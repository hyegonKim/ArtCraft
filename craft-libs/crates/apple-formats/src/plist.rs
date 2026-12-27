//! Apple Binary Property List (`bplist00`) and XML Property List (`<plist version="1.0">`)
//! clean-room reader and writer in pure Safe Rust.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Canonical value inside an Apple Property List (`bplist00` or XML `1.0`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum PlistValue {
    Bool(bool),
    Integer(i64),
    Real(f64),
    String(String),
    Data(Vec<u8>),
    Array(Vec<PlistValue>),
    Dict(BTreeMap<String, PlistValue>),
}

impl PlistValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Real(v) => Some(*v),
            Self::Integer(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[PlistValue]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&BTreeMap<String, PlistValue>> {
        match self {
            Self::Dict(map) => Some(map),
            _ => None,
        }
    }
}

/// Auto-detects and parses either `bplist00` binary bytes or UTF-8 `<plist version="1.0">` XML.
pub fn parse_plist(bytes: &[u8]) -> Result<PlistValue, String> {
    if bytes.starts_with(b"bplist00") {
        parse_bplist00(bytes)
    } else {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| "plist is neither bplist00 nor valid UTF-8 XML".to_string())?;
        parse_xml_plist(text)
    }
}

/// Serializes `root` into a standard UTF-8 Apple `<plist version="1.0">` XML document.
pub fn encode_xml_plist(root: &PlistValue) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n",
    );
    write_xml_value(&mut out, root, 0);
    out.push_str("</plist>\n");
    out
}

fn write_xml_value(out: &mut String, val: &PlistValue, indent: usize) {
    let pad = "  ".repeat(indent);
    match val {
        PlistValue::Bool(true) => out.push_str(&format!("{pad}<true/>\n")),
        PlistValue::Bool(false) => out.push_str(&format!("{pad}<false/>\n")),
        PlistValue::Integer(n) => out.push_str(&format!("{pad}<integer>{n}</integer>\n")),
        PlistValue::Real(r) => out.push_str(&format!("{pad}<real>{r:.6}</real>\n")),
        PlistValue::String(s) => {
            out.push_str(&format!("{pad}<string>{}</string>\n", escape_xml(s)));
        }
        PlistValue::Data(bytes) => {
            out.push_str(&format!("{pad}<data>{}</data>\n", base64_encode(bytes)));
        }
        PlistValue::Array(items) => {
            if items.is_empty() {
                out.push_str(&format!("{pad}<array/>\n"));
            } else {
                out.push_str(&format!("{pad}<array>\n"));
                for item in items {
                    write_xml_value(out, item, indent + 1);
                }
                out.push_str(&format!("{pad}</array>\n"));
            }
        }
        PlistValue::Dict(map) => {
            if map.is_empty() {
                out.push_str(&format!("{pad}<dict/>\n"));
            } else {
                out.push_str(&format!("{pad}<dict>\n"));
                let child_pad = "  ".repeat(indent + 1);
                for (k, v) in map {
                    out.push_str(&format!("{child_pad}<key>{}</key>\n", escape_xml(k)));
                    write_xml_value(out, v, indent + 1);
                }
                out.push_str(&format!("{pad}</dict>\n"));
            }
        }
    }
}

