//! Clean-room Movavi Video Editor 2027 `.mepx` / `.mepj` / `.mepb` project importer & exporter
//! (with `VE_EditorSerialization.dll` / `VE_EditorModel.dll` OID object-graph & PKZIP `.mepb` parity)
//! and Movavi Effects Store `.mpack` (`Package::InApp` `config_V4/config.json`) manifest & archive support.

use std::collections::{BTreeMap, BTreeSet};

use filmcraft_geom::Vec2;
use filmcraft_project::graphic::{ensure_layer_uids, new_shape_layer, new_text_layer};
use filmcraft_project::{
    Caption, CaptionFormat, CaptionTrack, ClipId, EffectInstance, ItemId, ItemKind, Keyframe, Label, Marker, MarkerId, MarkerKind, Param, ParamValue, Project,
    Sequence, TrackId, TrackItem, TrackKind, Transition, TransitionAlign, TransitionId, find_effect,
};
use filmcraft_time::{FrameRate, Tick};
use roxmltree::Node;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::common::{
    Builder, MAX_IMPORTED_TRACKS, MediaSpec, db_to_gain, empty_sequence, file_name, file_stem, gain_to_db, item_path, kind_from_ext, plausible_rate,
    rate_from_f64, resolve_path, set_param, settings_for, standard_effects, transition_effect, transition_name,
};
use crate::prproj::{crc32_bytes, decode_text_bytes, inflate_raw_deflate, is_gzip, maybe_decompress};
use crate::xml::{child, elements, parse as parse_xml};
use crate::{Error, ExportOptions, ImportOptions, Imported, Report, Result};

const MOVAVI_FMT: &str = "Movavi project";
const MAX_PACK_ITEMS: usize = 4096;
const MAX_ZIP_ENTRIES: usize = 2048;
const MAX_ZIP_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const ZIP_LOCAL_SIG: u32 = 0x0403_4B50;
const ZIP_CENTRAL_SIG: u32 = 0x0201_4B50;
const ZIP_EOCD_SIG: u32 = 0x0605_4B50;

fn parse_err(msg: impl Into<String>) -> Error {
    Error::Parse { format: MOVAVI_FMT, message: msg.into() }
}

/// Whether `bytes` begins with a PKZIP local file header (`PK\x03\x04`).
pub fn is_pkzip(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[..4] == [0x50, 0x4B, 0x03, 0x04]
}

/// Extracted in-memory entry from a `.mepb` / `.mepx` / `.mpack` PKZIP archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntry {
    pub name: String,
    pub data: Vec<u8>,
}

/// Safely extracts entries from an in-memory PKZIP archive (Stored `0` and Deflated `8`).
pub fn extract_zip_entries(bytes: &[u8]) -> Result<Vec<ZipEntry>> {
    if !is_pkzip(bytes) {
        return Err(parse_err("expected PKZIP header"));
    }
    let mut entries = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= bytes.len() && entries.len() < MAX_ZIP_ENTRIES {
        let sig = read_u32_le(bytes, pos);
        if sig == ZIP_CENTRAL_SIG || sig == ZIP_EOCD_SIG {
            break;
        }
        if sig != ZIP_LOCAL_SIG {
            break;
        }
        if pos + 30 > bytes.len() {
            return Err(parse_err("truncated PKZIP local header"));
        }
        let flags = read_u16_le(bytes, pos + 6);
        if flags & 0x01 != 0 {
            return Err(parse_err("encrypted PKZIP entry is not supported"));
        }
        let method = read_u16_le(bytes, pos + 8);
        let expected_crc = read_u32_le(bytes, pos + 14);
        let comp_sz = read_u32_le(bytes, pos + 18) as usize;
        let uncomp_sz = read_u32_le(bytes, pos + 22) as usize;
        let name_len = usize::from(read_u16_le(bytes, pos + 26));
        let extra_len = usize::from(read_u16_le(bytes, pos + 28));
        let name_start = pos + 30;
        let data_start = name_start.saturating_add(name_len).saturating_add(extra_len);
        let data_end = data_start.saturating_add(comp_sz);
        if data_end > bytes.len() {
            return Err(parse_err("truncated PKZIP entry payload"));
        }
        if uncomp_sz > MAX_ZIP_ENTRY_BYTES || comp_sz > MAX_ZIP_ENTRY_BYTES {
            return Err(parse_err("PKZIP entry exceeds maximum allowed size"));
        }
        let raw_name = String::from_utf8_lossy(&bytes[name_start..name_start + name_len]).replace('\\', "/");
        if is_safe_zip_path(&raw_name) && !raw_name.ends_with('/') {
            let slice = &bytes[data_start..data_end];
            let data = decode_zip_payload(method, slice, expected_crc, flags)?;
            entries.push(ZipEntry { name: raw_name, data });
        }
        pos = data_end;
    }
    Ok(entries)
}

fn decode_zip_payload(method: u16, slice: &[u8], expected_crc: u32, flags: u16) -> Result<Vec<u8>> {
    let data = match method {
        0 => slice.to_vec(),
        8 => inflate_raw_deflate(slice)?,
        other => return Err(parse_err(format!("unsupported PKZIP compression method {other}"))),
    };
    if data.len() > MAX_ZIP_ENTRY_BYTES {
        return Err(parse_err("decompressed PKZIP entry exceeds size limit"));
    }
    if flags & 0x08 == 0 && expected_crc != 0 && crc32_bytes(&data) != expected_crc {
        return Err(parse_err("PKZIP entry CRC-32 mismatch"));
    }
    Ok(data)
}

fn is_safe_zip_path(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.contains(':') {
        return false;
    }
    !name.split('/').any(|seg| seg == "..")
}

fn read_u16_le(b: &[u8], off: usize) -> u16 {
    b.get(off..off + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_le(b: &[u8], off: usize) -> u32 {
    b.get(off..off + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Builds a deterministic Stored PKZIP archive with IEEE CRC-32 central directory entries.
pub fn build_stored_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data) in entries {
        let nb = name.as_bytes();
        let sz = data.len() as u32;
        let crc = crc32_bytes(data);
        let local_off = out.len() as u32;

        out.extend_from_slice(&ZIP_LOCAL_SIG.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&sz.to_le_bytes());
        out.extend_from_slice(&sz.to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);

        central.extend_from_slice(&ZIP_CENTRAL_SIG.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&sz.to_le_bytes());
        central.extend_from_slice(&sz.to_le_bytes());
        central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&local_off.to_le_bytes());
        central.extend_from_slice(nb);
    }
    let cd_off = out.len() as u32;
    let cd_sz = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_sz.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn find_zip_project_document(bytes: &[u8]) -> Result<String> {
    let entries = extract_zip_entries(bytes)?;
    let score = |name: &str| -> u8 {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".mepx") || lower.ends_with(".mepj") {
            4
        } else if lower.contains("project") && (lower.ends_with(".xml") || lower.ends_with(".json")) {
            3
        } else if lower.ends_with(".xml") || (lower.ends_with(".json") && !lower.contains("config")) {
            2
        } else {
            0
        }
    };
    let best = entries.iter().filter(|e| score(&e.name) > 0).max_by_key(|e| score(&e.name)).ok_or_else(|| parse_err("ZIP archive contains no Movavi project descriptor"))?;
    decode_document_text(&best.data)
}

fn decode_document_text(bytes: &[u8]) -> Result<String> {
    if is_gzip(bytes) || bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return maybe_decompress(bytes);
    }
    if let Ok(s) = decode_text_bytes(bytes) {
        return Ok(s);
    }
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    Ok(stripped.iter().map(|&c| c as char).collect())
}

/// Whether `bytes` (with optional file `extension`) looks like a Movavi `.mepx` / `.mepj` / `.mepb` project.
pub fn is_movavi_project(bytes: &[u8], extension: Option<&str>) -> bool {
    if let Some(ext) = extension {
        let clean = ext.trim_start_matches('.').to_ascii_lowercase();
        if matches!(clean.as_str(), "mepx" | "mepj" | "mepb") {
            return true;
        }
    }
    if is_pkzip(bytes) {
        return find_zip_project_document(bytes).is_ok_and(|s| sniff_movavi_text(&s));
    }
    let decoded = if is_gzip(bytes) {
        maybe_decompress(bytes).unwrap_or_default()
    } else {
        String::from_utf8_lossy(&bytes[..bytes.len().min(8192)]).into_owned()
    };
    sniff_movavi_text(&decoded)
}

fn sniff_movavi_text(decoded: &str) -> bool {
    let head = decoded.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with('<') {
        head.contains("<MovaviProject")
            || head.contains("<MepxProject")
            || head.contains("<MovaviVideoEditor")
            || (head.contains("Timeline::Object") && (head.contains("<Predeclare") || head.contains("<Object") || head.contains("RootObject")))
    } else if head.starts_with('{') {
        ((head.contains("\"mepx\"") || head.contains("\"movavi\"") || head.contains("\"Movavi\""))
            && (head.contains("\"tracks\"") || head.contains("\"timeline\"")))
            || (head.contains("Timeline::Object") && (head.contains("\"RootRef\"") || head.contains("\"RootObject\"") || head.contains("\"Data\"")))
    } else {
        false
    }
}

/// Import a Movavi `.mepx` / `.mepj` / `.mepb` timeline document (JSON, XML, OID Object Graph, gzipped, or PKZIP `.mepb`).
pub fn import(bytes: &[u8], opts: &ImportOptions) -> Result<(Imported, Report)> {
    let text = if is_pkzip(bytes) { find_zip_project_document(bytes)? } else { decode_document_text(bytes)? };
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(Error::Empty);
    }
    let mut report = Report::default();
    let mut imported = if trimmed.starts_with('<') {
        import_xml(trimmed, opts, &mut report)?
    } else if trimmed.starts_with('{') {
        import_json(trimmed, opts, &mut report)?
    } else {
        return Err(parse_err("expected JSON, XML, or PKZIP Movavi project document"));
    };
    crate::bound_start_timecodes(&mut imported, &mut report);
    Ok((imported, report))
}

// ---------------------------------------------------------------------------------------------
// Shared Sequence & Context Types
// ---------------------------------------------------------------------------------------------

struct SeqSpec {
    title: String,
    width: u32,
    height: u32,
    rate: FrameRate,
    sample_rate: u32,
}

struct MovaviImportCtx<'a> {
    opts: &'a ImportOptions,
    spec: &'a SeqSpec,
    media_map: BTreeMap<String, String>,
    b: Builder,
    report: &'a mut Report,
}

fn parse_rational_or_fps(meta: &Value, root: &Value) -> FrameRate {
    let num = i64_field(meta, &["frameRateN", "fpsNum"]).or_else(|| i64_field(root, &["frameRateN", "fpsNum"]));
    let den = i64_field(meta, &["frameRateD", "fpsDen"]).or_else(|| i64_field(root, &["frameRateD", "fpsDen"]));
    if let (Some(n), Some(d)) = (num, den)
        && n > 0
        && d > 0
    {
        let r = FrameRate::new(n, d);
        if plausible_rate(r) {
            return r;
        }
    }
    let fps = f64_field(meta, &["fps", "frameRate", "rate"]).or_else(|| f64_field(root, &["fps", "frameRate", "rate"])).unwrap_or(30.0);
    rate_from_f64(fps)
}

fn read_seq_spec(root: &Value, opts: &ImportOptions) -> SeqSpec {
    let meta = root.get("project").or_else(|| root.get("settings")).or_else(|| root.get("timeline")).unwrap_or(root);
    let res = meta.get("resolution").unwrap_or(meta);
    let width = u32_field(res, &["width", "frameWidth"]).or_else(|| u32_field(root, &["width", "frameWidth"])).unwrap_or(1920).clamp(16, 16384);
    let height = u32_field(res, &["height", "frameHeight"]).or_else(|| u32_field(root, &["height", "frameHeight"])).unwrap_or(1080).clamp(16, 16384);
    let rate = parse_rational_or_fps(meta, root);
    let sample_rate = u32_field(meta, &["sampleRate", "audioSampleRate"]).or_else(|| u32_field(root, &["sampleRate"])).unwrap_or(48_000).clamp(8_000, 192_000);
    let title = str_field(meta, &["title", "name"])
        .or_else(|| str_field(root, &["title", "name"]))
        .or_else(|| opts.name.clone())
        .unwrap_or_else(|| "Movavi Project".to_string());
    SeqSpec { title, width, height, rate, sample_rate }
}

// ---------------------------------------------------------------------------------------------
// `VE_EditorSerialization.dll` / `VE_EditorModel.dll` OID Object-Graph Normalizer (JSON & XML)
// ---------------------------------------------------------------------------------------------

fn is_oid_json_graph(root: &Value) -> bool {
    root.get("RootRef").is_some()
        || root.get("RootObject").is_some()
        || root.get("predeclarations").is_some()
        || root.get("Data").and_then(Value::as_object).is_some_and(|m| m.values().any(|v| v.get("typeName").is_some()))
        || root.get("Data").and_then(Value::as_array).is_some_and(|a| a.iter().any(|v| v.get("typeName").is_some()))
}

fn normalize_oid_json_to_mepx(root: &Value, opts: &ImportOptions) -> Result<Value> {
    let mut objects: BTreeMap<String, Value> = BTreeMap::new();
    let mut predecl_types: BTreeMap<String, String> = BTreeMap::new();
    if let Some(arr) = root.get("predeclarations").and_then(Value::as_array) {
        for p in arr.iter().take(16384) {
            if let (Some(oid), Some(tn)) = (oid_string(p.get("oid")), str_field(p, &["typeName", "type"])) {
                predecl_types.insert(oid, tn);
            }
        }
    }
    collect_oid_data_entries(root.get("Data").or_else(|| root.get("objects")), &predecl_types, &mut objects);
    if objects.is_empty() {
        return Err(parse_err("EditorSerialization OID graph contains no Data objects"));
    }
    let root_oid = oid_string(root.get("RootRef"))
        .or_else(|| oid_string(root.get("RootObject")))
        .or_else(|| root.get("RootObject").and_then(|o| oid_string(o.get("oid"))))
        .or_else(|| find_oid_by_type(&objects, "Timeline::Object"))
        .ok_or_else(|| parse_err("EditorSerialization OID graph has no Timeline::Object root"))?;
    convert_oid_table_to_mepx(&objects, &root_oid, opts.name.as_deref())
}

fn collect_oid_data_entries(data_opt: Option<&Value>, predecl: &BTreeMap<String, String>, out: &mut BTreeMap<String, Value>) {
    let Some(data) = data_opt else { return };
    if let Some(map) = data.as_object() {
        for (k, v) in map.iter().take(16384) {
            let mut obj = v.clone();
            if obj.get("typeName").is_none()
                && let Some(tn) = predecl.get(k)
                && let Some(m) = obj.as_object_mut()
            {
                m.insert("typeName".into(), json!(tn));
            }
            out.insert(k.clone(), obj);
        }
    } else if let Some(arr) = data.as_array() {
        for v in arr.iter().take(16384) {
            let Some(oid) = oid_string(v.get("oid").or_else(|| v.get("id"))) else { continue };
            let mut obj = v.clone();
            if obj.get("typeName").is_none()
                && let Some(tn) = predecl.get(&oid)
                && let Some(m) = obj.as_object_mut()
            {
                m.insert("typeName".into(), json!(tn));
            }
            out.insert(oid, obj);
        }
    }
}

fn is_oid_xml_graph(root: Node<'_, '_>) -> bool {
    let tag = root.tag_name().name();
    if tag == "Serialization" || tag == "MovaviSerialization" || root.attribute("rootRef").is_some() || root.attribute("RootRef").is_some() {
        return true;
    }
    elements(root).any(|n| matches!(n.tag_name().name(), "RootObject" | "RootRef" | "predeclarations" | "Predeclarations" | "Data"))
}

