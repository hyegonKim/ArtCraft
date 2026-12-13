//! # effectcraft-plugin (L3)
//!
//! Loads **WebAssembly effect plug-ins** (WebAssembly ABI v1 and v2, see `docs/plugins.md`) AND
//! **cross-platform C++ Adobe After Effects `.aex` / Premiere Pro `.prm` / OpenFX `.ofx` /
//! Mach-O `.plugin` / ELF64 `.so` binary plug-ins** (`x86_64` & `AArch64` across `PE32+`,
//! `Mach-O`/Universal, and `ELF64`, zero-JIT, with multi-DLL companion linking) into the effect
//! registry ([`effectcraft_effects::plugin`]).
//!
//! A WebAssembly plug-in is a `.wasm` (or `.wat`) module with no imports that exports:
//!
//! | export | signature | |
//! |---|---|---|
//! | `memory` | memory | linear memory shared with the host |
//! | `ec_api_version` | `() -> i32` | 1 for ABI 1, 2 for ABI 2 (neighbouring frames) |
//! | `ec_manifest_ptr`, `ec_manifest_len` | `() -> i32` | a UTF-8 JSON [`PluginManifest`] in memory |
//! | `ec_alloc` | `(bytes: i32) -> i32` | a buffer of at least `bytes` bytes, 8-byte aligned; it may reuse the previous one |
//! | `ec_render` (ABI 1) | `(pixels: i32, width: i32, height: i32, params: i32, nparams: i32, time: f64, scale: f64) -> i32` | process the pixels in place; 0 = ok |
//! | `ec_render2` (ABI 2) | `ec_render`'s arguments, then `prev: i32, prev_time: f64, next: i32, next_time: f64, flags: i32` | the same, with the neighbouring frames; 0 = ok |
//!
//! Native C++ `.aex` / `.prm` / `.plugin` binaries execute inside [`native_vm`], a pure-Rust,
//! memory-safe, zero-JIT (`W^X` compliant) `x86_64` + `AArch64` user-mode VM compiled
//! unconditionally on every target including `wasm32-unknown-unknown`.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::sync::Arc;

use effectcraft_effects::EffectSpec;
pub use effectcraft_effects::plugin::{
    EffectPlugin, MIN_WASM_API_VERSION, PLUGIN_API_VERSION, PluginFrame, PluginImage, PluginManifest, PluginParamKind, PluginParams, WASM_API_VERSION,
    register_plugin,
};

pub mod native_ae;
pub mod native_frei0r;
pub mod native_ofx;
pub mod native_vapoursynth;
pub mod native_vm;
#[cfg(feature = "wasm")]
mod wasm;

pub use native_ae::NativeAePrmPlugin;
pub use native_frei0r::NativeFrei0rPlugin;
pub use native_ofx::NativeOfxPlugin;
pub use native_vapoursynth::NativeVapourSynthPlugin;
pub use native_vm::{AudioDllHost, AudioDllSummary, Frei0rHost, Frei0rParamSpec, Frei0rPluginSummary, SynthFilterSpec, VideoExtDllHost, VideoExtDllSummary};

/// Error message returned when loading or validating an effect plug-in fails.
pub type PluginLoadError = String;

/// Whether this build can load WebAssembly plug-ins.
pub fn wasm_available() -> bool {
    cfg!(feature = "wasm")
}

/// Whether `bytes` (or `file_hint`) identifies a compiled PE32+, Mach-O / Universal, ELF64,
/// macOS CFBundle directory, or `.craftpkg`/`.zip` portable binary plug-in.
pub fn is_native_plugin_binary(bytes: &[u8], file_hint: Option<&str>) -> bool {
    if bytes.starts_with(b"MZ") || native_vm::is_zip_archive(bytes) {
        return true;
    }
    if bytes.len() >= 4 {
        let le = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let be = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if matches!(le, 0xFEED_FACF | 0xFEED_FACE) || matches!(be, 0xCAFE_BABE | 0xCAFE_BABF) {
            return true;
        }
    }
    if native_vm::elf::is_elf64(bytes) {
        return true;
    }
    if let Some(hint) = file_hint {
        let lower = hint.trim().to_ascii_lowercase();
        if !bytes.starts_with(b"\0asm")
            && !bytes.starts_with(b"(module")
            && (lower.ends_with(".aex")
                || lower.ends_with(".prm")
                || lower.ends_with(".ofx")
                || lower.ends_with(".ofx.bundle")
                || lower.ends_with(".frei0r")
                || lower.ends_with(".ladspa")
                || lower.ends_with(".vpydll")
                || lower.ends_with(".plugin")
                || lower.ends_with(".bundle")
                || lower.ends_with(".craftpkg")
                || lower.ends_with(".zip")
                || lower.ends_with(".dll")
                || lower.ends_with(".dylib")
                || lower.ends_with(".so"))
        {
            return true;
        }
    }
    false
}