/// Serializes `root` into a compact Apple Binary Property List (`bplist00`) byte buffer.
pub fn encode_bplist00(root: &PlistValue) -> Vec<u8> {
    let mut flat: Vec<FlatObj> = Vec::new();
    flatten_plist(root, &mut flat);

    let ref_size: u8 = if flat.len() < 256 { 1 } else { 2 };
    let mut buf = Vec::from(&b"bplist00"[..]);
    let mut offsets = Vec::with_capacity(flat.len());

    for obj in &flat {
        offsets.push(buf.len());
        match obj {
            FlatObj::Bool(false) => buf.push(0x08),
            FlatObj::Bool(true) => buf.push(0x09),
            FlatObj::Int(v) => {
                buf.push(0x13);
                buf.extend_from_slice(&v.to_be_bytes());
            }
            FlatObj::Real(v) => {
                buf.push(0x23);
                buf.extend_from_slice(&v.to_be_bytes());
            }
            FlatObj::Data(d) => {
                write_bplist_header(&mut buf, 0x4, d.len());
                buf.extend_from_slice(d);
            }
            FlatObj::String(s) => {
                if s.is_ascii() {
                    write_bplist_header(&mut buf, 0x5, s.len());
                    buf.extend_from_slice(s.as_bytes());
                } else {
                    let units: Vec<u16> = s.encode_utf16().collect();
                    write_bplist_header(&mut buf, 0x6, units.len());
                    for u in units {
                        buf.extend_from_slice(&u.to_be_bytes());
                    }
                }
            }
            FlatObj::Array(refs) => {
                write_bplist_header(&mut buf, 0xA, refs.len());
                for &r in refs {
                    write_ref(&mut buf, r, ref_size);
                }
            }
            FlatObj::Dict(pairs) => {
                write_bplist_header(&mut buf, 0xD, pairs.len());
                for &(k, _) in pairs {
                    write_ref(&mut buf, k, ref_size);
                }
                for &(_, v) in pairs {
                    write_ref(&mut buf, v, ref_size);
                }
            }
        }
    }

    let offset_table_start = buf.len() as u64;
    let offset_int_size: u8 = if offset_table_start < 256 {
        1
    } else if offset_table_start < 65_536 {
        2
    } else {
        4
    };
    for off in offsets {
        match offset_int_size {
            1 => buf.push(off as u8),
            2 => buf.extend_from_slice(&(off as u16).to_be_bytes()),
            _ => buf.extend_from_slice(&(off as u32).to_be_bytes()),
        }
    }

    // 32-byte bplist00 trailer
    buf.extend_from_slice(&[0u8; 6]);
    buf.push(offset_int_size);
    buf.push(ref_size);
    buf.extend_from_slice(&(flat.len() as u64).to_be_bytes());
    buf.extend_from_slice(&0u64.to_be_bytes()); // top_object = 0
    buf.extend_from_slice(&offset_table_start.to_be_bytes());
    buf
}

enum FlatObj {
    Bool(bool),
    Int(i64),
    Real(f64),
    Data(Vec<u8>),
    String(String),
    Array(Vec<usize>),
    Dict(Vec<(usize, usize)>),
}

fn flatten_plist(val: &PlistValue, out: &mut Vec<FlatObj>) -> usize {
    let idx = out.len();
    out.push(FlatObj::Bool(false));
    match val {
        PlistValue::Bool(b) => out[idx] = FlatObj::Bool(*b),
        PlistValue::Integer(n) => out[idx] = FlatObj::Int(*n),
        PlistValue::Real(r) => out[idx] = FlatObj::Real(*r),
        PlistValue::Data(d) => out[idx] = FlatObj::Data(d.clone()),
        PlistValue::String(s) => out[idx] = FlatObj::String(s.clone()),
        PlistValue::Array(items) => {
            let mut refs = Vec::with_capacity(items.len());
            for item in items {
                refs.push(flatten_plist(item, out));
            }
            out[idx] = FlatObj::Array(refs);
        }
        PlistValue::Dict(map) => {
            let mut pairs = Vec::with_capacity(map.len());
            for (k, v) in map {
                let k_idx = flatten_plist(&PlistValue::String(k.clone()), out);
                let v_idx = flatten_plist(v, out);
                pairs.push((k_idx, v_idx));
            }
            out[idx] = FlatObj::Dict(pairs);
        }
    }
    idx
}

fn write_bplist_header(buf: &mut Vec<u8>, kind: u8, len: usize) {
    if len < 15 {
        buf.push((kind << 4) | (len as u8));
    } else {
        buf.push((kind << 4) | 0x0f);
        if len < 256 {
            buf.push(0x10);
            buf.push(len as u8);
        } else if len < 65_536 {
            buf.push(0x11);
            buf.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            buf.push(0x12);
            buf.extend_from_slice(&(len as u32).to_be_bytes());
        }
    }
}