fn normalize_oid_xml_to_mepx(root: Node<'_, '_>, opts: &ImportOptions) -> Result<Value> {
    let mut predecl: BTreeMap<String, String> = BTreeMap::new();
    let mut objects: BTreeMap<String, Value> = BTreeMap::new();
    let mut root_oid = root.attribute("rootRef").or_else(|| root.attribute("RootRef")).map(str::to_string);

    for node in elements(root) {
        let tag = node.tag_name().name();
        if matches!(tag, "RootObject" | "RootRef") {
            root_oid = node.attribute("oid").or_else(|| node.attribute("ref")).map(str::to_string).or_else(|| node.text().map(|s| s.trim().to_string()));
        } else if tag.eq_ignore_ascii_case("predeclarations") {
            for p in elements(node) {
                if let (Some(oid), Some(tn)) = (p.attribute("oid"), p.attribute("typeName").or_else(|| p.attribute("type"))) {
                    predecl.insert(oid.to_string(), tn.to_string());
                }
            }
        } else if tag.eq_ignore_ascii_case("data") || tag.eq_ignore_ascii_case("objects") {
            for obj_node in elements(node).take(16384) {
                if let Some((oid, val)) = xml_oid_object_to_json(obj_node, &predecl) {
                    objects.insert(oid, val);
                }
            }
        } else if node.attribute("oid").is_some()
            && let Some((oid, val)) = xml_oid_object_to_json(node, &predecl)
        {
            objects.insert(oid, val);
        }
    }
    let target_root = root_oid.filter(|s| !s.is_empty()).or_else(|| find_oid_by_type(&objects, "Timeline::Object")).ok_or_else(|| {
        parse_err("XML EditorSerialization OID graph has no Timeline::Object")
    })?;
    let title_hint = root.attribute("title").or_else(|| root.attribute("name")).or(opts.name.as_deref());
    convert_oid_table_to_mepx(&objects, &target_root, title_hint)
}

fn xml_oid_object_to_json(node: Node<'_, '_>, predecl: &BTreeMap<String, String>) -> Option<(String, Value)> {
    let oid = node.attribute("oid").or_else(|| node.attribute("id"))?.trim().to_string();
    let mut map = Map::new();
    for attr in node.attributes() {
        map.insert(attr.name().to_string(), parse_scalar_str(attr.value()));
    }
    if !map.contains_key("typeName") {
        let tag = node.tag_name().name();
        let inferred = if tag.eq_ignore_ascii_case("object") { predecl.get(&oid).cloned() } else { Some(tag.to_string()) };
        if let Some(tn) = inferred {
            map.insert("typeName".into(), json!(tn));
        }
    }
    for sub in elements(node) {
        let key = sub.attribute("name").or_else(|| sub.attribute("key")).unwrap_or_else(|| sub.tag_name().name());
        let val = xml_property_node_to_json(sub);
        if let Some(existing) = map.get_mut(key) {
            if let Some(arr) = existing.as_array_mut() {
                arr.push(val);
            } else {
                let prev = existing.take();
                *existing = Value::Array(vec![prev, val]);
            }
        } else {
            map.insert(key.to_string(), val);
        }
    }
    Some((oid, Value::Object(map)))
}

fn xml_property_node_to_json(sub: Node<'_, '_>) -> Value {
    if let Some(r) = sub.attribute("ref").or_else(|| sub.attribute("oid"))
        && elements(sub).next().is_none()
        && sub.attributes().len() <= 2
    {
        return json!(r.trim());
    }
    let child_elems: Vec<Node<'_, '_>> = elements(sub).collect();
    if !child_elems.is_empty() {
        let all_items = child_elems
            .iter()
            .all(|c| matches!(c.tag_name().name().to_ascii_lowercase().as_str(), "item" | "ref" | "element" | "point" | "keyframe" | "clip" | "track" | "marker"));
        if all_items {
            return Value::Array(child_elems.into_iter().map(xml_property_node_to_json).collect());
        }
        let mut obj = Map::new();
        for a in sub.attributes() {
            if a.name() != "name" {
                obj.insert(a.name().to_string(), parse_scalar_str(a.value()));
            }
        }
        for c in child_elems {
            let ck = c.attribute("name").unwrap_or_else(|| c.tag_name().name());
            obj.insert(ck.to_string(), xml_property_node_to_json(c));
        }
        return Value::Object(obj);
    }
    if let Some(v) = sub.attribute("value") {
        return parse_scalar_str(v);
    }
    if sub.attributes().len() > usize::from(sub.attribute("name").is_some()) {
        let mut obj = Map::new();
        for a in sub.attributes() {
            if a.name() != "name" {
                obj.insert(a.name().to_string(), parse_scalar_str(a.value()));
            }
        }
        return Value::Object(obj);
    }
    parse_scalar_str(sub.text().unwrap_or("").trim())
}

fn parse_scalar_str(raw: &str) -> Value {
    let t = raw.trim();
    if t.eq_ignore_ascii_case("true") {
        Value::Bool(true)
    } else if t.eq_ignore_ascii_case("false") {
        Value::Bool(false)
    } else if let Ok(i) = t.parse::<i64>() {
        json!(i)
    } else if let Ok(f) = t.parse::<f64>()
        && f.is_finite()
    {
        json!(f)
    } else {
        json!(t)
    }
}

fn oid_string(v: Option<&Value>) -> Option<String> {
    let val = v?;
    if let Some(s) = val.as_str() {
        let t = s.trim();
        return (!t.is_empty()).then(|| t.to_string());
    }
    if let Some(u) = val.as_u64() {
        return Some(u.to_string());
    }
    if let Some(i) = val.as_i64() {
        return Some(i.to_string());
    }
    val.as_object().and_then(|m| oid_string(m.get("ref").or_else(|| m.get("oid"))))
}

fn oid_ref_list(v: Option<&Value>) -> Vec<Value> {
    let Some(val) = v else { return Vec::new() };
    if let Some(arr) = val.as_array() {
        return arr.clone();
    }
    if val.is_object() || val.is_string() || val.is_number() {
        return vec![val.clone()];
    }
    Vec::new()
}

fn resolve_oid<'a>(objects: &'a BTreeMap<String, Value>, item: &'a Value) -> &'a Value {
    if let Some(id) = oid_string(Some(item))
        && let Some(found) = objects.get(&id)
    {
        return found;
    }
    item
}

fn find_oid_by_type(objects: &BTreeMap<String, Value>, needle: &str) -> Option<String> {
    let low = needle.to_ascii_lowercase();
    objects
        .iter()
        .find(|(_, v)| str_field(v, &["typeName", "type"]).is_some_and(|t| t.to_ascii_lowercase().contains(&low)))
        .map(|(k, _)| k.clone())
}

fn convert_oid_table_to_mepx(objects: &BTreeMap<String, Value>, root_oid: &str, title_hint: Option<&str>) -> Result<Value> {
    let tl = objects.get(root_oid).or_else(|| find_oid_by_type(objects, "Timeline::Object").and_then(|k| objects.get(&k))).ok_or_else(|| {
        parse_err("missing Timeline::Object in EditorSerialization table")
    })?;
    let width = u32_field(tl, &["width", "frameWidth"]).unwrap_or(1920);
    let height = u32_field(tl, &["height", "frameHeight"]).unwrap_or(1080);
    let fps_n = i64_field(tl, &["frameRateN", "fpsNum"]).unwrap_or(30);
    let fps_d = i64_field(tl, &["frameRateD", "fpsDen"]).unwrap_or(1).max(1);
    let sample_rate = u32_field(tl, &["sampleRate"]).unwrap_or(48_000);
    let title = str_field(tl, &["title", "name"]).or_else(|| title_hint.map(str::to_string)).unwrap_or_else(|| "Movavi OID Project".into());

    let media = collect_oid_resources(objects, tl);
    let mut tracks = Vec::new();
    for (field, default_kind) in [("videoTracks", "video"), ("overlayTracks", "video"), ("titleTracks", "title"), ("audioTracks", "audio"), ("tracks", "video")]
    {
        for tr_ref in oid_ref_list(tl.get(field)) {
            let tr_obj = resolve_oid(objects, &tr_ref);
            tracks.push(convert_oid_track(objects, tr_obj, default_kind));
        }
    }
    if let Some(main_aud) = tl.get("mainAudioTrack") {
        let tr_obj = resolve_oid(objects, main_aud);
        if tr_obj.is_object() {
            tracks.push(convert_oid_track(objects, tr_obj, "audio"));
        }
    }
    let markers: Vec<Value> = oid_ref_list(tl.get("markers")).into_iter().map(|m| resolve_oid(objects, &m).clone()).collect();

    Ok(json!({
        "format": "mepx",
        "project": {
            "title": title,
            "width": width,
            "height": height,
            "frameRateN": fps_n,
            "frameRateD": fps_d,
            "sampleRate": sample_rate,
        },
        "media": media,
        "timeline": {
            "tracks": tracks,
            "markers": markers,
        }
    }))
}

fn collect_oid_resources(objects: &BTreeMap<String, Value>, tl: &Value) -> Vec<Value> {
    let mut media = Vec::new();
    let mut seen = BTreeSet::new();
    for r in oid_ref_list(tl.get("resources")) {
        if let Some(id) = oid_string(Some(&r)) {
            let obj = resolve_oid(objects, &r);
            if let Some(path) = str_field(obj, &["path", "filePath", "fileName", "source", "url", "file"])
                && seen.insert(id.clone())
            {
                let dur = f64_field(obj, &["duration", "sourceDuration", "length"]);
                media.push(json!({ "id": id, "path": path, "duration": dur }));
            }
        }
    }
    for (oid, obj) in objects {
        let tn = str_field(obj, &["typeName", "type"]).unwrap_or_default().to_ascii_lowercase();
        if (tn.contains("media::source") || tn.contains("overlaysource") || tn.contains("package::resource"))
            && let Some(path) = str_field(obj, &["path", "filePath", "fileName", "source", "url", "file"])
            && seen.insert(oid.clone())
        {
            let dur = f64_field(obj, &["duration", "sourceDuration", "length"]);
            media.push(json!({ "id": oid, "path": path, "duration": dur }));
        }
    }
    media
}

fn convert_oid_track(objects: &BTreeMap<String, Value>, tr_obj: &Value, fallback_kind: &str) -> Value {
    let tn = str_field(tr_obj, &["typeName", "type", "kind"]).unwrap_or_else(|| fallback_kind.into());
    let low = tn.to_ascii_lowercase();
    let kind = if low.contains("audio") {
        "audio"
    } else if low.contains("label") || low.contains("title") {
        "title"
    } else {
        fallback_kind
    };
    let name = str_field(tr_obj, &["name", "title"]).unwrap_or_else(|| format!("Track {}", u32_field(tr_obj, &["trackLevel"]).unwrap_or(1)));
    let muted = tr_obj.get("muted").and_then(Value::as_bool).unwrap_or(false);
    let mut clips = Vec::new();
    for key in ["clips", "items", "labels", "segments"] {
        for c_ref in oid_ref_list(tr_obj.get(key)) {
            let c_obj = resolve_oid(objects, &c_ref);
            clips.push(convert_oid_clip(objects, c_obj));
        }
    }
    let mut transitions = Vec::new();
    for t_ref in oid_ref_list(tr_obj.get("transitions")) {
        transitions.push(resolve_oid(objects, &t_ref).clone());
    }
    json!({
        "name": name,
        "type": kind,
        "muted": muted,
        "clips": clips,
        "transitions": transitions,
    })
}

