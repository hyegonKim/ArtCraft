//! Import of Adobe Swatch Exchange (`.ase`, `ASEF` v1.0) palette files.
//!
//! Converts RGB, CMYK, CIE LAB, and Grayscale color entries (plus `0xC001`/`0xC002` swatch groups
//! and Global/Spot/Normal tags) into shared FigCraft [`StyleKind::Paint`] styles, `document_colors`,
//! and an organized Swatch Sheet frame on the initial canvas page.

use std::collections::BTreeMap;

use figcraft_doc::color::{Color, Paint};
use figcraft_doc::geom::Affine;
use figcraft_doc::{Corners, Document, Node, NodeKind, Style, StyleKind};

use crate::FormatError;

const ASE_MAGIC: &[u8; 4] = b"ASEF";
const MAX_ASE_BLOCKS: usize = 10_000;
const BLOCK_GROUP_START: u16 = 0xC001;
const BLOCK_GROUP_END: u16 = 0xC002;
const BLOCK_COLOR_ENTRY: u16 = 0x0001;

/// Returns `true` when `bytes` begins with an Adobe Swatch Exchange (`ASEF`) header.
pub fn is_ase(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == ASE_MAGIC
}

/// Import `bytes` when they look like an `.ase` palette; `None` otherwise.
pub fn try_import(bytes: &[u8], fallback_name: &str) -> Option<Result<(Document, Vec<String>), FormatError>> {
    is_ase(bytes).then(|| import(bytes, fallback_name))
}

#[derive(Clone, Debug)]
struct ParsedSwatch {
    style_name: String,
    tile_label: String,
    description: String,
    color: Color,
}

/// Parse an Adobe Swatch Exchange (`.ase`) binary and construct an editable FigCraft [`Document`]
/// populated with shared paint styles, document colors, and a visual swatch grid frame.
pub fn import(bytes: &[u8], fallback_name: &str) -> Result<(Document, Vec<String>), FormatError> {
    if !is_ase(bytes) {
        return Err(FormatError::Corrupt("missing ASEF header".into()));
    }
    let major = read_u16_be(bytes, 4).ok_or_else(|| FormatError::Corrupt("truncated ASE version".into()))?;
    let minor = read_u16_be(bytes, 6).ok_or_else(|| FormatError::Corrupt("truncated ASE version".into()))?;
    let declared_blocks = read_u32_be(bytes, 8).ok_or_else(|| FormatError::Corrupt("truncated ASE block count".into()))? as usize;

    let mut warnings = Vec::new();
    if major != 1 {
        warnings.push(format!("ASE version {major}.{minor} differs from standard 1.0; parsed best-effort"));
    }

    let max_blocks = declared_blocks.min(MAX_ASE_BLOCKS);
    if declared_blocks > MAX_ASE_BLOCKS {
        warnings.push(format!("ASE declared {declared_blocks} blocks; capped to {MAX_ASE_BLOCKS}"));
    }

    let mut pos = 12usize;
    let mut group_stack: Vec<String> = Vec::new();
    let mut swatches: Vec<ParsedSwatch> = Vec::new();

    for _ in 0..max_blocks {
        if pos >= bytes.len() {
            warnings.push("ASE file ended before declared block count".into());
            break;
        }
        let Some(block_type) = read_u16_be(bytes, pos) else {
            warnings.push("truncated ASE block header".into());
            break;
        };
        let Some(block_len) = read_u32_be(bytes, pos + 2) else {
            warnings.push("truncated ASE block length".into());
            break;
        };
        pos += 6;
        let end = pos.saturating_add(block_len as usize);
        let Some(payload) = bytes.get(pos..end) else {
            warnings.push("truncated ASE block payload".into());
            break;
        };
        pos = end;

        match block_type {
            BLOCK_GROUP_START => {
                if let Some((gname, _)) = read_utf16be_name(payload) {
                    let clean = sanitize_segment(&gname, "Group");
                    if group_stack.len() < 8 {
                        group_stack.push(clean);
                    }
                }
            }
            BLOCK_GROUP_END => {
                let _ = group_stack.pop();
            }
            BLOCK_COLOR_ENTRY => {
                if let Some(sw) = parse_color_entry(payload, &group_stack, swatches.len() + 1, &mut warnings) {
                    swatches.push(sw);
                }
            }
            other => {
                warnings.push(format!("skipped unknown ASE block 0x{other:04X}"));
            }
        }
    }

    let title = if fallback_name.trim().is_empty() { "Swatches" } else { fallback_name.trim() };
    let mut doc = Document::new(title);
    build_swatch_document(&mut doc, title, &swatches)?;
    Ok((doc, warnings))
}