fn write_ref(buf: &mut Vec<u8>, r: usize, ref_size: u8) {
    if ref_size == 1 {
        buf.push(r as u8);
    } else {
        buf.extend_from_slice(&(r as u16).to_be_bytes());
    }
}

fn parse_bplist00(bytes: &[u8]) -> Result<PlistValue, String> {
    if bytes.len() < 40 || !bytes.starts_with(b"bplist00") {
        return Err("truncated bplist00 header".into());
    }
    let trailer = &bytes[bytes.len() - 32..];
    let offset_size = trailer[6] as usize;
    let ref_size = trailer[7] as usize;
    if !(1..=8).contains(&offset_size) || !(1..=8).contains(&ref_size) {
        return Err("invalid bplist00 trailer offset/ref size".into());
    }
    let num_objects = usize::try_from(read_be(&trailer[8..16])).unwrap_or(0);
    let top_object = usize::try_from(read_be(&trailer[16..24])).unwrap_or(0);
    let table_start = usize::try_from(read_be(&trailer[24..32])).unwrap_or(0);
    if num_objects == 0 || num_objects > 65_536 || top_object >= num_objects {
        return Err("invalid bplist00 object table".into());
    }
    let table_end = table_start
        .checked_add(num_objects.checked_mul(offset_size).ok_or("bplist00 table overflow")?)
        .ok_or("bplist00 table bounds overflow")?;
    if table_end > bytes.len() - 32 {
        return Err("bplist00 offset table overlaps trailer".into());
    }
    let mut offsets = Vec::with_capacity(num_objects);
    for i in 0..num_objects {
        let s = &bytes[table_start + i * offset_size..table_start + (i + 1) * offset_size];
        let off = usize::try_from(read_be(s)).map_err(|_| "bplist00 offset overflow")?;
        if off >= table_start {
            return Err("bplist00 object offset out of range".into());
        }
        offsets.push(off);
    }
    decode_bplist_at(bytes, &offsets, ref_size, top_object, 0)
}

fn read_be(slice: &[u8]) -> u64 {
    let mut acc = 0u64;
    for &b in slice {
        acc = (acc << 8) | u64::from(b);
    }
    acc
}

fn read_bplist_len(bytes: &[u8], pos: usize, info: u8) -> Result<(usize, usize), String> {
    if info != 0x0f {
        return Ok((info as usize, pos));
    }
    let hdr = *bytes.get(pos).ok_or("truncated bplist00 length")?;
    if (hdr >> 4) != 0x1 {
        return Err("expected integer length marker in bplist00".into());
    }
    let n = 1usize << (hdr & 0x0f).min(4);
    let s = bytes.get(pos + 1..pos + 1 + n).ok_or("truncated bplist00 length bytes")?;
    let val = usize::try_from(read_be(s)).map_err(|_| "bplist00 length overflow")?;
    Ok((val, pos + 1 + n))
}