fn convert_oid_clip(objects: &BTreeMap<String, Value>, c_obj: &Value) -> Value {
    let mut out = c_obj.as_object().cloned().unwrap_or_default();
    if let Some(timing_ref) = c_obj.get("timing").or_else(|| c_obj.get("clipTiming")) {
        let timing = resolve_oid(objects, timing_ref);
        if let Some(tm) = timing.as_object() {
            for (k, v) in tm {
                out.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
    }
    if let Some(src_pos) = f64_field(&Value::Object(out.clone()), &["sourcePosition"]) {
        out.entry("trimIn").or_insert_with(|| json!(src_pos));
    }
    if let Some(spd) = f64_field(&Value::Object(out.clone()), &["scriptSpeed"]) {
        out.entry("speed").or_insert_with(|| json!(spd));
    }
    if !out.contains_key("duration")
        && let Some(sd) = f64_field(&Value::Object(out.clone()), &["sourceDuration"])
    {
        let spd = f64_field(&Value::Object(out.clone()), &["speed", "scriptSpeed"]).unwrap_or(1.0).max(0.01);
        out.insert("duration".into(), json!(sd / spd));
    }
    if let Some(res_val) = c_obj.get("resource").or_else(|| c_obj.get("resource_id")).or_else(|| c_obj.get("mediaSource")) {
        if let Some(res_oid) = oid_string(Some(res_val)) {
            let resolved = resolve_oid(objects, res_val);
            if let Some(p) = str_field(resolved, &["path", "filePath", "fileName", "source", "url"]) {
                out.insert("source".into(), json!(p));
            } else {
                out.insert("resourceId".into(), json!(res_oid));
            }
        }
    }
    let tn = str_field(c_obj, &["typeName", "type"]).unwrap_or_default().to_ascii_lowercase();
    if tn.contains("timeline::label") {
        out.insert("type".into(), json!("title"));
    }
    resolve_oid_clip_attachments(objects, c_obj, &mut out);
    Value::Object(out)
}

fn resolve_oid_clip_attachments(objects: &BTreeMap<String, Value>, c_obj: &Value, out: &mut Map<String, Value>) {
    let mut fx_list: Vec<Value> = oid_ref_list(c_obj.get("effects")).into_iter().map(|r| resolve_oid(objects, &r).clone()).collect();
    if let Some(stab_ref) = c_obj.get("stabilization") {
        let stab = resolve_oid(objects, stab_ref);
        if stab.is_object() {
            let smooth = f64_field(stab, &["smoothness", "amount", "strength"]).unwrap_or(50.0);
            fx_list.push(json!({ "id": "Stabilization::Object", "params": { "smoothness": smooth } }));
        }
    }
    if !fx_list.is_empty() {
        out.insert("effects".into(), Value::Array(fx_list));
    }
    if let Some(tr_ref) = c_obj.get("transformation").or_else(|| c_obj.get("transformationEnvelope")) {
        let tr = resolve_oid(objects, tr_ref);
        if tr.is_object() {
            out.insert("transform".into(), tr.clone());
        }
    }
    if let Some(cr_ref) = c_obj.get("cropEnvelope").or_else(|| c_obj.get("crop")) {
        let cr = resolve_oid(objects, cr_ref);
        if cr.is_object() {
            out.insert("crop".into(), cr.clone());
        }
    }
    if let Some(ve_ref) = c_obj.get("volumeEnvelope") {
        let ve = resolve_oid(objects, ve_ref);
        if let Some(pts) = ve.get("points").or_else(|| ve.get("keyframes")).and_then(Value::as_array) {
            out.insert("volumeKeyframes".into(), Value::Array(pts.clone()));
        } else if ve.is_array() {
            out.insert("volumeKeyframes".into(), ve.clone());
        }
    }
    if let Some(tr_in) = c_obj.get("transition").or_else(|| c_obj.get("transitionHalf")) {
        let tr_obj = resolve_oid(objects, tr_in);
        if tr_obj.is_object() || tr_obj.is_string() {
            out.insert("transitionIn".into(), tr_obj.clone());
        }
    }
}

// ---------------------------------------------------------------------------------------------
// JSON `.mepx` / `.mepj` Importer
// ---------------------------------------------------------------------------------------------

fn import_json(text: &str, opts: &ImportOptions, report: &mut Report) -> Result<Imported> {
    let raw_root: Value = serde_json::from_str(text).map_err(|e| parse_err(e.to_string()))?;
    let root = if is_oid_json_graph(&raw_root) {
        report.info("Imported Movavi EditorSerialization OID object-graph project");
        normalize_oid_json_to_mepx(&raw_root, opts)?
    } else {
        raw_root
    };
    import_normalized_json(&root, opts, report)
}

fn import_normalized_json(root: &Value, opts: &ImportOptions, report: &mut Report) -> Result<Imported> {
    let spec = read_seq_spec(root, opts);
    let mut b = Builder::new(&spec.title);
    let media_map = collect_json_media_table(root, opts, &spec, &mut b);

    let mut settings = settings_for(spec.rate, spec.width, spec.height, false);
    settings.sample_rate = spec.sample_rate;
    let seq_id = b.reserve_sequence(&spec.title, settings.clone(), None);
    b.top.push(seq_id);
    let mut seq = empty_sequence(settings);

    let mut ctx = MovaviImportCtx { opts, spec: &spec, media_map, b, report };
    let timeline = root.get("timeline").unwrap_or(root);
    let mut any_tracks = false;
    if let Some(tracks) = timeline.get("tracks").or_else(|| root.get("tracks")).and_then(Value::as_array) {
        any_tracks = true;
        for tr in tracks.iter().take(MAX_IMPORTED_TRACKS) {
            let tkind = str_field(tr, &["type", "kind", "trackType"]).unwrap_or_else(|| "video".into());
            import_json_track(&mut ctx, &mut seq, tr, &tkind);
        }
    }
    for (key, tkind) in [("videoTracks", "video"), ("overlayTracks", "overlay"), ("titleTracks", "title"), ("audioTracks", "audio")] {
        if let Some(arr) = timeline.get(key).or_else(|| root.get(key)).and_then(Value::as_array) {
            any_tracks = true;
            for tr in arr.iter().take(MAX_IMPORTED_TRACKS) {
                import_json_track(&mut ctx, &mut seq, tr, tkind);
            }
        }
    }
    if !any_tracks {
        let _ = ctx.b.ensure_tracks(&mut seq, TrackKind::Video, 1);
        let _ = ctx.b.ensure_tracks(&mut seq, TrackKind::Audio, 1);
    }
    import_json_markers(&mut ctx, &mut seq, timeline, root);
    import_json_captions(&mut ctx, &mut seq, timeline, root);
    import_json_blocks(&mut ctx, &mut seq, timeline, root);

    ctx.b.put_sequence(seq_id, seq);
    Ok(ctx.b.finish())
}

fn collect_json_media_table(root: &Value, opts: &ImportOptions, spec: &SeqSpec, b: &mut Builder) -> BTreeMap<String, String> {
    let mut id_to_path = BTreeMap::new();
    for key in ["media", "resources", "files", "sources"] {
        let Some(arr) = root.get(key).and_then(Value::as_array) else { continue };
        for entry in arr.iter().take(4096) {
            let Some(raw_path) = str_field(entry, &["path", "filePath", "fileName", "source", "url", "file"]) else { continue };
            let resolved = resolve_path(&raw_path, opts.base_dir.as_deref());
            let name = str_field(entry, &["name", "title"]).unwrap_or_else(|| file_name(&resolved).to_string());
            let dur = f64_field(entry, &["duration", "durationSec", "length"]).map(|s| Tick::from_seconds_f64(s.max(0.0)));
            let mkind = kind_from_ext(&resolved);
            let mspec = MediaSpec {
                duration: dur,
                video: (mkind != filmcraft_media::MediaKind::AudioOnly).then_some((spec.width, spec.height, spec.rate)),
                audio: Some((spec.sample_rate, 2)),
                start_tc: None,
                kind: Some(mkind),
            };
            let _ = b.file_media(&resolved, &name, &resolved, &mspec, None);
            if let Some(id) = str_field(entry, &["id", "mediaId", "resourceId", "oid"]) {
                id_to_path.insert(id, resolved);
            } else if let Some(num_id) = entry.get("id").or_else(|| entry.get("oid")).and_then(Value::as_u64) {
                id_to_path.insert(num_id.to_string(), resolved);
            }
        }
    }
    id_to_path
}

fn import_json_track(ctx: &mut MovaviImportCtx<'_>, seq: &mut Sequence, tr: &Value, track_type: &str) {
    let lower = track_type.to_ascii_lowercase();
    let is_audio = lower.contains("audio") || lower.contains("music") || lower.contains("voice");
    let is_title_track = lower.contains("title") || lower.contains("text") || lower.contains("caption") || lower.contains("callout");
    let kind = if is_audio { TrackKind::Audio } else { TrackKind::Video };

    let track_idx = seq.tracks(kind).len();
    if !ctx.b.ensure_tracks(seq, kind, track_idx + 1) {
        return;
    }
    if let Some(tname) = str_field(tr, &["name", "title"])
        && !tname.is_empty()
    {
        seq.tracks_mut(kind)[track_idx].name = tname;
    }
    if let Some(muted) = tr.get("muted").and_then(Value::as_bool) {
        seq.tracks_mut(kind)[track_idx].muted = muted;
        if kind == TrackKind::Video && muted {
            seq.tracks_mut(kind)[track_idx].enabled = false;
        }
    }

    let clips = tr.get("clips").or_else(|| tr.get("items")).or_else(|| tr.get("segments")).and_then(Value::as_array);
    let mut placed_clips: Vec<(ClipId, Option<(String, Tick)>)> = Vec::new();
    let mut cursor = Tick::ZERO;
    if let Some(arr) = clips {
        for clip_val in arr.iter().take(4096) {
            if let Some((cid, end_tick, inline_tr)) = import_json_clip(ctx, seq, clip_val, kind, is_title_track, track_idx, cursor) {
                cursor = end_tick;
                placed_clips.push((cid, inline_tr));
            }
        }
    }

    for idx in 0..placed_clips.len() {
        if let Some((ref tr_name, tr_dur)) = placed_clips[idx].1
            && tr_dur > Tick::ZERO
        {
            let to_id = placed_clips[idx].0;
            let from_id = idx.checked_sub(1).map(|prev| placed_clips[prev].0);
            add_movavi_transition(ctx, seq, kind, track_idx, (from_id, Some(to_id)), tr_name, tr_dur);
        }
    }

    if let Some(tr_arr) = tr.get("transitions").and_then(Value::as_array) {
        for tv in tr_arr.iter().take(1024) {
            let name = str_field(tv, &["type", "name", "id", "preset", "transitionId"]).unwrap_or_else(|| "CrossDissolve".into());
            let dur_s = f64_field(tv, &["duration", "durationSec", "length"]).unwrap_or(0.5).clamp(0.04, 30.0);
            let dur = Tick::from_seconds_f64(dur_s);
            let pos_opt = f64_field(tv, &["position", "start", "time"]).map(|s| Tick::from_seconds_f64(s.max(0.0)));
            attach_explicit_transition(ctx, seq, kind, track_idx, &name, dur, pos_opt);
        }
    }
}

fn import_json_clip(
    ctx: &mut MovaviImportCtx<'_>,
    seq: &mut Sequence,
    cv: &Value,
    kind: TrackKind,
    is_title_track: bool,
    track_idx: usize,
    cursor: Tick,
) -> Option<(ClipId, Tick, Option<(String, Tick)>)> {
    let start = read_tick_seconds_or_ms(cv, &["start", "position", "timelineStart", "timelinePos", "timelinePosition"], &["startMs", "positionMs"])
        .unwrap_or(cursor);
    let trim_in = read_tick_seconds_or_ms(cv, &["in", "trimIn", "sourceIn", "trimStart", "sourcePosition"], &["inMs", "trimInMs"]).unwrap_or(Tick::ZERO);
    let trim_out = read_tick_seconds_or_ms(cv, &["out", "trimOut", "sourceOut", "trimEnd"], &["outMs", "trimOutMs"]);
    let speed = f64_field(cv, &["speed", "playbackRate", "scriptSpeed"]).filter(|&s| s.is_finite() && (0.01..=100.0).contains(&s)).unwrap_or(1.0);
    let explicit_dur = read_tick_seconds_or_ms(cv, &["duration", "durationSec", "length"], &["durationMs", "lengthMs"]);
    let duration = explicit_dur
        .or_else(|| trim_out.filter(|&o| o > trim_in).map(|o| Tick(((o.0 - trim_in.0) as f64 / speed).round() as i64)))
        .unwrap_or_else(|| Tick::from_seconds_f64(4.0))
        .max(ctx.spec.rate.frame_duration());

    let text_overlay = cv.get("text").or_else(|| cv.get("titleText")).or_else(|| cv.get("callout"));
    let is_graphic = kind == TrackKind::Video
        && (is_title_track
            || text_overlay.is_some()
            || str_field(cv, &["type", "clipType"]).is_some_and(|t| matches!(t.to_ascii_lowercase().as_str(), "title" | "text" | "callout" | "sticker")));

    let mut ti = if is_graphic {
        build_graphic_clip_item(cv, start, duration, ctx.spec, &mut ctx.b)
    } else {
        build_media_clip_item(ctx, cv, kind, start, duration, trim_in, speed)?
    };

    apply_json_clip_audio(&mut ti, cv, kind);
    apply_json_clip_transform_and_crop(&mut ti, cv, ctx.spec, kind);
    apply_json_clip_effects(&mut ti, cv, ctx.report);

    let inline_tr = parse_inline_transition(cv);
    let cid = ti.id;
    let end_tick = ti.end();
    if track_idx < seq.tracks(kind).len() {
        let overlaps = seq.tracks(kind)[track_idx].items.iter().any(|o| o.start < ti.end() && ti.start < o.end());
        if overlaps {
            let _ = ctx.b.place(seq, kind, track_idx, ti);
        } else {
            seq.tracks_mut(kind)[track_idx].items.push(ti);
            seq.tracks_mut(kind)[track_idx].sort();
        }
    }
    Some((cid, end_tick, inline_tr))
}

fn build_media_clip_item(
    ctx: &mut MovaviImportCtx<'_>,
    cv: &Value,
    kind: TrackKind,
    start: Tick,
    duration: Tick,
    trim_in: Tick,
    speed: f64,
) -> Option<TrackItem> {
    let raw_ref = str_field(cv, &["source", "path", "filePath", "fileName", "url", "file"])
        .or_else(|| str_field(cv, &["mediaId", "resourceId", "resource_id"]).and_then(|id| ctx.media_map.get(&id).cloned()))
        .or_else(|| {
            cv.get("mediaId").or_else(|| cv.get("resourceId")).and_then(Value::as_u64).and_then(|id| ctx.media_map.get(&id.to_string()).cloned())
        })?;
    let resolved = resolve_path(&raw_ref, ctx.opts.base_dir.as_deref());
    let name = str_field(cv, &["name", "title"]).unwrap_or_else(|| file_stem(&resolved).to_string());
    let mkind = if kind == TrackKind::Audio { filmcraft_media::MediaKind::AudioOnly } else { kind_from_ext(&resolved) };
    let mspec = MediaSpec {
        duration: Some(trim_in + Tick(((duration.0 as f64) * speed).round() as i64)),
        video: (kind == TrackKind::Video).then_some((ctx.spec.width, ctx.spec.height, ctx.spec.rate)),
        audio: Some((ctx.spec.sample_rate, 2)),
        start_tc: None,
        kind: Some(mkind),
    };
    let item_id = ctx.b.file_media(&resolved, file_name(&resolved), &resolved, &mspec, None);
    let mut item = ctx.b.clip(item_id, kind, &name, start, duration, trim_in);
    item.speed = speed;
    item.scale_to_frame = cv.get("scaleToFrame").and_then(Value::as_bool).unwrap_or(true);
    Some(item)
}

fn build_graphic_clip_item(cv: &Value, start: Tick, duration: Tick, spec: &SeqSpec, b: &mut Builder) -> TrackItem {
    let caption = extract_caption_string(cv);
    let name = str_field(cv, &["name", "title"]).unwrap_or_else(|| {
        let line = caption.lines().next().unwrap_or("Title").trim();
        if line.is_empty() { "Title".to_string() } else { line.chars().take(32).collect() }
    });
    let gfx_id = b.p.add_item(&name, Label::Lavender, ItemKind::Graphic { width: spec.width, height: spec.height, rate: spec.rate }, None);
    let mut ti = b.clip(gfx_id, TrackKind::Video, &name, start, duration, Tick::ZERO);

    let font_size = f64_field(cv, &["fontSize", "size"]).unwrap_or(f64::from(spec.height) * 0.06).clamp(8.0, 400.0);
    let nx = f64_field(cv, &["x", "posX"]).unwrap_or(0.5);
    let ny = f64_field(cv, &["y", "posY"]).unwrap_or(0.82);
    let px = if (0.0..=1.0).contains(&nx) { nx * f64::from(spec.width) } else { nx };
    let py = if (0.0..=1.0).contains(&ny) { ny * f64::from(spec.height) } else { ny };

    let is_callout = cv.get("callout").is_some()
        || cv.get("backgroundBox").and_then(Value::as_bool).unwrap_or(false)
        || str_field(cv, &["type", "clipType", "style"]).is_some_and(|s| s.to_ascii_lowercase().contains("callout"));

    let mut layers = Vec::new();
    if is_callout {
        let explicit_w = f64_field(cv, &["textWidth", "boxWidth"]).filter(|&w| w > 16.0);
        let box_w = explicit_w.unwrap_or_else(|| (caption.chars().count().max(6) as f64 * font_size * 0.62).min(f64::from(spec.width) * 0.9));
        let box_h = font_size * 1.8;
        let mut bg = new_shape_layer(0, Vec2::new(px, py), Vec2::new(box_w, box_h), Vec::new());
        bg.params.insert("fill_color".into(), Param::new(ParamValue::Color([0.08, 0.10, 0.14, 0.85])));
        layers.push(bg);
    }
    let mut txt = new_text_layer(&caption, Vec2::new(px, py), font_size);
    txt.params.insert("align".into(), Param::new(ParamValue::Choice(1)));
    layers.push(txt);
    ensure_layer_uids(&mut layers);

    let insert_at = ti.effects.iter().position(|ef| ef.def().is_some_and(|d| d.intrinsic)).unwrap_or(ti.effects.len());
    for (offset, layer) in layers.into_iter().enumerate() {
        ti.effects.insert(insert_at + offset, layer);
    }
    ti
}

fn extract_caption_string(cv: &Value) -> String {
    if let Some(t) = cv.get("text") {
        if let Some(s) = t.as_str() {
            return s.to_string();
        }
        if let Some(s) = str_field(t, &["content", "value", "text", "caption"]) {
            return s;
        }
    }
    if let Some(c) = cv.get("callout") {
        if let Some(s) = c.as_str() {
            return s.to_string();
        }
        if let Some(s) = str_field(c, &["text", "label", "title"]) {
            return s;
        }
    }
    str_field(cv, &["titleText", "caption", "name"]).unwrap_or_else(|| "Title".into())
}

// ---------------------------------------------------------------------------------------------
// Clip Audio, Transform (Motion/Opacity/Crop/PanZoom), and Effect Mapping
// ---------------------------------------------------------------------------------------------

fn apply_json_clip_audio(ti: &mut TrackItem, cv: &Value, kind: TrackKind) {
    if let Some(db) = f64_field(cv, &["gainDb", "volumeDb"]) {
        ti.gain_db = db.clamp(-96.0, 24.0);
    } else if let Some(vol) = f64_field(cv, &["volume", "gain"]) {
        let linear = if vol > 4.0 { vol / 100.0 } else { vol.max(0.0) };
        ti.gain_db = gain_to_db(linear).clamp(-96.0, 24.0);
    }
    if cv.get("volumeNormalize").and_then(Value::as_bool) == Some(true) && ti.gain_db.abs() < 0.01 {
        ti.gain_db = 1.5;
    }
    if kind != TrackKind::Audio {
        return;
    }

    let mut kfs: Vec<Keyframe> = Vec::new();
    if let Some(arr) = cv.get("volumeKeyframes").or_else(|| cv.get("keyframes")).and_then(Value::as_array) {
        for kv in arr.iter().take(512) {
            let Some(t_tick) = read_tick_seconds_or_ms(kv, &["time", "t", "offset", "position"], &["timeMs", "offsetMs"]) else { continue };
            let db = if let Some(d) = f64_field(kv, &["db", "gainDb", "levelDb"]) {
                d.clamp(-96.0, 24.0)
            } else if let Some(v) = f64_field(kv, &["value", "volume", "gain"]) {
                gain_to_db(v.max(0.0)).clamp(-96.0, 24.0)
            } else {
                0.0
            };
            kfs.push(Keyframe::new(t_tick.clamp(Tick::ZERO, ti.duration), ParamValue::Float(db)));
        }
    } else {
        let fade_in = read_tick_seconds_or_ms(cv, &["fadeIn", "fadeInSec"], &["fadeInMs"]).unwrap_or(Tick::ZERO);
        let fade_out = read_tick_seconds_or_ms(cv, &["fadeOut", "fadeOutSec"], &["fadeOutMs"]).unwrap_or(Tick::ZERO);
        if fade_in > Tick::ZERO {
            kfs.push(Keyframe::new(Tick::ZERO, ParamValue::Float(-60.0)));
            kfs.push(Keyframe::new(fade_in.min(ti.duration), ParamValue::Float(0.0)));
        }
        if fade_out > Tick::ZERO && ti.duration > fade_out {
            kfs.push(Keyframe::new(ti.duration - fade_out, ParamValue::Float(0.0)));
            kfs.push(Keyframe::new(ti.duration, ParamValue::Float(-60.0)));
        }
    }
    if !kfs.is_empty() {
        kfs.sort_by_key(|k| k.time);
        kfs.dedup_by_key(|k| k.time);
        set_param(ti, "volume", "level", Param { value: ParamValue::Float(0.0), keyframes: kfs });
    }
}

fn apply_json_clip_transform_and_crop(ti: &mut TrackItem, cv: &Value, spec: &SeqSpec, kind: TrackKind) {
    if kind != TrackKind::Video {
        return;
    }
    let tf = cv.get("transform").or_else(|| cv.get("transformation")).unwrap_or(cv);
    if let Some(op) = f64_field(tf, &["opacity"]).or_else(|| f64_field(cv, &["opacity"])) {
        let pct = if op <= 1.0 && op >= 0.0 && tf.get("opacityPct").is_none() { op * 100.0 } else { op };
        set_param(ti, "opacity", "opacity", Param::new(ParamValue::Float(pct.clamp(0.0, 100.0))));
    }
    if let Some(rot) = f64_field(tf, &["rotation", "angle"]) {
        set_param(ti, "motion", "rotation", Param::new(ParamValue::Float(rot)));
    }
    if let Some(sc) = f64_field(tf, &["scale", "scalePct"]) {
        let pct = if (0.01..=4.0).contains(&sc) && tf.get("scalePct").is_none() { sc * 100.0 } else { sc };
        set_param(ti, "motion", "scale", Param::new(ParamValue::Float(pct.clamp(1.0, 10_000.0))));
    }
    if let (Some(px), Some(py)) = (f64_field(tf, &["posX", "centerX"]), f64_field(tf, &["posY", "centerY"])) {
        let x = if (0.0..=1.0).contains(&px) { px * f64::from(spec.width) } else { px };
        let y = if (0.0..=1.0).contains(&py) { py * f64::from(spec.height) } else { py };
        set_param(ti, "motion", "position", Param::new(ParamValue::Vec2(Vec2::new(x, y))));
    } else if let Some(pos_arr) = tf.get("position").and_then(Value::as_array)
        && pos_arr.len() >= 2
        && let (Some(x), Some(y)) = (pos_arr[0].as_f64(), pos_arr[1].as_f64())
    {
        set_param(ti, "motion", "position", Param::new(ParamValue::Vec2(Vec2::new(x, y))));
    }

    apply_pan_zoom_or_motion_keyframes(ti, cv, tf, spec);
    if let Some(crop) = cv.get("crop").or_else(|| tf.get("crop")) {
        apply_crop_spec(ti, crop);
    }
}

fn apply_pan_zoom_or_motion_keyframes(ti: &mut TrackItem, cv: &Value, tf: &Value, spec: &SeqSpec) {
    if let Some(pz) = cv.get("panZoom").or_else(|| tf.get("panZoom")) {
        let s0 = f64_field(pz, &["startScale"]).unwrap_or(100.0);
        let s1 = f64_field(pz, &["endScale"]).unwrap_or(120.0);
        let kfs = vec![Keyframe::new(Tick::ZERO, ParamValue::Float(s0)), Keyframe::new(ti.duration, ParamValue::Float(s1))];
        set_param(ti, "motion", "scale", Param { value: ParamValue::Float(s0), keyframes: kfs });
        if let (Some(x0), Some(y0), Some(x1), Some(y1)) =
            (f64_field(pz, &["startX"]), f64_field(pz, &["startY"]), f64_field(pz, &["endX"]), f64_field(pz, &["endY"]))
        {
            let p0 = Vec2::new(norm_or_px(x0, spec.width), norm_or_px(y0, spec.height));
            let p1 = Vec2::new(norm_or_px(x1, spec.width), norm_or_px(y1, spec.height));
            let pkfs = vec![Keyframe::new(Tick::ZERO, ParamValue::Vec2(p0)), Keyframe::new(ti.duration, ParamValue::Vec2(p1))];
            set_param(ti, "motion", "position", Param { value: ParamValue::Vec2(p0), keyframes: pkfs });
        }
    }
    let Some(mkfs) = tf.get("keyframes").or_else(|| cv.get("motionKeyframes")).and_then(Value::as_array) else { return };
    let mut scale_kfs = Vec::new();
    let mut pos_kfs = Vec::new();
    let mut rot_kfs = Vec::new();
    for kv in mkfs.iter().take(512) {
        let Some(t) = read_tick_seconds_or_ms(kv, &["time", "t", "position"], &["timeMs"]) else { continue };
        let tc = t.clamp(Tick::ZERO, ti.duration);
        if let Some(sc) = f64_field(kv, &["scale", "scalePct"]) {
            let pct = if (0.01..=4.0).contains(&sc) && kv.get("scalePct").is_none() { sc * 100.0 } else { sc };
            scale_kfs.push(Keyframe::new(tc, ParamValue::Float(pct)));
        }
        if let (Some(x), Some(y)) = (f64_field(kv, &["x", "posX"]), f64_field(kv, &["y", "posY"])) {
            pos_kfs.push(Keyframe::new(tc, ParamValue::Vec2(Vec2::new(norm_or_px(x, spec.width), norm_or_px(y, spec.height)))));
        }
        if let Some(r) = f64_field(kv, &["rotation", "angle"]) {
            rot_kfs.push(Keyframe::new(tc, ParamValue::Float(r)));
        }
    }
    commit_float_kfs(ti, "motion", "scale", scale_kfs);
    commit_vec2_kfs(ti, "motion", "position", pos_kfs);
    commit_float_kfs(ti, "motion", "rotation", rot_kfs);
}

fn commit_float_kfs(ti: &mut TrackItem, fx: &str, param: &str, mut kfs: Vec<Keyframe>) {
    if kfs.is_empty() {
        return;
    }
    kfs.sort_by_key(|k| k.time);
    kfs.dedup_by_key(|k| k.time);
    let base = kfs[0].value.clone();
    set_param(ti, fx, param, Param { value: base, keyframes: kfs });
}

fn commit_vec2_kfs(ti: &mut TrackItem, fx: &str, param: &str, mut kfs: Vec<Keyframe>) {
    if kfs.is_empty() {
        return;
    }
    kfs.sort_by_key(|k| k.time);
    kfs.dedup_by_key(|k| k.time);
    let base = kfs[0].value.clone();
    set_param(ti, fx, param, Param { value: base, keyframes: kfs });
}

fn norm_or_px(v: f64, dim: u32) -> f64 {
    if (0.0..=1.0).contains(&v) { v * f64::from(dim) } else { v }
}

fn apply_crop_spec(ti: &mut TrackItem, crop: &Value) {
    let Some(def) = find_effect("crop") else { return };
    let mut inst = def.instance();
    for key in ["left", "top", "right", "bottom"] {
        if let Some(v) = f64_field(crop, &[key]) {
            let pct = if (0.0..=1.0).contains(&v) && crop.get("percent").is_none() && v > 0.0 && v < 1.0 { v * 100.0 } else { v };
            inst.params.insert(key.into(), Param::new(ParamValue::Float(pct.clamp(0.0, 99.0))));
        }
    }
    if let Some(zoom) = crop.get("zoom").and_then(Value::as_bool) {
        inst.params.insert("zoom".into(), Param::new(ParamValue::Bool(zoom)));
    }
    if let Some(kfs) = crop.get("keyframes").and_then(Value::as_array) {
        for key in ["left", "top", "right", "bottom"] {
            let mut list = Vec::new();
            for kv in kfs.iter().take(256) {
                if let (Some(t), Some(v)) = (read_tick_seconds_or_ms(kv, &["time", "t"], &["timeMs"]), f64_field(kv, &[key])) {
                    list.push(Keyframe::new(t.clamp(Tick::ZERO, ti.duration), ParamValue::Float(v.clamp(0.0, 99.0))));
                }
            }
            if !list.is_empty() {
                list.sort_by_key(|k| k.time);
                let first = list[0].value.clone();
                inst.params.insert(key.into(), Param { value: first, keyframes: list });
            }
        }
    }
    insert_non_intrinsic_effect(ti, inst);
}

fn apply_json_clip_effects(ti: &mut TrackItem, cv: &Value, report: &mut Report) {
    let Some(arr) = cv.get("effects").or_else(|| cv.get("filters")).and_then(Value::as_array) else {
        return;
    };
    for ev in arr.iter().take(128) {
        let raw_id = if let Some(s) = ev.as_str() {
            s.to_string()
        } else {
            str_field(ev, &["id", "effectId", "filterId", "type", "name", "typeName"]).unwrap_or_default()
        };
        if raw_id.is_empty() {
            continue;
        }
        let strength = f64_field(ev, &["intensity", "amount", "strength", "value", "radius"]).unwrap_or(0.5);
        apply_mapped_movavi_effect(ti, &raw_id, strength, Some(ev), report);
    }
}

fn apply_mapped_movavi_effect(ti: &mut TrackItem, raw_id: &str, strength: f64, ev_opt: Option<&Value>, report: &mut Report) {
    let norm = raw_id.trim().to_ascii_lowercase();
    let s01 = if strength > 1.5 { (strength / 100.0).clamp(0.0, 1.0) } else { strength.clamp(0.0, 1.0) };
    let mapped: Option<(&str, Vec<(&str, ParamValue)>)> = if norm.contains("fixvertvideo") || norm == "vertical_backdrop" {
        ti.scale_to_frame = true;
        report.info(format!("Movavi `{raw_id}` mapped to Vertical Video Backdrop (`vertical_backdrop`)"));
        Some(("vertical_backdrop", vec![("blur_radius", ParamValue::Float((32.0 * s01).clamp(4.0, 96.0)))]))
    } else if norm.contains("tiltshift") || norm == "tilt_shift" {
        Some(("tilt_shift", vec![("blur_radius", ParamValue::Float((20.0 * s01).clamp(2.0, 48.0)))]))
    } else if norm.contains("bokeh") || norm == "bokeh_blur" {
        let rad = if strength > 1.5 { strength.clamp(1.0, 120.0) } else { (s01 * 28.0).max(2.0) };
        Some(("bokeh_blur", vec![("amount", ParamValue::Float(rad))]))
    } else if norm.contains("blur") && !norm.contains("motion") {
        let rad = if strength > 1.5 { strength.clamp(1.0, 120.0) } else { (s01 * 32.0).max(2.0) };
        Some(("gaussian_blur", vec![("blurriness", ParamValue::Float(rad))]))
    } else if norm.contains("censored") || norm.contains("effectaim") || norm.contains("spotlight") || norm == "highlight_conceal" {
        let mode = if norm.contains("spotlight") || norm.contains("aim") { 2 } else { 0 };
        Some(("highlight_conceal", vec![("mode", ParamValue::Choice(mode)), ("strength", ParamValue::Float((s01 * 100.0).clamp(10.0, 100.0)))]))
    } else if norm.contains("mosaic") || norm.contains("pixelate") {
        let blocks = (8.0 + (1.0 - s01) * 32.0).round().clamp(4.0, 64.0);
        Some(("mosaic", vec![("horizontal", ParamValue::Float(blocks)), ("vertical", ParamValue::Float(blocks))]))
    } else if norm.contains("camerashake") || norm == "camera_shake" {
        Some(("camera_shake", vec![("amplitude", ParamValue::Float((s01 * 100.0).clamp(5.0, 100.0)))]))
    } else if norm.contains("shake") || norm.contains("motionblur") {
        let len = (4.0 + s01 * 18.0).clamp(1.0, 64.0);
        Some(("directional_blur", vec![("length", ParamValue::Float(len)), ("direction", ParamValue::Float(15.0))]))
    } else {
        map_secondary_movavi_effect(&norm, raw_id, s01, ev_opt)
    };

    if let Some((fx_id, defaults)) = mapped
        && let Some(def) = find_effect(fx_id)
    {
        let mut inst = def.instance();
        for (k, v) in defaults {
            inst.params.insert(k.to_string(), Param::new(v));
        }
        if let Some(ev) = ev_opt {
            overlay_json_effect_params(&mut inst, ev, ti.duration);
        }
        insert_non_intrinsic_effect(ti, inst);
    } else {
        report.warn(format!("Movavi effect `{raw_id}` has no direct equivalent and was skipped"));
    }
}

fn map_secondary_movavi_effect(norm: &str, raw_id: &str, s01: f64, ev_opt: Option<&Value>) -> Option<(&'static str, Vec<(&'static str, ParamValue)>)> {
    if norm.contains("denoise") || norm == "movavi_video_denoise" {
        Some(("movavi_video_denoise", vec![("luma_strength", ParamValue::Float((s01 * 100.0).clamp(5.0, 100.0)))]))
    } else if norm.contains("bgremove") || norm.contains("backgroundremoval") || norm == "movavi_bg_remove" {
        Some(("movavi_bg_remove", vec![("sensitivity", ParamValue::Float((s01 * 100.0).clamp(10.0, 100.0)))]))
    } else if norm == "movavi_stabilize" || norm.contains("filestabilizer") {
        Some(("movavi_stabilize", vec![("smoothness", ParamValue::Float((s01 * 100.0).clamp(10.0, 100.0)))]))
    } else if norm.contains("stabiliz") || norm == "warp_stabilizer" {
        Some(("warp_stabilizer", vec![("smoothness", ParamValue::Float((s01 * 100.0).clamp(10.0, 200.0)))]))
    } else if norm.contains("chromakey") || norm.contains("greenscreen") || norm == "ultra_key" {
        let mut params = vec![("tolerance", ParamValue::Float((s01 * 100.0).clamp(10.0, 100.0)))];
        if let Some(ev) = ev_opt
            && let Some(col) = parse_json_rgba(ev.get("keyColor").or_else(|| ev.get("color")))
        {
            params.push(("key_color", ParamValue::Color(col)));
        }
        Some(("ultra_key", params))
    } else if norm.contains("vignette") {
        Some(("lumetri", vec![("vignette_amount", ParamValue::Float(-2.5 * s01.max(0.2)))]))
    } else if norm.contains("lut") || norm.contains("color") || norm.contains("contrast") || norm.contains("sepia") || norm.contains("retro") || norm.contains("vhs")
    {
        let mut params = vec![("contrast", ParamValue::Float(20.0 * s01)), ("saturation", ParamValue::Float(100.0 + 20.0 * s01))];
        if let Some(ev) = ev_opt
            && let Some(lut_path) = str_field(ev, &["lut", "lutPath", "cubePath", "file"])
        {
            params.push(("look_lut", ParamValue::Text(lut_path)));
            params.push(("look_intensity", ParamValue::Float((s01 * 100.0).clamp(10.0, 200.0))));
        }
        Some(("lumetri", params))
    } else {
        find_effect(raw_id.trim()).map(|d| (d.id, Vec::new()))
    }
}

fn overlay_json_effect_params(inst: &mut EffectInstance, ev: &Value, clip_dur: Tick) {
    if let Some(pmap) = ev.get("params").and_then(Value::as_object) {
        for (k, v) in pmap {
            if let Some(pv) = json_to_param_value(v, inst.params.get(k).map(|p| &p.value)) {
                inst.params.insert(k.clone(), Param::new(pv));
            }
        }
    }
    if let Some(kmap) = ev.get("keyframes").and_then(Value::as_object) {
        for (k, arr_val) in kmap {
            let Some(arr) = arr_val.as_array() else { continue };
            let hint = inst.params.get(k).map(|p| p.value.clone());
            let mut kfs = Vec::new();
            for kv in arr.iter().take(256) {
                let Some(t) = read_tick_seconds_or_ms(kv, &["time", "t"], &["timeMs"]) else { continue };
                if let Some(val_node) = kv.get("value")
                    && let Some(pv) = json_to_param_value(val_node, hint.as_ref())
                {
                    kfs.push(Keyframe::new(t.clamp(Tick::ZERO, clip_dur), pv));
                }
            }
            if !kfs.is_empty() {
                kfs.sort_by_key(|x| x.time);
                let base = inst.params.get(k).map_or_else(|| kfs[0].value.clone(), |p| p.value.clone());
                inst.params.insert(k.clone(), Param { value: base, keyframes: kfs });
            }
        }
    }
}

fn json_to_param_value(v: &Value, hint: Option<&ParamValue>) -> Option<ParamValue> {
    match hint {
        Some(ParamValue::Choice(_)) => v.as_u64().map(|u| ParamValue::Choice(u as u32)),
        Some(ParamValue::Bool(_)) => v.as_bool().map(ParamValue::Bool),
        Some(ParamValue::Text(_)) => v.as_str().map(|s| ParamValue::Text(s.to_string())),
        Some(ParamValue::Color(_)) => parse_json_rgba(Some(v)).map(ParamValue::Color),
        Some(ParamValue::Vec2(_)) => {
            let a = v.as_array()?;
            Some(ParamValue::Vec2(Vec2::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?)))
        }
        _ => {
            if let Some(b) = v.as_bool() {
                Some(ParamValue::Bool(b))
            } else if let Some(n) = v.as_f64() {
                Some(ParamValue::Float(n))
            } else if let Some(s) = v.as_str() {
                Some(ParamValue::Text(s.to_string()))
            } else {
                parse_json_rgba(Some(v)).map(ParamValue::Color)
            }
        }
    }
}

