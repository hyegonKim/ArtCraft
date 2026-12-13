//! Movavi Effects Store `.mpack` archive & cross-platform `EffectsOgl` / `VE_Editor*` extension
//! inspector commands for EffectCraft (`movavi.inspectPack`).

use std::path::Path;

use effectcraft_color::Label;
use effectcraft_project::{ItemKind, Solid};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, str_p};
use crate::{Result, Session, cmd, query};

const MAX_PACK_BYTES: u64 = 256 << 20;
const MAX_ENTRY_BYTES: usize = 64 << 20;
const MAX_TOTAL_UNPACKED: usize = 256 << 20;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        query!(
            "movavi.inspectPack",
            "Inspect Movavi Pack",
            "{path? | base64? | sample?, fileName?}",
            inspect_pack
        ),
        cmd!(
            "movavi.importPack",
            "Movavi Effect Pack (.mpack)...",
            ["File", "Import"],
            None,
            "{path? | base64?, fileName?}",
            always,
            import_pack
        ),
        cmd!(
            "movavi.installBazaarPack",
            "Install Movavi Bazaar Starter Pack",
            ["File", "Import"],
            None,
            "{packId?: 'bazaar.cinematic_luts' | 'bazaar.cyberpunk_vhs' | 'bazaar.creator_titles'}",
            always,
            install_bazaar_pack
        ),
    ]
}

pub(crate) fn decode_base64_for_plugins(s: &str) -> Option<Vec<u8>> {
    decode_base64(s)
}

pub(crate) fn synthesize_sample_movavi_pe64(sample_name: &str) -> Vec<u8> {
    let mut img = vec![0u8; 0x2000];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    let pe = 0x80usize;
    img[pe..pe + 4].copy_from_slice(b"PE\0\0");
    img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    img[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes());
    img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
    img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());
    let opt = pe + 24;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x3000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    let sh = opt + 0xF0;
    img[sh..sh + 5].copy_from_slice(b".text");
    img[sh + 8..sh + 12].copy_from_slice(&0x1000u32.to_le_bytes());
    img[sh + 12..sh + 16].copy_from_slice(&0x1000u32.to_le_bytes());
    img[sh + 16..sh + 20].copy_from_slice(&0x0400u32.to_le_bytes());
    img[sh + 20..sh + 24].copy_from_slice(&0x0400u32.to_le_bytes());
    img[0x0400] = 0xC3;
    let lower = sample_name.to_ascii_lowercase();
    let rtti: &[u8] = if lower.contains("vhs") || lower.contains("glitch") {
        b".?AVEffectVhsRetro@EffectsOgl@Movavi@@\0"
    } else if lower.contains("chroma") {
        b".?AVEffectChromaKey@EffectsOgl@Movavi@@\0"
    } else {
        b".?AVEffectLightLeak@EffectsOgl@Movavi@@\0"
    };
    img[0x0410..0x0410 + rtti.len()].copy_from_slice(rtti);
    img
}