fn parse_color_entry(payload: &[u8], groups: &[String], ordinal: usize, warnings: &mut Vec<String>) -> Option<ParsedSwatch> {
    let (raw_name, after_name) = read_utf16be_name(payload)?;
    let model = payload.get(after_name..after_name + 4)?;
    let values = payload.get(after_name + 4..)?;

    let (color, model_label, after_vals) = match model {
        b"RGB " => {
            let r = read_f32_be(values, 0)?.clamp(0.0, 1.0);
            let g = read_f32_be(values, 4)?.clamp(0.0, 1.0);
            let b = read_f32_be(values, 8)?.clamp(0.0, 1.0);
            (Color::new(r, g, b, 1.0), "RGB", 12usize)
        }
        b"CMYK" => {
            let c = read_f32_be(values, 0)?.clamp(0.0, 1.0);
            let m = read_f32_be(values, 4)?.clamp(0.0, 1.0);
            let y = read_f32_be(values, 8)?.clamp(0.0, 1.0);
            let k = read_f32_be(values, 12)?.clamp(0.0, 1.0);
            let inv_k = 1.0 - k;
            let r = ((1.0 - c) * inv_k).clamp(0.0, 1.0);
            let g = ((1.0 - m) * inv_k).clamp(0.0, 1.0);
            let b = ((1.0 - y) * inv_k).clamp(0.0, 1.0);
            (Color::new(r, g, b, 1.0), "CMYK", 16usize)
        }
        b"LAB " => {
            let raw_l = read_f32_be(values, 0)?;
            let a = read_f32_be(values, 4)?.clamp(-128.0, 128.0);
            let b = read_f32_be(values, 8)?.clamp(-128.0, 128.0);
            let l_star = if raw_l <= 1.0001 { (raw_l * 100.0).clamp(0.0, 100.0) } else { raw_l.clamp(0.0, 100.0) };
            (lab_to_srgb(l_star, a, b), "LAB", 12usize)
        }
        b"Gray" => {
            let v = read_f32_be(values, 0)?.clamp(0.0, 1.0);
            (Color::new(v, v, v, 1.0), "Gray", 4usize)
        }
        _ => {
            let tag = String::from_utf8_lossy(model);
            warnings.push(format!("unsupported ASE color model `{}` on swatch #{ordinal}", tag.trim()));
            return None;
        }
    };

    let mode_tag = match read_u16_be(values, after_vals) {
        Some(0) => "Global",
        Some(1) => "Spot",
        _ => "Normal",
    };

    let leaf = sanitize_segment(&raw_name, &format!("Swatch {ordinal}"));
    let style_name = if groups.is_empty() { leaf.clone() } else { format!("{}/{leaf}", groups.join("/")) };

    Some(ParsedSwatch { style_name, tile_label: leaf, description: format!("ASE {model_label} ({mode_tag})"), color })
}