/// Whether `bytes` (or `file_hint`) identifies a Frei0r 1.x (`f0r_get_plugin_info`) C/C++ binary plug-in.
pub fn is_frei0r_binary(bytes: &[u8], file_hint: Option<&str>) -> bool {
    if let Ok(desc) = native_vm::inspect_plugin_binary(bytes, file_hint) {
        if desc.plugin_format == native_vm::PluginFormat::Frei0r
            || desc.exported_symbols.iter().any(|s| s == "f0r_get_plugin_info" || s == "_f0r_get_plugin_info")
        {
            return true;
        }
        return false;
    }
    file_hint.is_some_and(|hint| {
        let lower = hint.trim().to_ascii_lowercase();
        lower.ends_with(".frei0r") || lower.contains("frei0r")
    })
}

/// Whether `bytes` (or `file_hint`) identifies an OpenFX (`.ofx` / `OfxGetPlugin`) C++ binary plug-in.
pub fn is_openfx_binary(bytes: &[u8], file_hint: Option<&str>) -> bool {
    if let Ok(desc) = native_vm::inspect_plugin_binary(bytes, file_hint) {
        if desc.plugin_format == native_vm::PluginFormat::OpenFx || desc.exported_symbols.iter().any(|s| s == "OfxGetPlugin" || s == "_OfxGetPlugin") {
            return true;
        }
        return false;
    }
    if let Some(hint) = file_hint {
        let lower = hint.trim().to_ascii_lowercase();
        if lower.ends_with(".ofx") || lower.contains(".ofx.bundle") {
            return true;
        }
    }
    false
}

/// Whether `bytes` (or `file_hint`) identifies a VapourSynth R4 (`VapourSynthPluginInit2`) or
/// Movavi C++ video filter module (`MovaviModule`, including `.craftpkg` portable bundles).
pub fn is_vapoursynth_binary(bytes: &[u8], file_hint: Option<&str>) -> bool {
    if let Ok(desc) = native_vm::inspect_plugin_binary(bytes, file_hint) {
        return matches!(desc.plugin_format, native_vm::PluginFormat::VapourSynth | native_vm::PluginFormat::MovaviModule)
            || desc.exported_symbols.iter().any(|s| s == "VapourSynthPluginInit2" || s == "_VapourSynthPluginInit2");
    }
    file_hint.is_some_and(|hint| {
        let lower = hint.trim().to_ascii_lowercase();
        lower.ends_with(".vpydll") || lower.contains("vapoursynth") || lower.contains("movavi") || lower.contains("effectsogl")
    })
}

/// Inspects a VapourSynth R4 (`VapourSynthPluginInit2`), AviSynth+ (`AvisynthPluginInit3`), or
/// Movavi C++ binary module (`MovaviModule`) inside the zero-JIT VM.
pub fn inspect_video_ext_dll(bytes: &[u8], file_hint: Option<&str>) -> Result<VideoExtDllSummary, PluginLoadError> {
    let host = VideoExtDllHost::from_bytes(bytes.to_vec(), file_hint, native_vm::Limits::default()).map_err(|e| e.to_string())?;
    Ok(host.summary().clone())
}

/// Executes a registered VapourSynth R4 (`VapourSynthPluginInit2` / `VSAPI` v4 `createVideoFilter`)
/// planar filter on straight RGBA `f32` pixels (`width × height`) inside the zero-JIT VM.
pub fn render_vapoursynth_dll(
    bytes: &[u8],
    file_hint: Option<&str>,
    filter_name: Option<&str>,
    (width, height): (u32, u32),
    pixels: &[[f32; 4]],
    frame_index: i32,
    param_values: &std::collections::BTreeMap<String, f64>,
) -> Result<Vec<[f32; 4]>, PluginLoadError> {
    let host = VideoExtDllHost::from_bytes(bytes.to_vec(), file_hint, native_vm::Limits::default()).map_err(|e| e.to_string())?;
    let rgba_in = native_vm::RgbaFrame::new(width, height, pixels.to_vec()).map_err(|e| e.to_string())?;
    let out = host.render_filter(filter_name, &rgba_in, frame_index, param_values).map_err(|e| e.to_string())?;
    Ok(out.pixels)
}

/// Inspects a C/C++ `.clap`, `.vst3`, `LADSPA` (`ladspa_descriptor`), or Audition `.amio` audio DLL.
pub fn inspect_audio_dll(bytes: &[u8], file_hint: Option<&str>) -> Result<AudioDllSummary, PluginLoadError> {
    let host = AudioDllHost::from_bytes(bytes.to_vec(), file_hint, native_vm::Limits::default()).map_err(|e| e.to_string())?;
    Ok(host.summary().clone())
}