fn parse_json_rgba(v: Option<&Value>) -> Option<[f32; 4]> {
    let val = v?;
    if let Some(arr) = val.as_array()
        && arr.len() >= 3
    {
        let r = arr[0].as_f64()? as f32;
        let g = arr[1].as_f64()? as f32;
        let b = arr[2].as_f64()? as f32;
        let a = arr.get(3).and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let scale = if r > 1.0 || g > 1.0 || b > 1.0 { 1.0 / 255.0 } else { 1.0 };
        return Some([(r * scale).clamp(0.0, 1.0), (g * scale).clamp(0.0, 1.0), (b * scale).clamp(0.0, 1.0), (a * scale).clamp(0.0, 1.0)]);
    }
    None
}

fn insert_non_intrinsic_effect(ti: &mut TrackItem, inst: EffectInstance) {
    let pos = ti.effects.iter().position(|e| e.def().is_some_and(|d| d.intrinsic)).unwrap_or(ti.effects.len());
    ti.effects.insert(pos, inst);
}

// ---------------------------------------------------------------------------------------------
// Sequence Markers, Captions (Subtitles), and Movavi 2027 Modular Blocks
// ---------------------------------------------------------------------------------------------

fn import_json_markers(ctx: &mut MovaviImportCtx<'_>, seq: &mut Sequence, timeline: &Value, root: &Value) {
    let Some(arr) = timeline.get("markers").or_else(|| root.get("markers")).and_then(Value::as_array) else { return };
    for mv in arr.iter().take(1024) {
        let start = read_tick_seconds_or_ms(mv, &["position", "start", "time"], &["positionMs", "timeMs"]).unwrap_or(Tick::ZERO);
        let duration = read_tick_seconds_or_ms(mv, &["duration", "length"], &["durationMs"]).unwrap_or(Tick::ZERO);
        let name = str_field(mv, &["name", "title", "label"]).unwrap_or_else(|| "Marker".into());
        let comment = str_field(mv, &["comment", "note", "description"]).unwrap_or_default();
        seq.markers.push(Marker {
            url: String::new(),
            author: String::new(),
            custom_color: None,
            id: MarkerId(ctx.b.alloc()),
            start,
            duration,
            name,
            comment,
            kind: MarkerKind::Comment,
            color: Label::Cerulean,
        });
    }
}

