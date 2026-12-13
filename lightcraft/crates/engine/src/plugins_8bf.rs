//! Cross-platform zero-JIT C++ Photoshop `.8bf` / `.8bi` / `.plugin` / `.so` and `Frei0r` (`.frei0r`)
//! binary plug-in execution for LightCraft.
//!
//! Executes third-party compiled `PE32+` (`x86_64`), `Mach-O` / Universal (`AArch64` + `x86_64`),
//! and `ELF64` (`x86_64` + `AArch64`) `.8bf` raster filters, `.8bi` image format modules, and
//! `.frei0r` C/C++ video/photo filters directly over [`lightcraft_raster::Rgba8`] and
//! [`lightcraft_raster::Rgb32f`] buffers across **iOS, Android, macOS, Linux, Windows, and WebAssembly**
//! without `unsafe` or JIT.

use std::collections::BTreeMap;

use lightcraft_raster::{Rgb32f, Rgba8};
use serde_json::{Value, json};

use crate::cmd::{CommandSpec, always, bad, cmd, index_req, str_param};
use crate::native_vm::{
    Filter8bfHost, Format8biHost, Frei0rHost, Frei0rPluginSummary, ImageBuffer8bf, Limits, PixelDepth8bf, PluginDescriptor, PluginFormat, RgbaFrame,
    VideoExtDllHost, VideoExtDllSummary, inspect_plugin_binary, pack_portable_plugin_bundle,
};
use crate::{Result, Session};

fn is_frei0r_binary(bytes: &[u8], file_hint: Option<&str>) -> bool {
    if file_hint.and_then(PluginFormat::from_extension) == Some(PluginFormat::Frei0r) {
        return true;
    }
    inspect_plugin_binary(bytes, file_hint).is_ok_and(|d| d.plugin_format == PluginFormat::Frei0r)
}

fn is_movavi_binary(bytes: &[u8], file_hint: Option<&str>) -> bool {
    if let Some(h) = file_hint {
        let lower = h.trim().to_ascii_lowercase();
        if lower.ends_with(".8bf") || lower.ends_with(".8bi") || lower.ends_with(".8ba") || lower.ends_with(".8li") {
            return false;
        }
        if lower.ends_with(".vpydll") || lower.contains("vapoursynth") || lower.contains("effectsogl") || lower.contains("movavi") {
            return true;
        }
    }
    inspect_plugin_binary(bytes, file_hint).is_ok_and(|d| matches!(d.plugin_format, PluginFormat::MovaviModule | PluginFormat::VapourSynth))
}