fn decode_bplist_at(
    bytes: &[u8],
    offsets: &[usize],
    ref_size: usize,
    idx: usize,
    depth: usize,
) -> Result<PlistValue, String> {
    if depth > 28 {
        return Err("bplist00 nesting depth limit exceeded".into());
    }
    let off = *offsets.get(idx).ok_or("bplist00 ref out of bounds")?;
    let marker = *bytes.get(off).ok_or("truncated bplist00 object")?;
    let kind = marker >> 4;
    let info = marker & 0x0f;
    match kind {
        0x0 => match info {
            0x8 => Ok(PlistValue::Bool(false)),
            0x9 => Ok(PlistValue::Bool(true)),
            _ => Ok(PlistValue::String(String::new())),
        },
        0x1 => {
            let n = 1usize << info.min(4);
            let s = bytes.get(off + 1..off + 1 + n).ok_or("truncated bplist00 int")?;
            let v = match n {
                1 => i64::from(s[0]),
                2 => i64::from(u16::from_be_bytes([s[0], s[1]])),
                4 => i64::from(u32::from_be_bytes([s[0], s[1], s[2], s[3]])),
                8 => i64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]),
                _ => read_be(s) as i64,
            };
            Ok(PlistValue::Integer(v))
        }
        0x2 => {
            let n = 1usize << info.min(3);
            let s = bytes.get(off + 1..off + 1 + n).ok_or("truncated bplist00 real")?;
            let v = match n {
                4 => f64::from(f32::from_be_bytes([s[0], s[1], s[2], s[3]])),
                8 => f64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]),
                _ => 0.0,
            };
            Ok(PlistValue::Real(v))
        }
        0x4 => {
            let (len, start) = read_bplist_len(bytes, off + 1, info)?;
            let s = bytes
                .get(start..start.saturating_add(len.min(8 * 1024 * 1024)))
                .ok_or("truncated bplist00 data")?;
            Ok(PlistValue::Data(s.to_vec()))
        }
        0x5 => {
            let (len, start) = read_bplist_len(bytes, off + 1, info)?;
            let s = bytes.get(start..start.saturating_add(len)).ok_or("truncated bplist00 string")?;
            Ok(PlistValue::String(String::from_utf8_lossy(s).into_owned()))
        }
        0x6 => {
            let (chars, start) = read_bplist_len(bytes, off + 1, info)?;
            let blen = chars.checked_mul(2).ok_or("bplist00 utf16 overflow")?;
            let s = bytes.get(start..start.saturating_add(blen)).ok_or("truncated bplist00 utf16")?;
            let u16s: Vec<u16> = s.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            Ok(PlistValue::String(String::from_utf16_lossy(&u16s)))
        }
        0xA => {
            let (count, start) = read_bplist_len(bytes, off + 1, info)?;
            let mut arr = Vec::with_capacity(count.min(4096));
            for i in 0..count.min(4096) {
                let rs = bytes
                    .get(start + i * ref_size..start + (i + 1) * ref_size)
                    .ok_or("truncated bplist00 array ref")?;
                arr.push(decode_bplist_at(
                    bytes,
                    offsets,
                    ref_size,
                    read_be(rs) as usize,
                    depth + 1,
                )?);
            }
            Ok(PlistValue::Array(arr))
        }
        0xD => {
            let (count, start) = read_bplist_len(bytes, off + 1, info)?;
            let vstart = start
                .checked_add(count.checked_mul(ref_size).ok_or("bplist00 dict overflow")?)
                .ok_or("bplist00 dict offset overflow")?;
            let mut map = BTreeMap::new();
            for i in 0..count.min(4096) {
                let ks = bytes
                    .get(start + i * ref_size..start + (i + 1) * ref_size)
                    .ok_or("truncated bplist00 dict key")?;
                let vs = bytes
                    .get(vstart + i * ref_size..vstart + (i + 1) * ref_size)
                    .ok_or("truncated bplist00 dict val")?;
                let k = decode_bplist_at(bytes, offsets, ref_size, read_be(ks) as usize, depth + 1)?;
                let v = decode_bplist_at(bytes, offsets, ref_size, read_be(vs) as usize, depth + 1)?;
                if let Some(key_str) = k.as_str() {
                    map.insert(key_str.to_string(), v);
                }
            }
            Ok(PlistValue::Dict(map))
        }
        _ => Ok(PlistValue::String(String::new())),
    }
}

fn parse_xml_plist(xml: &str) -> Result<PlistValue, String> {
    let tokens = tokenize_xml(xml);
    let mut cursor = 0usize;
    while cursor < tokens.len() {
        if tokens[cursor] == "<plist" || tokens[cursor].starts_with("<plist ") {
            cursor += 1;
            if cursor < tokens.len() {
                return parse_xml_val(&tokens, &mut cursor);
            }
        }
        cursor += 1;
    }
    Err("missing <plist> root tag".into())
}

