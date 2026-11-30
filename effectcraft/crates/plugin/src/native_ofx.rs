//! Cross-platform OpenFX 1.4 (`.ofx` / `.ofx.bundle` / `.so`) C++ binary effect adapter
//! implementing [`effectcraft_effects::plugin::EffectPlugin`].

use std::collections::HashSet;
use std::path::Path;

use effectcraft_effects::plugin::{EffectPlugin, PLUGIN_API_VERSION, PluginFrame, PluginHost, PluginManifest, PluginParam, PluginParamKind, PluginParams};

use crate::native_vm::{CompanionLibrary, Limits, OfxHostRuntime, OfxParamSpec, OfxPluginSummary, RgbaFrame};

/// Sandboxed, zero-JIT OpenFX 1.4 (`.ofx` / `.ofx.bundle`) C++ binary effect plug-in.
pub struct NativeOfxPlugin {
    manifest: PluginManifest,
    source: String,
    host: OfxHostRuntime,
    param_bindings: Vec<(String, usize)>,
}

impl NativeOfxPlugin {
    /// Loads and probes a 64-bit PE32+, Mach-O / Universal, or ELF64 OpenFX C++ binary plug-in.
    pub fn new(bytes: &[u8], file_hint: Option<&str>) -> Result<Self, String> {
        Self::new_with_companions(bytes, Vec::new(), file_hint)
    }

    /// Loads an OpenFX C++ binary plug-in together with explicit companion `.dll`/`.dylib`/`.so` modules.
    pub fn new_with_companions(bytes: &[u8], companions: Vec<CompanionLibrary>, file_hint: Option<&str>) -> Result<Self, String> {
        let host = OfxHostRuntime::from_bytes_with_companions(bytes.to_vec(), companions, file_hint, Limits::default()).map_err(|e| e.to_string())?;
        let summary = host.summary();
        let source = file_hint.unwrap_or("native-ofx").to_string();
        let manifest = build_ofx_manifest(summary, file_hint)?;
        let param_bindings = summary.params.iter().zip(manifest.params.iter()).map(|(sp, mp)| (sp.name.clone(), mp.kind.width())).collect();
        Ok(Self { manifest, source, host, param_bindings })
    }

    /// Static + `Describe` summary discovered from the OpenFX binary.
    pub fn summary(&self) -> &OfxPluginSummary {
        self.host.summary()
    }

    fn extract_param_overrides(&self, flat: &[f64]) -> Vec<(String, Vec<f64>)> {
        let mut out = Vec::with_capacity(self.param_bindings.len());
        let mut cursor = 0usize;
        for (raw_name, width) in &self.param_bindings {
            if *width == 0 {
                continue;
            }
            if let Some(slice) = flat.get(cursor..cursor + *width) {
                let vals = slice.iter().map(|&v| if v.is_finite() { v } else { 0.0 }).collect();
                out.push((raw_name.clone(), vals));
            }
            cursor = cursor.saturating_add(*width);
        }
        out
    }

    fn render_at(&self, frame: &mut PluginFrame, params: &PluginParams, time: f64, fps: f64) -> Result<(), String> {
        if frame.width == 0 || frame.height == 0 || frame.pixels.is_empty() {
            return Ok(());
        }
        let unpre = unpremultiply_pixels(frame.pixels);
        let rgba_in = RgbaFrame::new(frame.width, frame.height, unpre).map_err(|e| e.to_string())?;
        let overrides = self.extract_param_overrides(params.flat);
        let safe_fps = if fps.is_finite() && fps > 0.0 { fps } else { 30.0 };
        let safe_time = if time.is_finite() { time } else { 0.0 };
        let out = self.host.render(&rgba_in, &overrides, safe_time * safe_fps).map_err(|e| e.to_string())?;
        premultiply_into_pixels(frame.pixels, &out.pixels);
        Ok(())
    }
}

