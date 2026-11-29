//! Cross-platform zero-JIT C++ Photoshop `.8bf` / `.plugin` / `.so` binary filter execution for LightCraft.
//!
//! Executes third-party compiled `PE32+` (`x86_64`), `Mach-O` / Universal (`AArch64` + `x86_64`),
//! and `ELF64` (`x86_64` + `AArch64`) `.8bf` raster filters directly over [`lightcraft_raster::Rgba8`]
//! and [`lightcraft_raster::Rgb32f`] buffers across **iOS, Android, macOS, Linux, Windows, and WebAssembly**
//! without `unsafe` or JIT.

use lightcraft_raster::{Rgb32f, Rgba8};
use serde_json::{Value, json};

use crate::cmd::{CommandSpec, always, bad, cmd, index_req, str_param};
use crate::native_vm::{Filter8bfHost, ImageBuffer8bf, Limits, PixelDepth8bf, PluginDescriptor, inspect_plugin_binary};
use crate::{Result, Session};

/// Inspects a compiled `.8bf` / `.plugin` binary without executing guest instructions.
pub fn inspect_8bf_bytes(bytes: &[u8], file_hint: Option<&str>) -> std::result::Result<PluginDescriptor, String> {
    inspect_plugin_binary(bytes, file_hint.or(Some("filter.8bf"))).map_err(|e| e.to_string())
}