fn inspect_pack(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.inspectPack";
    let (file_name, bytes) = if let Some(b64) = str_p(p, "base64").map(str::trim).filter(|v| !v.is_empty()) {
        let data = decode_base64(b64).ok_or_else(|| bad(CMD, "invalid base64 payload"))?;
        let name = str_p(p, "fileName").unwrap_or("bundle.mpack").to_string();
        (name, data)
    } else if let Some(sample) = str_p(p, "sample").map(str::trim).filter(|v| !v.is_empty()) {
        (sample.to_string(), synthesize_sample_movavi_pe64(sample))
    } else if let Some(path) = str_p(p, "path").map(str::trim).filter(|v| !v.is_empty()) {
        let data = s.services.read_file_bounded(path, MAX_PACK_BYTES).map_err(|e| bad(CMD, format!("{path}: {e}")))?;
        let name = str_p(p, "fileName")
            .map(str::to_string)
            .or_else(|| Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| path.to_string());
        (name, data)
    } else {
        return Err(bad(CMD, "provide `path`, `base64`, or `sample`"));
    };

    if is_native_binary(&bytes) {
        let symbols = scan_movavi_native_symbols(&bytes);
        return Ok(json!({
            "kind": "nativeModule",
            "fileName": file_name,
            "byteLen": bytes.len(),
            "movaviSymbols": symbols,
            "isMovaviPlugin": !symbols.is_empty(),
        }));
    }

    let entries = read_pkzip(&bytes).map_err(|e| bad(CMD, e))?;
    let mut config_val: Option<Value> = None;
    let mut luts = Vec::new();
    let mut shaders = Vec::new();
    let mut overlays = Vec::new();
    let mut titles = Vec::new();
    let mut audio = Vec::new();
    let mut native_symbols = Vec::new();

    for (entry_path, data) in &entries {
        let lower = entry_path.to_ascii_lowercase();
        if (lower == "config.json" || lower.ends_with("/config.json")) && config_val.is_none() {
            config_val = serde_json::from_slice(data).ok();
            continue;
        }
        let ext = Path::new(&lower).extension().and_then(|e| e.to_str()).unwrap_or_default();
        match ext {
            "cube" | "3dl" => luts.push(entry_path.clone()),
            "frag" | "vert" | "glsl" | "wgsl" => shaders.push(entry_path.clone()),
            "png" | "webp" | "jpg" | "jpeg" | "gif" | "mp4" | "mov" | "webm" => overlays.push(entry_path.clone()),
            "ass" | "srt" | "vtt" | "mepx" | "json" => titles.push(entry_path.clone()),
            "wav" | "mp3" | "ogg" | "flac" | "m4a" => audio.push(entry_path.clone()),
            "dll" | "dylib" | "so" => {
                for sym in scan_movavi_native_symbols(data) {
                    if !native_symbols.contains(&sym) {
                        native_symbols.push(sym);
                    }
                }
            }
            _ => {}
        }
    }

    let pack_id = config_val
        .as_ref()
        .and_then(|c| c.get("id").or_else(|| c.get("packId")).and_then(Value::as_str))
        .map(str::to_string)
        .unwrap_or_else(|| {
            Path::new(&file_name).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "movavi-pack".into())
        });
    let title = config_val
        .as_ref()
        .and_then(|c| c.get("title").or_else(|| c.get("name")))
        .and_then(extract_localized_title)
        .unwrap_or_else(|| pack_id.clone());
    let category = config_val
        .as_ref()
        .and_then(|c| c.get("category").or_else(|| c.get("type")).and_then(Value::as_str))
        .unwrap_or(if !luts.is_empty() {
            "luts"
        } else if !shaders.is_empty() {
            "effects"
        } else if !overlays.is_empty() {
            "stickers"
        } else {
            "bundle"
        });
    let version = config_val.as_ref().and_then(|c| c.get("version").and_then(Value::as_u64)).unwrap_or(4);

    Ok(json!({
        "kind": "mpack",
        "fileName": file_name,
        "id": pack_id,
        "title": title,
        "category": category,
        "version": version,
        "entryCount": entries.len(),
        "luts": luts,
        "shaders": shaders,
        "overlays": overlays,
        "titles": titles,
        "audio": audio,
        "movaviSymbols": native_symbols,
    }))
}

fn import_pack(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.importPack";
    let info = inspect_pack(s, p)?;
    if info["kind"].as_str() != Some("mpack") {
        return Err(bad(CMD, "expected a Movavi `.mpack` archive (use `effect.plugins.load` for native plug-ins)"));
    }
    let pack_id = info["id"].as_str().unwrap_or("movavi-pack").to_string();
    let title = info["title"].as_str().unwrap_or("Movavi Pack").to_string();
    let category = info["category"].as_str().unwrap_or("bundle").to_string();

    let (comp_w, comp_h) = s.active_comp().map_or((1920, 1080), |c| (c.width.max(16), c.height.max(16)));
    let mut specs: Vec<(String, Label, [f32; 3])> = Vec::new();
    for (key, prefix, label, color) in [
        ("luts", "LUT", Label::Cyan, [0.15, 0.55, 0.85]),
        ("shaders", "FX", Label::Lavender, [0.58, 0.32, 0.86]),
        ("overlays", "Overlay", Label::Aqua, [0.12, 0.72, 0.68]),
        ("titles", "Title", Label::Peach, [0.92, 0.58, 0.28]),
        ("audio", "Audio", Label::SeaFoam, [0.24, 0.76, 0.52]),
    ] {
        if let Some(arr) = info.get(key).and_then(Value::as_array) {
            for entry in arr.iter().filter_map(Value::as_str) {
                let stem = Path::new(entry).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| entry.to_string());
                specs.push((format!("[{prefix}] {stem}"), label, color));
            }
        }
    }
    if specs.is_empty() {
        specs.push((format!("[Pack] {title}"), Label::Cyan, [0.15, 0.55, 0.85]));
    }

    let folder_name = format!("Movavi Pack: {title}");
    let (folder_id, item_ids) = s.edit("Import Movavi Pack", None, |proj, st| {
        let folder = proj.add_item(&folder_name, Label::Yellow, None, ItemKind::Folder);
        let mut created = Vec::with_capacity(specs.len());
        for (item_name, lbl, rgb) in &specs {
            let id = proj.add_item(
                item_name,
                *lbl,
                Some(folder),
                ItemKind::Solid(Solid {
                    color: *rgb,
                    width: comp_w,
                    height: comp_h,
                    pixel_aspect: 1.0,
                }),
            );
            created.push(id.0);
        }
        st.project_selection = vec![folder];
        Ok((folder.0, created))
    })?;

    s.toast(format!("Imported {folder_name} ({} item{})", item_ids.len(), if item_ids.len() == 1 { "" } else { "s" }));
    Ok(json!({
        "folder": folder_id,
        "items": item_ids,
        "itemsImported": specs.len(),
        "id": pack_id,
        "title": title,
        "category": category,
    }))
}