impl EffectPlugin for NativeOfxPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn source(&self) -> String {
        self.source.clone()
    }

    fn render(&self, frame: &mut PluginFrame, params: &PluginParams, time: f64) -> Result<(), String> {
        self.render_at(frame, params, time, 30.0)
    }

    fn render_v2(&self, frame: &mut PluginFrame, params: &PluginParams, time: f64, host: &dyn PluginHost) -> Result<(), String> {
        self.render_at(frame, params, time, host.frame_rate())
    }
}

fn build_ofx_manifest(summary: &OfxPluginSummary, file_hint: Option<&str>) -> Result<PluginManifest, String> {
    let hint_stem =
        file_hint.and_then(|s| Path::new(s).file_stem()).map(|st| st.to_string_lossy().to_string()).filter(|st| !st.trim().is_empty() && st != "preview");
    let raw_id = if !summary.plugin_identifier.trim().is_empty() && summary.plugin_identifier != "ofx.plugin" {
        summary.plugin_identifier.trim()
    } else {
        hint_stem.as_deref().unwrap_or("plugin")
    };
    let id = normalize_ofx_id(raw_id);
    let id_tail = summary
        .plugin_identifier
        .rsplit(['.', ':', '/'])
        .find(|seg| !seg.trim().is_empty() && !seg.eq_ignore_ascii_case("ofx") && !seg.eq_ignore_ascii_case("plugin"))
        .map(str::to_string);
    let name = hint_stem.or(id_tail).unwrap_or_else(|| "OpenFX Plug-in".to_string());
    let version = if summary.version_major != 0 || summary.version_minor != 0 {
        format!("{}.{}", summary.version_major, summary.version_minor)
    } else {
        "1.0".to_string()
    };
    let mut seen = HashSet::new();
    let params = summary.params.iter().enumerate().map(|(idx, sp)| ofx_spec_to_manifest_param(sp, idx, &mut seen)).collect();
    let manifest = PluginManifest {
        api: PLUGIN_API_VERSION,
        id,
        name,
        category: "OpenFX C++ Plug-ins".to_string(),
        version,
        author: String::new(),
        description: format!("{} ({:?}/{:?})", summary.plugin_identifier, summary.arch, summary.guest_os),
        params,
    };
    manifest.validate()?;
    Ok(manifest)
}

fn normalize_ofx_id(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    let mut prev_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            slug.push(ch);
            prev_sep = false;
        } else if !prev_sep {
            slug.push('_');
            prev_sep = true;
        }
    }
    let trimmed = slug.trim_matches(['_', '.', '-']);
    let body = if trimmed.is_empty() { "plugin" } else { trimmed };
    if body.starts_with("ofx.") { body.to_string() } else { format!("ofx.{body}") }
}

fn sanitize_ofx_param_id(name: &str, index: usize, seen: &mut HashSet<String>) -> String {
    let mut base = String::new();
    let mut prev_under = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            base.push(ch.to_ascii_lowercase());
            prev_under = false;
        } else if !prev_under && !base.is_empty() {
            base.push('_');
            prev_under = true;
        }
    }
    let trimmed = base.trim_matches('_');
    let candidate =
        if trimmed.is_empty() || trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) { format!("param_{}", index + 1) } else { trimmed.to_string() };
    if seen.insert(candidate.clone()) {
        return candidate;
    }
    let unique = format!("{candidate}_{}", index + 1);
    seen.insert(unique.clone());
    unique
}

fn clean_f64(val: f64, fallback: f64) -> f64 {
    if val.is_finite() { val } else { fallback }
}

fn norm_fraction(val: f64) -> f64 {
    if val.is_finite() && (0.0..=1.0).contains(&val) { val } else { 0.5 }
}