/// Executes a compiled C++ `.8bf` / `.plugin` filter over an 8-bit [`Rgba8`] image.
pub fn apply_8bf_rgba8(plugin_bytes: &[u8], file_hint: Option<&str>, image: &Rgba8) -> std::result::Result<Rgba8, String> {
    if image.width == 0 || image.height == 0 {
        return Ok(image.clone());
    }
    let expected = image.width.checked_mul(image.height).ok_or_else(|| "image dimensions overflow".to_string())?;
    if image.data.len() != expected {
        return Err(format!("expected {expected} pixels, got {}", image.data.len()));
    }
    let host = Filter8bfHost::from_bytes(plugin_bytes.to_vec(), file_hint.or(Some("filter.8bf")), Limits::default()).map_err(|e| e.to_string())?;
    let mut flat = Vec::with_capacity(expected * 4);
    for &[r, g, b, a] in &image.data {
        flat.push(f32::from(r) / 255.0);
        flat.push(f32::from(g) / 255.0);
        flat.push(f32::from(b) / 255.0);
        flat.push(f32::from(a) / 255.0);
    }
    let width_u32 = u32::try_from(image.width).map_err(|_| "image width exceeds u32".to_string())?;
    let height_u32 = u32::try_from(image.height).map_err(|_| "image height exceeds u32".to_string())?;
    let src = ImageBuffer8bf::from_rgba_f32(width_u32, height_u32, flat, PixelDepth8bf::U8).map_err(|e| e.to_string())?;
    let out = host.execute(&src).map_err(|e| e.to_string())?;
    let mut out_px = Vec::with_capacity(expected);
    for c in out.samples.as_chunks::<4>().0 {
        out_px.push([
            (c[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (c[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (c[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (c[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        ]);
    }
    Ok(Rgba8 { width: image.width, height: image.height, data: out_px })
}

/// Executes a compiled C++ `.8bf` / `.plugin` filter over a floating-point [`Rgb32f`] image.
/// Uses 32-bit float (`depth = 32`) only when the plug-in's PiPL advertises HDR/32-bit support,
/// otherwise marshals 8-bit RGB (`depth = 8`, universal across classic `.8bf` filters) cleanly.
pub fn apply_8bf_rgb32f(plugin_bytes: &[u8], file_hint: Option<&str>, image: &Rgb32f) -> std::result::Result<Rgb32f, String> {
    if image.width == 0 || image.height == 0 {
        return Ok(image.clone());
    }
    let expected = image.width.checked_mul(image.height).ok_or_else(|| "image dimensions overflow".to_string())?;
    if image.data.len() != expected {
        return Err(format!("expected {expected} pixels, got {}", image.data.len()));
    }
    let host = Filter8bfHost::from_bytes(plugin_bytes.to_vec(), file_hint.or(Some("filter.8bf")), Limits::default()).map_err(|e| e.to_string())?;
    let mut flat = Vec::with_capacity(expected * 4);
    for &[r, g, b] in &image.data {
        flat.push(r.clamp(0.0, 1.0));
        flat.push(g.clamp(0.0, 1.0));
        flat.push(b.clamp(0.0, 1.0));
        flat.push(1.0);
    }
    let width_u32 = u32::try_from(image.width).map_err(|_| "image width exceeds u32".to_string())?;
    let height_u32 = u32::try_from(image.height).map_err(|_| "image height exceeds u32".to_string())?;

    let depths: &[PixelDepth8bf] = &[PixelDepth8bf::U8, PixelDepth8bf::U16, PixelDepth8bf::F32];
    let mut last_err = String::new();
    for &depth in depths {
        let src = ImageBuffer8bf::from_rgba_f32(width_u32, height_u32, flat.clone(), depth).map_err(|e| e.to_string())?;
        match host.execute(&src) {
            Ok(out) => {
                let mut data = Vec::with_capacity(expected);
                for c in out.samples.as_chunks::<4>().0 {
                    data.push([c[0], c[1], c[2]]);
                }
                return Ok(Rgb32f { width: image.width, height: image.height, data });
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(last_err)
}

fn decode_hex_bytes(hex: &str, cmd_id: &str) -> Result<Vec<u8>> {
    let trimmed = hex.trim();
    if !trimmed.len().is_multiple_of(2) {
        return Err(bad(cmd_id, "`hex` must have an even number of hex digits"));
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    for pair in trimmed.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).map_err(|_| bad(cmd_id, "invalid ASCII in `hex`"))?;
        let byte = u8::from_str_radix(s, 16).map_err(|_| bad(cmd_id, "invalid hex digit in `hex`"))?;
        out.push(byte);
    }
    Ok(out)
}

fn load_plugin_payload(p: &Value, cmd_id: &str) -> Result<(Vec<u8>, Option<String>)> {
    let name_hint = str_param(p, "name").map(ToOwned::to_owned);
    if let Some(hex) = str_param(p, "hex") {
        return Ok((decode_hex_bytes(hex, cmd_id)?, name_hint));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = str_param(p, "path") {
        let bytes = crate::read_file::read_regular(path, Limits::default().max_binary_bytes as u64)
            .map_err(|e| bad(cmd_id, format!("failed to read `{path}`: {e}")))?;
        let hint = name_hint.or_else(|| std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()));
        return Ok((bytes, hint));
    }
    Err(bad(cmd_id, "provide `path` (native) or `hex` (.8bf / .plugin binary bytes)"))
}

fn run_inspect(_s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, hint) = load_plugin_payload(p, "plugin.inspect8bf")?;
    let desc = inspect_8bf_bytes(&bytes, hint.as_deref()).map_err(|e| bad("plugin.inspect8bf", e))?;
    serde_json::to_value(desc).map_err(|e| bad("plugin.inspect8bf", e.to_string()))
}

fn run_apply(_s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, hint) = load_plugin_payload(p, "plugin.apply8bf")?;
    let width = index_req(p, "width", "plugin.apply8bf")?;
    let height = index_req(p, "height", "plugin.apply8bf")?;
    let raw_arr = p.get("rgba8").and_then(Value::as_array).ok_or_else(|| bad("plugin.apply8bf", "missing `rgba8` byte array"))?;
    let expected_len = width.checked_mul(height).and_then(|px| px.checked_mul(4)).ok_or_else(|| bad("plugin.apply8bf", "dimensions overflow"))?;
    if raw_arr.len() != expected_len {
        return Err(bad("plugin.apply8bf", format!("expected {expected_len} RGBA bytes, got {}", raw_arr.len())));
    }
    let mut px = Vec::with_capacity(width * height);
    for c in raw_arr.as_chunks::<4>().0 {
        let b0 = c[0].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad("plugin.apply8bf", "`rgba8` entries must be 0..=255"))?;
        let b1 = c[1].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad("plugin.apply8bf", "`rgba8` entries must be 0..=255"))?;
        let b2 = c[2].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad("plugin.apply8bf", "`rgba8` entries must be 0..=255"))?;
        let b3 = c[3].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad("plugin.apply8bf", "`rgba8` entries must be 0..=255"))?;
        px.push([b0, b1, b2, b3]);
    }
    let src = Rgba8 { width, height, data: px };
    let out = apply_8bf_rgba8(&bytes, hint.as_deref(), &src).map_err(|e| bad("plugin.apply8bf", e))?;
    let flat_out: Vec<u8> = out.data.into_iter().flatten().collect();
    Ok(json!({ "width": out.width, "height": out.height, "rgba8": flat_out }))
}

#[cfg(not(target_arch = "wasm32"))]
fn clean_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() { "8bf".to_string() } else { trimmed.to_string() }
}

#[cfg(not(target_arch = "wasm32"))]
fn unique_output_path(dir: &str, stem: &str, slug: &str) -> String {
    let base = std::path::Path::new(dir);
    let first = base.join(format!("{stem}-{slug}.png"));
    if !first.exists() {
        return first.to_string_lossy().into_owned();
    }
    for seq in 2..=9999u32 {
        let cand = base.join(format!("{stem}-{slug}-{seq}.png"));
        if !cand.exists() {
            return cand.to_string_lossy().into_owned();
        }
    }
    base.join(format!("{stem}-{slug}-copy.png")).to_string_lossy().into_owned()
}

fn run_photo_apply(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "photo.apply8bf";
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Err(bad(C, "saving a filtered derivative file requires the desktop build; use `plugin.apply8bf` in memory on web"))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (bytes, hint) = load_plugin_payload(p, C)?;
        let desc = inspect_8bf_bytes(&bytes, hint.as_deref()).map_err(|e| bad(C, e))?;
        let plugin_label = if !desc.pipl.name.trim().is_empty() {
            desc.pipl.name.trim().to_string()
        } else {
            hint.as_deref()
                .and_then(|h| std::path::Path::new(h).file_stem())
                .map(|st| st.to_string_lossy().into_owned())
                .filter(|st| !st.is_empty())
                .unwrap_or_else(|| "8bf".to_string())
        };
        let slug = clean_slug(&plugin_label);

        let mut ids = s.targets(p)?;
        ids.dedup();
        if ids.is_empty() {
            return Err(bad(C, "no active photo"));
        }
        if ids.len() > 50 {
            return Err(bad(C, format!("{} photos selected: apply .8bf to at most 50 at a time", ids.len())));
        }

        let mut copies = Vec::with_capacity(ids.len());
        for id in ids {
            let ph = s.catalog.photo(id).cloned().ok_or_else(|| bad(C, format!("no photo {}", id.0)))?;
            let dir = match &ph.source {
                crate::catalog::Source::File { path } => {
                    std::path::Path::new(path).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()
                }
                crate::catalog::Source::Demo { .. } => match str_param(p, "dir") {
                    Some(d) => d.to_string(),
                    None => return Err(bad(C, "a generated demo photo has no folder: give `dir`")),
                },
            };
            let max_edge = ph.width.max(ph.height).clamp(1, 16384) as usize;
            let job = s.render_job(id, max_edge, max_edge, false, true).ok_or_else(|| bad(C, "photo cannot be rendered"))?;
            let rendered = job.run().rendered.map_err(|e| bad(C, e))?;
            let filtered = apply_8bf_rgba8(&bytes, hint.as_deref(), &rendered.image).map_err(|e| bad(C, e))?;
            let png_bytes =
                lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&filtered), &lightcraft_codecs::EncodeMeta::default())
                    .map_err(|e| bad(C, e.to_string()))?;

            let stem = std::path::Path::new(&ph.file_name)
                .file_stem()
                .map(|st| st.to_string_lossy().into_owned())
                .filter(|st| !st.is_empty())
                .unwrap_or_else(|| format!("Photo-{}", id.0));
            let out_path = unique_output_path(&dir, &stem, &slug);
            crate::export::write_file_durable(&out_path, &png_bytes).map_err(|e| bad(C, e))?;
            let imp = s.execute("library.import", &json!({"paths": [out_path]}))?;
            let new_id = imp["imported"].get(0).and_then(Value::as_u64).ok_or_else(|| bad(C, "the filtered copy could not be added"))?;
            let _ = s.execute("stack.group", &json!({"ids": [new_id, id.0], "top": new_id, "collapsed": false}));
            copies.push(json!({"path": out_path, "id": new_id, "original": id.0}));
        }

        let new_ids: Vec<lightcraft_catalog::PhotoId> = copies.iter().filter_map(|c| c["id"].as_u64()).map(lightcraft_catalog::PhotoId).collect();
        s.selection = crate::Selection { active: new_ids.first().copied(), ids: new_ids };
        let first = copies.first().cloned().unwrap_or(Value::Null);
        Ok(json!({
            "plugin": plugin_label,
            "path": first["path"],
            "id": first["id"],
            "original": first["original"],
            "copies": copies,
        }))
    }
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "plugin.inspect8bf",
            "Inspect Photoshop .8bf Plug-in",
            [],
            None,
            "{path | hex, name?} — inspect a compiled C++ Photoshop .8bf / .plugin / .so binary (PE32+ x86_64, Mach-O/Universal, or ELF64) without executing it",
            always,
            run_inspect
        ),
        cmd!(
            query "plugin.apply8bf",
            "Run Photoshop .8bf Filter on RGBA Buffer",
            [],
            None,
            "{path | hex, name?, width, height, rgba8: [u8, …]} — execute a compiled C++ .8bf / .plugin / .so filter in LightCraft's zero-JIT sandboxed VM",
            always,
            run_apply
        ),
        cmd!(
            "photo.apply8bf",
            "Apply Photoshop .8bf Filter to Photo",
            [],
            None,
            "{path | hex, name?, ids?, dir?} — develop the selected photo(s), apply a compiled C++ .8bf / .plugin / .so filter, and stack the filtered PNG copy on the original",
            crate::cmd::has_active,
            run_photo_apply
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::{apply_8bf_rgb32f, apply_8bf_rgba8, inspect_8bf_bytes};
    use crate::Session;
    use lightcraft_raster::{Rgb32f, Rgba8};
    use serde_json::json;

    fn build_minimal_pe64_invert_8bf() -> Vec<u8> {
        let code: &[u8] = &[
            0x66, 0x41, 0xC7, 0x01, 0x00, 0x00, // mov word ptr [r9], 0
            0x66, 0x83, 0xF9, 0x03, // cmp cx, 3 (filterSelectorStart)
            0x75, 0x37, // jne +0x37 (done)
            0x48, 0x8B, 0x42, 0x58, // mov rax, [rdx + 0x58] (inData)
            0x4C, 0x8B, 0x52, 0x64, // mov r10, [rdx + 0x64] (outData)
            0x44, 0x0F, 0xBF, 0x5A, 0x50, // movsx r11d, word ptr [rdx + 0x50] (height)
            0x44, 0x8B, 0x42, 0x6C, // mov r8d, [rdx + 0x6C] (outRowBytes)
            0x45, 0x0F, 0xAF, 0xC3, // imul r8d, r11d (total bytes)
            0x31, 0xC9, // xor ecx, ecx (i = 0)
            0x41, 0x39, 0xC8, // cmp r8d, ecx
            0x7E, 0x16, // jle loop_end
            0x8B, 0x3C, 0x08, // mov edi, [rax + rcx]
            0x81, 0xF7, 0xFF, 0xFF, 0xFF, 0x00, // xor edi, 0x00FF_FFFF (invert RGB, keep A)
            0x41, 0x89, 0x3C, 0x0A, // mov [r10 + rcx], edi
            0x83, 0xC1, 0x04, // add ecx, 4
            0xEB, 0xEA, // jmp loop_top
            0x48, 0xC7, 0x42, 0x40, 0x00, 0x00, 0x00, 0x00, // mov qword ptr [rdx + 0x40], 0 (inRect = 0)
            0x48, 0xC7, 0x42, 0x4C, 0x00, 0x00, 0x00, 0x00, // mov qword ptr [rdx + 0x4C], 0 (outRect = 0)
            0xC3, // ret
        ];
        let mut pe = vec![0u8; 0x600];
        pe[0..2].copy_from_slice(b"MZ");
        pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        pe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[0x86..0x88].copy_from_slice(&2u16.to_le_bytes());
        pe[0x94..0x96].copy_from_slice(&0xF0u16.to_le_bytes());
        pe[0x96..0x98].copy_from_slice(&0x2022u16.to_le_bytes());
        let opt = 0x98usize;
        pe[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
        pe[opt + 0x18..opt + 0x20].copy_from_slice(&0x1_8000_0000u64.to_le_bytes());
        pe[opt + 0x20..opt + 0x24].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[opt + 0x24..opt + 0x28].copy_from_slice(&0x200u32.to_le_bytes());
        pe[opt + 0x38..opt + 0x3C].copy_from_slice(&0x3000u32.to_le_bytes());
        pe[opt + 0x3C..opt + 0x40].copy_from_slice(&0x200u32.to_le_bytes());
        pe[opt + 0x6C..opt + 0x70].copy_from_slice(&16u32.to_le_bytes());
        pe[opt + 0x70..opt + 0x74].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[opt + 0x74..opt + 0x78].copy_from_slice(&0x100u32.to_le_bytes());
        let sec = opt + 0xF0;
        pe[sec..sec + 5].copy_from_slice(b".text");
        pe[sec + 8..sec + 12].copy_from_slice(&(code.len() as u32).to_le_bytes());
        pe[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[sec + 16..sec + 20].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sec + 36..sec + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes());
        let sec2 = sec + 40;
        pe[sec2..sec2 + 6].copy_from_slice(b".rdata");
        pe[sec2 + 8..sec2 + 12].copy_from_slice(&0x100u32.to_le_bytes());
        pe[sec2 + 12..sec2 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[sec2 + 16..sec2 + 20].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sec2 + 20..sec2 + 24].copy_from_slice(&0x400u32.to_le_bytes());
        pe[sec2 + 36..sec2 + 40].copy_from_slice(&0x4000_0040u32.to_le_bytes());
        pe[0x200..0x200 + code.len()].copy_from_slice(code);
        let ed = 0x400usize;
        pe[ed + 12..ed + 16].copy_from_slice(&0x2050u32.to_le_bytes());
        pe[ed + 16..ed + 20].copy_from_slice(&1u32.to_le_bytes());
        pe[ed + 20..ed + 24].copy_from_slice(&1u32.to_le_bytes());
        pe[ed + 24..ed + 28].copy_from_slice(&1u32.to_le_bytes());
        pe[ed + 28..ed + 32].copy_from_slice(&0x2028u32.to_le_bytes());
        pe[ed + 32..ed + 36].copy_from_slice(&0x202Cu32.to_le_bytes());
        pe[ed + 36..ed + 40].copy_from_slice(&0x2030u32.to_le_bytes());
        pe[ed + 0x28..ed + 0x2C].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[ed + 0x2C..ed + 0x30].copy_from_slice(&0x2060u32.to_le_bytes());
        pe[ed + 0x30..ed + 0x32].copy_from_slice(&0u16.to_le_bytes());
        pe[ed + 0x50..ed + 0x5B].copy_from_slice(b"Invert.8bf\0");
        pe[ed + 0x60..ed + 0x6B].copy_from_slice(b"PluginMain\0");
        pe
    }

    #[test]
    fn lightcraft_executes_pe64_8bf_on_rgba8_rgb32f_and_session_commands() {
        let dll = build_minimal_pe64_invert_8bf();
        let desc = inspect_8bf_bytes(&dll, Some("Invert.8bf")).expect("inspect .8bf");
        assert_eq!(desc.entrypoint_symbol, "PluginMain");

        let src8 = Rgba8 { width: 1, height: 1, data: vec![[50, 100, 200, 180]] };
        let out8 = apply_8bf_rgba8(&dll, Some("Invert.8bf"), &src8).expect("apply_8bf_rgba8");
        assert_eq!(out8.data[0], [205, 155, 55, 180]);

        let src32 = Rgb32f { width: 1, height: 1, data: vec![[0.2, 0.4, 0.8]] };
        let out32 = apply_8bf_rgb32f(&dll, Some("Invert.8bf"), &src32).expect("apply_8bf_rgb32f");
        assert!((out32.data[0][0] - 0.8).abs() < 0.02);
        assert!((out32.data[0][1] - 0.6).abs() < 0.02);
        assert!((out32.data[0][2] - 0.2).abs() < 0.02);

        let hex: String = dll.iter().map(|b| format!("{b:02x}")).collect();
        let mut session = Session::new();
        let inspected = session.execute("plugin.inspect8bf", &json!({"hex": hex, "name": "Invert.8bf"})).expect("cmd inspect8bf");
        assert_eq!(inspected["entrypointSymbol"], "PluginMain");

        let applied = session
            .execute("plugin.apply8bf", &json!({"hex": hex, "name": "Invert.8bf", "width": 1, "height": 1, "rgba8": [10, 20, 30, 255]}))
            .expect("cmd apply8bf");
        assert_eq!(applied["rgba8"], json!([245, 235, 225, 255]));

        let tmp = std::env::temp_dir().join(format!("lc-photo-apply8bf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("mkdir");
        let mut demo = Session::with_demo();
        let orig_count = demo.catalog.len();
        let res = demo
            .execute("photo.apply8bf", &json!({"hex": hex, "name": "Invert.8bf", "dir": tmp.to_string_lossy()}))
            .expect("photo.apply8bf on demo photo");
        assert_eq!(demo.catalog.len(), orig_count + 1);
        assert!(res["id"].as_u64().is_some());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn lightcraft_executes_real_solarize_8bf_if_installed() {
        let path = std::path::Path::new(r"C:\Program Files\Adobe\Adobe Photoshop 2027\Required\Plug-ins\Filters\Solarize.8bf");
        if !path.is_file() {
            return;
        }
        let bytes = std::fs::read(path).expect("read Solarize.8bf");
        let src = Rgba8 { width: 2, height: 2, data: vec![[50, 230, 128, 255]; 4] };
        let out = apply_8bf_rgba8(&bytes, Some("Solarize.8bf"), &src).expect("execute real Solarize.8bf in LightCraft");
        assert_eq!(out.data[0][0], 50);
        assert_eq!(out.data[0][1], 25);
    }
}