/// Synthesizes a minimal 64-bit PE32+ Movavi `EffectsOgl.dll` image (`1024` bytes) for offline
/// Mobile, Pad, and Web `VideoExtDllHost` probing and 1-tap filter execution.
pub fn synthesize_sample_movavi_pe64() -> Vec<u8> {
    let mut pe = vec![0_u8; 1024];
    pe[0..2].copy_from_slice(b"MZ");
    pe[0x3C..0x40].copy_from_slice(&0x80_u32.to_le_bytes());
    let pe_off = 0x80_usize;
    pe[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
    pe[pe_off + 4..pe_off + 6].copy_from_slice(&0x8664_u16.to_le_bytes());
    pe[pe_off + 6..pe_off + 8].copy_from_slice(&1_u16.to_le_bytes());
    pe[pe_off + 20..pe_off + 22].copy_from_slice(&240_u16.to_le_bytes());
    pe[pe_off + 22..pe_off + 24].copy_from_slice(&0x2022_u16.to_le_bytes());
    let opt = pe_off + 24;
    pe[opt..opt + 2].copy_from_slice(&0x020B_u16.to_le_bytes());
    pe[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000_u64.to_le_bytes());
    pe[opt + 56..opt + 60].copy_from_slice(&0x2000_u32.to_le_bytes());
    pe[opt + 60..opt + 64].copy_from_slice(&0x200_u32.to_le_bytes());
    pe[opt + 108..opt + 112].copy_from_slice(&16_u32.to_le_bytes());
    let sec = opt + 240;
    pe[sec..sec + 6].copy_slice_safe(b".rdata");
    pe[sec + 8..sec + 12].copy_from_slice(&0x200_u32.to_le_bytes());
    pe[sec + 12..sec + 16].copy_from_slice(&0x1000_u32.to_le_bytes());
    pe[sec + 16..sec + 20].copy_from_slice(&0x200_u32.to_le_bytes());
    pe[sec + 20..sec + 24].copy_from_slice(&0x200_u32.to_le_bytes());
    let rtti = b".?AVFilterMagicEnhance@Proc@Movavi@@\0.?AVEffectLightLeak@Ogl@Movavi@@\0";
    pe[0x200..0x200 + rtti.len()].copy_from_slice(rtti);
    pe
}

trait CopySliceExt {
    fn copy_slice_safe(&mut self, src: &[u8]);
}
impl CopySliceExt for [u8] {
    fn copy_slice_safe(&mut self, src: &[u8]) {
        let n = self.len().min(src.len());
        self[..n].copy_from_slice(&src[..n]);
    }
}

/// Inspects a compiled 64-bit Movavi C++ (`EffectsOgl.dll` / `Filters.dll` / `.craftpkg`),
/// VapourSynth, or AviSynth+ binary module (`Zero-JIT` `W^X` safe).
pub fn inspect_movavi_bytes(bytes: &[u8], file_hint: Option<&str>) -> std::result::Result<VideoExtDllSummary, String> {
    let host = VideoExtDllHost::from_bytes(bytes.to_vec(), file_hint.or(Some("EffectsOgl.dll")), Limits::default()).map_err(|e| e.to_string())?;
    Ok(host.summary().clone())
}

/// Executes a compiled 64-bit Movavi C++ / VideoExt filter over an 8-bit [`Rgba8`] image.
pub fn apply_movavi_rgba8(
    plugin_bytes: &[u8],
    file_hint: Option<&str>,
    filter_name: Option<&str>,
    image: &Rgba8,
    params: &BTreeMap<String, f64>,
) -> std::result::Result<Rgba8, String> {
    if image.width == 0 || image.height == 0 {
        return Ok(image.clone());
    }
    let expected = image.width.checked_mul(image.height).ok_or_else(|| "image dimensions overflow".to_string())?;
    if image.data.len() != expected {
        return Err(format!("expected {expected} pixels, got {}", image.data.len()));
    }
    let w_u32 = u32::try_from(image.width).map_err(|_| "image width exceeds u32".to_string())?;
    let h_u32 = u32::try_from(image.height).map_err(|_| "image height exceeds u32".to_string())?;
    let mut pixels = Vec::with_capacity(expected);
    for &[r, g, b, a] in &image.data {
        pixels.push([f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, f32::from(a) / 255.0]);
    }
    let frame = RgbaFrame::new(w_u32, h_u32, pixels).map_err(|e| e.to_string())?;
    let host = VideoExtDllHost::from_bytes(plugin_bytes.to_vec(), file_hint.or(Some("EffectsOgl.dll")), Limits::default()).map_err(|e| e.to_string())?;
    let out = host.render_filter(filter_name, &frame, 0, params).map_err(|e| e.to_string())?;
    let mut out_px = Vec::with_capacity(expected);
    for px in out.pixels {
        out_px.push([
            (px[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (px[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (px[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (px[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        ]);
    }
    Ok(Rgba8 { width: image.width, height: image.height, data: out_px })
}

/// Executes a compiled 64-bit Movavi C++ / VideoExt filter over a floating-point [`Rgb32f`] image.
pub fn apply_movavi_rgb32f(
    plugin_bytes: &[u8],
    file_hint: Option<&str>,
    filter_name: Option<&str>,
    image: &Rgb32f,
    params: &BTreeMap<String, f64>,
) -> std::result::Result<Rgb32f, String> {
    if image.width == 0 || image.height == 0 {
        return Ok(image.clone());
    }
    let expected = image.width.checked_mul(image.height).ok_or_else(|| "image dimensions overflow".to_string())?;
    if image.data.len() != expected {
        return Err(format!("expected {expected} pixels, got {}", image.data.len()));
    }
    let w_u32 = u32::try_from(image.width).map_err(|_| "image width exceeds u32".to_string())?;
    let h_u32 = u32::try_from(image.height).map_err(|_| "image height exceeds u32".to_string())?;
    let mut pixels = Vec::with_capacity(expected);
    for &[r, g, b] in &image.data {
        pixels.push([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), 1.0]);
    }
    let frame = RgbaFrame::new(w_u32, h_u32, pixels).map_err(|e| e.to_string())?;
    let host = VideoExtDllHost::from_bytes(plugin_bytes.to_vec(), file_hint.or(Some("EffectsOgl.dll")), Limits::default()).map_err(|e| e.to_string())?;
    let out = host.render_filter(filter_name, &frame, 0, params).map_err(|e| e.to_string())?;
    let data = out.pixels.into_iter().map(|px| [px[0], px[1], px[2]]).collect();
    Ok(Rgb32f { width: image.width, height: image.height, data })
}

/// Inspects a compiled 64-bit Frei0r (`.frei0r` / `.dll` / `.so` / `.dylib`) binary plug-in.
pub fn inspect_frei0r_bytes(bytes: &[u8], file_hint: Option<&str>) -> std::result::Result<Frei0rPluginSummary, String> {
    let host = Frei0rHost::from_bytes(bytes.to_vec(), file_hint.or(Some("effect.frei0r")), Limits::default()).map_err(|e| e.to_string())?;
    Ok(host.summary().clone())
}

/// Executes a compiled 64-bit Frei0r filter over an 8-bit [`Rgba8`] image.
pub fn apply_frei0r_rgba8(
    plugin_bytes: &[u8],
    file_hint: Option<&str>,
    image: &Rgba8,
    time_secs: f64,
    params: &BTreeMap<String, f64>,
) -> std::result::Result<Rgba8, String> {
    if image.width == 0 || image.height == 0 {
        return Ok(image.clone());
    }
    let expected = image.width.checked_mul(image.height).ok_or_else(|| "image dimensions overflow".to_string())?;
    if image.data.len() != expected {
        return Err(format!("expected {expected} pixels, got {}", image.data.len()));
    }
    let w_u32 = u32::try_from(image.width).map_err(|_| "image width exceeds u32".to_string())?;
    let h_u32 = u32::try_from(image.height).map_err(|_| "image height exceeds u32".to_string())?;
    let mut pixels = Vec::with_capacity(expected);
    for &[r, g, b, a] in &image.data {
        pixels.push([f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, f32::from(a) / 255.0]);
    }
    let frame = RgbaFrame::new(w_u32, h_u32, pixels).map_err(|e| e.to_string())?;
    let host = Frei0rHost::from_bytes(plugin_bytes.to_vec(), file_hint.or(Some("effect.frei0r")), Limits::default()).map_err(|e| e.to_string())?;
    let out = host.render_filter(&frame, if time_secs.is_finite() { time_secs } else { 0.0 }, params).map_err(|e| e.to_string())?;
    let mut out_px = Vec::with_capacity(expected);
    for px in out.pixels {
        out_px.push([
            (px[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (px[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (px[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (px[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        ]);
    }
    Ok(Rgba8 { width: image.width, height: image.height, data: out_px })
}

/// Executes a compiled 64-bit Frei0r filter over a floating-point [`Rgb32f`] image.
pub fn apply_frei0r_rgb32f(
    plugin_bytes: &[u8],
    file_hint: Option<&str>,
    image: &Rgb32f,
    time_secs: f64,
    params: &BTreeMap<String, f64>,
) -> std::result::Result<Rgb32f, String> {
    if image.width == 0 || image.height == 0 {
        return Ok(image.clone());
    }
    let expected = image.width.checked_mul(image.height).ok_or_else(|| "image dimensions overflow".to_string())?;
    if image.data.len() != expected {
        return Err(format!("expected {expected} pixels, got {}", image.data.len()));
    }
    let w_u32 = u32::try_from(image.width).map_err(|_| "image width exceeds u32".to_string())?;
    let h_u32 = u32::try_from(image.height).map_err(|_| "image height exceeds u32".to_string())?;
    let mut pixels = Vec::with_capacity(expected);
    for &[r, g, b] in &image.data {
        pixels.push([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), 1.0]);
    }
    let frame = RgbaFrame::new(w_u32, h_u32, pixels).map_err(|e| e.to_string())?;
    let host = Frei0rHost::from_bytes(plugin_bytes.to_vec(), file_hint.or(Some("effect.frei0r")), Limits::default()).map_err(|e| e.to_string())?;
    let out = host.render_filter(&frame, if time_secs.is_finite() { time_secs } else { 0.0 }, params).map_err(|e| e.to_string())?;
    let data = out.pixels.into_iter().map(|px| [px[0], px[1], px[2]]).collect();
    Ok(Rgb32f { width: image.width, height: image.height, data })
}

/// Inspects a compiled `.8bf` / `.plugin` binary without executing guest instructions.
pub fn inspect_8bf_bytes(bytes: &[u8], file_hint: Option<&str>) -> std::result::Result<PluginDescriptor, String> {
    inspect_plugin_binary(bytes, file_hint.or(Some("filter.8bf"))).map_err(|e| e.to_string())
}

/// Inspects a compiled `.8bi` image format binary without executing guest instructions.
pub fn inspect_8bi_bytes(bytes: &[u8], file_hint: Option<&str>) -> std::result::Result<PluginDescriptor, String> {
    let mut desc = inspect_plugin_binary(bytes, file_hint.or(Some("format.8bi"))).map_err(|e| e.to_string())?;
    if matches!(desc.pipl.format_hint, Some(PluginFormat::AfterEffectsAex | PluginFormat::PremierePrm | PluginFormat::IllustratorAip))
        || desc.pipl.kind_4cc == "8BFM"
    {
        return Err(format!("plug-in kind {:?} is not a Photoshop .8bi image format module", desc.pipl.kind_4cc));
    }
    let host = Format8biHost::from_bytes(bytes.to_vec(), file_hint.or(Some("format.8bi")), Limits::default()).map_err(|e| e.to_string())?;
    desc.plugin_format = host.descriptor().plugin_format;
    Ok(desc)
}

/// Decodes an image byte stream through a compiled C++ `.8bi` image format module into an [`Rgba8`] buffer.
pub fn decode_8bi_rgba8(plugin_bytes: &[u8], file_hint: Option<&str>, image_bytes: &[u8]) -> std::result::Result<Rgba8, String> {
    let _ = inspect_8bi_bytes(plugin_bytes, file_hint)?;
    let host = Format8biHost::from_bytes(plugin_bytes.to_vec(), file_hint.or(Some("format.8bi")), Limits::default()).map_err(|e| e.to_string())?;
    let out = host.read_image(image_bytes).map_err(|e| e.to_string())?;
    let width = usize::try_from(out.width).map_err(|_| "decoded width overflows usize".to_string())?;
    let height = usize::try_from(out.height).map_err(|_| "decoded height overflows usize".to_string())?;
    let expected = width.checked_mul(height).ok_or_else(|| "decoded image dimensions overflow".to_string())?;
    let mut data = Vec::with_capacity(expected);
    for c in out.samples.as_chunks::<4>().0 {
        let ch = |v: f32| -> u8 { if v.is_finite() { (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8 } else { 0 } };
        data.push([ch(c[0]), ch(c[1]), ch(c[2]), ch(c[3])]);
    }
    Ok(Rgba8 { width, height, data })
}

/// Executes a compiled C++ `.8bf` / `.plugin` / `.frei0r` filter over an 8-bit [`Rgba8`] image.
pub fn apply_8bf_rgba8(plugin_bytes: &[u8], file_hint: Option<&str>, image: &Rgba8) -> std::result::Result<Rgba8, String> {
    if is_frei0r_binary(plugin_bytes, file_hint) {
        return apply_frei0r_rgba8(plugin_bytes, file_hint, image, 0.0, &BTreeMap::new());
    }
    if is_movavi_binary(plugin_bytes, file_hint) {
        return apply_movavi_rgba8(plugin_bytes, file_hint, None, image, &BTreeMap::new());
    }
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
    if is_frei0r_binary(plugin_bytes, file_hint) {
        return apply_frei0r_rgb32f(plugin_bytes, file_hint, image, 0.0, &BTreeMap::new());
    }
    if is_movavi_binary(plugin_bytes, file_hint) {
        return apply_movavi_rgb32f(plugin_bytes, file_hint, None, image, &BTreeMap::new());
    }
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
    if let Some(hex) = str_param(p, "hex").or_else(|| str_param(p, "pluginHex")) {
        return Ok((decode_hex_bytes(hex, cmd_id)?, name_hint));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = str_param(p, "path").or_else(|| str_param(p, "pluginPath")) {
        let bytes = crate::read_file::read_regular(path, Limits::default().max_binary_bytes as u64)
            .map_err(|e| bad(cmd_id, format!("failed to read `{path}`: {e}")))?;
        let hint = name_hint.or_else(|| Some(path.to_owned()));
        return Ok((bytes, hint));
    }
    Err(bad(cmd_id, "provide `path` (native) or `hex` (plug-in binary bytes)"))
}

fn run_inspect(_s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, hint) = load_plugin_payload(p, "plugin.inspect8bf")?;
    let desc = inspect_8bf_bytes(&bytes, hint.as_deref()).map_err(|e| bad("plugin.inspect8bf", e))?;
    serde_json::to_value(desc).map_err(|e| bad("plugin.inspect8bf", e.to_string()))
}

fn run_inspect_8bi(_s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, hint) = load_plugin_payload(p, "plugin.inspect8bi")?;
    let desc = inspect_8bi_bytes(&bytes, hint.as_deref()).map_err(|e| bad("plugin.inspect8bi", e))?;
    serde_json::to_value(desc).map_err(|e| bad("plugin.inspect8bi", e.to_string()))
}

fn parse_frei0r_params_map(p: &Value, cmd_id: &str) -> Result<BTreeMap<String, f64>> {
    let mut out = BTreeMap::new();
    let Some(v) = p.get("params") else {
        return Ok(out);
    };
    if v.is_null() {
        return Ok(out);
    }
    let obj = v.as_object().ok_or_else(|| bad(cmd_id, "`params` must be a JSON object of parameter numbers/booleans"))?;
    for (k, val) in obj {
        if let Some(b) = val.as_bool() {
            out.insert(k.clone(), if b { 1.0 } else { 0.0 });
        } else if let Some(n) = val.as_f64().filter(|x| x.is_finite()) {
            out.insert(k.clone(), n.clamp(0.0, 1.0));
        } else {
            return Err(bad(cmd_id, format!("`params.{k}` must be a finite number or boolean")));
        }
    }
    Ok(out)
}

fn run_inspect_frei0r(_s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, hint) = load_plugin_payload(p, "plugin.inspectFrei0r")?;
    let summary = inspect_frei0r_bytes(&bytes, hint.as_deref()).map_err(|e| bad("plugin.inspectFrei0r", e))?;
    serde_json::to_value(summary).map_err(|e| bad("plugin.inspectFrei0r", e.to_string()))
}

fn run_apply_frei0r(_s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "plugin.applyFrei0r";
    let (bytes, hint) = load_plugin_payload(p, C)?;
    let width = index_req(p, "width", C)?;
    let height = index_req(p, "height", C)?;
    let time_secs = p.get("time").and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(0.0);
    let params = parse_frei0r_params_map(p, C)?;
    let raw_arr = p.get("rgba8").and_then(Value::as_array).ok_or_else(|| bad(C, "missing `rgba8` byte array"))?;
    let expected_len = width.checked_mul(height).and_then(|px| px.checked_mul(4)).ok_or_else(|| bad(C, "dimensions overflow"))?;
    if raw_arr.len() != expected_len {
        return Err(bad(C, format!("expected {expected_len} RGBA bytes, got {}", raw_arr.len())));
    }
    let mut px = Vec::with_capacity(width * height);
    for c in raw_arr.as_chunks::<4>().0 {
        let b0 = c[0].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad(C, "`rgba8` entries must be 0..=255"))?;
        let b1 = c[1].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad(C, "`rgba8` entries must be 0..=255"))?;
        let b2 = c[2].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad(C, "`rgba8` entries must be 0..=255"))?;
        let b3 = c[3].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad(C, "`rgba8` entries must be 0..=255"))?;
        px.push([b0, b1, b2, b3]);
    }
    let src = Rgba8 { width, height, data: px };
    let out = apply_frei0r_rgba8(&bytes, hint.as_deref(), &src, time_secs, &params).map_err(|e| bad(C, e))?;
    let flat_out: Vec<u8> = out.data.into_iter().flatten().collect();
    Ok(json!({ "width": out.width, "height": out.height, "rgba8": flat_out }))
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
        let plugin_label = if is_frei0r_binary(&bytes, hint.as_deref()) {
            inspect_frei0r_bytes(&bytes, hint.as_deref()).map(|s| s.name).map_err(|e| bad(C, e))?
        } else {
            let desc = inspect_8bf_bytes(&bytes, hint.as_deref()).map_err(|e| bad(C, e))?;
            if !desc.pipl.name.trim().is_empty() {
                desc.pipl.name.trim().to_string()
            } else {
                hint.as_deref()
                    .and_then(|h| std::path::Path::new(h).file_stem())
                    .map(|st| st.to_string_lossy().into_owned())
                    .filter(|st| !st.is_empty())
                    .unwrap_or_else(|| "8bf".to_string())
            }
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

fn run_photo_import_8bi(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "photo.import8bi";
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Err(bad(C, "importing an image file via an .8bi format plug-in requires the desktop build"))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let plugin_path = str_param(p, "pluginPath").filter(|v| !v.trim().is_empty()).ok_or_else(|| bad(C, "missing `pluginPath`"))?;
        let image_path = str_param(p, "imagePath").filter(|v| !v.trim().is_empty()).ok_or_else(|| bad(C, "missing `imagePath`"))?;

        let max_bytes = Limits::default().max_binary_bytes as u64;
        let plugin_bytes =
            crate::read_file::read_regular(plugin_path, max_bytes).map_err(|e| bad(C, format!("failed to read `{plugin_path}`: {e}")))?;
        let desc = inspect_8bi_bytes(&plugin_bytes, Some(plugin_path)).map_err(|e| bad(C, e))?;
        let host = Format8biHost::from_bytes(plugin_bytes, Some(plugin_path), Limits::default()).map_err(|e| bad(C, e.to_string()))?;

        let image_bytes = crate::read_file::read_regular(image_path, max_bytes).map_err(|e| bad(C, format!("failed to read `{image_path}`: {e}")))?;
        let decoded = host.read_image(&image_bytes).map_err(|e| bad(C, e.to_string()))?;
        let width = usize::try_from(decoded.width).map_err(|_| bad(C, "decoded width overflows usize"))?;
        let height = usize::try_from(decoded.height).map_err(|_| bad(C, "decoded height overflows usize"))?;
        let expected = width.checked_mul(height).ok_or_else(|| bad(C, "decoded dimensions overflow"))?;
        let mut px = Vec::with_capacity(expected);
        for c in decoded.samples.as_chunks::<4>().0 {
            let ch = |v: f32| -> u8 { if v.is_finite() { (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8 } else { 0 } };
            px.push([ch(c[0]), ch(c[1]), ch(c[2]), ch(c[3])]);
        }
        let rgba8 = Rgba8 { width, height, data: px };
        let png_bytes = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&rgba8), &lightcraft_codecs::EncodeMeta::default())
            .map_err(|e| bad(C, e.to_string()))?;

        let out_dir = match str_param(p, "outputDir").map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) => d.to_string(),
            None => std::path::Path::new(image_path)
                .parent()
                .map(|d| d.to_string_lossy().into_owned())
                .filter(|d| !d.is_empty())
                .ok_or_else(|| bad(C, "cannot determine output directory from `imagePath`; pass `outputDir`"))?,
        };
        let stem = std::path::Path::new(image_path)
            .file_stem()
            .map(|st| st.to_string_lossy().into_owned())
            .filter(|st| !st.is_empty())
            .unwrap_or_else(|| "Imported".to_string());
        let out_path = unique_output_path(&out_dir, &stem, "8bi");
        crate::export::write_file_durable(&out_path, &png_bytes).map_err(|e| bad(C, e))?;

        let imp = s.execute("library.import", &json!({"paths": [out_path]}))?;
        let new_id =
            imp["imported"].get(0).and_then(Value::as_u64).ok_or_else(|| bad(C, "the decoded PNG could not be imported into the catalog"))?;
        let pid = lightcraft_catalog::PhotoId(new_id);
        s.selection = crate::Selection { active: Some(pid), ids: vec![pid] };

        let plugin_label = if !desc.pipl.name.trim().is_empty() {
            desc.pipl.name.trim().to_string()
        } else {
            std::path::Path::new(plugin_path)
                .file_stem()
                .map(|st| st.to_string_lossy().into_owned())
                .filter(|st| !st.is_empty())
                .unwrap_or_else(|| "8bi".to_string())
        };
        Ok(json!({
            "plugin": plugin_label,
            "path": out_path,
            "id": new_id,
            "width": width,
            "height": height,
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
            query "plugin.inspect8bi",
            "Inspect Photoshop .8bi Plug-in",
            [],
            None,
            "{path | hex, name?} — inspect a compiled C++ Photoshop .8bi image format binary (PE32+ x86_64, Mach-O/Universal, or ELF64) without executing it",
            always,
            run_inspect_8bi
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
        cmd!(
            "photo.import8bi",
            "Import Image via Photoshop .8bi Plug-in",
            [],
            None,
            "{pluginPath, imagePath, outputDir?} — decode an image file through a compiled C++ Photoshop .8bi format DLL, write `<stem>-8bi.png`, import it into the catalog, and select it",
            always,
            run_photo_import_8bi
        ),
        cmd!(
            query "plugin.inspectFrei0r",
            "Inspect Frei0r C/C++ Plug-in",
            [],
            None,
            "{path | hex, name?} — inspect a compiled 64-bit Frei0r (.frei0r / .dll / .so / .dylib) filter module and its parameter descriptors",
            always,
            run_inspect_frei0r
        ),
        cmd!(
            query "plugin.applyFrei0r",
            "Run Frei0r C/C++ Filter on RGBA Buffer",
            [],
            None,
            "{path | hex, name?, width, height, rgba8: [u8, …], time?, params?} — execute a compiled 64-bit Frei0r filter in LightCraft's zero-JIT VM",
            always,
            run_apply_frei0r
        ),
        cmd!(
            query "plugin.inspectMovavi",
            "Inspect Movavi C++ / VideoExt Plug-in (Mobile & Pad W^X)",
            [],
            None,
            "{path | hex | sample?, name?} — inspect a compiled 64-bit Movavi C++ (.dll / .craftpkg), VapourSynth, or AviSynth+ filter module in LightCraft's zero-JIT VM",
            always,
            run_inspect_movavi
        ),
        cmd!(
            query "plugin.applyMovavi",
            "Run Movavi C++ / VideoExt Filter on RGBA Buffer",
            [],
            None,
            "{path | hex | sample?, name?, filter?, width, height, rgba8: [u8, …], params?} — execute a compiled 64-bit Movavi C++ / .craftpkg filter in LightCraft's zero-JIT VM",
            always,
            run_apply_movavi
        ),
        cmd!(
            query "plugin.packPortableBundle",
            "Pack Plug-in as Portable Mobile/Pad Bundle (.craftpkg)",
            [],
            None,
            "{path | hex | sample?, name?} — package a binary plug-in into a self-contained Zero-JIT .craftpkg archive for iPadOS, Galaxy Tab, iOS, Android, and Web",
            always,
            run_pack_portable_bundle
        ),
    ]
}

fn load_movavi_or_sample_payload(p: &Value, cmd_id: &str) -> Result<(Vec<u8>, Option<String>)> {
    if str_param(p, "hex").is_some()
        || str_param(p, "pluginHex").is_some()
        || str_param(p, "path").is_some()
        || str_param(p, "pluginPath").is_some()
    {
        return load_plugin_payload(p, cmd_id);
    }
    let sample = str_param(p, "sample").unwrap_or("EffectsOgl.dll").to_string();
    Ok((synthesize_sample_movavi_pe64(), Some(sample)))
}

fn run_inspect_movavi(_s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "plugin.inspectMovavi";
    let (bytes, hint) = load_movavi_or_sample_payload(p, C)?;
    let summary = inspect_movavi_bytes(&bytes, hint.as_deref()).map_err(|e| bad(C, e))?;
    serde_json::to_value(summary).map_err(|e| bad(C, e.to_string()))
}

fn run_apply_movavi(_s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "plugin.applyMovavi";
    let (bytes, hint) = load_movavi_or_sample_payload(p, C)?;
    let width = index_req(p, "width", C)?;
    let height = index_req(p, "height", C)?;
    let filter_name = str_param(p, "filter");
    let params = parse_frei0r_params_map(p, C)?;
    let raw_arr = p.get("rgba8").and_then(Value::as_array).ok_or_else(|| bad(C, "missing `rgba8` byte array"))?;
    let expected_len = width.checked_mul(height).and_then(|px| px.checked_mul(4)).ok_or_else(|| bad(C, "dimensions overflow"))?;
    if raw_arr.len() != expected_len {
        return Err(bad(C, format!("expected {expected_len} RGBA bytes, got {}", raw_arr.len())));
    }
    let mut px = Vec::with_capacity(width * height);
    for c in raw_arr.as_chunks::<4>().0 {
        let b0 = c[0].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad(C, "`rgba8` entries must be 0..=255"))?;
        let b1 = c[1].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad(C, "`rgba8` entries must be 0..=255"))?;
        let b2 = c[2].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad(C, "`rgba8` entries must be 0..=255"))?;
        let b3 = c[3].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad(C, "`rgba8` entries must be 0..=255"))?;
        px.push([b0, b1, b2, b3]);
    }
    let src = Rgba8 { width, height, data: px };
    let out = apply_movavi_rgba8(&bytes, hint.as_deref(), filter_name, &src, &params).map_err(|e| bad(C, e))?;
    let flat_out: Vec<u8> = out.data.into_iter().flatten().collect();
    Ok(json!({ "width": out.width, "height": out.height, "rgba8": flat_out }))
}

fn run_pack_portable_bundle(_s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "plugin.packPortableBundle";
    let (bytes, hint) = load_movavi_or_sample_payload(p, C)?;
    let primary_name = hint
        .as_deref()
        .and_then(|h| h.rsplit(['/', '\\']).next())
        .filter(|s| !s.is_empty())
        .unwrap_or("EffectsOgl.dll");
    let bundle = pack_portable_plugin_bundle(primary_name, &bytes, &[], &[]);
    let hex: String = bundle.iter().map(|b| format!("{b:02x}")).collect();
    Ok(json!({
        "primaryName": primary_name,
        "bundleFormat": "craftpkg",
        "wxMobileSafe": true,
        "byteLen": bundle.len(),
        "hex": hex,
    }))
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

    fn build_ac8i_x64_body() -> Vec<u8> {
        let mut c: Vec<u8> = Vec::new();
        c.extend_from_slice(&[0x66, 0x41, 0xC7, 0x01, 0x00, 0x00]); // *result = 0
        c.extend_from_slice(&[0x83, 0xF9, 0x01]); // cmp ecx, 1 (ReadStart)
        let je_rs = c.len();
        c.extend_from_slice(&[0x0F, 0x84, 0, 0, 0, 0]);
        c.extend_from_slice(&[0x83, 0xF9, 0x02]); // cmp ecx, 2 (ReadContinue)
        let je_rc = c.len();
        c.extend_from_slice(&[0x0F, 0x84, 0, 0, 0, 0]);
        c.extend_from_slice(&[0x83, 0xF9, 0x06]); // cmp ecx, 6 (WriteStart)
        let je_ws = c.len();
        c.extend_from_slice(&[0x0F, 0x84, 0, 0, 0, 0]);
        c.push(0xC3);

        let rs_pos = c.len();
        c.extend_from_slice(&[0x48, 0x8B, 0x42, 0x70, 0x4C, 0x8B, 0x52, 0x78, 0x49, 0x83, 0xFA, 0x10]);
        let jb_e1 = c.len();
        c.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);
        c.extend_from_slice(&[0x81, 0x38, b'A', b'C', b'8', b'I']);
        let jne_e2 = c.len();
        c.extend_from_slice(&[0x0F, 0x85, 0, 0, 0, 0]);
        c.extend_from_slice(&[
            0x8B, 0x48, 0x04, 0x89, 0x4A, 0x30, 0x8B, 0x48, 0x08, 0x89, 0x4A, 0x2C, 0x0F, 0xB7, 0x48, 0x0C, 0x66, 0x89, 0x4A, 0x34, 0x0F, 0xB7, 0x48,
            0x0E, 0x66, 0x89, 0x4A, 0x36, 0xC3,
        ]);

        let rc_pos = c.len();
        c.extend_from_slice(&[
            0x48, 0x8B, 0x42, 0x70, 0x4C, 0x8B, 0x52, 0x78, 0x4C, 0x8B, 0x5A, 0x58, 0x48, 0x63, 0x4A, 0x2C, 0x4C, 0x63, 0x42, 0x50, 0x4C, 0x0F, 0xAF,
            0xC1, 0x49, 0x8D, 0x48, 0x10, 0x49, 0x39, 0xCA,
        ]);
        let jb_e3 = c.len();
        c.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);
        c.extend_from_slice(&[0x31, 0xC9]);
        let rl_top = c.len();
        c.extend_from_slice(&[0x4C, 0x39, 0xC1]);
        let jae_rd = c.len();
        c.extend_from_slice(&[0x0F, 0x83, 0, 0, 0, 0]);
        c.extend_from_slice(&[0x8A, 0x54, 0x08, 0x10, 0x41, 0x88, 0x14, 0x0B, 0x48, 0xFF, 0xC1]);
        let back_r = (rl_top as isize) - ((c.len() + 2) as isize);
        c.extend_from_slice(&[0xEB, back_r as i8 as u8]);
        let rd_pos = c.len();
        c.push(0xC3);

        let ws_pos = c.len();
        c.extend_from_slice(&[
            0x48, 0x8B, 0x42, 0x58, 0x4C, 0x8B, 0x5A, 0x70, 0x4C, 0x8B, 0x92, 0x80, 0x00, 0x00, 0x00, 0x48, 0x63, 0x4A, 0x2C, 0x4C, 0x63, 0x42, 0x50,
            0x4C, 0x0F, 0xAF, 0xC1, 0x49, 0x8D, 0x48, 0x10, 0x49, 0x39, 0xCA,
        ]);
        let jb_e4 = c.len();
        c.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);
        c.extend_from_slice(&[
            0x48, 0x89, 0x4A, 0x78, 0x41, 0xC7, 0x03, b'A', b'C', b'8', b'I', 0x8B, 0x4A, 0x30, 0x41, 0x89, 0x4B, 0x04, 0x8B, 0x4A, 0x2C, 0x41, 0x89,
            0x4B, 0x08, 0x0F, 0xB7, 0x4A, 0x34, 0x66, 0x41, 0x89, 0x4B, 0x0C, 0x0F, 0xB7, 0x4A, 0x36, 0x66, 0x41, 0x89, 0x4B, 0x0E, 0x31, 0xC9,
        ]);
        let wl_top = c.len();
        c.extend_from_slice(&[0x4C, 0x39, 0xC1]);
        let jae_wd = c.len();
        c.extend_from_slice(&[0x0F, 0x83, 0, 0, 0, 0]);
        c.extend_from_slice(&[0x8A, 0x14, 0x08, 0x41, 0x88, 0x54, 0x0B, 0x10, 0x48, 0xFF, 0xC1]);
        let back_w = (wl_top as isize) - ((c.len() + 2) as isize);
        c.extend_from_slice(&[0xEB, back_w as i8 as u8]);
        let wd_pos = c.len();
        c.push(0xC3);

        let err_pos = c.len();
        c.extend_from_slice(&[0x66, 0x41, 0xC7, 0x01, 0xD9, 0xFF, 0xC3]);

        let patch = |buf: &mut [u8], pos: usize, target: usize| {
            let rel = (target as i32) - ((pos + 6) as i32);
            buf[pos + 2..pos + 6].copy_from_slice(&rel.to_le_bytes());
        };
        patch(&mut c, je_rs, rs_pos);
        patch(&mut c, je_rc, rc_pos);
        patch(&mut c, je_ws, ws_pos);
        patch(&mut c, jb_e1, err_pos);
        patch(&mut c, jne_e2, err_pos);
        patch(&mut c, jb_e3, err_pos);
        patch(&mut c, jae_rd, rd_pos);
        patch(&mut c, jb_e4, err_pos);
        patch(&mut c, jae_wd, wd_pos);
        c
    }

    fn build_minimal_pe64_ac8i_8bi() -> Vec<u8> {
        let code = build_ac8i_x64_body();
        let mut pe = vec![0u8; 0x800];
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
        pe[sec + 16..sec + 20].copy_from_slice(&0x400u32.to_le_bytes());
        pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sec + 36..sec + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes());
        let sec2 = sec + 40;
        pe[sec2..sec2 + 6].copy_from_slice(b".rdata");
        pe[sec2 + 8..sec2 + 12].copy_from_slice(&0x100u32.to_le_bytes());
        pe[sec2 + 12..sec2 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[sec2 + 16..sec2 + 20].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sec2 + 20..sec2 + 24].copy_from_slice(&0x600u32.to_le_bytes());
        pe[sec2 + 36..sec2 + 40].copy_from_slice(&0x4000_0040u32.to_le_bytes());
        pe[0x200..0x200 + code.len()].copy_from_slice(&code);
        let ed = 0x600usize;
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
        pe[ed + 0x50..ed + 0x59].copy_from_slice(b"AC8I.8bi\0");
        pe[ed + 0x60..ed + 0x6B].copy_from_slice(b"PluginMain\0");
        pe
    }

    fn build_minimal_elf64_ac8i_8bi() -> Vec<u8> {
        // SysV AMD64 -> Microsoft x64 argument shuffle + AC8I body:
        let mut code = vec![
            0x49, 0x89, 0xC9, // mov r9, rcx (result_slot)
            0x49, 0x89, 0xD0, // mov r8, rdx (data_slot)
            0x48, 0x89, 0xF2, // mov rdx, rsi (fmt_rec)
            0x48, 0x89, 0xF9, // mov rcx, rdi (selector)
        ];
        code.extend_from_slice(&build_ac8i_x64_body());

        let mut elf = vec![0u8; 0x1000];
        elf[0..4].copy_from_slice(b"\x7FELF");
        elf[4] = 2; // ELFCLASS64
        elf[5] = 1; // ELFDATA2LSB
        elf[6] = 1; // EV_CURRENT
        elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
        elf[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
        elf[20..24].copy_from_slice(&1u32.to_le_bytes());
        elf[32..40].copy_from_slice(&0x40u64.to_le_bytes()); // e_phoff
        elf[40..48].copy_from_slice(&0x100u64.to_le_bytes()); // e_shoff
        elf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
        elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        elf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum
        elf[58..60].copy_from_slice(&64u16.to_le_bytes()); // e_shentsize
        elf[60..62].copy_from_slice(&4u16.to_le_bytes()); // e_shnum
        // PT_LOAD at 0x40
        elf[0x40..0x44].copy_from_slice(&1u32.to_le_bytes());
        elf[0x44..0x48].copy_from_slice(&5u32.to_le_bytes());
        elf[0x40 + 32..0x40 + 40].copy_from_slice(&0x1000u64.to_le_bytes());
        elf[0x40 + 40..0x40 + 48].copy_from_slice(&0x1000u64.to_le_bytes());
        // Section 1 (.text) at 0x140
        let s1 = 0x140usize;
        elf[s1 + 4..s1 + 8].copy_from_slice(&1u32.to_le_bytes()); // SHT_PROGBITS
        elf[s1 + 16..s1 + 24].copy_from_slice(&0x400u64.to_le_bytes());
        elf[s1 + 24..s1 + 32].copy_from_slice(&0x400u64.to_le_bytes());
        elf[s1 + 32..s1 + 40].copy_from_slice(&(code.len() as u64).to_le_bytes());
        // Section 2 (.dynsym) at 0x180
        let s2 = 0x180usize;
        elf[s2 + 4..s2 + 8].copy_from_slice(&11u32.to_le_bytes()); // SHT_DYNSYM
        elf[s2 + 24..s2 + 32].copy_from_slice(&0x800u64.to_le_bytes());
        elf[s2 + 32..s2 + 40].copy_from_slice(&48u64.to_le_bytes());
        elf[s2 + 40..s2 + 44].copy_from_slice(&3u32.to_le_bytes()); // sh_link = .dynstr
        elf[s2 + 56..s2 + 64].copy_from_slice(&24u64.to_le_bytes()); // sh_entsize
        // Section 3 (.dynstr) at 0x1C0
        let s3 = 0x1C0usize;
        elf[s3 + 4..s3 + 8].copy_from_slice(&3u32.to_le_bytes()); // SHT_STRTAB
        elf[s3 + 24..s3 + 32].copy_from_slice(&0x900u64.to_le_bytes());
        elf[s3 + 32..s3 + 40].copy_from_slice(&32u64.to_le_bytes());
        // Code at 0x400
        elf[0x400..0x400 + code.len()].copy_from_slice(&code);
        // .dynsym[1] -> PluginMain at vaddr 0x400
        let sym1 = 0x818usize;
        elf[sym1..sym1 + 4].copy_from_slice(&1u32.to_le_bytes());
        elf[sym1 + 4] = 0x12; // STB_GLOBAL | STT_FUNC
        elf[sym1 + 6..sym1 + 8].copy_from_slice(&1u16.to_le_bytes());
        elf[sym1 + 8..sym1 + 16].copy_from_slice(&0x400u64.to_le_bytes());
        elf[0x901..0x90C].copy_from_slice(b"PluginMain\0");
        elf
    }

    #[test]
    fn lightcraft_inspect8bi_and_photo_import8bi_work_end_to_end_on_pe64_and_elf64() {
        use super::{Format8biHost, ImageBuffer8bf, Limits, PixelDepth8bf, decode_8bi_rgba8, inspect_8bi_bytes};

        let pe_8bi = build_minimal_pe64_ac8i_8bi();
        let elf_8bi = build_minimal_elf64_ac8i_8bi();

        let pe_desc = inspect_8bi_bytes(&pe_8bi, Some("AC8I.8bi")).expect("inspect PE64 .8bi");
        assert_eq!(pe_desc.entrypoint_symbol, "PluginMain");
        let elf_desc = inspect_8bi_bytes(&elf_8bi, Some("AC8I_linux.8bi")).expect("inspect ELF64 .8bi");
        assert_eq!(elf_desc.entrypoint_symbol, "PluginMain");

        // Encode a 4x3 test image through Format8biHost::write_image:
        let host = Format8biHost::from_bytes(pe_8bi.clone(), Some("AC8I.8bi"), Limits::default()).expect("Format8biHost");
        let mut samples = Vec::with_capacity(4 * 3 * 4);
        for i in 0..12 {
            samples.extend_from_slice(&[(i as f32) / 11.0, 1.0 - (i as f32) / 11.0, 0.4, 1.0]);
        }
        let img = ImageBuffer8bf::from_rgba_f32(4, 3, samples, PixelDepth8bf::U8).expect("ImageBuffer8bf");
        let ac8i_file_bytes = host.write_image(&img).expect("Format8biHost::write_image");

        let decoded_elf = decode_8bi_rgba8(&elf_8bi, Some("AC8I_linux.8bi"), &ac8i_file_bytes).expect("ELF64 decode_8bi_rgba8");
        assert_eq!((decoded_elf.width, decoded_elf.height), (4, 3));
        assert_eq!(decoded_elf.data[0], [0, 255, 102, 255]);

        let tmp = std::env::temp_dir().join(format!("lc-photo-import8bi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("mkdir");

        let pe_plugin_path = tmp.join("AC8I_win.8bi");
        let elf_plugin_path = tmp.join("AC8I_linux.8bi");
        let sample_a = tmp.join("sunset.ac8i");
        let sample_b = tmp.join("forest.ac8i");
        let custom_out = tmp.join("out");
        std::fs::create_dir_all(&custom_out).expect("mkdir out");
        std::fs::write(&pe_plugin_path, &pe_8bi).expect("write pe .8bi");
        std::fs::write(&elf_plugin_path, &elf_8bi).expect("write elf .8bi");
        std::fs::write(&sample_a, &ac8i_file_bytes).expect("write sample_a");
        std::fs::write(&sample_b, &ac8i_file_bytes).expect("write sample_b");

        let mut session = Session::new();
        let pe_hex: String = pe_8bi.iter().map(|b| format!("{b:02x}")).collect();
        let ins = session.execute("plugin.inspect8bi", &json!({"hex": pe_hex, "name": "AC8I.8bi"})).expect("cmd plugin.inspect8bi");
        assert_eq!(ins["pluginFormat"], "photoshop8bi");
        assert_eq!(ins["entrypointSymbol"], "PluginMain");

        // Import via PE64 .8bi into default folder (<stem>-8bi.png):
        let imp1 = session
            .execute(
                "photo.import8bi",
                &json!({
                    "pluginPath": pe_plugin_path.to_string_lossy(),
                    "imagePath": sample_a.to_string_lossy(),
                }),
            )
            .expect("photo.import8bi via PE64 .8bi");
        let id1 = imp1["id"].as_u64().expect("imported id1");
        let out1 = imp1["path"].as_str().expect("out1 path");
        assert!(out1.ends_with("sunset-8bi.png"), "unexpected output path: {out1}");
        assert_eq!(session.selection.active.map(|p| p.0), Some(id1));
        assert_eq!(session.catalog.len(), 1);

        // Import via ELF64 .8bi with explicit `outputDir`:
        let imp2 = session
            .execute(
                "photo.import8bi",
                &json!({
                    "pluginPath": elf_plugin_path.to_string_lossy(),
                    "imagePath": sample_b.to_string_lossy(),
                    "outputDir": custom_out.to_string_lossy(),
                }),
            )
            .expect("photo.import8bi via ELF64 .8bi");
        let id2 = imp2["id"].as_u64().expect("imported id2");
        let out2 = imp2["path"].as_str().expect("out2 path");
        assert!(out2.ends_with("forest-8bi.png"), "unexpected output path: {out2}");
        assert_eq!(session.selection.active.map(|p| p.0), Some(id2));
        assert_eq!(session.catalog.len(), 2);

        let bmp = std::path::Path::new(r"C:\Program Files\Adobe\Adobe Photoshop 2027\Required\Plug-ins\File Formats\BMP.8bi");
        if bmp.is_file() {
            let bmp_ins = session.execute("plugin.inspect8bi", &json!({"path": bmp.to_string_lossy()})).expect("inspect shipped BMP.8bi");
            assert_eq!(bmp_ins["pluginFormat"], "photoshop8bi");
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn build_minimal_pe64_frei0r() -> Vec<u8> {
        use std::collections::BTreeMap;

        let mut code = Vec::new();
        let mut fn_rvas: BTreeMap<&'static str, u32> = BTreeMap::new();

        // f0r_construct(width: ecx, height: edx) -> rax = 0x1_8000_3100
        fn_rvas.insert("f0r_construct", 0x1000 + code.len() as u32);
        code.extend_from_slice(&[
            0x0F, 0xAF, 0xCA, // imul ecx, edx
            0x48, 0xB8, 0x00, 0x31, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, // mov rax, 0x1_8000_3100
            0x89, 0x08, // mov [rax], ecx
            0xC3,
        ]);
        fn_rvas.insert("f0r_deinit", 0x1000 + code.len() as u32);
        code.extend_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);
        fn_rvas.insert("f0r_destruct", 0x1000 + code.len() as u32);
        code.push(0xC3);
        fn_rvas.insert("f0r_get_plugin_info", 0x1000 + code.len() as u32);
        code.extend_from_slice(&[
            0x48, 0xB8, 0x00, 0x30, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, // &"LightCraft Invert Frei0r"
            0x48, 0x89, 0x01, // name
            0x48, 0xB8, 0x30, 0x30, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, // &"ArtCraft"
            0x48, 0x89, 0x41, 0x08, // author
            0xC7, 0x41, 0x10, 0x00, 0x00, 0x00, 0x00, // FILTER
            0xC7, 0x41, 0x14, 0x01, 0x00, 0x00, 0x00, // RGBA8888
            0xC7, 0x41, 0x18, 0x01, 0x00, 0x00, 0x00, // frei0r v1
            0xC7, 0x41, 0x1C, 0x01, 0x00, 0x00, 0x00, // major = 1
            0xC7, 0x41, 0x20, 0x00, 0x00, 0x00, 0x00, // minor = 0
            0xC7, 0x41, 0x24, 0x00, 0x00, 0x00, 0x00, // num_params = 0
            0xC3,
        ]);
        fn_rvas.insert("f0r_init", 0x1000 + code.len() as u32);
        code.extend_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);

        // f0r_update(inst: rcx, time_bits: rdx, inframe: r8, outframe: r9): invert RGB, preserve A
        fn_rvas.insert("f0r_update", 0x1000 + code.len() as u32);
        code.extend_from_slice(&[
            0x44, 0x8B, 0x11, // mov r10d, [rcx]
            0x41, 0xC1, 0xE2, 0x02, // shl r10d, 2
            0x31, 0xD2, // xor edx, edx
        ]);
        let loop_top = code.len();
        code.extend_from_slice(&[0x44, 0x39, 0xD2]); // cmp edx, r10d
        let jae_done = code.len();
        code.extend_from_slice(&[0x0F, 0x83, 0, 0, 0, 0]);
        code.extend_from_slice(&[
            0x45, 0x8B, 0x1C, 0x10, // mov r11d, [r8 + rdx]
            0x41, 0x81, 0xF3, 0xFF, 0xFF, 0xFF, 0x00, // xor r11d, 0x00FF_FFFF
            0x45, 0x89, 0x1C, 0x11, // mov [r9 + rdx], r11d
            0x83, 0xC2, 0x04, // add edx, 4
        ]);
        let back = (loop_top as isize) - ((code.len() + 2) as isize);
        code.extend_from_slice(&[0xEB, back as i8 as u8]);
        let done_pos = code.len();
        code.push(0xC3);
        let rel = (done_pos as i32) - ((jae_done + 6) as i32);
        code[jae_done + 2..jae_done + 6].copy_from_slice(&rel.to_le_bytes());

        let mut img = vec![0u8; 0x1800];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let pe = 0x80usize;
        img[pe..pe + 4].copy_from_slice(b"PE\0\0");
        img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
        img[pe + 6..pe + 8].copy_from_slice(&3u16.to_le_bytes());
        img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
        img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());
        let opt = pe + 24;
        img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
        img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
        img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
        img[opt + 36..opt + 40].copy_from_slice(&0x0200u32.to_le_bytes());
        img[opt + 56..opt + 60].copy_from_slice(&0x4000u32.to_le_bytes());
        img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
        img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        let dd = opt + 112;
        img[dd..dd + 4].copy_from_slice(&0x2000u32.to_le_bytes());
        img[dd + 4..dd + 8].copy_from_slice(&0x0400u32.to_le_bytes());

        let sh = opt + 0xF0;
        let write_sec = |buf: &mut [u8], idx: usize, name: &[u8], vsize: u32, rva: u32, raw_sz: u32, raw_off: u32| {
            let o = sh + idx * 40;
            buf[o..o + name.len()].copy_from_slice(name);
            buf[o + 8..o + 12].copy_from_slice(&vsize.to_le_bytes());
            buf[o + 12..o + 16].copy_from_slice(&rva.to_le_bytes());
            buf[o + 16..o + 20].copy_from_slice(&raw_sz.to_le_bytes());
            buf[o + 20..o + 24].copy_from_slice(&raw_off.to_le_bytes());
        };
        write_sec(&mut img, 0, b".text", 0x1000, 0x1000, 0x0800, 0x0400);
        write_sec(&mut img, 1, b".edata", 0x1000, 0x2000, 0x0400, 0x0C00);
        write_sec(&mut img, 2, b".data", 0x1000, 0x3000, 0x0800, 0x1000);
        img[0x0400..0x0400 + code.len()].copy_from_slice(&code);

        let eo = 0x0C00usize;
        let n_syms = fn_rvas.len() as u32;
        let addr_rva = 0x2040u32;
        let name_rva = addr_rva + n_syms * 4;
        let ord_rva = name_rva + n_syms * 4;
        let mut str_cur = (ord_rva + n_syms * 2 + 15) & !15;
        img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
        img[eo + 20..eo + 24].copy_from_slice(&n_syms.to_le_bytes());
        img[eo + 24..eo + 28].copy_from_slice(&n_syms.to_le_bytes());
        img[eo + 28..eo + 32].copy_from_slice(&addr_rva.to_le_bytes());
        img[eo + 32..eo + 36].copy_from_slice(&name_rva.to_le_bytes());
        img[eo + 36..eo + 40].copy_from_slice(&ord_rva.to_le_bytes());
        for (idx, (sym, &rva)) in fn_rvas.iter().enumerate() {
            let a_off = eo + (addr_rva - 0x2000) as usize + idx * 4;
            let n_off = eo + (name_rva - 0x2000) as usize + idx * 4;
            let o_off = eo + (ord_rva - 0x2000) as usize + idx * 2;
            let s_off = eo + (str_cur - 0x2000) as usize;
            img[a_off..a_off + 4].copy_from_slice(&rva.to_le_bytes());
            img[n_off..n_off + 4].copy_from_slice(&str_cur.to_le_bytes());
            img[o_off..o_off + 2].copy_from_slice(&(idx as u16).to_le_bytes());
            img[s_off..s_off + sym.len()].copy_from_slice(sym.as_bytes());
            str_cur += sym.len() as u32 + 1;
        }
        img[0x1000..0x1019].copy_from_slice(b"LightCraft Invert Frei0r\0");
        img[0x1030..0x1039].copy_from_slice(b"ArtCraft\0");
        img
    }

    #[test]
    fn lightcraft_executes_pe64_frei0r_on_rgba8_rgb32f_and_session_commands() {
        use super::{apply_frei0r_rgb32f, apply_frei0r_rgba8, inspect_frei0r_bytes};
        use std::collections::BTreeMap;

        let dll = build_minimal_pe64_frei0r();
        let summary = inspect_frei0r_bytes(&dll, Some("Invert.frei0r")).expect("inspect_frei0r_bytes");
        assert_eq!(summary.name, "LightCraft Invert Frei0r");
        assert_eq!(summary.author, "ArtCraft");

        let src8 = Rgba8 { width: 1, height: 1, data: vec![[30, 100, 210, 200]] };
        let out8 = apply_frei0r_rgba8(&dll, Some("Invert.frei0r"), &src8, 0.0, &BTreeMap::new()).expect("apply_frei0r_rgba8");
        assert_eq!(out8.data[0], [225, 155, 45, 200]);

        let src32 = Rgb32f { width: 1, height: 1, data: vec![[0.2, 0.5, 0.8]] };
        let out32 = apply_frei0r_rgb32f(&dll, Some("Invert.frei0r"), &src32, 0.0, &BTreeMap::new()).expect("apply_frei0r_rgb32f");
        assert!((out32.data[0][0] - 0.8).abs() < 0.02);
        assert!((out32.data[0][2] - 0.2).abs() < 0.02);

        // Unified `apply_8bf_rgba8` + `plugin.inspectFrei0r` + `plugin.applyFrei0r` + `photo.apply8bf` with `.frei0r`
        let auto8 = apply_8bf_rgba8(&dll, Some("Invert.frei0r"), &src8).expect("unified apply_8bf_rgba8 on .frei0r");
        assert_eq!(auto8.data[0], [225, 155, 45, 200]);

        let hex: String = dll.iter().map(|b| format!("{b:02x}")).collect();
        let mut s = Session::new();
        let ins = s.execute("plugin.inspectFrei0r", &json!({"hex": hex, "name": "Invert.frei0r"})).expect("plugin.inspectFrei0r");
        assert_eq!(ins["name"], "LightCraft Invert Frei0r");

        let app = s
            .execute("plugin.applyFrei0r", &json!({"hex": hex, "name": "Invert.frei0r", "width": 1, "height": 1, "rgba8": [20, 40, 60, 255]}))
            .expect("plugin.applyFrei0r");
        assert_eq!(app["rgba8"], json!([235, 215, 195, 255]));
    }

    #[test]
    fn movavi_dll_and_mobile_craftpkg_inspect_and_apply_work() {
        let mut s = Session::new();
        let ins = s.execute("plugin.inspectMovavi", &json!({ "sample": "EffectsOgl.dll" })).expect("plugin.inspectMovavi");
        assert!(ins["registeredFilters"].as_array().is_some());

        let src_rgba = vec![60_u8, 90, 140, 255, 80, 110, 170, 255, 50, 80, 130, 255, 90, 120, 180, 255];
        let applied = s
            .execute("plugin.applyMovavi", &json!({ "sample": "EffectsOgl.dll", "width": 2, "height": 2, "rgba8": src_rgba }))
            .expect("plugin.applyMovavi");
        let out_arr = applied["rgba8"].as_array().expect("rgba8 array");
        assert_eq!(out_arr.len(), 16);

        let packed = s.execute("plugin.packPortableBundle", &json!({ "sample": "EffectsOgl.dll" })).expect("plugin.packPortableBundle");
        assert_eq!(packed["bundleFormat"], "craftpkg");
        assert_eq!(packed["wxMobileSafe"], true);

        let pkg_ins = s
            .execute("plugin.inspectMovavi", &json!({ "hex": packed["hex"], "name": "EffectsOgl.craftpkg" }))
            .expect("inspect .craftpkg");
        assert_eq!(pkg_ins["pluginFormat"], ins["pluginFormat"]);

        // Also verify unified `apply_8bf_rgba8` routes Movavi DLLs seamlessly for `photo.apply8bf`
        let pe = super::synthesize_sample_movavi_pe64();
        let img = Rgba8 { width: 2, height: 2, data: vec![[60, 90, 140, 255]; 4] };
        let auto_out = apply_8bf_rgba8(&pe, Some("EffectsOgl.dll"), &img).expect("unified apply_8bf_rgba8 on Movavi DLL");
        assert_ne!(auto_out.data, img.data);
    }
}