fn import_json_captions(ctx: &mut MovaviImportCtx<'_>, seq: &mut Sequence, timeline: &Value, root: &Value) {
    let Some(arr) = timeline
        .get("captions")
        .or_else(|| timeline.get("subtitles"))
        .or_else(|| root.get("captions"))
        .or_else(|| root.get("subtitles"))
        .and_then(Value::as_array)
    else {
        return;
    };
    if arr.is_empty() {
        return;
    }
    let mut track = CaptionTrack::new(TrackId(ctx.b.alloc()), "Subtitles".into(), CaptionFormat::Subtitle);
    if let Some(lang) = str_field(timeline, &["subtitleLanguage", "captionLanguage"]).or_else(|| str_field(root, &["subtitleLanguage"])) {
        track.language = lang;
    }
    let mut last_end = Tick::ZERO;
    for cv in arr.iter().take(4096) {
        let raw_start = read_tick_seconds_or_ms(cv, &["start", "position", "in"], &["startMs", "inMs"]).unwrap_or(last_end);
        let start = raw_start.max(last_end);
        let dur = read_tick_seconds_or_ms(cv, &["duration", "length"], &["durationMs"])
            .or_else(|| read_tick_seconds_or_ms(cv, &["end", "out"], &["endMs", "outMs"]).filter(|&e| e > start).map(|e| e - start))
            .unwrap_or_else(|| Tick::from_seconds_f64(2.0))
            .max(ctx.spec.rate.frame_duration());
        let text = extract_caption_string(cv);
        let settings = str_field(cv, &["highlightStyle", "karaokeStyle", "settings"]).unwrap_or_default();
        track.captions.push(Caption {
            id: ClipId(ctx.b.alloc()),
            start,
            duration: dur,
            text,
            speaker: str_field(cv, &["speaker"]),
            cue_id: str_field(cv, &["id", "cueId"]),
            settings,
        });
        last_end = start + dur;
    }
    track.sort();
    seq.caption_tracks.push(track);
}

fn import_json_blocks(ctx: &mut MovaviImportCtx<'_>, seq: &mut Sequence, timeline: &Value, root: &Value) {
    let Some(arr) = timeline.get("blocks").or_else(|| root.get("blocks")).and_then(Value::as_array) else { return };
    for bv in arr.iter().take(256) {
        let start = read_tick_seconds_or_ms(bv, &["start", "position"], &["startMs"]).unwrap_or(Tick::ZERO);
        let duration = read_tick_seconds_or_ms(bv, &["duration", "length"], &["durationMs"]).unwrap_or_else(|| Tick::from_seconds_f64(3.0));
        let kind = str_field(bv, &["blockType", "kind", "type"]).unwrap_or_else(|| "Block".into());
        let title = str_field(bv, &["title", "name"]).unwrap_or_else(|| kind.clone());
        seq.markers.push(Marker {
            url: String::new(),
            author: String::new(),
            custom_color: None,
            id: MarkerId(ctx.b.alloc()),
            start,
            duration,
            name: format!("Block: {title}"),
            comment: format!("movavi.block:{kind}"),
            kind: MarkerKind::Segmentation,
            color: Label::Mango,
        });
    }
}

// ---------------------------------------------------------------------------------------------
// Transitions (All 43 `EffectsOgl.dll` `Transition*` Families)
// ---------------------------------------------------------------------------------------------

fn parse_inline_transition(cv: &Value) -> Option<(String, Tick)> {
    let tv = cv.get("transitionIn").or_else(|| cv.get("transition"))?;
    if let Some(s) = tv.as_str() {
        return Some((s.to_string(), Tick::from_seconds_f64(0.5)));
    }
    let name = str_field(tv, &["type", "name", "id", "preset", "transitionId"]).unwrap_or_else(|| "CrossDissolve".into());
    let dur = read_tick_seconds_or_ms(tv, &["duration", "durationSec", "length"], &["durationMs"]).unwrap_or_else(|| Tick::from_seconds_f64(0.5));
    Some((name, dur))
}

fn add_movavi_transition(
    ctx: &mut MovaviImportCtx<'_>,
    seq: &mut Sequence,
    kind: TrackKind,
    track_idx: usize,
    pair: (Option<ClipId>, Option<ClipId>),
    raw_name: &str,
    dur: Tick,
) {
    let (from, to) = pair;
    let mapped_name = normalize_movavi_transition_name(raw_name);
    let effect = transition_effect(&mapped_name, kind == TrackKind::Audio, ctx.report);
    let Some(track) = seq.tracks_mut(kind).get_mut(track_idx) else { return };
    let cut = to.and_then(|id| track.item(id).map(|i| i.start)).or_else(|| from.and_then(|id| track.item(id).map(|i| i.end()))).unwrap_or(Tick::ZERO);
    let half = Tick(dur.0 / 2);
    let start = if from.is_some() && cut >= half { cut - half } else { cut };
    let align = if from.is_some() { TransitionAlign::CenterAtCut } else { TransitionAlign::StartAtCut };
    track.transitions.push(Transition { id: TransitionId(ctx.b.alloc()), from, to, start, duration: dur, align, effect, reverse: false });
}

fn attach_explicit_transition(
    ctx: &mut MovaviImportCtx<'_>,
    seq: &mut Sequence,
    kind: TrackKind,
    track_idx: usize,
    raw_name: &str,
    dur: Tick,
    pos_opt: Option<Tick>,
) {
    let pair = {
        let Some(track) = seq.tracks(kind).get(track_idx) else { return };
        if track.items.is_empty() {
            return;
        }
        if let Some(pos) = pos_opt {
            let incoming = track.items.iter().enumerate().min_by_key(|(_, it)| (it.start.0 - pos.0).abs());
            match incoming {
                Some((idx, it)) => (idx.checked_sub(1).map(|p| track.items[p].id), Some(it.id)),
                None => return,
            }
        } else if track.items.len() >= 2 {
            (Some(track.items[0].id), Some(track.items[1].id))
        } else {
            (None, Some(track.items[0].id))
        }
    };
    add_movavi_transition(ctx, seq, kind, track_idx, pair, raw_name, dur);
}

/// Maps all 43 `EffectsOgl.dll` `Movavi::Ogl::Transition*` classes onto unambiguous FilmCraft transition IDs.
pub fn normalize_movavi_transition_name(raw: &str) -> String {
    let clean = raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "");
    let body = clean.strip_prefix("transition").unwrap_or(&clean);
    match body {
        "cross" | "crossfade" | "crossdissolve" | "dissolve" | "fade" => "cross_dissolve".into(),
        "fadeinfadeout" | "fadetoblack" | "diptoblack" | "dip" | "black" => "dip_to_black".into(),
        "fadetowhite" | "diptowhite" => "dip_to_white".into(),
        "barndoor" | "barndoors" => "barn_doors".into(),
        "blinds" | "venetianblinds" => "venetian_blinds".into(),
        "blur" | "blurdissolve" => "blur_dissolve".into(),
        "circle" | "iris" | "irisround" => "iris_round".into(),
        "cube" | "cubespin" => "cube_spin".into(),
        "disintegrate" | "shapedissolve" => "shape_dissolve".into(),
        "flash" => "flash".into(),
        "glitch" => "glitch".into(),
        "kenburns" | "scale" | "zoom" | "ragezoom" | "crosszoom" => "cross_zoom".into(),
        "lens" | "lensblur" => "lens_blur".into(),
        "matrix" | "mosaic" | "pixels" | "pieces" | "puzzle" => "mosaic_transition".into(),
        "motionspin" | "spin" => "spin_motion".into(),
        "origamiflips" | "origamipleats" | "origamivalley" | "fold" => "fold_motion".into(),
        "pageturn" | "pagepeel" => "page_peel".into(),
        "parallax" | "travel" => "travel_motion".into(),
        "pinwheel" | "radial" | "spiral" | "clockwipe" => "clock_wipe".into(),
        "push" => "push".into(),
        "ripple" | "waterbrush" | "wave" => "wave".into(),
        "roll" => "roll".into(),
        "shatter" | "glass" => "glass".into(),
        "slide" => "slide".into(),
        "slidingdoor" | "split" => "split".into(),
        "smear" | "whoosh" | "whip" => "whip".into(),
        "snake" | "panelwipe" => "panel_wipe".into(),
        "twist" | "mobiuszoom" => "vr_mobius_zoom".into(),
        "wipe" | "masktransition" | "mask" | "linearwipe" => "linear_wipe".into(),
        _ => normalize_movavi_transition_fallback(&clean, raw),
    }
}

fn normalize_movavi_transition_fallback(clean: &str, raw: &str) -> String {
    if clean.contains("cross") || clean.contains("dissolve") {
        "cross_dissolve".into()
    } else if clean.contains("black") || clean.contains("dip") {
        "dip_to_black".into()
    } else if clean.contains("wipe") {
        "wipe".into()
    } else {
        raw.trim().to_string()
    }
}

// ---------------------------------------------------------------------------------------------
// XML `.mepx` / `.mepb` Importer (Plain `<MovaviProject>` + `EditorSerialization` OID XML)
// ---------------------------------------------------------------------------------------------

fn import_xml(xml_text: &str, opts: &ImportOptions, report: &mut Report) -> Result<Imported> {
    let doc = parse_xml(xml_text).map_err(parse_err)?;
    let root = doc.root_element();
    if is_oid_xml_graph(root) {
        report.info("Imported Movavi XML EditorSerialization OID object-graph project");
        let normalized = normalize_oid_xml_to_mepx(root, opts)?;
        return import_normalized_json(&normalized, opts, report);
    }

    let settings_node = child(root, "Settings").or_else(|| child(root, "ProjectSettings")).unwrap_or(root);
    let width = xml_u32(settings_node, "width").or_else(|| xml_u32(root, "width")).unwrap_or(1920).clamp(16, 16384);
    let height = xml_u32(settings_node, "height").or_else(|| xml_u32(root, "height")).unwrap_or(1080).clamp(16, 16384);
    let rate = match (xml_u32(settings_node, "frameRateN"), xml_u32(settings_node, "frameRateD")) {
        (Some(n), Some(d)) if n > 0 && d > 0 => FrameRate::new(i64::from(n), i64::from(d)),
        _ => rate_from_f64(xml_f64(settings_node, "fps").or_else(|| xml_f64(root, "fps")).unwrap_or(30.0)),
    };
    let title =
        root.attribute("title").or_else(|| root.attribute("name")).map(str::to_string).or_else(|| opts.name.clone()).unwrap_or_else(|| "Movavi Project".into());

    let spec = SeqSpec { title: title.clone(), width, height, rate, sample_rate: 48_000 };
    let mut b = Builder::new(&title);
    let settings = settings_for(rate, width, height, false);
    let seq_id = b.reserve_sequence(&title, settings.clone(), None);
    b.top.push(seq_id);
    let mut seq = empty_sequence(settings);
    let mut ctx = MovaviImportCtx { opts, spec: &spec, media_map: BTreeMap::new(), b, report };

    let tracks_parent = child(root, "Tracks").or_else(|| child(root, "Timeline")).unwrap_or(root);
    for tr_node in elements(tracks_parent).filter(|n| n.tag_name().name().eq_ignore_ascii_case("track")).take(MAX_IMPORTED_TRACKS) {
        import_xml_track(&mut ctx, &mut seq, tr_node);
    }
    if seq.video_tracks.is_empty() && seq.audio_tracks.is_empty() {
        let _ = ctx.b.ensure_tracks(&mut seq, TrackKind::Video, 1);
        let _ = ctx.b.ensure_tracks(&mut seq, TrackKind::Audio, 1);
    }
    ctx.b.put_sequence(seq_id, seq);
    Ok(ctx.b.finish())
}