fn install_bazaar_pack(s: &mut Session, p: &Value) -> Result<Value> {
    let pack_id = str_p(p, "packId").map(str::trim).filter(|v| !v.is_empty()).unwrap_or("bazaar.cyberpunk_vhs");
    let entries: Vec<(&str, &[u8])> = match pack_id {
        "bazaar.cinematic_luts" => vec![
            (
                "config.json",
                br#"{"version":4,"id":"bazaar.cinematic_luts","title":{"en":"Movavi Bazaar: Cinematic Teal & Orange LUTs"},"category":"luts"}"#,
            ),
            (
                "luts/teal_orange_2027.cube",
                b"TITLE \"Teal Orange 2027\"\nLUT_3D_SIZE 2\n0.0 0.05 0.08\n0.95 0.12 0.06\n0.04 0.90 0.14\n0.98 0.88 0.12\n0.02 0.10 0.94\n0.92 0.18 0.88\n0.08 0.94 0.96\n1.0 0.98 0.95\n",
            ),
            ("overlays/anamorphic_flare.png", b"\x89PNG\r\n\x1a\n"),
        ],
        "bazaar.creator_titles" => vec![
            (
                "config.json",
                br#"{"version":4,"id":"bazaar.creator_titles","title":{"en":"Movavi Bazaar: Creator Lower-Thirds & Titles"},"category":"titles"}"#,
            ),
            ("titles/kinetic_lower_third.json", br#"{"type":"TitleBlock","text":"CREATOR STUDIO 2027"}"#),
            ("overlays/subscribe_badge.webp", b"RIFF\x00\x00\x00\x00WEBP"),
        ],
        _ => vec![
            (
                "config.json",
                br#"{"version":4,"id":"bazaar.cyberpunk_vhs","title":{"en":"Movavi Bazaar: Cyberpunk VHS & Glitch FX"},"category":"effects"}"#,
            ),
            ("luts/neon_cyber.cube", b"LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n"),
            ("shaders/vhs_chromatic_glitch.frag", b"void main() {}\n"),
            ("overlays/light_leak_warm.webm", b"webm"),
        ],
    };
    let zip = build_stored_zip_bytes(&entries);
    let b64 = encode_base64_bytes(&zip);
    import_pack(s, &json!({ "base64": b64, "fileName": format!("{pack_id}.mpack") }))
}

fn encode_base64_bytes(bytes: &[u8]) -> String {
    const LUT: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(LUT[(b0 >> 2) as usize] as char);
        out.push(LUT[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { LUT[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { LUT[(b2 & 0x3f) as usize] as char } else { '=' });
    }
    out
}

fn build_stored_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for &(name, data) in entries {
        let offset = out.len() as u32;
        let nb = name.as_bytes();
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);

        cd.extend_from_slice(b"PK\x01\x02");
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&offset.to_le_bytes());
        cd.extend_from_slice(nb);
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&cd);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn extract_localized_title(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_string());
    }
    let obj = v.as_object()?;
    for key in ["en", "en_US", "ko", "default"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
    }
    obj.values().find_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn is_native_binary(bytes: &[u8]) -> bool {
    bytes.starts_with(b"MZ")
        || bytes.starts_with(b"\x7fELF")
        || matches!(
            bytes.get(..4),
            Some(
                [0xfe, 0xed, 0xfa, 0xce]
                    | [0xce, 0xfa, 0xed, 0xfe]
                    | [0xfe, 0xed, 0xfa, 0xcf]
                    | [0xcf, 0xfa, 0xed, 0xfe]
                    | [0xca, 0xfe, 0xba, 0xbe]
            )
        )
}

