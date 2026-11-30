//! Clean-room Substance 3D Archive (`.sbsar`) inspector and embedded texture reader.
//!
//! Published `.sbsar` packages use either a standard PKZIP container (`PK\x03\x04`) or a 7z
//! container (`7z\xBC\xAF\x27\x1C`) holding:
//! - an XML package descriptor (`*.xml` / `*.sbsasm` with `<sbsdescription>` or `<package>` listing
//!   `<graph>`, `<input>`, `<output>`, and `<preset>` definitions),
//! - compiled `.sbsbin` / `.sbsasm` bytecode, and
//! - embedded preview thumbnails or pre-baked texture streams (`PNG`, `JPEG`, `WebP`).
//!
//! [`inspect_sbsar_bytes`] and [`extract_sbsar_textures`] inspect untrusted `.sbsar` bytes safely
//! with strict size, entry, and XML bounds, never panicking on truncated or hostile inputs.

use std::io::{Cursor, Read};

use serde::{Deserialize, Serialize};

use crate::{FormatError, MAX_RESOURCE, Result};

/// Canonical Substance 3D Archive file extension.
pub const SBSAR_EXT: &str = "sbsar";

/// 7z container magic signature (`7z\xBC\xAF\x27\x1C`).
pub const SEVEN_ZIP_MAGIC: [u8; 6] = [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C];

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MAX_SBSAR_BYTES: usize = 256 << 20;
const MAX_XML_BYTES: u64 = 16 << 20;
const MAX_ENTRIES: usize = 512;
const MAX_PNG_CHUNKS: usize = 4096;

/// Outer container format of a `.sbsar` file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SbsarContainer {
    Zip,
    SevenZip,
}

/// Exposed parameter descriptor inside a `.sbsar` graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SbsarInput {
    pub identifier: String,
    pub label: String,
    pub widget: String,
    pub kind: String,
    pub default_value: Option<String>,
    pub group: Option<String>,
}

/// Output channel descriptor inside a `.sbsar` graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SbsarOutput {
    pub identifier: String,
    pub label: String,
    pub usage: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Named parameter preset declared in a `.sbsar` graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SbsarPreset {
    pub label: String,
    pub values: Vec<(String, String)>,
}

/// One material graph declared in a `.sbsar` archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SbsarGraph {
    pub pkgurl: String,
    pub identifier: String,
    pub label: String,
    pub description: String,
    pub category: String,
    pub inputs: Vec<SbsarInput>,
    pub outputs: Vec<SbsarOutput>,
    pub presets: Vec<SbsarPreset>,
}

/// Metadata summary extracted from a `.sbsar` archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SbsarInspection {
    pub container: SbsarContainer,
    pub format_version: Option<String>,
    pub asm_file: Option<String>,
    pub graphs: Vec<SbsarGraph>,
    pub embedded_texture_count: usize,
}

/// An embedded preview or PBR channel texture recovered from a `.sbsar` archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbsarTexture {
    pub name: String,
    pub usage: Option<String>,
    pub format: &'static str,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

fn bad(msg: impl Into<String>) -> FormatError {
    FormatError::BadPackage(format!("sbsar: {}", msg.into()))
}