fn import_xml_track(ctx: &mut MovaviImportCtx<'_>, seq: &mut Sequence, tr_node: Node<'_, '_>) {
    let ttype = tr_node.attribute("type").or_else(|| tr_node.attribute("kind")).unwrap_or("video").to_ascii_lowercase();
    let is_audio = ttype.contains("audio");
    let is_title = ttype.contains("title") || ttype.contains("text");
    let kind = if is_audio { TrackKind::Audio } else { TrackKind::Video };

    let track_idx = seq.tracks(kind).len();
    if !ctx.b.ensure_tracks(seq, kind, track_idx + 1) {
        return;
    }
    let mut cursor = Tick::ZERO;
    let mut prev_clip: Option<ClipId> = None;

    for cnode in elements(tr_node) {
        let tag = cnode.tag_name().name().to_ascii_lowercase();
        if tag == "transition" {
            let name = cnode.attribute("type").or_else(|| cnode.attribute("name")).unwrap_or("CrossDissolve");
            let dur = Tick::from_seconds_f64(xml_f64(cnode, "duration").unwrap_or(0.5).clamp(0.04, 30.0));
            let pos = xml_f64(cnode, "position").or_else(|| xml_f64(cnode, "start")).map(|s| Tick::from_seconds_f64(s.max(0.0)));
            attach_explicit_transition(ctx, seq, kind, track_idx, name, dur, pos);
            continue;
        }
        if !matches!(tag.as_str(), "clip" | "title" | "item" | "label") {
            continue;
        }
        if let Some(cid) = import_xml_clip_node(ctx, seq, cnode, kind, is_title || tag == "title" || tag == "label", track_idx, &mut cursor, prev_clip) {
            prev_clip = Some(cid);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn import_xml_clip_node(
    ctx: &mut MovaviImportCtx<'_>,
    seq: &mut Sequence,
    cnode: Node<'_, '_>,
    kind: TrackKind,
    is_title: bool,
    track_idx: usize,
    cursor: &mut Tick,
    prev_clip: Option<ClipId>,
) -> Option<ClipId> {
    let start = xml_f64(cnode, "start").or_else(|| xml_f64(cnode, "position")).map_or(*cursor, |s| Tick::from_seconds_f64(s.max(0.0)));
    let trim_in =
        xml_f64(cnode, "in").or_else(|| xml_f64(cnode, "trimIn")).or_else(|| xml_f64(cnode, "sourcePosition")).map_or(Tick::ZERO, |s| Tick::from_seconds_f64(s.max(0.0)));
    let speed = xml_f64(cnode, "speed").or_else(|| xml_f64(cnode, "scriptSpeed")).filter(|&s| (0.01..=100.0).contains(&s)).unwrap_or(1.0);
    let dur_s = xml_f64(cnode, "duration").or_else(|| xml_f64(cnode, "out").map(|o| ((o - trim_in.seconds()) / speed).max(0.04))).unwrap_or(4.0).max(0.04);
    let duration = Tick::from_seconds_f64(dur_s);

    let mut ti = if kind == TrackKind::Video && (is_title || cnode.attribute("text").is_some()) {
        let text_val = cnode.attribute("text").unwrap_or_else(|| cnode.text().map(str::trim).unwrap_or("Title"));
        build_graphic_clip_item(&json!({ "text": text_val }), start, duration, ctx.spec, &mut ctx.b)
    } else {
        let src = cnode.attribute("source").or_else(|| cnode.attribute("path")).or_else(|| cnode.attribute("file"))?;
        let resolved = resolve_path(src, ctx.opts.base_dir.as_deref());
        let mkind = if kind == TrackKind::Audio { filmcraft_media::MediaKind::AudioOnly } else { kind_from_ext(&resolved) };
        let mspec = MediaSpec {
            duration: Some(trim_in + Tick(((duration.0 as f64) * speed).round() as i64)),
            video: (kind == TrackKind::Video).then_some((ctx.spec.width, ctx.spec.height, ctx.spec.rate)),
            audio: Some((ctx.spec.sample_rate, 2)),
            start_tc: None,
            kind: Some(mkind),
        };
        let item_id = ctx.b.file_media(&resolved, file_name(&resolved), &resolved, &mspec, None);
        let mut item = ctx.b.clip(item_id, kind, file_stem(&resolved), start, duration, trim_in);
        item.speed = speed;
        item.scale_to_frame = true;
        item
    };

    if let Some(vol) = xml_f64(cnode, "volume") {
        ti.gain_db = gain_to_db(vol.max(0.0)).clamp(-96.0, 24.0);
    }
    for sub in elements(cnode) {
        if sub.tag_name().name().eq_ignore_ascii_case("effect")
            && let Some(eid) = sub.attribute("id").or_else(|| sub.attribute("name"))
        {
            let strength = xml_f64(sub, "intensity").or_else(|| xml_f64(sub, "amount")).unwrap_or(0.5);
            apply_mapped_movavi_effect(&mut ti, eid, strength, None, ctx.report);
        }
    }
    let tr_in = cnode.attribute("transitionIn").map(str::to_string);
    let cid = ti.id;
    *cursor = ti.end();
    seq.tracks_mut(kind)[track_idx].items.push(ti);
    seq.tracks_mut(kind)[track_idx].sort();

    if let Some(tr_name) = tr_in {
        let tr_dur = Tick::from_seconds_f64(xml_f64(cnode, "transitionDuration").unwrap_or(0.5).max(0.04));
        add_movavi_transition(ctx, seq, kind, track_idx, (prev_clip, Some(cid)), &tr_name, tr_dur);
    }
    Some(cid)
}

// ---------------------------------------------------------------------------------------------
// High-Fidelity `.mepx` JSON & `.mepb` PKZIP Exporters
// ---------------------------------------------------------------------------------------------

/// Export a sequence of `project` as a clean-room Movavi 2027 `.mepx` JSON document.
pub fn export(project: &Project, sequence: Option<ItemId>, opts: &ExportOptions) -> Result<(Vec<u8>, Report)> {
    let seq_id = sequence.or_else(|| project.sequences().next().map(|i| i.id)).ok_or(Error::Empty)?;
    let seq = project.sequence(seq_id).ok_or(Error::NoSequence(seq_id))?;
    let report = Report::default();
    let title = opts.name.clone().or_else(|| project.item(seq_id).map(|i| i.name.clone())).unwrap_or_else(|| project.name.clone());

    let mut media_table = Vec::new();
    let mut path_to_id: BTreeMap<String, String> = BTreeMap::new();
    collect_export_media(project, seq, &mut media_table, &mut path_to_id);

    let mut tracks_json = Vec::new();
    for tr in &seq.video_tracks {
        tracks_json.push(export_track_json(project, tr, "video", &path_to_id));
    }
    for tr in &seq.audio_tracks {
        tracks_json.push(export_track_json(project, tr, "audio", &path_to_id));
    }

    let markers_json: Vec<Value> = seq
        .markers
        .iter()
        .filter(|m| !m.comment.starts_with("movavi.block:"))
        .map(|m| json!({ "name": m.name, "comment": m.comment, "position": m.start.seconds(), "duration": m.duration.seconds() }))
        .collect();
    let blocks_json: Vec<Value> = seq
        .markers
        .iter()
        .filter_map(|m| {
            let kind = m.comment.strip_prefix("movavi.block:")?;
            Some(json!({
                "blockType": kind,
                "title": m.name.strip_prefix("Block: ").unwrap_or(&m.name),
                "start": m.start.seconds(),
                "duration": m.duration.seconds(),
            }))
        })
        .collect();
    let captions_json: Vec<Value> = seq
        .caption_tracks
        .iter()
        .flat_map(|ct| &ct.captions)
        .map(|c| {
            json!({
                "start": c.start.seconds(),
                "duration": c.duration.seconds(),
                "text": c.text,
                "speaker": c.speaker,
                "highlightStyle": c.settings,
            })
        })
        .collect();

    let doc = json!({
        "format": "mepx",
        "exporter": "FilmCraft",
        "version": "27.4",
        "project": {
            "title": title,
            "width": seq.settings.width,
            "height": seq.settings.height,
            "fps": seq.settings.frame_rate.as_f64(),
            "frameRateN": seq.settings.frame_rate.num,
            "frameRateD": seq.settings.frame_rate.den,
            "sampleRate": seq.settings.sample_rate,
        },
        "media": media_table,
        "timeline": {
            "tracks": tracks_json,
            "markers": markers_json,
            "captions": captions_json,
            "blocks": blocks_json,
        }
    });
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| Error::Other(e.to_string()))?;
    Ok((bytes, report))
}

/// Export a sequence as a portable PKZIP-bundled Movavi `.mepb` project archive containing `project.mepx`.
pub fn export_mepb_zip(project: &Project, sequence: Option<ItemId>, opts: &ExportOptions) -> Result<(Vec<u8>, Report)> {
    let (mepx_bytes, report) = export(project, sequence, opts)?;
    let zip = build_stored_zip_bytes(&[("project.mepx", &mepx_bytes)]);
    Ok((zip, report))
}

fn collect_export_media(project: &Project, seq: &Sequence, table: &mut Vec<Value>, path_to_id: &mut BTreeMap<String, String>) {
    for tr in seq.all_tracks() {
        for it in &tr.items {
            let Some(path) = item_path(project, it.item) else { continue };
            if path_to_id.contains_key(path) {
                continue;
            }
            let mid = format!("m{}", path_to_id.len() + 1);
            let dur = project.item(it.item).and_then(|pi| pi.as_media()).map(|m| m.info.duration.seconds());
            path_to_id.insert(path.to_string(), mid.clone());
            table.push(json!({ "id": mid, "path": path, "duration": dur }));
        }
    }
}

fn export_track_json(project: &Project, tr: &filmcraft_project::Track, kind_label: &str, path_to_id: &BTreeMap<String, String>) -> Value {
    let mut clips = Vec::new();
    for it in &tr.items {
        clips.push(export_clip_json(project, it, path_to_id));
    }
    let transitions: Vec<Value> = tr
        .transitions
        .iter()
        .map(|x| {
            json!({
                "type": transition_name(&x.effect),
                "position": x.start.seconds(),
                "duration": x.duration.seconds(),
            })
        })
        .collect();
    json!({
        "name": tr.name,
        "type": kind_label,
        "muted": tr.muted,
        "clips": clips,
        "transitions": transitions,
    })
}

fn export_clip_json(project: &Project, it: &TrackItem, path_to_id: &BTreeMap<String, String>) -> Value {
    let effects: Vec<Value> = standard_effects(it)
        .filter(|e| !filmcraft_project::graphic::is_layer(e) && e.effect != "crop")
        .map(export_effect_instance_json)
        .collect();
    let text_layer = it.effects.iter().find(|e| e.effect == filmcraft_project::graphic::TEXT_LAYER);
    let has_shape_box = it.effects.iter().any(|e| e.effect == filmcraft_project::graphic::SHAPE_LAYER);
    let mut obj = json!({
        "name": it.name,
        "start": it.start.seconds(),
        "in": it.source_in.seconds(),
        "duration": it.duration.seconds(),
        "speed": it.speed,
        "scriptSpeed": it.speed,
        "scaleToFrame": it.scale_to_frame,
        "volume": db_to_gain(it.gain_db),
        "effects": effects,
    });
    if let Some(tl) = text_layer {
        if let Some(ParamValue::Text(s)) = tl.params.get("text").map(|p| &p.value)
            && let Some(map) = obj.as_object_mut()
        {
            map.insert("type".into(), json!(if has_shape_box { "callout" } else { "title" }));
            map.insert("text".into(), json!(s));
            map.insert("backgroundBox".into(), json!(has_shape_box));
        }
    } else if let Some(path) = item_path(project, it.item)
        && let Some(map) = obj.as_object_mut()
    {
        map.insert("source".into(), json!(path));
        if let Some(mid) = path_to_id.get(path) {
            map.insert("mediaId".into(), json!(mid));
        }
    }
    export_clip_envelopes_json(it, &mut obj);
    obj
}

fn export_effect_instance_json(e: &EffectInstance) -> Value {
    let mut pmap = Map::new();
    let mut kmap = Map::new();
    for (k, p) in &e.params {
        if let Some(v) = param_value_to_json(&p.value) {
            pmap.insert(k.clone(), v);
        }
        if !p.keyframes.is_empty() {
            let kfs: Vec<Value> = p
                .keyframes
                .iter()
                .filter_map(|kf| Some(json!({ "time": kf.time.seconds(), "value": param_value_to_json(&kf.value)? })))
                .collect();
            if !kfs.is_empty() {
                kmap.insert(k.clone(), Value::Array(kfs));
            }
        }
    }
    let mut out = json!({ "id": e.effect, "params": pmap });
    if !kmap.is_empty()
        && let Some(m) = out.as_object_mut()
    {
        m.insert("keyframes".into(), Value::Object(kmap));
    }
    out
}

fn export_clip_envelopes_json(it: &TrackItem, obj: &mut Value) {
    let Some(map) = obj.as_object_mut() else { return };
    if let Some(vol_fx) = it.effect("volume")
        && let Some(level) = vol_fx.param("level")
        && !level.keyframes.is_empty()
    {
        let kfs: Vec<Value> = level.keyframes.iter().map(|k| json!({ "time": k.time.seconds(), "db": k.value.as_f64().unwrap_or(0.0) })).collect();
        map.insert("volumeKeyframes".into(), json!(kfs));
    }
    let mut tf = Map::new();
    if let Some(op_fx) = it.effect("opacity")
        && let Some(op) = op_fx.param("opacity").and_then(|p| p.value.as_f64())
        && (op - 100.0).abs() > 1e-3
    {
        tf.insert("opacity".into(), json!(op));
        tf.insert("opacityPct".into(), json!(true));
    }
    if let Some(mot) = it.effect("motion") {
        export_motion_transform_json(mot, &mut tf);
    }
    if !tf.is_empty() {
        map.insert("transform".into(), Value::Object(tf));
    }
    if let Some(crop_fx) = it.effect("crop") {
        let mut cm = Map::new();
        for key in ["left", "top", "right", "bottom"] {
            if let Some(v) = crop_fx.param(key).and_then(|p| p.value.as_f64()) {
                cm.insert(key.into(), json!(v));
            }
        }
        cm.insert("percent".into(), json!(true));
        map.insert("crop".into(), Value::Object(cm));
    }
}

fn export_motion_transform_json(mot: &EffectInstance, tf: &mut Map<String, Value>) {
    if let Some(sc) = mot.param("scale").and_then(|p| p.value.as_f64())
        && (sc - 100.0).abs() > 1e-3
    {
        tf.insert("scalePct".into(), json!(sc));
    }
    if let Some(rot) = mot.param("rotation").and_then(|p| p.value.as_f64())
        && rot.abs() > 1e-3
    {
        tf.insert("rotation".into(), json!(rot));
    }
    if let Some(ParamValue::Vec2(v)) = mot.param("position").map(|p| &p.value)
        && v.x.is_finite()
        && v.y.is_finite()
    {
        tf.insert("position".into(), json!([v.x, v.y]));
    }
    let mut kf_map: BTreeMap<i64, Map<String, Value>> = BTreeMap::new();
    if let Some(sp) = mot.param("scale") {
        for k in &sp.keyframes {
            let entry = kf_map.entry(k.time.0).or_default();
            entry.insert("time".into(), json!(k.time.seconds()));
            if let Some(v) = k.value.as_f64() {
                entry.insert("scalePct".into(), json!(v));
            }
        }
    }
    if let Some(pp) = mot.param("position") {
        for k in &pp.keyframes {
            if let ParamValue::Vec2(v) = k.value {
                let entry = kf_map.entry(k.time.0).or_default();
                entry.insert("time".into(), json!(k.time.seconds()));
                entry.insert("x".into(), json!(v.x));
                entry.insert("y".into(), json!(v.y));
            }
        }
    }
    if !kf_map.is_empty() {
        tf.insert("keyframes".into(), Value::Array(kf_map.into_values().map(Value::Object).collect()));
    }
}

fn param_value_to_json(pv: &ParamValue) -> Option<Value> {
    match pv {
        ParamValue::Float(n) => n.is_finite().then(|| json!(n)),
        ParamValue::Bool(b) => Some(json!(b)),
        ParamValue::Choice(c) => Some(json!(c)),
        ParamValue::Text(s) => Some(json!(s)),
        ParamValue::Color(c) => Some(json!(c)),
        ParamValue::Vec2(v) => (v.x.is_finite() && v.y.is_finite()).then(|| json!([v.x, v.y])),
        ParamValue::Curve(_) | ParamValue::Path(_) => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Movavi `.mpack` / `Package::InApp` `config_V4/config.json` Effect Pack Manifest & Archive Parser
// ---------------------------------------------------------------------------------------------

/// Movavi Effects Store package categories (`Package::InApp`, Movavi Unlimited 2027).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MovaviStoreCategory {
    Titles,
    Transitions,
    Stickers,
    Callouts,
    Luts,
    Overlays,
    IntroOutro,
    Backgrounds,
    Frames,
    TemplatesBlocks,
    Audio,
    Effects,
}

impl MovaviStoreCategory {
    pub fn from_raw(raw: &str) -> Self {
        let lower = raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "");
        if lower.contains("block") || lower.contains("template") || lower.contains("montage") {
            Self::TemplatesBlocks
        } else if lower.contains("frame") || lower.contains("border") {
            Self::Frames
        } else if lower.contains("intro") || lower.contains("outro") || lower.contains("opener") {
            Self::IntroOutro
        } else if lower.contains("callout") || lower.contains("arrow") || lower.contains("pointer") {
            Self::Callouts
        } else if lower.contains("title") || lower.contains("caption") || lower.contains("lowerthird") || lower.contains("text") {
            Self::Titles
        } else if lower.contains("transition") {
            Self::Transitions
        } else if lower.contains("sticker") || lower.contains("emoji") || lower.contains("decal") {
            Self::Stickers
        } else if lower.contains("lut") || lower.contains("colorgrade") || lower.contains("colorpreset") {
            Self::Luts
        } else if lower.contains("overlay") || lower.contains("lightleak") || lower.contains("flare") {
            Self::Overlays
        } else if lower.contains("background") || lower.contains("backdrop") || lower.contains("wallpaper") {
            Self::Backgrounds
        } else if lower.contains("audio") || lower.contains("music") || lower.contains("sfx") || lower.contains("sound") {
            Self::Audio
        } else {
            Self::Effects
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Titles => "Titles",
            Self::Transitions => "Transitions",
            Self::Stickers => "Stickers",
            Self::Callouts => "Callouts",
            Self::Luts => "LUTs",
            Self::Overlays => "Overlays",
            Self::IntroOutro => "IntroOutro",
            Self::Backgrounds => "Backgrounds",
            Self::Frames => "Frames",
            Self::TemplatesBlocks => "TemplatesBlocks",
            Self::Audio => "Audio",
            Self::Effects => "Effects",
        }
    }

    /// Destination folder inside FilmCraft's Effects / Essential Graphics / Media catalog.
    pub fn filmcraft_catalog_folder(self) -> &'static str {
        match self {
            Self::Titles => "Essential Graphics/Titles",
            Self::Transitions => "Video Transitions/Movavi Pack",
            Self::Stickers => "Essential Graphics/Stickers",
            Self::Callouts => "Essential Graphics/Callouts",
            Self::Luts => "Color Grading Presets/LUTs",
            Self::Overlays => "Video Effects/Overlays",
            Self::IntroOutro => "Essential Graphics/Intro & Outro",
            Self::Backgrounds => "Generators/Backgrounds",
            Self::Frames => "Essential Graphics/Frames",
            Self::TemplatesBlocks => "Essential Graphics/Templates & Blocks",
            Self::Audio => "Audio/Sound & Music",
            Self::Effects => "Video Effects/Stylize",
        }
    }

    pub fn filmcraft_asset_kind(self) -> &'static str {
        match self {
            Self::Titles | Self::Callouts | Self::IntroOutro => "graphic_template",
            Self::Transitions => "video_transition",
            Self::Stickers => "sticker_overlay",
            Self::Luts => "lut_cube",
            Self::Overlays => "blend_overlay",
            Self::Backgrounds => "background_media",
            Self::Frames => "frame_border",
            Self::TemplatesBlocks => "timeline_block",
            Self::Audio => "audio_clip",
            Self::Effects => "video_effect",
        }
    }
}

