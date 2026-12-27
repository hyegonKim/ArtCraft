//! Clean-Room Apple Bundle (`.app`, `.component` AudioUnit `AUv2`, `.appex`/`.fxplug` `FxPlug4` /
//! `AUv3`, `.logicx`, `.pxd`), Binary Plist (`bplist00`), XML `Info.plist`, and `Assets.car`
//! BOM Catalog Inspector in pure zero-dependency Rust.

use crate::hopper_types::rea_evidence_id;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub enum PlistVal {
    Bool(bool),
    Int(i64),
    Real(f64),
    String(String),
    Data(Vec<u8>),
    Array(Vec<PlistVal>),
    Dict(BTreeMap<String, PlistVal>),
    Null,
}

impl PlistVal {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            PlistVal::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            PlistVal::Int(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            PlistVal::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[PlistVal]> {
        match self {
            PlistVal::Array(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&BTreeMap<String, PlistVal>> {
        match self {
            PlistVal::Dict(m) => Some(m),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioUnitDescriptor {
    pub component_type: String,
    pub component_subtype: String,
    pub manufacturer: String,
    pub name: String,
    pub factory_function: Option<String>,
    pub version: u32,
    pub sandbox_safe: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlugInKitDescriptor {
    pub extension_point_identifier: String,
    pub principal_class: Option<String>,
    pub protocol_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetsCarSummary {
    pub bom_version: u32,
    pub block_count: u32,
    pub named_blocks: Vec<String>,
    pub rendition_hint_count: usize,
}

#[derive(Debug, Clone)]
pub struct AppleBundleSummary {
    pub bundle_path: PathBuf,
    pub plist_format: &'static str,
    pub bundle_identifier: Option<String>,
    pub bundle_name: Option<String>,
    pub bundle_version: Option<String>,
    pub package_type: Option<String>,
    pub executable_name: Option<String>,
    pub resolved_executable: Option<PathBuf>,
    pub minimum_system_version: Option<String>,
    pub audio_units: Vec<AudioUnitDescriptor>,
    pub pluginkit: Option<PlugInKitDescriptor>,
    pub assets_car: Option<AssetsCarSummary>,
    pub evidence_id: String,
}

/// Parses either a Binary Plist (`bplist00`) or an XML Plist (`<plist ...>`).
pub fn parse_plist_bytes(bytes: &[u8]) -> Result<(&'static str, PlistVal), String> {
    if bytes.starts_with(b"bplist00") {
        parse_bplist00(bytes).map(|v| ("bplist00", v))
    } else {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| "Plist is neither bplist00 nor valid UTF-8 XML".to_string())?;
        parse_xml_plist(text).map(|v| ("xml1", v))
    }
}

// ============================================================================
// Binary Plist (`bplist00`) Parser
// ============================================================================

fn parse_bplist00(bytes: &[u8]) -> Result<PlistVal, String> {
    if bytes.len() < 40 || !bytes.starts_with(b"bplist00") {
        return Err("Truncated or invalid bplist00 header".into());
    }
    let trailer = &bytes[bytes.len() - 32..];
    let offset_int_size = trailer[6] as usize;
    let object_ref_size = trailer[7] as usize;
    if !(1..=8).contains(&offset_int_size) || !(1..=8).contains(&object_ref_size) {
        return Err("Invalid bplist00 trailer int/ref size".into());
    }
    let num_objects = usize::try_from(read_be_uint(&trailer[8..16])).unwrap_or(0);
    let top_object = usize::try_from(read_be_uint(&trailer[16..24])).unwrap_or(0);
    let offset_table_start = usize::try_from(read_be_uint(&trailer[24..32])).unwrap_or(0);
    if num_objects == 0 || num_objects > 131_072 || top_object >= num_objects {
        return Err("Invalid bplist00 object count or top index".into());
    }
    let table_bytes = num_objects
        .checked_mul(offset_int_size)
        .ok_or("bplist00 offset table overflow")?;
    let table_end = offset_table_start
        .checked_add(table_bytes)
        .ok_or("bplist00 offset table bounds overflow")?;
    if table_end > bytes.len() - 32 {
        return Err("bplist00 offset table overlaps trailer".into());
    }

    let mut offsets = Vec::with_capacity(num_objects);
    for i in 0..num_objects {
        let start = offset_table_start + i * offset_int_size;
        let off = usize::try_from(read_be_uint(&bytes[start..start + offset_int_size]))
            .map_err(|_| "bplist00 object offset overflow")?;
        if off >= offset_table_start {
            return Err("bplist00 object offset points outside object region".into());
        }
        offsets.push(off);
    }

    decode_bplist_obj(bytes, &offsets, object_ref_size, top_object, 0)
}

fn read_be_uint(slice: &[u8]) -> u64 {
    let mut acc = 0u64;
    for &b in slice {
        acc = (acc << 8) | u64::from(b);
    }
    acc
}

fn read_bplist_count(bytes: &[u8], pos: usize, low_nibble: u8) -> Result<(usize, usize), String> {
    if low_nibble != 0x0f {
        return Ok((low_nibble as usize, pos));
    }
    let int_marker = *bytes.get(pos).ok_or("Truncated bplist00 size integer")?;
    if (int_marker >> 4) != 0x1 {
        return Err("Expected integer marker after 0x0F count".into());
    }
    let nbytes = 1usize << (int_marker & 0x0f);
    let slice = bytes
        .get(pos + 1..pos + 1 + nbytes)
        .ok_or("Truncated bplist00 count payload")?;
    let count = usize::try_from(read_be_uint(slice)).map_err(|_| "bplist00 count overflow")?;
    Ok((count, pos + 1 + nbytes))
}

fn decode_bplist_obj(
    bytes: &[u8],
    offsets: &[usize],
    ref_size: usize,
    obj_idx: usize,
    depth: usize,
) -> Result<PlistVal, String> {
    if depth > 32 {
        return Err("bplist00 recursion depth exceeded".into());
    }
    let off = *offsets.get(obj_idx).ok_or("bplist00 object ref out of bounds")?;
    let marker = *bytes.get(off).ok_or("Truncated bplist00 object")?;
    let kind = marker >> 4;
    let info = marker & 0x0f;

    match kind {
        0x0 => match info {
            0x0 => Ok(PlistVal::Null),
            0x8 => Ok(PlistVal::Bool(false)),
            0x9 => Ok(PlistVal::Bool(true)),
            _ => Ok(PlistVal::Null),
        },
        0x1 => {
            let nbytes = 1usize << info.min(4);
            let s = bytes
                .get(off + 1..off + 1 + nbytes)
                .ok_or("Truncated bplist00 int")?;
            let val = match nbytes {
                1 => i64::from(s[0]),
                2 => i64::from(u16::from_be_bytes([s[0], s[1]])),
                4 => i64::from(u32::from_be_bytes([s[0], s[1], s[2], s[3]])),
                8 => i64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]),
                _ => read_be_uint(s) as i64,
            };
            Ok(PlistVal::Int(val))
        }
        0x2 => {
            let nbytes = 1usize << info.min(3);
            let s = bytes
                .get(off + 1..off + 1 + nbytes)
                .ok_or("Truncated bplist00 real")?;
            let val = match nbytes {
                4 => f64::from(f32::from_be_bytes([s[0], s[1], s[2], s[3]])),
                8 => f64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]),
                _ => 0.0,
            };
            Ok(PlistVal::Real(val))
        }
        0x4 => {
            let (len, data_off) = read_bplist_count(bytes, off + 1, info)?;
            let d = bytes
                .get(data_off..data_off.saturating_add(len.min(4 * 1024 * 1024)))
                .ok_or("Truncated bplist00 data")?;
            Ok(PlistVal::Data(d.to_vec()))
        }
        0x5 => {
            let (len, str_off) = read_bplist_count(bytes, off + 1, info)?;
            let s = bytes
                .get(str_off..str_off.saturating_add(len))
                .ok_or("Truncated bplist00 ASCII string")?;
            Ok(PlistVal::String(String::from_utf8_lossy(s).into_owned()))
        }
        0x6 => {
            let (char_len, str_off) = read_bplist_count(bytes, off + 1, info)?;
            let byte_len = char_len.checked_mul(2).ok_or("UTF-16 string overflow")?;
            let s = bytes
                .get(str_off..str_off.saturating_add(byte_len))
                .ok_or("Truncated bplist00 UTF-16BE string")?;
            let units: Vec<u16> = s
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            Ok(PlistVal::String(String::from_utf16_lossy(&units)))
        }
        0xA => {
            let (count, refs_off) = read_bplist_count(bytes, off + 1, info)?;
            let mut items = Vec::with_capacity(count.min(4096));
            for i in 0..count.min(4096) {
                let r_start = refs_off + i * ref_size;
                let r_slice = bytes
                    .get(r_start..r_start + ref_size)
                    .ok_or("Truncated bplist00 array ref")?;
                let child_idx = read_be_uint(r_slice) as usize;
                items.push(decode_bplist_obj(
                    bytes,
                    offsets,
                    ref_size,
                    child_idx,
                    depth + 1,
                )?);
            }
            Ok(PlistVal::Array(items))
        }
        0xD => {
            let (count, refs_off) = read_bplist_count(bytes, off + 1, info)?;
            let vals_off = refs_off
                .checked_add(count.checked_mul(ref_size).ok_or("dict key overflow")?)
                .ok_or("dict val offset overflow")?;
            let mut map = BTreeMap::new();
            for i in 0..count.min(4096) {
                let k_slice = bytes
                    .get(refs_off + i * ref_size..refs_off + (i + 1) * ref_size)
                    .ok_or("Truncated bplist00 dict key ref")?;
                let v_slice = bytes
                    .get(vals_off + i * ref_size..vals_off + (i + 1) * ref_size)
                    .ok_or("Truncated bplist00 dict val ref")?;
                let k_val = decode_bplist_obj(
                    bytes,
                    offsets,
                    ref_size,
                    read_be_uint(k_slice) as usize,
                    depth + 1,
                )?;
                let v_val = decode_bplist_obj(
                    bytes,
                    offsets,
                    ref_size,
                    read_be_uint(v_slice) as usize,
                    depth + 1,
                )?;
                if let Some(k) = k_val.as_str() {
                    map.insert(k.to_string(), v_val);
                }
            }
            Ok(PlistVal::Dict(map))
        }
        _ => Ok(PlistVal::Null),
    }
}

// ============================================================================
// XML Plist (`<plist version="1.0">`) Parser
// ============================================================================

fn parse_xml_plist(xml: &str) -> Result<PlistVal, String> {
    let mut tokens = tokenize_xml_plist(xml);
    let mut cursor = 0usize;
    while cursor < tokens.len() {
        if tokens[cursor] == "<plist" || tokens[cursor].starts_with("<plist ") {
            cursor += 1;
            if cursor < tokens.len() {
                return parse_xml_node(&mut tokens, &mut cursor);
            }
        }
        cursor += 1;
    }
    Err("Missing <plist> root element".into())
}

fn tokenize_xml_plist(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    let b = xml.as_bytes();
    while pos < b.len() {
        if b[pos] == b'<' {
            if xml[pos..].starts_with("<!--") {
                if let Some(end) = xml[pos + 4..].find("-->") {
                    pos += 4 + end + 3;
                    continue;
                }
            }
            if xml[pos..].starts_with("<?") || xml[pos..].starts_with("<!") {
                if let Some(end) = xml[pos + 2..].find('>') {
                    pos += 2 + end + 1;
                    continue;
                }
            }
            if let Some(end) = xml[pos..].find('>') {
                out.push(xml[pos..=pos + end].trim().to_string());
                pos += end + 1;
                continue;
            }
            break;
        } else {
            let next = xml[pos..].find('<').unwrap_or(b.len() - pos);
            let txt = xml[pos..pos + next].trim();
            if !txt.is_empty() {
                out.push(unescape_xml(txt));
            }
            pos += next;
        }
    }
    out
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn read_text_until_close(tokens: &[String], cursor: &mut usize, close_tag: &str) -> String {
    let mut text = String::new();
    while *cursor < tokens.len() {
        if tokens[*cursor] == close_tag {
            *cursor += 1;
            break;
        }
        if !tokens[*cursor].starts_with('<') {
            text.push_str(&tokens[*cursor]);
        }
        *cursor += 1;
    }
    text
}

fn parse_xml_node(tokens: &mut [String], cursor: &mut usize) -> Result<PlistVal, String> {
    if *cursor >= tokens.len() {
        return Err("Unexpected EOF in XML plist".into());
    }
    let tok = tokens[*cursor].clone();
    *cursor += 1;
    match tok.as_str() {
        "<true/>" | "<true />" => Ok(PlistVal::Bool(true)),
        "<false/>" | "<false />" => Ok(PlistVal::Bool(false)),
        "<string/>" | "<string />" => Ok(PlistVal::String(String::new())),
        "<array/>" | "<array />" => Ok(PlistVal::Array(Vec::new())),
        "<dict/>" | "<dict />" => Ok(PlistVal::Dict(BTreeMap::new())),
        "<string>" | "<date>" => Ok(PlistVal::String(read_text_until_close(
            tokens,
            cursor,
            if tok == "<date>" { "</date>" } else { "</string>" },
        ))),
        "<integer>" => {
            let t = read_text_until_close(tokens, cursor, "</integer>");
            Ok(PlistVal::Int(t.trim().parse().unwrap_or(0)))
        }
        "<real>" => {
            let t = read_text_until_close(tokens, cursor, "</real>");
            Ok(PlistVal::Real(t.trim().parse().unwrap_or(0.0)))
        }
        "<data>" => {
            let t = read_text_until_close(tokens, cursor, "</data>");
            Ok(PlistVal::Data(t.into_bytes()))
        }
        "<array>" => {
            let mut items = Vec::new();
            while *cursor < tokens.len() && tokens[*cursor] != "</array>" {
                items.push(parse_xml_node(tokens, cursor)?);
            }
            if *cursor < tokens.len() {
                *cursor += 1;
            }
            Ok(PlistVal::Array(items))
        }
        "<dict>" => {
            let mut map = BTreeMap::new();
            while *cursor < tokens.len() && tokens[*cursor] != "</dict>" {
                if tokens[*cursor] == "<key>" {
                    *cursor += 1;
                    let key = read_text_until_close(tokens, cursor, "</key>");
                    if *cursor < tokens.len() && tokens[*cursor] != "</dict>" {
                        let val = parse_xml_node(tokens, cursor)?;
                        map.insert(key, val);
                    }
                } else {
                    *cursor += 1;
                }
            }
            if *cursor < tokens.len() {
                *cursor += 1;
            }
            Ok(PlistVal::Dict(map))
        }
        _ => Ok(PlistVal::Null),
    }
}

// ============================================================================
// `Assets.car` BOMStore & Bundle Directory Inspector
// ============================================================================

/// Inspects an Apple `Assets.car` compiled asset catalog (`BOMStore` big-endian header).
pub fn inspect_assets_car_bytes(bytes: &[u8]) -> Result<AssetsCarSummary, String> {
    if bytes.len() < 32 || &bytes[..8] != b"BOMStore" {
        return Err("Expected 'BOMStore' magic in Assets.car".into());
    }
    let bom_version = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let block_count = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let vars_offset = u32::from_be_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]) as usize;

    let mut named_blocks = Vec::new();
    if vars_offset >= 32 {
        if let Some(vars) =
            bytes.get(vars_offset..bytes.len().min(vars_offset.saturating_add(65_536)))
        {
            if vars.len() >= 4 {
                let count = u32::from_be_bytes([vars[0], vars[1], vars[2], vars[3]]) as usize;
                let mut cur = 4usize;
                for _ in 0..count.min(64) {
                    if cur + 5 > vars.len() {
                        break;
                    }
                    let nlen = vars[cur + 4] as usize;
                    cur += 5;
                    if nlen == 0 || cur + nlen > vars.len() {
                        break;
                    }
                    let raw = &vars[cur..cur + nlen];
                    if raw.iter().all(|b| (0x20..=0x7e).contains(b)) {
                        named_blocks.push(String::from_utf8_lossy(raw).into_owned());
                    }
                    cur += nlen;
                }
            }
        }
    }
    // Fallback scan for well-known CoreUI BOM variable names if custom packed
    if named_blocks.is_empty() {
        for known in [
            "CARHEADER",
            "RENDITIONS",
            "FACETKEYS",
            "APPEARANCEKEYS",
            "KEYFORMAT",
            "BITMAPKEYS",
        ] {
            if bytes
                .windows(known.len())
                .any(|w| w == known.as_bytes())
            {
                named_blocks.push(known.to_string());
            }
        }
    }
    let rendition_hint_count = bytes.windows(4).filter(|w| *w == b"CTSI").count();
    Ok(AssetsCarSummary {
        bom_version,
        block_count,
        named_blocks,
        rendition_hint_count,
    })
}

/// Inspects an Apple bundle directory (`.app`, `.component`, `.fxplug`, `.appex`, `.logicx`) or a
/// direct `Info.plist` file.
pub fn inspect_apple_bundle(path: &Path) -> Result<AppleBundleSummary, String> {
    let (bundle_root, plist_path) = if path.is_file() {
        (
            path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf(),
            path.to_path_buf(),
        )
    } else {
        let macos_plist = path.join("Contents").join("Info.plist");
        let ios_plist = path.join("Info.plist");
        let logic_plist = path.join("Resources").join("ProjectInformation.plist");
        if macos_plist.is_file() {
            (path.to_path_buf(), macos_plist)
        } else if ios_plist.is_file() {
            (path.to_path_buf(), ios_plist)
        } else if logic_plist.is_file() {
            (path.to_path_buf(), logic_plist)
        } else {
            return Err(format!("No Info.plist found inside {}", path.display()));
        }
    };

    let plist_bytes = fs::read(&plist_path).map_err(|e| format!("Read Info.plist: {e}"))?;
    let (plist_format, root_val) = parse_plist_bytes(&plist_bytes)?;
    let dict = root_val
        .as_dict()
        .ok_or("Info.plist top-level object is not a dictionary")?;

    let str_key = |k: &str| dict.get(k).and_then(PlistVal::as_str).map(str::to_string);
    let executable_name = str_key("CFBundleExecutable");
    let resolved_executable = executable_name.as_ref().and_then(|exe| {
        let mac_bin = bundle_root.join("Contents").join("MacOS").join(exe);
        let flat_bin = bundle_root.join(exe);
        if mac_bin.is_file() {
            Some(mac_bin)
        } else if flat_bin.is_file() {
            Some(flat_bin)
        } else {
            None
        }
    });

    // Extract `AudioComponents` (`AUv2` / `AUv3` Audio Units)
    let mut audio_units = Vec::new();
    let au_array = dict
        .get("AudioComponents")
        .and_then(PlistVal::as_array)
        .or_else(|| {
            dict.get("NSExtension")
                .and_then(PlistVal::as_dict)
                .and_then(|ns| ns.get("NSExtensionAttributes"))
                .and_then(PlistVal::as_dict)
                .and_then(|attr| attr.get("AudioComponents"))
                .and_then(PlistVal::as_array)
        });
    if let Some(items) = au_array {
        for item in items {
            if let Some(d) = item.as_dict() {
                let s = |k: &str| d.get(k).and_then(PlistVal::as_str).unwrap_or("").to_string();
                audio_units.push(AudioUnitDescriptor {
                    component_type: s("type"),
                    component_subtype: s("subtype"),
                    manufacturer: s("manufacturer"),
                    name: s("name"),
                    factory_function: d
                        .get("factoryFunction")
                        .and_then(PlistVal::as_str)
                        .map(str::to_string),
                    version: d.get("version").and_then(PlistVal::as_int).unwrap_or(0) as u32,
                    sandbox_safe: d
                        .get("sandboxSafe")
                        .and_then(PlistVal::as_bool)
                        .unwrap_or(false),
                });
            }
        }
    }

    // Extract `NSExtension` / `PlugInKit` (`FxPlug4` / `AUv3` / Share & Action extensions)
    let pluginkit = dict
        .get("NSExtension")
        .and_then(PlistVal::as_dict)
        .and_then(|ns| {
            let pt = ns.get("NSExtensionPointIdentifier")?.as_str()?.to_string();
            Some(PlugInKitDescriptor {
                extension_point_identifier: pt,
                principal_class: ns
                    .get("NSExtensionPrincipalClass")
                    .and_then(PlistVal::as_str)
                    .map(str::to_string),
                protocol_version: ns
                    .get("FxPlugProtocolVersion")
                    .or_else(|| ns.get("NSExtensionVersion"))
                    .and_then(PlistVal::as_str)
                    .map(str::to_string),
            })
        });

    // Optional `Assets.car` inspection
    let car_candidates = [
        bundle_root.join("Contents").join("Resources").join("Assets.car"),
        bundle_root.join("Assets.car"),
    ];
    let assets_car = car_candidates
        .iter()
        .find(|p| p.is_file())
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| inspect_assets_car_bytes(&b).ok());

    let evidence_id = rea_evidence_id("inspect_bundle_resources", &plist_bytes);

    Ok(AppleBundleSummary {
        bundle_path: bundle_root,
        plist_format,
        bundle_identifier: str_key("CFBundleIdentifier"),
        bundle_name: str_key("CFBundleDisplayName").or_else(|| str_key("CFBundleName")),
        bundle_version: str_key("CFBundleShortVersionString").or_else(|| str_key("CFBundleVersion")),
        package_type: str_key("CFBundlePackageType"),
        executable_name,
        resolved_executable,
        minimum_system_version: str_key("LSMinimumSystemVersion")
            .or_else(|| str_key("MinimumOSVersion")),
        audio_units,
        pluginkit,
        assets_car,
        evidence_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_minimal_bplist00() -> Vec<u8> {
        // Object 0: Dict { 1 -> 2 } (`"CFBundleIdentifier"` -> `"com.apple.Logic10"`)
        let mut out = Vec::new();
        out.extend_from_slice(b"bplist00");
        let off0 = out.len() as u8;
        out.extend_from_slice(&[0xD1, 0x01, 0x02]);
        let off1 = out.len() as u8;
        let k = b"CFBundleIdentifier";
        out.extend_from_slice(&[0x5F, 0x10, k.len() as u8]);
        out.extend_from_slice(k);
        let off2 = out.len() as u8;
        let v = b"com.apple.Logic10";
        out.extend_from_slice(&[0x5F, 0x10, v.len() as u8]);
        out.extend_from_slice(v);
        let table_off = out.len() as u64;
        out.extend_from_slice(&[off0, off1, off2]);
        // 32-byte trailer
        out.extend_from_slice(&[0u8; 6]);
        out.push(1); // offset_int_size
        out.push(1); // object_ref_size
        out.extend_from_slice(&3u64.to_be_bytes()); // num_objects
        out.extend_from_slice(&0u64.to_be_bytes()); // top_object
        out.extend_from_slice(&table_off.to_be_bytes());
        out
    }

    #[test]
    fn test_bplist00_and_xml_audiounit_plist_and_assets_car() {
        let (fmt, val) = parse_plist_bytes(&build_minimal_bplist00()).unwrap();
        assert_eq!(fmt, "bplist00");
        assert_eq!(
            val.as_dict()
                .unwrap()
                .get("CFBundleIdentifier")
                .and_then(PlistVal::as_str),
            Some("com.apple.Logic10")
        );

        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.artcraft.ChromaGlowAU</string>
  <key>AudioComponents</key>
  <array>
    <dict>
      <key>type</key><string>aufx</string>
      <key>subtype</key><string>chgl</string>
      <key>manufacturer</key><string>AAPL</string>
      <key>name</key><string>Apple: ChromaGlow</string>
      <key>factoryFunction</key><string>ChromaGlowAUFactory</string>
      <key>version</key><integer>65536</integer>
      <key>sandboxSafe</key><true/>
    </dict>
  </array>
</dict>
</plist>"#;
        let (xfmt, xval) = parse_plist_bytes(xml.as_bytes()).unwrap();
        assert_eq!(xfmt, "xml1");
        let au = xval
            .as_dict()
            .unwrap()
            .get("AudioComponents")
            .and_then(PlistVal::as_array)
            .unwrap();
        assert_eq!(au.len(), 1);

        let mut car = vec![0u8; 64];
        car[..8].copy_from_slice(b"BOMStore");
        car[8..12].copy_from_slice(&1u32.to_be_bytes());
        car[12..16].copy_from_slice(&12u32.to_be_bytes());
        car[32..41].copy_from_slice(b"CARHEADER");
        car[44..48].copy_from_slice(b"CTSI");
        let car_sum = inspect_assets_car_bytes(&car).unwrap();
        assert_eq!(car_sum.bom_version, 1);
        assert_eq!(car_sum.block_count, 12);
        assert!(car_sum.named_blocks.iter().any(|n| n == "CARHEADER"));
        assert_eq!(car_sum.rendition_hint_count, 1);
    }
}