/// Processes planar `f32` audio channels (`[channel][frame]`) through a `.clap`, `.vst3`,
/// `LADSPA` (`ladspa_descriptor`), or `.amio` C/C++ audio DLL inside the zero-JIT VM.
pub fn process_audio_dll(bytes: &[u8], file_hint: Option<&str>, inputs: &[Vec<f32>], sample_rate: f64) -> Result<Vec<Vec<f32>>, PluginLoadError> {
    let sr = if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 };
    let host = AudioDllHost::from_bytes(bytes.to_vec(), file_hint, native_vm::Limits::default()).map_err(|e| e.to_string())?;
    let mut outputs = host.process_f32(inputs, sr).map_err(|e| e.to_string())?;
    for chan in &mut outputs {
        for sample in chan.iter_mut() {
            if !sample.is_finite() {
                *sample = 0.0;
            }
        }
    }
    Ok(outputs)
}

/// Load and register a compiled 64-bit PE32+ (`.aex`, `.prm`, `.ofx`, `.frei0r`), Mach-O / Universal
/// (`.plugin`, `.bundle`, `.ofx`), or ELF64 (`.so`, `.ofx`, `.frei0r`) C/C++ binary plug-in into the
/// effect registry. Works on all targets including `wasm32`.
pub fn load_native_binary(bytes: &[u8], file_hint: Option<&str>) -> Result<&'static EffectSpec, PluginLoadError> {
    if is_frei0r_binary(bytes, file_hint) {
        let plugin = NativeFrei0rPlugin::new(bytes, file_hint)?;
        register_plugin(Arc::new(plugin))
    } else if is_vapoursynth_binary(bytes, file_hint) {
        let plugin = NativeVapourSynthPlugin::new(bytes, file_hint)?;
        register_plugin(Arc::new(plugin))
    } else if is_openfx_binary(bytes, file_hint) {
        let plugin = NativeOfxPlugin::new(bytes, file_hint)?;
        register_plugin(Arc::new(plugin))
    } else {
        let plugin = NativeAePrmPlugin::new(bytes, file_hint)?;
        register_plugin(Arc::new(plugin))
    }
}

/// Load and register a WebAssembly plug-in (`bytes` = a `.wasm` binary or `.wat` text;
/// `source` = where it came from, for listings). Returns the registered effect.
pub fn load_wasm(bytes: &[u8], source: &str) -> Result<&'static EffectSpec, PluginLoadError> {
    #[cfg(feature = "wasm")]
    {
        let p = wasm::WasmPlugin::new(bytes, source)?;
        register_plugin(Arc::new(p))
    }
    #[cfg(not(feature = "wasm"))]
    {
        let _ = (bytes, source);
        Err("WebAssembly plug-ins are not available in this build".into())
    }
}

/// Auto-detects binary magic (`\0asm` / `.wat` -> [`load_wasm`], PE32+ `MZ`, Mach-O/Fat
/// `0xFEEDFACF`/`0xCAFEBABE`, or ELF64 `\x7FELF` -> [`load_native_binary`]) and registers the
/// effect plug-in.
pub fn load_plugin(bytes: &[u8], source: &str) -> Result<&'static EffectSpec, PluginLoadError> {
    if is_native_plugin_binary(bytes, Some(source)) { load_native_binary(bytes, Some(source)) } else { load_wasm(bytes, source) }
}

/// Alias for [`load_plugin`] accepting in-memory plug-in bytes (`.wasm`, `.aex`, `.prm`, `.ofx`, `.plugin`, `.so`).
pub fn load_plugin_bytes(bytes: &[u8], source: &str) -> Result<&'static EffectSpec, PluginLoadError> {
    load_plugin(bytes, source)
}

/// Reads a bounded plug-in file from disk (including auto-discovery of companion `.dll`/`.dylib`/`.so`
/// libraries in the same directory or bundle) and registers it in the effect registry.
pub fn load_plugin_file(path: &std::path::Path) -> Result<&'static EffectSpec, PluginLoadError> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let limits = native_vm::Limits::default();
        let meta = std::fs::metadata(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        if meta.is_dir() {
            let pkg = native_vm::load_plugin_package_from_path(path, limits).map_err(|e| e.to_string())?;
            let packed = native_vm::pack_portable_plugin_bundle(&pkg.primary_name, &pkg.primary_bytes, &pkg.companions, &pkg.extra_rsrc_blobs);
            return load_plugin(&packed, &path.to_string_lossy());
        }
        if !meta.is_file() {
            return Err(format!("`{}` is not a file or bundle directory", path.display()));
        }
        if meta.len() > limits.max_binary_bytes as u64 {
            return Err(format!("`{}` exceeds {} byte limit", path.display(), limits.max_binary_bytes));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        load_plugin(&bytes, &path.to_string_lossy())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err("filesystem plug-in loading is unavailable on wasm32".into())
    }
}