/// One asset or template entry inside a Movavi `.mpack` (`Package::InApp`) manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovaviPackItem {
    pub id: String,
    pub title: String,
    pub category: MovaviStoreCategory,
    pub filmcraft_folder: String,
    pub filmcraft_kind: String,
    pub resource_path: String,
    pub duration_seconds: Option<f64>,
    pub tags: Vec<String>,
}

/// Parsed Movavi `.mpack` / `Package::InApp` `config.json` pack manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovaviPackManifest {
    pub pack_id: String,
    pub title: String,
    pub vendor: String,
    pub version: String,
    pub package_kind: String,
    pub categories: Vec<MovaviStoreCategory>,
    pub category_counts: BTreeMap<String, usize>,
    pub items: Vec<MovaviPackItem>,
}

/// Inspects either a PKZIP `.mpack` archive (Stored or Deflated) or a raw `config.json` byte buffer.
pub fn inspect_movavi_pack_bytes(bytes: &[u8]) -> Result<(MovaviPackManifest, Vec<ZipEntry>)> {
    if is_pkzip(bytes) {
        let entries = extract_zip_entries(bytes)?;
        let cfg_entry = entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case("config_V4/config.json") || e.name.to_ascii_lowercase().ends_with("config.json"))
            .ok_or_else(|| Error::Parse { format: "Movavi mpack", message: "missing config.json inside .mpack archive".into() })?;
        let text = decode_document_text(&cfg_entry.data)?;
        let manifest = inspect_movavi_pack_json(&text)?;
        Ok((manifest, entries))
    } else {
        let text = decode_document_text(bytes)?;
        let manifest = inspect_movavi_pack_json(&text)?;
        Ok((manifest, Vec::new()))
    }
}

/// Parses a Movavi `.mpack` / `Package::InApp` `config.json` manifest into FilmCraft catalog descriptors.
pub fn inspect_movavi_pack_json(json_text: &str) -> Result<MovaviPackManifest> {
    let trimmed = json_text.trim_start_matches('\u{feff}').trim();
    let root: Value = serde_json::from_str(trimmed).map_err(|e| Error::Parse { format: "Movavi mpack", message: e.to_string() })?;
    if !root.is_object() {
        return Err(Error::Parse { format: "Movavi mpack", message: "manifest root must be a JSON object".into() });
    }

    let pack_id = str_field(&root, &["id", "packId", "packageId", "guid"]).unwrap_or_else(|| "com.movavi.pack.custom".into());
    let title = localized_str_field(&root, &["title", "name", "displayName"]).unwrap_or_else(|| pack_id.clone());
    let vendor = str_field(&root, &["vendor", "author", "publisher"]).unwrap_or_else(|| "Movavi Effects Store".into());
    let version = str_field(&root, &["version", "packVersion"]).unwrap_or_else(|| "1.0".into());
    let package_kind = str_field(&root, &["packageType", "kind", "schema"]).unwrap_or_else(|| "Package::InApp".into());

    let default_cat = str_field(&root, &["category", "type"]).map_or(MovaviStoreCategory::Effects, |c| MovaviStoreCategory::from_raw(&c));
    let mut items = Vec::new();
    collect_pack_array_items(&root, default_cat, &mut items);
    collect_pack_bucket_items(&root, &mut items);

    let mut cat_set = BTreeSet::new();
    let mut category_counts = BTreeMap::new();
    for it in &items {
        cat_set.insert(it.category);
        *category_counts.entry(it.category.label().to_string()).or_insert(0) += 1;
    }
    if cat_set.is_empty() {
        cat_set.insert(default_cat);
    }

    Ok(MovaviPackManifest { pack_id, title, vendor, version, package_kind, categories: cat_set.into_iter().collect(), category_counts, items })
}

fn collect_pack_array_items(root: &Value, default_cat: MovaviStoreCategory, items: &mut Vec<MovaviPackItem>) {
    for array_key in ["items", "elements", "assets", "effects", "resources", "contents"] {
        if let Some(arr) = root.get(array_key).and_then(Value::as_array) {
            for (idx, entry) in arr.iter().enumerate() {
                if items.len() >= MAX_PACK_ITEMS {
                    return;
                }
                if let Some(parsed) = parse_pack_item(entry, default_cat, idx) {
                    items.push(parsed);
                }
            }
        }
    }
}

fn collect_pack_bucket_items(root: &Value, items: &mut Vec<MovaviPackItem>) {
    for (bucket_key, bucket_cat) in [
        ("titles", MovaviStoreCategory::Titles),
        ("transitions", MovaviStoreCategory::Transitions),
        ("stickers", MovaviStoreCategory::Stickers),
        ("callouts", MovaviStoreCategory::Callouts),
        ("luts", MovaviStoreCategory::Luts),
        ("overlays", MovaviStoreCategory::Overlays),
        ("introOutro", MovaviStoreCategory::IntroOutro),
        ("intros", MovaviStoreCategory::IntroOutro),
        ("backgrounds", MovaviStoreCategory::Backgrounds),
        ("frames", MovaviStoreCategory::Frames),
        ("blocks", MovaviStoreCategory::TemplatesBlocks),
        ("templates", MovaviStoreCategory::TemplatesBlocks),
        ("templatesBlocks", MovaviStoreCategory::TemplatesBlocks),
        ("audio", MovaviStoreCategory::Audio),
    ] {
        if let Some(arr) = root.get(bucket_key).and_then(Value::as_array) {
            for (idx, entry) in arr.iter().enumerate() {
                if items.len() >= MAX_PACK_ITEMS {
                    return;
                }
                if let Some(parsed) = parse_pack_item(entry, bucket_cat, idx) {
                    items.push(parsed);
                }
            }
        }
    }
}

fn parse_pack_item(entry: &Value, fallback_cat: MovaviStoreCategory, idx: usize) -> Option<MovaviPackItem> {
    if let Some(s) = entry.as_str() {
        return Some(MovaviPackItem {
            id: format!("item_{idx}"),
            title: file_stem(s).to_string(),
            category: fallback_cat,
            filmcraft_folder: fallback_cat.filmcraft_catalog_folder().into(),
            filmcraft_kind: fallback_cat.filmcraft_asset_kind().into(),
            resource_path: s.to_string(),
            duration_seconds: None,
            tags: Vec::new(),
        });
    }
    if !entry.is_object() {
        return None;
    }
    let cat = str_field(entry, &["category", "type", "kind"]).map_or(fallback_cat, |s| MovaviStoreCategory::from_raw(&s));
    let resource_path = str_field(entry, &["path", "file", "resource", "asset", "lut", "template"]).unwrap_or_default();
    let id = str_field(entry, &["id", "guid", "key"]).unwrap_or_else(|| {
        if !resource_path.is_empty() { file_stem(&resource_path).to_string() } else { format!("{}_{idx}", cat.label().to_ascii_lowercase()) }
    });
    let title = localized_str_field(entry, &["title", "name", "label"]).unwrap_or_else(|| id.clone());
    let duration_seconds = f64_field(entry, &["duration", "durationSec", "length"]).filter(|&d| d > 0.0);
    let tags = entry.get("tags").and_then(Value::as_array).map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();

    Some(MovaviPackItem {
        id,
        title,
        category: cat,
        filmcraft_folder: cat.filmcraft_catalog_folder().into(),
        filmcraft_kind: cat.filmcraft_asset_kind().into(),
        resource_path,
        duration_seconds,
        tags,
    })
}

// ---------------------------------------------------------------------------------------------
// Field Reader Helpers
// ---------------------------------------------------------------------------------------------

fn str_field(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(*k)?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
}

fn localized_str_field(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        let Some(sub) = v.get(*k) else { continue };
        if let Some(s) = sub.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
        if let Some(obj) = sub.as_object() {
            if let Some(en) = obj.get("en").or_else(|| obj.get("en_US")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                return Some(en.to_string());
            }
            if let Some(any) = obj.values().find_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty())) {
                return Some(any.to_string());
            }
        }
    }
    None
}

fn f64_field(v: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| {
        let val = v.get(*k)?;
        val.as_f64().or_else(|| val.as_str()?.trim().parse::<f64>().ok()).filter(|n| n.is_finite())
    })
}

fn i64_field(v: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|k| {
        let val = v.get(*k)?;
        val.as_i64().or_else(|| val.as_str()?.trim().parse::<i64>().ok())
    })
}

fn u32_field(v: &Value, keys: &[&str]) -> Option<u32> {
    keys.iter().find_map(|k| {
        let val = v.get(*k)?;
        val.as_u64().and_then(|u| u32::try_from(u).ok()).or_else(|| val.as_str()?.trim().parse::<u32>().ok())
    })
}

fn read_tick_seconds_or_ms(v: &Value, sec_keys: &[&str], ms_keys: &[&str]) -> Option<Tick> {
    if let Some(secs) = f64_field(v, sec_keys) {
        return Some(Tick::from_seconds_f64(secs.clamp(0.0, 360_000.0)));
    }
    if let Some(ms) = f64_field(v, ms_keys) {
        return Some(Tick::from_seconds_f64((ms / 1000.0).clamp(0.0, 360_000.0)));
    }
    None
}

fn xml_u32(n: Node<'_, '_>, attr: &str) -> Option<u32> {
    n.attribute(attr)?.trim().parse::<u32>().ok()
}