fn build_swatch_document(doc: &mut Document, title: &str, swatches: &[ParsedSwatch]) -> Result<(), FormatError> {
    let Some(page_id) = doc.first_page() else {
        return Err(FormatError::Corrupt("document missing initial page".into()));
    };

    let cols = 8usize;
    let pad = 32.0_f64;
    let tile_size = 88.0_f64;
    let gap = 20.0_f64;
    let rows = swatches.len().div_ceil(cols).max(1);
    let actual_cols = swatches.len().clamp(1, cols);
    let frame_w = pad * 2.0 + (actual_cols as f64) * tile_size + (actual_cols.saturating_sub(1) as f64) * gap;
    let frame_h = pad * 2.0 + (rows as f64) * tile_size + (rows.saturating_sub(1) as f64) * gap;

    let frame_id = doc.alloc_id();
    let mut frame = Node::new(frame_id, NodeKind::Frame, format!("Swatches — {title}"), frame_w, frame_h);
    frame.clip = true;
    frame.fills = vec![Paint::solid(Color::WHITE)];
    doc.insert(frame, page_id, None).map_err(|e| FormatError::Corrupt(e.to_string()))?;

    for (idx, sw) in swatches.iter().enumerate() {
        let style_id = format!("ase-style-{}", idx + 1);
        doc.styles.push(Style {
            id: style_id.clone(),
            name: sw.style_name.clone(),
            description: sw.description.clone(),
            kind: StyleKind::Paint { paints: vec![Paint::solid(sw.color)] },
            bound: BTreeMap::new(),
        });
        if doc.document_colors.len() < 256 && !doc.document_colors.contains(&sw.color) {
            doc.document_colors.push(sw.color);
        }

        let col = idx % cols;
        let row = idx / cols;
        let tx = pad + (col as f64) * (tile_size + gap);
        let ty = pad + (row as f64) * (tile_size + gap);

        let tile_id = doc.alloc_id();
        let mut tile = Node::new(tile_id, NodeKind::Rectangle, sw.tile_label.clone(), tile_size, tile_size);
        tile.transform = Affine::translate((tx, ty));
        tile.corners = Corners { radii: [8.0; 4], smoothing: 0.0 };
        tile.fills = vec![Paint::solid(sw.color)];
        tile.styles.fill = Some(style_id);
        let _ = doc.insert(tile, frame_id, None);
    }

    Ok(())
}

fn lab_to_srgb(l_star: f32, a: f32, b: f32) -> Color {
    let fy = (l_star + 16.0) / 116.0;
    let fx = a / 500.0 + fy;
    let fz = fy - b / 200.0;
    let inv_f = |t: f32| {
        let delta = 6.0 / 29.0;
        if t > delta { t * t * t } else { 3.0 * delta * delta * (t - 4.0 / 29.0) }
    };
    // D65 reference white
    let x = 0.950_47 * inv_f(fx);
    let y = 1.000_00 * inv_f(fy);
    let z = 1.088_83 * inv_f(fz);

    let r_lin = 3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z;
    let g_lin = -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z;
    let b_lin = 0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z;

    let gamma = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
    };
    Color::new(gamma(r_lin), gamma(g_lin), gamma(b_lin), 1.0)
}

fn read_utf16be_name(buf: &[u8]) -> Option<(String, usize)> {
    let units = read_u16_be(buf, 0)? as usize;
    let byte_len = units.checked_mul(2)?;
    let raw = buf.get(2..2 + byte_len)?;
    let iter = (0..units).map(|i| u16::from_be_bytes([raw[i * 2], raw[i * 2 + 1]]));
    let mut out = String::new();
    for ch in char::decode_utf16(iter) {
        let c = ch.unwrap_or('\u{FFFD}');
        if c != '\0' {
            out.push(c);
        }
    }
    Some((out, 2 + byte_len))
}

fn sanitize_segment(s: &str, fallback: &str) -> String {
    let trimmed: String = s.trim().chars().filter(|c| !c.is_control()).take(120).collect();
    if trimmed.is_empty() { fallback.to_string() } else { trimmed }
}