/// [`load_plugin`] for the engine's plug-in loader hook: `{id, name, category, version, api, params}`.
pub fn loader(bytes: &[u8], source: &str) -> Result<serde_json::Value, String> {
    let spec = load_plugin(bytes, source)?;
    let m = effectcraft_effects::plugin::plugin(spec.id).map(|p| p.manifest().clone());
    Ok(serde_json::json!({
        "id": spec.id,
        "name": spec.name,
        "category": spec.category,
        "version": m.as_ref().map(|m| m.version.clone()).unwrap_or_default(),
        "api": m.as_ref().map(|m| m.api).unwrap_or(PLUGIN_API_VERSION),
        "params": spec.params.len(),
    }))
}

/// Returns the plug-in loader function pointer (available on all targets, including `wasm32` and
/// `cfg(not(feature = "wasm"))`).
pub fn plugin_loader() -> fn(&[u8], &str) -> Result<serde_json::Value, String> {
    loader
}

fn preview_effect_plugin(
    p: &dyn EffectPlugin,
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
    times: &[f64],
) -> Result<(serde_json::Value, Vec<Vec<[f32; 4]>>), String> {
    let m = p.manifest();
    let mut flat = Vec::with_capacity(m.flat_len());
    for param in &m.params {
        match &param.kind {
            PluginParamKind::Slider { default, .. } | PluginParamKind::Angle { default } => flat.push(*default),
            PluginParamKind::Checkbox { default } => flat.push(if *default { 1.0 } else { 0.0 }),
            PluginParamKind::Popup { default, .. } => flat.push(*default as f64),
            // Points default to fractions of the layer: the frame is the layer.
            PluginParamKind::Point { default } => flat.extend([default[0] * f64::from(width), default[1] * f64::from(height)]),
            PluginParamKind::Color { default } => flat.extend(default.iter().copied()),
            PluginParamKind::Point3 { default } => flat.extend(default.iter().copied()),
            PluginParamKind::Layer => flat.push(-1.0),
            PluginParamKind::Text { .. } | PluginParamKind::Hidden { .. } => {}
        }
    }
    let params = PluginParams { manifest: m, flat: &flat, texts: &[] };
    let mut frames = Vec::with_capacity(times.len());
    for &t in times {
        let mut px = pixels.to_vec();
        let mut frame = PluginFrame { width, height, pixels: &mut px, scale: 1.0, origin: [0.0; 2], layer_size: [f64::from(width), f64::from(height)] };
        p.render(&mut frame, &params, t)?;
        frames.push(px);
    }
    let manifest = serde_json::to_value(m).map_err(|e| e.to_string())?;
    Ok((manifest, frames))
}

/// Render a module's effect without registering it (the Plug-in Library's preview): default
/// parameters, `pixels` (premultiplied RGBA, `width × height`) at each of `times` (seconds).
/// Returns the manifest as JSON and one frame per time.
pub fn preview(bytes: &[u8], width: u32, height: u32, pixels: &[[f32; 4]], times: &[f64]) -> Result<(serde_json::Value, Vec<Vec<[f32; 4]>>), String> {
    if is_native_plugin_binary(bytes, None) {
        if is_frei0r_binary(bytes, None) {
            let p = NativeFrei0rPlugin::new(bytes, Some("preview.frei0r"))?;
            return preview_effect_plugin(&p, width, height, pixels, times);
        }
        if is_vapoursynth_binary(bytes, None) {
            let p = NativeVapourSynthPlugin::new(bytes, Some("preview.vpydll"))?;
            return preview_effect_plugin(&p, width, height, pixels, times);
        }
        if is_openfx_binary(bytes, None) {
            let p = NativeOfxPlugin::new(bytes, Some("preview.ofx"))?;
            return preview_effect_plugin(&p, width, height, pixels, times);
        }
        let p = NativeAePrmPlugin::new(bytes, Some("preview.aex"))?;
        return preview_effect_plugin(&p, width, height, pixels, times);
    }
    #[cfg(feature = "wasm")]
    {
        let p = wasm::WasmPlugin::new(bytes, "preview")?;
        preview_effect_plugin(&p, width, height, pixels, times)
    }
    #[cfg(not(feature = "wasm"))]
    {
        let _ = (width, height, pixels, times);
        Err("WebAssembly plug-ins are not available in this build".into())
    }
}

/// Returns the plug-in previewer function pointer (available on all targets).
pub fn plugin_previewer() -> fn(&[u8], u32, u32, &[[f32; 4]], &[f64]) -> Result<(serde_json::Value, Vec<Vec<[f32; 4]>>), String> {
    preview
}

#[cfg(test)]
mod native_tests;
// Two attributes, so clippy sees `cfg(test)` and treats the module as test code.
#[cfg(test)]
#[cfg(feature = "wasm")]
mod tests;