fn tokenize_xml(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    let b = xml.as_bytes();
    while pos < b.len() {
        if b[pos] == b'<' {
            if xml[pos..].starts_with("<!--") {
                if let Some(end) = xml[pos + 4..].find("-->") {
                    pos += 7 + end;
                    continue;
                }
            }
            if xml[pos..].starts_with("<?") || xml[pos..].starts_with("<!") {
                if let Some(end) = xml[pos + 2..].find('>') {
                    pos += 3 + end;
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

fn parse_xml_val(tokens: &[String], cursor: &mut usize) -> Result<PlistValue, String> {
    let Some(tok) = tokens.get(*cursor) else {
        return Err("unexpected EOF in XML plist".into());
    };
    *cursor += 1;
    match tok.as_str() {
        "<true/>" | "<true />" => Ok(PlistValue::Bool(true)),
        "<false/>" | "<false />" => Ok(PlistValue::Bool(false)),
        "<string/>" | "<string />" => Ok(PlistValue::String(String::new())),
        "<data/>" | "<data />" => Ok(PlistValue::Data(Vec::new())),
        "<array/>" | "<array />" => Ok(PlistValue::Array(Vec::new())),
        "<dict/>" | "<dict />" => Ok(PlistValue::Dict(BTreeMap::new())),
        "<string>" | "<date>" => {
            let close = if tok == "<date>" { "</date>" } else { "</string>" };
            Ok(PlistValue::String(collect_until(tokens, cursor, close)))
        }
        "<integer>" => {
            let raw = collect_until(tokens, cursor, "</integer>");
            Ok(PlistValue::Integer(raw.trim().parse().unwrap_or(0)))
        }
        "<real>" => {
            let raw = collect_until(tokens, cursor, "</real>");
            Ok(PlistValue::Real(raw.trim().parse().unwrap_or(0.0)))
        }
        "<data>" => {
            let raw = collect_until(tokens, cursor, "</data>");
            Ok(PlistValue::Data(base64_decode(&raw)))
        }
        "<array>" => {
            let mut arr = Vec::new();
            while *cursor < tokens.len() && tokens[*cursor] != "</array>" {
                arr.push(parse_xml_val(tokens, cursor)?);
            }
            if *cursor < tokens.len() {
                *cursor += 1;
            }
            Ok(PlistValue::Array(arr))
        }
        "<dict>" => {
            let mut map = BTreeMap::new();
            while *cursor < tokens.len() && tokens[*cursor] != "</dict>" {
                if tokens[*cursor] == "<key>" {
                    *cursor += 1;
                    let key = collect_until(tokens, cursor, "</key>");
                    if *cursor < tokens.len() && tokens[*cursor] != "</dict>" {
                        let val = parse_xml_val(tokens, cursor)?;
                        map.insert(key, val);
                    }
                } else {
                    *cursor += 1;
                }
            }
            if *cursor < tokens.len() {
                *cursor += 1;
            }
            Ok(PlistValue::Dict(map))
        }
        _ => Ok(PlistValue::String(String::new())),
    }
}

fn collect_until(tokens: &[String], cursor: &mut usize, close_tag: &str) -> String {
    let mut s = String::new();
    while *cursor < tokens.len() {
        if tokens[*cursor] == close_tag {
            *cursor += 1;
            break;
        }
        if !tokens[*cursor].starts_with('<') {
            s.push_str(&tokens[*cursor]);
        }
        *cursor += 1;
    }
    s
}

pub fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(s: &str) -> Vec<u8> {
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace() && *b != b'=').collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let Some(a) = chunk.first().and_then(|&c| val(c)) else { break };
        let Some(b) = chunk.get(1).and_then(|&c| val(c)) else { break };
        out.push((a << 2) | (b >> 4));
        if let Some(c) = chunk.get(2).and_then(|&x| val(x)) {
            out.push((b << 4) | (c >> 2));
            if let Some(d) = chunk.get(3).and_then(|&x| val(x)) {
                out.push((c << 6) | d);
            }
        }
    }
    out
}