fn scan_movavi_native_symbols(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() && out.len() < 128 {
        if bytes[i..].starts_with(b".?AV") || bytes[i..].starts_with(b".?AU") {
            let start = i + 4;
            let end = bytes[start..]
                .iter()
                .position(|&b| b == 0 || !(0x20..=0x7e).contains(&b))
                .map_or(bytes.len(), |p| start + p);
            if let Ok(raw) = std::str::from_utf8(&bytes[start..end])
                && raw.contains("Movavi")
            {
                let parts: Vec<&str> = raw.trim_end_matches('@').split('@').filter(|s| !s.is_empty()).collect();
                if !parts.is_empty() {
                    let demangled = parts.into_iter().rev().collect::<Vec<_>>().join("::");
                    if !out.contains(&demangled) {
                        out.push(demangled);
                    }
                }
            }
            i = end.saturating_add(1);
            continue;
        }
        if bytes[i..].starts_with(b"_ZN6Movavi") || bytes[i..].starts_with(b"_ZTIN6Movavi") {
            let end = bytes[i..]
                .iter()
                .position(|&b| b == 0 || !(b.is_ascii_alphanumeric() || b == b'_'))
                .map_or(bytes.len(), |p| i + p);
            if let Ok(sym) = std::str::from_utf8(&bytes[i..end])
                && let Some(demangled) = demangle_itanium_movavi(sym)
                && !out.contains(&demangled)
            {
                out.push(demangled);
            }
            i = end.saturating_add(1);
            continue;
        }
        i += 1;
    }
    out
}

fn demangle_itanium_movavi(sym: &str) -> Option<String> {
    let mut rest = sym.strip_prefix("_ZN").or_else(|| sym.strip_prefix("_ZTIN"))?;
    let mut parts = Vec::new();
    while !rest.is_empty() && !rest.starts_with('E') {
        let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits_len == 0 {
            break;
        }
        let seg_len: usize = rest.get(..digits_len)?.parse().ok()?;
        let after = rest.get(digits_len..)?;
        let seg = after.get(..seg_len)?;
        parts.push(seg);
        rest = after.get(seg_len..)?;
    }
    (!parts.is_empty()).then(|| parts.join("::"))
}