/// Returns `true` if `bytes` appear to be a Substance 3D `.sbsar` archive (ZIP or 7z container).
pub fn is_sbsar(bytes: &[u8]) -> bool {
    if bytes.len() > MAX_SBSAR_BYTES {
        return false;
    }
    if bytes.starts_with(&SEVEN_ZIP_MAGIC) {
        return bytes.len() >= 32
            && (contains_subslice(bytes, b"<sbsdescription")
                || contains_subslice(bytes, b"<package")
                || contains_subslice(bytes, b"<graph")
                || contains_subslice(bytes, b".sbsasm")
                || contains_subslice(bytes, b".sbsbin"));
    }
    if bytes.starts_with(b"PK\x03\x04") {
        let Ok(mut z) = zip::ZipArchive::new(Cursor::new(bytes)) else {
            return false;
        };
        let count = z.len().min(MAX_ENTRIES);
        for i in 0..count {
            let Ok(entry) = z.by_index_raw(i) else { continue };
            let lower = entry.name().to_ascii_lowercase();
            if lower.ends_with(".sbsasm") || lower.ends_with(".sbsbin") {
                return true;
            }
            if lower.ends_with(".xml") {
                drop(entry);
                if let Ok(f) = z.by_index(i) {
                    let mut head = Vec::with_capacity(512);
                    if f.take(512).read_to_end(&mut head).is_ok() && (contains_subslice(&head, b"<sbsdescription") || contains_subslice(&head, b"<package")) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Inspects a `.sbsar` archive (ZIP or 7z) and extracts its graph, parameter, output, and texture summary.
pub fn inspect_sbsar_bytes(bytes: &[u8]) -> Result<SbsarInspection> {
    crate::guard(|| inspect_inner(bytes), || bad("parser failed on malformed archive"))
}

/// Extracts embedded preview thumbnails and PBR texture streams (`PNG`, `JPEG`, `WebP`) from a `.sbsar` archive.
pub fn extract_sbsar_textures(bytes: &[u8]) -> Result<Vec<SbsarTexture>> {
    crate::guard(|| extract_textures_inner(bytes), || bad("parser failed on malformed archive"))
}

fn inspect_inner(bytes: &[u8]) -> Result<SbsarInspection> {
    if bytes.is_empty() {
        return Err(bad("archive is empty"));
    }
    if bytes.len() > MAX_SBSAR_BYTES {
        return Err(bad(format!("archive exceeds {MAX_SBSAR_BYTES} bytes")));
    }
    if bytes.starts_with(b"PK\x03\x04") {
        inspect_zip_sbsar(bytes)
    } else if bytes.starts_with(&SEVEN_ZIP_MAGIC) {
        inspect_7z_sbsar(bytes)
    } else {
        Err(bad("unrecognized container header (expected PKZIP or 7z signature)"))
    }
}

fn extract_textures_inner(bytes: &[u8]) -> Result<Vec<SbsarTexture>> {
    if bytes.is_empty() {
        return Err(bad("archive is empty"));
    }
    if bytes.len() > MAX_SBSAR_BYTES {
        return Err(bad(format!("archive exceeds {MAX_SBSAR_BYTES} bytes")));
    }
    if bytes.starts_with(b"PK\x03\x04") {
        let (_, textures) = read_zip_sbsar(bytes)?;
        Ok(textures)
    } else if bytes.starts_with(&SEVEN_ZIP_MAGIC) {
        if bytes.len() < 32 {
            return Err(bad("truncated 7z header"));
        }
        let desc = scan_7z_xml_descriptor(bytes);
        Ok(scan_embedded_image_streams(bytes, desc.as_ref()))
    } else {
        Err(bad("unrecognized container header (expected PKZIP or 7z signature)"))
    }
}

fn inspect_zip_sbsar(bytes: &[u8]) -> Result<SbsarInspection> {
    let (mut desc, textures) = read_zip_sbsar(bytes)?;
    desc.embedded_texture_count = textures.len();
    Ok(desc)
}

fn read_zip_sbsar(bytes: &[u8]) -> Result<(SbsarInspection, Vec<SbsarTexture>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| bad(e.to_string()))?;
    if z.len() > MAX_ENTRIES {
        return Err(bad(format!("archive has too many entries ({})", z.len())));
    }

    let mut xml_doc: Option<SbsarInspection> = None;
    let mut asm_entry: Option<String> = None;
    let mut raw_textures: Vec<(String, Vec<u8>)> = Vec::new();

    for i in 0..z.len() {
        let entry = z.by_index(i).map_err(|e| bad(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        let entry_name = entry.name().to_string();
        let lower = entry_name.to_ascii_lowercase();
        if lower.ends_with(".sbsasm") || lower.ends_with(".sbsbin") {
            if asm_entry.is_none() {
                asm_entry = Some(entry_name.clone());
            }
            if !lower.ends_with(".xml") {
                // `.sbsasm` can occasionally be XML in older Substance builds; peek safely if small
                if entry.size() <= MAX_XML_BYTES {
                    let mut data = Vec::new();
                    entry.take(MAX_XML_BYTES + 1).read_to_end(&mut data).map_err(|e| FormatError::Io(e.to_string()))?;
                    if data.len() as u64 <= MAX_XML_BYTES
                        && xml_doc.is_none()
                        && let Some(parsed) = try_parse_xml_bytes(&data, SbsarContainer::Zip)
                    {
                        xml_doc = Some(parsed);
                    }
                }
                continue;
            }
        }

        if lower.ends_with(".xml") && xml_doc.is_none() {
            if entry.size() > MAX_XML_BYTES {
                return Err(bad(format!("{entry_name} exceeds XML limit")));
            }
            let mut data = Vec::new();
            entry.take(MAX_XML_BYTES + 1).read_to_end(&mut data).map_err(|e| FormatError::Io(e.to_string()))?;
            if data.len() as u64 > MAX_XML_BYTES {
                return Err(bad(format!("{entry_name} exceeds XML limit")));
            }
            if let Some(parsed) = try_parse_xml_bytes(&data, SbsarContainer::Zip) {
                xml_doc = Some(parsed);
            }
            continue;
        }

        if is_image_extension(&lower) {
            if entry.size() > MAX_RESOURCE {
                return Err(bad(format!("{entry_name} exceeds resource limit")));
            }
            let mut data = Vec::new();
            entry.take(MAX_RESOURCE + 1).read_to_end(&mut data).map_err(|e| FormatError::Io(e.to_string()))?;
            if data.len() as u64 <= MAX_RESOURCE {
                raw_textures.push((entry_name, data));
            }
        }
    }

    let mut inspection = match (xml_doc, asm_entry.clone()) {
        (Some(mut d), asm) => {
            if d.asm_file.is_none() {
                d.asm_file = asm;
            }
            d
        }
        (None, Some(asm)) => {
            SbsarInspection { container: SbsarContainer::Zip, format_version: None, asm_file: Some(asm), graphs: Vec::new(), embedded_texture_count: 0 }
        }
        (None, None) => return Err(bad("ZIP archive contains neither an <sbsdescription> XML descriptor nor a .sbsasm/.sbsbin stream")),
    };

    let mut textures = Vec::new();
    for (entry_name, data) in raw_textures {
        if let Some(tex) = decode_texture_header(&entry_name, data, Some(&inspection)) {
            textures.push(tex);
        }
    }
    inspection.embedded_texture_count = textures.len();
    Ok((inspection, textures))
}

fn inspect_7z_sbsar(bytes: &[u8]) -> Result<SbsarInspection> {
    if bytes.len() < 32 {
        return Err(bad("truncated 7z header (fewer than 32 bytes)"));
    }
    let desc = scan_7z_xml_descriptor(bytes);
    let textures = scan_embedded_image_streams(bytes, desc.as_ref());
    if let Some(mut d) = desc {
        d.embedded_texture_count = textures.len();
        return Ok(d);
    }
    if !textures.is_empty() || contains_subslice(bytes, b".sbsasm") || contains_subslice(bytes, b".sbsbin") {
        return Ok(SbsarInspection {
            container: SbsarContainer::SevenZip,
            format_version: None,
            asm_file: scan_ascii_filename_with_ext(bytes, ".sbsasm").or_else(|| scan_ascii_filename_with_ext(bytes, ".sbsbin")),
            graphs: Vec::new(),
            embedded_texture_count: textures.len(),
        });
    }
    Err(bad("7z archive contains no recognizable Substance <sbsdescription> metadata or embedded texture streams"))
}

fn try_parse_xml_bytes(data: &[u8], container: SbsarContainer) -> Option<SbsarInspection> {
    if let Ok(text) = std::str::from_utf8(data)
        && let Some(parsed) = parse_sbsar_xml_str(text, container)
    {
        return Some(parsed);
    }
    // Handle zlib-compressed XML descriptors used in some Substance builds
    let mut inflated = Vec::new();
    let mut dec = flate2::read::ZlibDecoder::new(data).take(MAX_XML_BYTES);
    if dec.read_to_end(&mut inflated).is_ok()
        && let Ok(text) = std::str::from_utf8(&inflated)
    {
        return parse_sbsar_xml_str(text, container);
    }
    None
}

fn parse_sbsar_xml_str(xml: &str, container: SbsarContainer) -> Option<SbsarInspection> {
    let trimmed = xml.trim_start_matches('\u{feff}').trim();
    let doc = roxmltree::Document::parse(trimmed).ok()?;
    let root = doc.root_element();
    let root_tag = root.tag_name().name();
    if !matches!(root_tag, "sbsdescription" | "package" | "graph") {
        return None;
    }

    let format_version = root.attribute("formatversion").or_else(|| root.attribute("version")).map(str::to_string);
    let asm_file = root.attribute("asmfile").map(str::to_string).or_else(|| {
        root.children()
            .find(|n| n.is_element() && matches!(n.tag_name().name(), "asmfile" | "global"))
            .and_then(|n| n.attribute("filename").or_else(|| n.attribute("v")).map(str::to_string))
    });

    let mut graphs = Vec::new();
    if root_tag == "graph" {
        graphs.push(parse_graph_node(root));
    } else {
        for node in root.descendants().filter(|n| n.is_element() && n.tag_name().name() == "graph") {
            graphs.push(parse_graph_node(node));
        }
    }

    Some(SbsarInspection { container, format_version, asm_file, graphs, embedded_texture_count: 0 })
}

fn parse_graph_node(node: roxmltree::Node<'_, '_>) -> SbsarGraph {
    let pkgurl = node.attribute("pkgurl").unwrap_or("").to_string();
    let identifier = node
        .attribute("identifier")
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| pkgurl.trim_start_matches("pkg:///").trim_start_matches("pkg://").rsplit('/').next().unwrap_or("material").to_string());
    let gui_node = node.children().find(|c| c.is_element() && c.tag_name().name() == "gui");
    let label = node.attribute("label").or_else(|| gui_node.and_then(|g| g.attribute("label"))).filter(|s| !s.is_empty()).unwrap_or(&identifier).to_string();
    let description = node.attribute("description").or_else(|| gui_node.and_then(|g| g.attribute("description"))).unwrap_or("").to_string();
    let category = node.attribute("category").or_else(|| gui_node.and_then(|g| g.attribute("category"))).unwrap_or("").to_string();

    let mut inputs = Vec::new();
    for inp in node.descendants().filter(|n| n.is_element() && matches!(n.tag_name().name(), "input" | "paraminput")) {
        // Avoid picking up `<presetinput>` or nested non-parameter inputs without an identifier
        let Some(id) = inp.attribute("identifier").filter(|s| !s.is_empty()) else {
            continue;
        };
        if id.starts_with('$') {
            // Skip built-in engine system parameters ($outputsize, $randomseed) unless explicitly exposed with a widget
            if inp.attribute("widget").is_none() && !inp.children().any(|c| c.is_element() && c.tag_name().name() == "gui") {
                continue;
            }
        }
        let igui = inp.children().find(|c| c.is_element() && c.tag_name().name() == "gui");
        let in_label = inp.attribute("label").or_else(|| igui.and_then(|g| g.attribute("label"))).unwrap_or(id).to_string();
        let widget = inp.attribute("widget").or_else(|| igui.and_then(|g| g.attribute("widget"))).unwrap_or("default").to_string();
        let kind = inp.attribute("type").unwrap_or("float").to_string();
        let default_value = inp.attribute("default").map(str::to_string).or_else(|| {
            inp.children()
                .find(|c| c.is_element() && c.tag_name().name() == "default")
                .and_then(|d| d.attribute("v").or_else(|| d.attribute("value")).or_else(|| d.text()).map(str::to_string))
        });
        let group = inp
            .attribute("group")
            .or_else(|| inp.attribute("guigroup"))
            .or_else(|| igui.and_then(|g| g.attribute("group")))
            .or_else(|| {
                igui.and_then(|g| {
                    g.children().find(|c| c.is_element() && c.tag_name().name() == "group").and_then(|gr| gr.attribute("value").or_else(|| gr.attribute("v")))
                })
            })
            .map(str::to_string);

        inputs.push(SbsarInput { identifier: id.to_string(), label: in_label, widget, kind, default_value, group });
    }

    let mut outputs = Vec::new();
    for out in node.descendants().filter(|n| n.is_element() && n.tag_name().name() == "output") {
        let Some(id) = out.attribute("identifier").filter(|s| !s.is_empty()) else {
            continue;
        };
        let ogui = out.children().find(|c| c.is_element() && c.tag_name().name() == "gui");
        let out_label = out.attribute("label").or_else(|| ogui.and_then(|g| g.attribute("label"))).unwrap_or(id).to_string();
        let raw_usage = out
            .attribute("usage")
            .or_else(|| {
                out.descendants().find(|c| c.is_element() && c.tag_name().name() == "usage").and_then(|u| u.attribute("name").or_else(|| u.attribute("v")))
            })
            .unwrap_or(id);
        let usage = canonical_pbr_usage(raw_usage).unwrap_or(raw_usage).to_string();
        let width = out.attribute("width").and_then(|w| w.parse::<u32>().ok());
        let height = out.attribute("height").and_then(|h| h.parse::<u32>().ok());

        outputs.push(SbsarOutput { identifier: id.to_string(), label: out_label, usage, width, height });
    }

    let mut presets = Vec::new();
    for pr in node.descendants().filter(|n| n.is_element() && n.tag_name().name() == "preset") {
        let plabel = pr.attribute("label").unwrap_or("Preset").to_string();
        let mut values = Vec::new();
        for pv in pr.children().filter(|c| c.is_element() && c.tag_name().name() == "presetinput") {
            if let (Some(k), Some(v)) = (pv.attribute("identifier"), pv.attribute("value").or_else(|| pv.attribute("v"))) {
                values.push((k.to_string(), v.to_string()));
            }
        }
        presets.push(SbsarPreset { label: plabel, values });
    }

    SbsarGraph { pkgurl, identifier, label, description, category, inputs, outputs, presets }
}

fn scan_7z_xml_descriptor(bytes: &[u8]) -> Option<SbsarInspection> {
    for (open_tag, close_tag) in
        [(&b"<sbsdescription"[..], &b"</sbsdescription>"[..]), (&b"<package"[..], &b"</package>"[..]), (&b"<graph "[..], &b"</graph>"[..])]
    {
        if let Some(start) = find_subslice(bytes, open_tag)
            && let Some(rel_end) = find_subslice(&bytes[start..], close_tag)
        {
            let end = start + rel_end + close_tag.len();
            if (end - start) as u64 <= MAX_XML_BYTES
                && let Ok(xml_str) = std::str::from_utf8(&bytes[start..end])
                && let Some(mut parsed) = parse_sbsar_xml_str(xml_str, SbsarContainer::SevenZip)
            {
                if parsed.asm_file.is_none() {
                    parsed.asm_file = scan_ascii_filename_with_ext(bytes, ".sbsasm").or_else(|| scan_ascii_filename_with_ext(bytes, ".sbsbin"));
                }
                return Some(parsed);
            }
        }
    }
    None
}

fn scan_embedded_image_streams(bytes: &[u8], desc: Option<&SbsarInspection>) -> Vec<SbsarTexture> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    let output_usages: Vec<String> = desc.and_then(|d| d.graphs.first()).map(|g| g.outputs.iter().map(|o| o.usage.clone()).collect()).unwrap_or_default();

    while cursor + PNG_MAGIC.len() < bytes.len() && out.len() < MAX_ENTRIES {
        let Some(rel) = find_subslice(&bytes[cursor..], PNG_MAGIC) else {
            break;
        };
        let png_start = cursor + rel;
        if let Some(png_end) = find_png_stream_end(bytes, png_start) {
            let idx = out.len();
            let usage_hint = if output_usages.len() == 1 && idx == 0 {
                Some(output_usages[0].as_str())
            } else if idx > 0 {
                output_usages.get(idx - 1).map(String::as_str)
            } else {
                Some("thumbnail")
            };
            let name = match usage_hint {
                Some(u) => format!("{u}_{idx}.png"),
                None => format!("embedded_{idx}.png"),
            };
            let slice = bytes[png_start..png_end].to_vec();
            if let Some(mut tex) = decode_texture_header(&name, slice, desc) {
                if tex.usage.is_none() {
                    tex.usage = usage_hint.map(str::to_string);
                }
                out.push(tex);
            }
            cursor = png_end;
        } else {
            cursor = png_start + PNG_MAGIC.len();
        }
    }
    out
}

/// Walks PNG chunk headers from `start` (`\x89PNG\r\n\x1a\n`) to the end of `IEND` + CRC.
fn find_png_stream_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start..start.checked_add(8)?) != Some(PNG_MAGIC) {
        return None;
    }
    let mut pos = start + 8;
    for _ in 0..MAX_PNG_CHUNKS {
        let hdr = bytes.get(pos..pos.checked_add(8)?)?;
        let chunk_len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        if chunk_len > MAX_RESOURCE as usize {
            return None;
        }
        let chunk_type = &hdr[4..8];
        let next = pos.checked_add(12)?.checked_add(chunk_len)?;
        if next > bytes.len() {
            return None;
        }
        if chunk_type == b"IEND" {
            return Some(next);
        }
        pos = next;
    }
    None
}

fn decode_texture_header(name: &str, bytes: Vec<u8>, desc: Option<&SbsarInspection>) -> Option<SbsarTexture> {
    let reader = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format().ok()?;
    let fmt = match reader.format()? {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpeg",
        image::ImageFormat::WebP => "webp",
        image::ImageFormat::Tga => "tga",
        image::ImageFormat::Bmp => "bmp",
        image::ImageFormat::Tiff => "tiff",
        _ => "bitmap",
    };
    let (width, height) = reader.into_dimensions().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    let usage = infer_usage_from_name(name, desc);
    Some(SbsarTexture { name: name.to_string(), usage, format: fmt, width, height, bytes })
}

fn infer_usage_from_name(name: &str, desc: Option<&SbsarInspection>) -> Option<String> {
    let file_stem = name.rsplit(['/', '\\']).next().unwrap_or(name).rsplit_once('.').map_or(name, |(s, _)| s);
    let clean = file_stem.to_ascii_lowercase();

    // Check against declared graph output identifiers first
    if let Some(d) = desc {
        for g in &d.graphs {
            for out in &g.outputs {
                let oid = out.identifier.to_ascii_lowercase();
                if clean == oid || clean.ends_with(&format!("_{oid}")) || clean.starts_with(&format!("{oid}_")) {
                    return Some(out.usage.clone());
                }
            }
        }
    }

    for token in clean.split(['_', '-', '.', ' ']).rev() {
        if let Some(u) = canonical_pbr_usage(token) {
            return Some(u.to_string());
        }
    }
    canonical_pbr_usage(&clean).map(str::to_string)
}

/// Normalizes Substance / PBR channel identifiers into canonical MaterialCraft usage names.
pub fn canonical_pbr_usage(raw: &str) -> Option<&'static str> {
    let norm: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    match norm.as_str() {
        "basecolor" | "albedo" | "diffuse" | "color" => Some("baseColor"),
        "normal" | "normalmap" => Some("normal"),
        "roughness" | "rough" => Some("roughness"),
        "metallic" | "metalness" | "metal" => Some("metallic"),
        "height" | "displacement" | "bump" => Some("height"),
        "ambientocclusion" | "ao" | "occlusion" => Some("ambientOcclusion"),
        "emissive" | "emission" => Some("emissive"),
        "opacity" | "alpha" => Some("opacity"),
        "specular" | "specularlevel" => Some("specular"),
        "thumbnail" | "preview" | "icon" => Some("thumbnail"),
        _ => None,
    }
}

fn is_image_extension(lower_name: &str) -> bool {
    [".png", ".jpg", ".jpeg", ".webp", ".tga", ".bmp", ".tif", ".tiff"].iter().any(|ext| lower_name.ends_with(ext))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    find_subslice(haystack, needle).is_some()
}

fn scan_ascii_filename_with_ext(bytes: &[u8], ext: &str) -> Option<String> {
    let pos = find_subslice(bytes, ext.as_bytes())?;
    let mut start = pos;
    while start > 0 && pos - start < 128 {
        let b = bytes[start - 1];
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') {
            start -= 1;
        } else {
            break;
        }
    }
    let end = pos + ext.len();
    std::str::from_utf8(bytes.get(start..end)?).ok().filter(|s| s.len() > ext.len()).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tiny_png(r: u8, g: u8, b: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([r, g, b, 255]));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    const SAMPLE_SBS_DESC_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<sbsdescription asmfile="terracotta.sbsbin" formatversion="1.1.0">
  <graphs>
    <graph pkgurl="pkg:///terracotta_tiles" label="Terracotta Tiles" description="Procedural glazed roof tiles" category="Ceramic">
      <inputs>
        <input identifier="$outputsize" type="4" default="11,11"/>
        <input identifier="grout_width" label="Grout Width" type="0" widget="slider" default="0.18" group="Pattern"/>
        <input identifier="glaze_color" type="2" default="0.72,0.28,0.14">
          <gui label="Glaze Color" widget="color">
            <group value="Surface"/>
          </gui>
        </input>
      </inputs>
      <outputs>
        <output identifier="basecolor" label="Base Color" width="2048" height="2048">
          <usages><usage name="baseColor"/></usages>
        </output>
        <output identifier="normal" label="Normal" usage="normal" width="2048" height="2048"/>
        <output identifier="roughness" label="Roughness" usage="roughness" width="2048" height="2048"/>
      </outputs>
      <presets>
        <preset label="Aged Roof">
          <presetinput identifier="grout_width" value="0.32"/>
        </preset>
      </presets>
    </graph>
  </graphs>
</sbsdescription>"#;

    #[test]
    fn zip_sbsar_inspects_graphs_inputs_outputs_and_extracts_textures() {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("terracotta.xml", opts).unwrap();
            z.write_all(SAMPLE_SBS_DESC_XML.as_bytes()).unwrap();
            z.start_file("terracotta.sbsbin", opts).unwrap();
            z.write_all(b"SBSBIN01").unwrap();
            z.start_file("maps/terracotta_basecolor.png", opts).unwrap();
            z.write_all(&tiny_png(184, 72, 36)).unwrap();
            z.start_file("maps/terracotta_normal.png", opts).unwrap();
            z.write_all(&tiny_png(128, 128, 255)).unwrap();
            z.start_file("thumbnail.png", opts).unwrap();
            z.write_all(&tiny_png(200, 100, 60)).unwrap();
            z.finish().unwrap();
        }
        let archive = buf.into_inner();
        assert!(is_sbsar(&archive));

        let info = inspect_sbsar_bytes(&archive).unwrap();
        assert_eq!(info.container, SbsarContainer::Zip);
        assert_eq!(info.format_version.as_deref(), Some("1.1.0"));
        assert_eq!(info.asm_file.as_deref(), Some("terracotta.sbsbin"));
        assert_eq!(info.embedded_texture_count, 3);
        assert_eq!(info.graphs.len(), 1);

        let g = &info.graphs[0];
        assert_eq!(g.pkgurl, "pkg:///terracotta_tiles");
        assert_eq!(g.identifier, "terracotta_tiles");
        assert_eq!(g.label, "Terracotta Tiles");
        assert_eq!(g.inputs.len(), 2);
        assert_eq!(g.inputs[0].identifier, "grout_width");
        assert_eq!(g.inputs[0].widget, "slider");
        assert_eq!(g.inputs[1].identifier, "glaze_color");
        assert_eq!(g.inputs[1].widget, "color");
        assert_eq!(g.inputs[1].group.as_deref(), Some("Surface"));
        assert_eq!(g.outputs.len(), 3);
        assert_eq!(g.outputs[0].usage, "baseColor");
        assert_eq!(g.outputs[1].usage, "normal");
        assert_eq!(g.outputs[2].usage, "roughness");
        assert_eq!(g.presets.len(), 1);
        assert_eq!(g.presets[0].label, "Aged Roof");

        let textures = extract_sbsar_textures(&archive).unwrap();
        assert_eq!(textures.len(), 3);
        assert_eq!(textures[0].usage.as_deref(), Some("baseColor"));
        assert_eq!((textures[0].width, textures[0].height), (4, 4));
        assert_eq!(textures[1].usage.as_deref(), Some("normal"));
        assert_eq!(textures[2].usage.as_deref(), Some("thumbnail"));
    }

    #[test]
    fn seven_zip_sbsar_scans_xml_metadata_and_png_streams_cleanly() {
        let mut archive = Vec::new();
        // 32-byte 7z signature header (`7z\xBC\xAF\x27\x1C` + version 0.4 + header fields)
        archive.extend_from_slice(&SEVEN_ZIP_MAGIC);
        archive.extend_from_slice(&[0x00, 0x04]);
        archive.extend_from_slice(&[0u8; 24]);
        // Embedded bytecode filename marker + XML descriptor + two PNG streams (thumbnail + baseColor)
        archive.extend_from_slice(b"\0terracotta.sbsasm\0");
        archive.extend_from_slice(SAMPLE_SBS_DESC_XML.as_bytes());
        archive.extend_from_slice(b"\0\xFF\x00");
        archive.extend_from_slice(&tiny_png(210, 120, 80));
        archive.extend_from_slice(b"PADDING");
        archive.extend_from_slice(&tiny_png(184, 72, 36));

        assert!(is_sbsar(&archive));
        let info = inspect_sbsar_bytes(&archive).unwrap();
        assert_eq!(info.container, SbsarContainer::SevenZip);
        assert_eq!(info.graphs.len(), 1);
        assert_eq!(info.graphs[0].label, "Terracotta Tiles");
        assert_eq!(info.embedded_texture_count, 2);

        let textures = extract_sbsar_textures(&archive).unwrap();
        assert_eq!(textures.len(), 2);
        assert_eq!(textures[0].usage.as_deref(), Some("thumbnail"));
        assert_eq!(textures[1].usage.as_deref(), Some("baseColor"));
        assert_eq!(textures[1].format, "png");
    }

    #[test]
    fn invalid_or_truncated_sbsar_inputs_return_errors_without_panicking() {
        for bad_bytes in
            [&[][..], b"not an archive", &SEVEN_ZIP_MAGIC[..], b"7z\xBC\xAF\x27\x1C\x00\x04\x00\x00\x89PNG\r\n\x1a\ntruncated", b"PK\x03\x04\xff\xff\xff"]
        {
            assert!(inspect_sbsar_bytes(bad_bytes).is_err());
            assert!(extract_sbsar_textures(bad_bytes).is_err());
        }
    }
}