fn xml_f64(n: Node<'_, '_>, attr: &str) -> Option<f64> {
    n.attribute(attr)?.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

#[cfg(test)]
#[allow(clippy::wildcard_imports)]
mod tests {
    use super::*;

    #[test]
    fn imports_mepx_json_timeline_with_effects_transitions_callouts_and_audio_fades() {
        let mepx = json!({
            "format": "mepx",
            "project": {
                "title": "Summer Travel Vlog",
                "resolution": { "width": 1920, "height": 1080 },
                "fps": 29.97
            },
            "media": [
                { "id": "m1", "path": "clips/intro_vertical.mp4", "duration": 10.0 },
                { "id": "m2", "path": "clips/beach_broll.mp4", "duration": 12.0 },
                { "id": "a1", "path": "music/sunny_beat.mp3", "duration": 30.0 }
            ],
            "timeline": {
                "tracks": [
                    {
                        "type": "video",
                        "name": "Main Video",
                        "clips": [
                            {
                                "mediaId": "m1",
                                "start": 0.0,
                                "trimIn": 1.0,
                                "trimOut": 5.0,
                                "effects": [
                                    { "id": "EffectFixVertVideo", "intensity": 0.8 },
                                    { "id": "EffectCameraShake", "intensity": 0.4 }
                                ]
                            },
                            {
                                "mediaId": "m2",
                                "start": 4.0,
                                "trimIn": 2.0,
                                "duration": 6.0,
                                "transitionIn": { "type": "CrossFade", "duration": 1.0 },
                                "effects": [
                                    { "id": "EffectBokehBlur", "radius": 14.0 },
                                    { "id": "EffectCensored", "amount": 0.5 }
                                ]
                            }
                        ]
                    },
                    {
                        "type": "title",
                        "name": "Titles & Callouts",
                        "clips": [
                            {
                                "type": "callout",
                                "start": 1.5,
                                "duration": 3.0,
                                "callout": { "text": "Lisbon Coastline" },
                                "x": 0.5,
                                "y": 0.85,
                                "fontSize": 48.0
                            }
                        ]
                    },
                    {
                        "type": "audio",
                        "name": "Soundtrack",
                        "clips": [
                            {
                                "mediaId": "a1",
                                "start": 0.0,
                                "trimIn": 0.0,
                                "duration": 10.0,
                                "volume": 0.8,
                                "fadeIn": 1.0,
                                "fadeOut": 1.5
                            }
                        ]
                    }
                ]
            }
        });

        let raw = serde_json::to_vec_pretty(&mepx).expect("serialize mepx");
        assert!(is_movavi_project(&raw, Some("mepx")));
        let opts = ImportOptions { base_dir: Some("/proj".into()), name: None, edl_frame_rate: None };
        let (imported, report) = import(&raw, &opts).expect("import .mepx");
        assert!(report.mentions("EffectFixVertVideo"));

        let seq_id = imported.sequences[0];
        let seq = imported.project.sequence(seq_id).expect("sequence");
        assert_eq!(seq.settings.width, 1920);
        assert_eq!(seq.settings.height, 1080);
        assert_eq!(seq.settings.frame_rate, FrameRate::FPS_29_97);
        assert_eq!(seq.video_tracks.len(), 2);
        assert_eq!(seq.audio_tracks.len(), 1);

        let v1 = &seq.video_tracks[0];
        assert_eq!(v1.items.len(), 2);
        assert!((v1.items[0].source_in.seconds() - 1.0).abs() < 1e-4);
        assert!((v1.items[0].duration.seconds() - 4.0).abs() < 1e-4);
        assert!(v1.items[0].effect("vertical_backdrop").is_some());
        assert!(v1.items[0].effect("camera_shake").is_some());
        assert!(v1.items[1].effect("bokeh_blur").is_some());
        assert!(v1.items[1].effect("highlight_conceal").is_some());
        assert_eq!(v1.transitions.len(), 1);
        assert_eq!(v1.transitions[0].effect.effect, "cross_dissolve");

        let v2 = &seq.video_tracks[1];
        assert_eq!(v2.items.len(), 1);
        assert!(v2.items[0].effects.iter().any(|e| e.effect == filmcraft_project::graphic::SHAPE_LAYER));
        assert!(v2.items[0].effects.iter().any(|e| e.effect == filmcraft_project::graphic::TEXT_LAYER));

        let a1_clip = &seq.audio_tracks[0].items[0];
        let vol_fx = a1_clip.effect("volume").expect("intrinsic volume effect");
        let level_p = vol_fx.param("level").expect("level param");
        assert_eq!(level_p.keyframes.len(), 4);

        let (exported, _) = export(&imported.project, Some(seq_id), &ExportOptions::default()).expect("export .mepx");
        let (reimported, _) = import(&exported, &opts).expect("re-import exported .mepx");
        let seq2 = reimported.project.sequence(reimported.sequences[0]).expect("reimported sequence");
        assert_eq!(seq2.settings.width, 1920);
        assert_eq!(seq2.video_tracks[0].items.len(), 2);
        assert_eq!(seq2.video_tracks[1].items.len(), 1);
        assert_eq!(seq2.audio_tracks[0].items.len(), 1);
    }

    #[test]
    fn imports_xml_and_gzipped_mepb_projects() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<MovaviProject title="XML Cut">
  <Settings width="3840" height="2160" fps="60"/>
  <Tracks>
    <Track type="video">
      <Clip source="shots/a.mp4" start="0.0" in="0.5" duration="3.0">
        <Effect id="EffectCensored" amount="0.7"/>
      </Clip>
      <Clip source="shots/b.mp4" start="3.0" in="0.0" duration="2.5" transitionIn="FadeToBlack" transitionDuration="0.8"/>
    </Track>
    <Track type="title">
      <Title start="0.5" duration="2.0" text="Chapter One"/>
    </Track>
  </Tracks>
</MovaviProject>"#;
        let gz = crate::prproj::gzip_compress_stored(xml.as_bytes());
        assert!(is_movavi_project(&gz, Some("mepb")));
        let (imp, _) = import(&gz, &ImportOptions { base_dir: Some("/media".into()), ..Default::default() }).expect("import gzipped XML .mepb");
        let seq = imp.project.sequence(imp.sequences[0]).expect("seq");
        assert_eq!(seq.settings.width, 3840);
        assert_eq!(seq.settings.height, 2160);
        assert_eq!(seq.settings.frame_rate, FrameRate::FPS_60);
        assert_eq!(seq.video_tracks[0].items.len(), 2);
        assert!(seq.video_tracks[0].items[0].effect("highlight_conceal").is_some());
        assert_eq!(seq.video_tracks[0].transitions[0].effect.effect, "dip_to_black");
        assert_eq!(seq.video_tracks[1].items.len(), 1);
    }

    #[test]
    fn imports_editor_serialization_oid_xml_and_json_and_zip_mepb_round_trips() {
        let oid_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Serialization title="Movavi 2027 OID Cut">
  <RootObject oid="1"/>
  <predeclarations>
    <Predeclare oid="1" typeName="Timeline::Object"/>
    <Predeclare oid="2" typeName="Media::Source"/>
    <Predeclare oid="3" typeName="Timeline::Track"/>
    <Predeclare oid="4" typeName="Timeline::Clip"/>
    <Predeclare oid="5" typeName="Stabilization::Object"/>
    <Predeclare oid="6" typeName="Composition::Marker"/>
  </predeclarations>
  <Data>
    <Object oid="1" width="1080" height="1920" frameRateN="60000" frameRateD="1001" sampleRate="48000">
      <resources><item ref="2"/></resources>
      <videoTracks><item ref="3"/></videoTracks>
      <markers><item ref="6"/></markers>
    </Object>
    <Object oid="2" fileName="reels/skate.mp4" duration="24.0"/>
    <Object oid="3" kind="video" trackLevel="1">
      <clips><item ref="4"/></clips>
    </Object>
    <Object oid="4" resource="2" position="0.0" sourcePosition="2.0" sourceDuration="12.0" scriptSpeed="2.0" stabilization="5">
      <transition type="TransitionOrigamiFlips" duration="0.6"/>
      <effects>
        <item id="EffectVideoDenoise" intensity="0.6"/>
        <item id="EffectChromakey" intensity="0.45"/>
      </effects>
    </Object>
    <Object oid="5" smoothness="75.0" pathOriginal="a.trj" pathStabilized="b.trj"/>
    <Object oid="6" name="Drop Beat" position="1.5" duration="0.0" comment="Hero trick"/>
  </Data>
</Serialization>"#;

        assert!(is_movavi_project(oid_xml.as_bytes(), None));
        let opts = ImportOptions { base_dir: Some("/work".into()), ..Default::default() };
        let (imp, _) = import(oid_xml.as_bytes(), &opts).expect("import OID XML");
        let seq_id = imp.sequences[0];
        let seq = imp.project.sequence(seq_id).expect("seq");
        assert_eq!(seq.settings.width, 1080);
        assert_eq!(seq.settings.height, 1920);
        assert_eq!(seq.settings.frame_rate, FrameRate::FPS_59_94);
        assert_eq!(seq.markers.len(), 1);
        assert_eq!(seq.markers[0].name, "Drop Beat");

        let clip = &seq.video_tracks[0].items[0];
        assert!((clip.speed - 2.0).abs() < 1e-6);
        assert!((clip.duration.seconds() - 6.0).abs() < 1e-3);
        assert!(clip.effect("warp_stabilizer").is_some());
        assert!(clip.effect("movavi_video_denoise").is_some());
        assert!(clip.effect("ultra_key").is_some());
        assert_eq!(seq.video_tracks[0].transitions[0].effect.effect, "fold_motion");

        // Export as PKZIP `.mepb` bundle and re-import preserving rational fps, markers, speed, and effects
        let (mepb_zip, _) = export_mepb_zip(&imp.project, Some(seq_id), &ExportOptions::default()).expect("export .mepb zip");
        assert!(is_pkzip(&mepb_zip));
        assert!(is_movavi_project(&mepb_zip, None));
        let (reimp, _) = import(&mepb_zip, &opts).expect("reimport .mepb zip");
        let seq2 = reimp.project.sequence(reimp.sequences[0]).expect("reimported seq");
        assert_eq!(seq2.settings.frame_rate, FrameRate::FPS_59_94);
        assert_eq!(seq2.markers.len(), 1);
        assert!((seq2.video_tracks[0].items[0].speed - 2.0).abs() < 1e-6);
        assert!(seq2.video_tracks[0].items[0].effect("warp_stabilizer").is_some());
    }

    #[test]
    fn maps_all_43_effects_ogl_transitions_and_preserves_captions_blocks_and_keyframes() {
        for (movavi_tr, expected_fc) in [
            ("TransitionBarnDoor", "barn_doors"),
            ("TransitionBlinds", "venetian_blinds"),
            ("TransitionBlur", "blur_dissolve"),
            ("TransitionCircle", "iris_round"),
            ("TransitionCube", "cube_spin"),
            ("TransitionDisintegrate", "shape_dissolve"),
            ("TransitionFlash", "flash"),
            ("TransitionGlitch", "glitch"),
            ("TransitionKenBurns", "cross_zoom"),
            ("TransitionMatrix", "mosaic_transition"),
            ("TransitionMotionSpin", "spin_motion"),
            ("TransitionOrigamiPleats", "fold_motion"),
            ("TransitionPageturn", "page_peel"),
            ("TransitionParallax", "travel_motion"),
            ("TransitionPinwheel", "clock_wipe"),
            ("TransitionPush", "push"),
            ("TransitionRipple", "wave"),
            ("TransitionShatter", "glass"),
            ("TransitionSlidingDoor", "split"),
            ("TransitionWhoosh", "whip"),
            ("TransitionSnake", "panel_wipe"),
            ("TransitionTwist", "vr_mobius_zoom"),
            ("MaskTransition", "linear_wipe"),
        ] {
            assert_eq!(normalize_movavi_transition_name(movavi_tr), expected_fc, "{movavi_tr}");
            assert!(find_effect(expected_fc).is_some(), "missing transition effect {expected_fc}");
        }

        let doc = json!({
            "format": "mepx",
            "project": { "title": "2027 Features", "width": 1080, "height": 1920, "frameRateN": 30, "frameRateD": 1 },
            "timeline": {
                "tracks": [{
                    "type": "video",
                    "clips": [{
                        "source": "vlog.mp4",
                        "start": 0.0,
                        "duration": 5.0,
                        "panZoom": { "startScale": 100.0, "endScale": 128.0, "startX": 0.5, "startY": 0.5, "endX": 0.4, "endY": 0.5 },
                        "crop": { "left": 10.0, "right": 10.0, "top": 0.0, "bottom": 0.0, "percent": true }
                    }]
                }],
                "captions": [
                    { "start": 0.2, "duration": 1.8, "text": "Welcome back creators!", "highlightStyle": "karaoke=NeonKaraoke" }
                ],
                "blocks": [
                    { "blockType": "Intro", "title": "Cyber Opener", "start": 0.0, "duration": 2.5 }
                ]
            }
        });
        let (imp, _) = import(&serde_json::to_vec(&doc).unwrap(), &ImportOptions::default()).expect("import 2027 doc");
        let seq_id = imp.sequences[0];
        let seq = imp.project.sequence(seq_id).unwrap();
        assert_eq!(seq.caption_tracks.len(), 1);
        assert_eq!(seq.caption_tracks[0].captions[0].text, "Welcome back creators!");
        assert!(seq.markers.iter().any(|m| m.comment == "movavi.block:Intro"));

        let (exported, _) = export(&imp.project, Some(seq_id), &ExportOptions::default()).expect("export");
        let (reimp, _) = import(&exported, &ImportOptions::default()).expect("reimport");
        let seq2 = reimp.project.sequence(reimp.sequences[0]).unwrap();
        assert_eq!(seq2.caption_tracks.len(), 1);
        assert!(seq2.markers.iter().any(|m| m.comment == "movavi.block:Intro"));
        assert!(seq2.video_tracks[0].items[0].effect("crop").is_some());
        assert_eq!(seq2.video_tracks[0].items[0].effect("motion").unwrap().param("scale").unwrap().keyframes.len(), 2);
    }

    #[test]
    fn parses_movavi_mpack_inapp_config_json_categories_and_zip_bundles() {
        let config_json = json!({
            "id": "com.movavi.effects.cinematic27",
            "packageType": "Package::InApp",
            "version": "27.4.0",
            "title": { "en": "Cinematic Creator Pack", "de": "Kino-Paket" },
            "titles": [
                { "id": "t_hero", "title": { "en": "Neon Hero Title" }, "path": "titles/neon_hero.json", "duration": 5.0 }
            ],
            "transitions": [
                { "id": "tr_whip", "title": "Whip Pan Zoom", "path": "transitions/whip_pan.glsl", "duration": 0.8 }
            ],
            "stickers": [
                { "id": "st_like", "title": "Subscribe Badge", "path": "stickers/sub.webm" }
            ],
            "callouts": [
                { "id": "co_arrow", "title": "Tapered Pointer", "path": "callouts/arrow.json" }
            ],
            "luts": [
                { "id": "lut_teal", "title": "Teal & Orange 27", "path": "luts/teal_orange.cube" }
            ],
            "overlays": [
                { "id": "ov_leak", "title": "Anamorphic Flare", "path": "overlays/flare.mp4" }
            ],
            "introOutro": [
                { "id": "io_clean", "title": "Minimal Opener", "path": "intros/minimal.json", "duration": 6.0 }
            ],
            "backgrounds": [
                { "id": "bg_grad", "title": "Soft Mesh Gradient", "path": "backgrounds/mesh.mp4" }
            ],
            "frames": [
                { "id": "fr_polaroid", "title": "Polaroid Frame", "path": "frames/polaroid.png" }
            ],
            "blocks": [
                { "id": "blk_quick", "title": "Quick Cut Block", "path": "blocks/quick_cut.json", "duration": 4.0 }
            ]
        });

        let cfg_bytes = serde_json::to_vec(&config_json).unwrap();
        let zip = build_stored_zip_bytes(&[("config_V4/config.json", &cfg_bytes)]);
        let (manifest, entries) = inspect_movavi_pack_bytes(&zip).expect("parse .mpack zip");
        assert_eq!(entries.len(), 1);
        assert_eq!(manifest.pack_id, "com.movavi.effects.cinematic27");
        assert_eq!(manifest.title, "Cinematic Creator Pack");
        assert_eq!(manifest.package_kind, "Package::InApp");
        assert_eq!(manifest.items.len(), 10);
        assert_eq!(manifest.categories.len(), 10);
        assert_eq!(manifest.category_counts.get("Titles"), Some(&1));
        assert_eq!(manifest.category_counts.get("LUTs"), Some(&1));
        assert_eq!(manifest.category_counts.get("Frames"), Some(&1));
        assert_eq!(manifest.category_counts.get("TemplatesBlocks"), Some(&1));
        let lut_item = manifest.items.iter().find(|i| i.id == "lut_teal").expect("lut item");
        assert_eq!(lut_item.filmcraft_folder, "Color Grading Presets/LUTs");
        assert_eq!(lut_item.filmcraft_kind, "lut_cube");
    }
}