fn read_u16_be(buf: &[u8], off: usize) -> Option<u16> {
    let b = buf.get(off..off + 2)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

fn read_u32_be(buf: &[u8], off: usize) -> Option<u32> {
    let b = buf.get(off..off + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_f32_be(buf: &[u8], off: usize) -> Option<f32> {
    let bits = read_u32_be(buf, off)?;
    let v = f32::from_bits(bits);
    v.is_finite().then_some(v)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn encode_utf16be_z(s: &str) -> Vec<u8> {
        let mut units: Vec<u16> = s.encode_utf16().collect();
        units.push(0);
        let mut out = (units.len() as u16).to_be_bytes().to_vec();
        for u in units {
            out.extend_from_slice(&u.to_be_bytes());
        }
        out
    }

    fn push_block(buf: &mut Vec<u8>, btype: u16, payload: &[u8]) {
        buf.extend_from_slice(&btype.to_be_bytes());
        buf.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        buf.extend_from_slice(payload);
    }

    #[test]
    fn imports_ase_groups_rgb_cmyk_lab_and_gray_into_shared_styles() {
        let mut ase = b"ASEF".to_vec();
        ase.extend_from_slice(&1u16.to_be_bytes());
        ase.extend_from_slice(&0u16.to_be_bytes());
        ase.extend_from_slice(&6u32.to_be_bytes());

        // Group start: "Brand"
        push_block(&mut ase, BLOCK_GROUP_START, &encode_utf16be_z("Brand"));

        // 1. RGB Spot swatch
        let mut rgb_payload = encode_utf16be_z("Primary Blue");
        rgb_payload.extend_from_slice(b"RGB ");
        for ch in [0.10_f32, 0.45_f32, 0.90_f32] {
            rgb_payload.extend_from_slice(&ch.to_be_bytes());
        }
        rgb_payload.extend_from_slice(&1u16.to_be_bytes()); // Spot
        push_block(&mut ase, BLOCK_COLOR_ENTRY, &rgb_payload);

        // 2. CMYK Global swatch
        let mut cmyk_payload = encode_utf16be_z("Print Magenta");
        cmyk_payload.extend_from_slice(b"CMYK");
        for ch in [0.0_f32, 0.85_f32, 0.15_f32, 0.05_f32] {
            cmyk_payload.extend_from_slice(&ch.to_be_bytes());
        }
        cmyk_payload.extend_from_slice(&0u16.to_be_bytes()); // Global
        push_block(&mut ase, BLOCK_COLOR_ENTRY, &cmyk_payload);

        // Group end
        push_block(&mut ase, BLOCK_GROUP_END, &[]);

        // 3. LAB swatch outside group
        let mut lab_payload = encode_utf16be_z("Warm Ivory");
        lab_payload.extend_from_slice(b"LAB ");
        for ch in [0.92_f32, 2.0_f32, 8.0_f32] {
            lab_payload.extend_from_slice(&ch.to_be_bytes());
        }
        lab_payload.extend_from_slice(&2u16.to_be_bytes());
        push_block(&mut ase, BLOCK_COLOR_ENTRY, &lab_payload);

        // 4. Grayscale swatch
        let mut gray_payload = encode_utf16be_z("Neutral 50");
        gray_payload.extend_from_slice(b"Gray");
        gray_payload.extend_from_slice(&0.5_f32.to_be_bytes());
        gray_payload.extend_from_slice(&2u16.to_be_bytes());
        push_block(&mut ase, BLOCK_COLOR_ENTRY, &gray_payload);

        assert!(is_ase(&ase));
        let (doc, warnings) = import(&ase, "Studio Palette").unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(doc.styles.len(), 4);
        assert_eq!(doc.styles[0].name, "Brand/Primary Blue");
        assert!(doc.styles[0].description.contains("Spot"));
        assert_eq!(doc.styles[1].name, "Brand/Print Magenta");
        assert_eq!(doc.styles[2].name, "Warm Ivory");
        assert_eq!(doc.styles[3].name, "Neutral 50");
        assert_eq!(doc.document_colors.len(), 4);

        let rect_count = doc.nodes().filter(|n| matches!(n.kind, NodeKind::Rectangle)).count();
        assert_eq!(rect_count, 4);
    }

    #[test]
    fn rejects_non_ase_and_handles_truncated_blocks_gracefully() {
        assert!(!is_ase(b"not an ase"));
        assert!(import(b"short", "x").is_err());

        let mut truncated = b"ASEF\x00\x01\x00\x00\x00\x00\x00\x02".to_vec();
        truncated.extend_from_slice(&[0x00, 0x01, 0x00, 0x00, 0x00, 0xFF, 0x00]);
        let (doc, warnings) = import(&truncated, "Truncated").unwrap();
        assert_eq!(doc.styles.len(), 0);
        assert!(!warnings.is_empty());
    }
}