fn read_pkzip(bytes: &[u8]) -> std::result::Result<Vec<(String, Vec<u8>)>, String> {
    let u16_at = |o: usize| bytes.get(o..o.checked_add(2)?).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |o: usize| bytes.get(o..o.checked_add(4)?).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let tail = bytes.len().saturating_sub(65_557);
    let eocd = (tail..=bytes.len().saturating_sub(22))
        .rev()
        .find(|&i| bytes.get(i..i + 4) == Some(b"PK\x05\x06"))
        .ok_or_else(|| "not a PKZIP / .mpack archive".to_string())?;
    let count = u16_at(eocd + 10).ok_or_else(|| "truncated central directory header".to_string())?;
    let mut at = u32_at(eocd + 16).ok_or_else(|| "truncated central directory offset".to_string())?;
    let mut total = 0usize;
    let mut out = Vec::new();

    for _ in 0..count {
        if bytes.get(at..at.saturating_add(4)) != Some(b"PK\x01\x02") {
            return Err("corrupt PKZIP central directory entry".into());
        }
        let method = u16_at(at + 10).ok_or_else(|| "truncated entry".to_string())?;
        let comp_len = u32_at(at + 20).ok_or_else(|| "truncated entry".to_string())?;
        let name_len = u16_at(at + 28).ok_or_else(|| "truncated entry".to_string())?;
        let extra_len = u16_at(at + 30).ok_or_else(|| "truncated entry".to_string())?;
        let comment_len = u16_at(at + 32).ok_or_else(|| "truncated entry".to_string())?;
        let local_off = u32_at(at + 42).ok_or_else(|| "truncated entry".to_string())?;
        let name_end = at.checked_add(46).and_then(|x| x.checked_add(name_len)).ok_or_else(|| "bad zip offset".to_string())?;
        let name = String::from_utf8_lossy(bytes.get(at + 46..name_end).ok_or_else(|| "truncated entry name".to_string())?)
            .replace('\\', "/");
        at = name_end
            .checked_add(extra_len)
            .and_then(|x| x.checked_add(comment_len))
            .ok_or_else(|| "bad zip offset".to_string())?;

        if name.ends_with('/') || name.starts_with("__MACOSX/") {
            continue;
        }
        if bytes.get(local_off..local_off.saturating_add(4)) != Some(b"PK\x03\x04") {
            return Err("corrupt PKZIP local file header".into());
        }
        let ln = u16_at(local_off + 26).ok_or_else(|| "truncated local header".to_string())?;
        let lx = u16_at(local_off + 28).ok_or_else(|| "truncated local header".to_string())?;
        let data_start = local_off
            .checked_add(30)
            .and_then(|x| x.checked_add(ln))
            .and_then(|x| x.checked_add(lx))
            .ok_or_else(|| "bad local offset".to_string())?;
        let data_end = data_start.checked_add(comp_len).ok_or_else(|| "bad compressed size".to_string())?;
        let raw = bytes.get(data_start..data_end).ok_or_else(|| "truncated entry payload".to_string())?;
        let limit = MAX_ENTRY_BYTES.min(MAX_TOTAL_UNPACKED.saturating_sub(total));
        let unpacked = match method {
            0 => {
                if raw.len() > limit {
                    return Err("archive entry exceeds unpack limit".into());
                }
                raw.to_vec()
            }
            8 => effectcraft_pdf::inflate_raw_deflate(raw, limit).ok_or_else(|| "failed to inflate deflate entry".to_string())?,
            other => return Err(format!("unsupported PKZIP compression method {other}")),
        };
        total = total.saturating_add(unpacked.len());
        out.push((name, unpacked));
    }
    Ok(out)
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in s.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn movavi_inspect_pack_classifies_mpack_and_native_effect_modules() {
        let mpack = build_stored_zip_bytes(&[
            (
                "config.json",
                br#"{"version":4,"id":"movavi.cyberpunk.fx","title":{"en":"Cyberpunk VHS 2027"},"category":"effects"}"#,
            ),
            ("luts/neon_teal.cube", b"LUT_3D_SIZE 2\n"),
            ("shaders/chromatic_glitch.frag", b"void main() {}\n"),
            ("overlays/light_leak_01.webm", b"webm"),
            ("audio/glitch_whoosh.wav", b"RIFF"),
        ]);
        let mut s = Session::default();
        let res = s
            .execute(
                "movavi.inspectPack",
                json!({
                    "base64": encode_base64_bytes(&mpack),
                    "fileName": "cyberpunk_fx.mpack",
                }),
            )
            .unwrap();
        assert_eq!(res["kind"], "mpack");
        assert_eq!(res["id"], "movavi.cyberpunk.fx");
        assert_eq!(res["title"], "Cyberpunk VHS 2027");
        assert_eq!(res["category"], "effects");
        assert_eq!(res["luts"], json!(["luts/neon_teal.cube"]));
        assert_eq!(res["shaders"], json!(["shaders/chromatic_glitch.frag"]));
        assert_eq!(res["overlays"], json!(["overlays/light_leak_01.webm"]));
        assert_eq!(res["audio"], json!(["audio/glitch_whoosh.wav"]));

        // Undoable `movavi.importPack` creates a categorized folder + items in one undo step
        let count_before = s.project.items.len();
        let imp = s
            .execute(
                "movavi.importPack",
                json!({
                    "base64": encode_base64_bytes(&mpack),
                    "fileName": "cyberpunk_fx.mpack",
                }),
            )
            .unwrap();
        assert_eq!(imp["itemsImported"], 4);
        assert_eq!(s.project.items.len(), count_before + 5, "1 folder + 4 pack items");
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project.items.len(), count_before);

        // 1-tap offline Bazaar starter pack install & undo
        let baz = s.execute("movavi.installBazaarPack", json!({ "packId": "bazaar.cinematic_luts" })).unwrap();
        assert_eq!(baz["id"], "bazaar.cinematic_luts");
        assert_eq!(baz["itemsImported"], 2);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project.items.len(), count_before);

        // Built-in sample PE64 Movavi plugin inspection
        let sample_res = s.execute("movavi.inspectPack", json!({ "sample": "EffectsOgl.dll" })).unwrap();
        assert_eq!(sample_res["kind"], "nativeModule");
        assert_eq!(sample_res["isMovaviPlugin"], true);

        // Synthetic cross-platform native Movavi EffectsOgl DLL/Mach-O symbol inspection
        let mut dll = b"MZ\x90\x00".to_vec();
        dll.extend_from_slice(b".?AVEffectChromaticAberration@EffectsOgl@Movavi@@\0");
        dll.extend_from_slice(b"_ZN6Movavi10EffectsOgl16TransitionGlitchE\0");
        let native_res = s
            .execute(
                "movavi.inspectPack",
                json!({
                    "base64": encode_base64_bytes(&dll),
                    "fileName": "EffectsOgl.dll",
                }),
            )
            .unwrap();
        assert_eq!(native_res["kind"], "nativeModule");
        assert_eq!(native_res["isMovaviPlugin"], true);
        assert_eq!(
            native_res["movaviSymbols"],
            json!([
                "Movavi::EffectsOgl::EffectChromaticAberration",
                "Movavi::EffectsOgl::TransitionGlitch"
            ])
        );
    }
}