fn ofx_spec_to_manifest_param(spec: &OfxParamSpec, idx: usize, seen: &mut HashSet<String>) -> PluginParam {
    let id = sanitize_ofx_param_id(&spec.name, idx, seen);
    let name = if spec.name.trim().is_empty() { format!("Param {}", idx + 1) } else { spec.name.clone() };
    let def0 = spec.default_values.first().copied().unwrap_or(1.0);
    let kind = match spec.param_type.as_str() {
        "OfxParamTypeBoolean" => PluginParamKind::Checkbox { default: clean_f64(def0, 0.0) != 0.0 },
        "OfxParamTypeChoice" => {
            let options: Vec<String> = (1..=8).map(|i| format!("Option {i}")).collect();
            PluginParamKind::Popup { options, default: (clean_f64(def0, 0.0).max(0.0) as u32).min(7) }
        }
        "OfxParamTypeInteger" => {
            let d = clean_f64(def0, 0.0).round();
            PluginParamKind::Slider {
                default: d,
                min: d.min(-1000.0),
                max: d.max(1000.0),
                slider_min: Some(d.min(0.0)),
                slider_max: Some(d.max(100.0)),
                decimals: 0,
                integer: true,
            }
        }
        "OfxParamTypeRGB" | "OfxParamTypeRGBA" => {
            let r = clean_f64(def0, 1.0).clamp(0.0, 1.0);
            let g = clean_f64(spec.default_values.get(1).copied().unwrap_or(r), 1.0).clamp(0.0, 1.0);
            let b = clean_f64(spec.default_values.get(2).copied().unwrap_or(r), 1.0).clamp(0.0, 1.0);
            let a = clean_f64(spec.default_values.get(3).copied().unwrap_or(1.0), 1.0).clamp(0.0, 1.0);
            PluginParamKind::Color { default: [r, g, b, a] }
        }
        "OfxParamTypeDouble2D" | "OfxParamTypeInteger2D" => {
            let x = norm_fraction(spec.default_values.first().copied().unwrap_or(0.5));
            let y = norm_fraction(spec.default_values.get(1).copied().unwrap_or(0.5));
            PluginParamKind::Point { default: [x, y] }
        }
        "OfxParamTypeDouble3D" | "OfxParamTypeInteger3D" => {
            let x = clean_f64(spec.default_values.first().copied().unwrap_or(0.0), 0.0);
            let y = clean_f64(spec.default_values.get(1).copied().unwrap_or(0.0), 0.0);
            let z = clean_f64(spec.default_values.get(2).copied().unwrap_or(0.0), 0.0);
            PluginParamKind::Point3 { default: [x, y, z] }
        }
        _ => {
            let d = clean_f64(def0, 1.0);
            PluginParamKind::Slider {
                default: d,
                min: d.min(-1000.0),
                max: d.max(1000.0),
                slider_min: Some(d.min(0.0)),
                slider_max: Some(d.max(10.0)),
                decimals: 2,
                integer: false,
            }
        }
    };
    PluginParam { id, name, group: String::new(), kind }
}

fn unpremultiply_pixels(pixels: &[[f32; 4]]) -> Vec<[f32; 4]> {
    let mut out = Vec::with_capacity(pixels.len());
    for px in pixels {
        let a = if px[3].is_finite() { px[3].clamp(0.0, 1.0) } else { 0.0 };
        if a > 1e-6 {
            let r = if px[0].is_finite() { px[0] / a } else { 0.0 };
            let g = if px[1].is_finite() { px[1] / a } else { 0.0 };
            let b = if px[2].is_finite() { px[2] / a } else { 0.0 };
            out.push([r, g, b, a]);
        } else {
            out.push([0.0, 0.0, 0.0, 0.0]);
        }
    }
    out
}

fn premultiply_into_pixels(dst: &mut [[f32; 4]], src: &[[f32; 4]]) {
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        let a = if s[3].is_finite() { s[3].clamp(0.0, 1.0) } else { 0.0 };
        let r = if s[0].is_finite() { s[0] } else { 0.0 };
        let g = if s[1].is_finite() { s[1] } else { 0.0 };
        let b = if s[2].is_finite() { s[2] } else { 0.0 };
        *d = [r * a, g * a, b * a, a];
    }
}
