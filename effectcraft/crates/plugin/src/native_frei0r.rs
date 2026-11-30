//! Cross-platform Frei0r 1.x (`f0r_init` / `f0r_update` / `f0r_update2`) C/C++ binary video
//! filter & transition adapter implementing [`effectcraft_effects::plugin::EffectPlugin`].

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use effectcraft_effects::plugin::{EffectPlugin, PLUGIN_API_VERSION, PluginFrame, PluginHost, PluginManifest, PluginParam, PluginParamKind, PluginParams};

use crate::native_vm::host_frei0r::{F0R_PARAM_BOOL, F0R_PARAM_COLOR, F0R_PARAM_DOUBLE, F0R_PARAM_POSITION, F0R_PLUGIN_TYPE_MIXER2, F0R_PLUGIN_TYPE_MIXER3};
use crate::native_vm::{CompanionLibrary, Frei0rHost, Frei0rParamSpec, Frei0rPluginSummary, Limits, RgbaFrame};

/// Sandboxed, zero-JIT Frei0r 1.x C/C++ binary video filter & transition plug-in.
pub struct NativeFrei0rPlugin {
    manifest: PluginManifest,
    source: String,
    host: Frei0rHost,
    param_bindings: Vec<(String, i32, usize)>,
}

impl NativeFrei0rPlugin {
    /// Loads and probes a 64-bit PE32+, Mach-O / Universal, or ELF64 Frei0r 1.x C/C++ binary plug-in.
    pub fn new(bytes: &[u8], file_hint: Option<&str>) -> Result<Self, String> {
        Self::new_with_companions(bytes, Vec::new(), file_hint)
    }

    /// Loads a Frei0r C/C++ binary plug-in together with explicit companion `.dll`/`.dylib`/`.so` modules.
    pub fn new_with_companions(bytes: &[u8], companions: Vec<CompanionLibrary>, file_hint: Option<&str>) -> Result<Self, String> {
        let host = Frei0rHost::from_bytes_with_companions(bytes.to_vec(), companions, file_hint, Limits::default()).map_err(|e| e.to_string())?;
        let summary = host.summary();
        let source = file_hint.unwrap_or("native-frei0r").to_string();
        let manifest = build_frei0r_manifest(summary, file_hint)?;
        let param_bindings = summary.params.iter().zip(manifest.params.iter()).map(|(sp, mp)| (sp.name.clone(), sp.param_type, mp.kind.width())).collect();
        Ok(Self { manifest, source, host, param_bindings })
    }

    /// Discovered Frei0r 1.x plugin metadata (`f0r_get_plugin_info` + `f0r_get_param_info`).
    pub fn summary(&self) -> &Frei0rPluginSummary {
        self.host.summary()
    }

    /// Renders a two-input Frei0r transition (`F0R_PLUGIN_TYPE_MIXER2` / `f0r_update2`) on premultiplied RGBA pixels.
    pub fn render_transition(
        &self,
        width: u32,
        height: u32,
        pixels_a: &[[f32; 4]],
        pixels_b: &[[f32; 4]],
        time: f64,
        param_values: &BTreeMap<String, f64>,
    ) -> Result<Vec<[f32; 4]>, String> {
        let unpre_a = unpremultiply_pixels(pixels_a);
        let unpre_b = unpremultiply_pixels(pixels_b);
        let rgba_a = RgbaFrame::new(width, height, unpre_a).map_err(|e| e.to_string())?;
        let rgba_b = RgbaFrame::new(width, height, unpre_b).map_err(|e| e.to_string())?;
        let safe_time = if time.is_finite() { time.max(0.0) } else { 0.0 };
        let out = self.host.render_transition(&rgba_a, &rgba_b, safe_time, param_values).map_err(|e| e.to_string())?;
        let mut dst = vec![[0.0; 4]; out.pixels.len()];
        premultiply_into_pixels(&mut dst, &out.pixels);
        Ok(dst)
    }

    fn extract_param_map(&self, flat: &[f64], width: u32) -> BTreeMap<String, f64> {
        let mut out = BTreeMap::new();
        let mut cursor = 0usize;
        let w_scale = f64::from(width.max(1));
        for (raw_name, ptype, slot_w) in &self.param_bindings {
            if *slot_w == 0 {
                continue;
            }
            if let Some(slice) = flat.get(cursor..cursor + *slot_w)
                && let Some(&v0) = slice.first()
                && v0.is_finite()
            {
                let norm = if *ptype == F0R_PARAM_POSITION && v0 > 1.0 { (v0 / w_scale).clamp(0.0, 1.0) } else { v0 };
                out.insert(raw_name.clone(), norm);
            }
            cursor = cursor.saturating_add(*slot_w);
        }
        out
    }

    fn render_at(&self, frame: &mut PluginFrame, params: &PluginParams, time: f64) -> Result<(), String> {
        if frame.width == 0 || frame.height == 0 || frame.pixels.is_empty() {
            return Ok(());
        }
        let unpre = unpremultiply_pixels(frame.pixels);
        let rgba_in = RgbaFrame::new(frame.width, frame.height, unpre).map_err(|e| e.to_string())?;
        let param_map = self.extract_param_map(params.flat, frame.width);
        let safe_time = if time.is_finite() { time.max(0.0) } else { 0.0 };
        let out = self.host.render_filter(&rgba_in, safe_time, &param_map).map_err(|e| e.to_string())?;
        premultiply_into_pixels(frame.pixels, &out.pixels);
        Ok(())
    }
}

impl EffectPlugin for NativeFrei0rPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn source(&self) -> String {
        self.source.clone()
    }

    fn render(&self, frame: &mut PluginFrame, params: &PluginParams, time: f64) -> Result<(), String> {
        self.render_at(frame, params, time)
    }

    fn render_v2(&self, frame: &mut PluginFrame, params: &PluginParams, time: f64, _host: &dyn PluginHost) -> Result<(), String> {
        self.render_at(frame, params, time)
    }
}

fn build_frei0r_manifest(summary: &Frei0rPluginSummary, file_hint: Option<&str>) -> Result<PluginManifest, String> {
    let hint_stem =
        file_hint.and_then(|s| Path::new(s).file_stem()).map(|st| st.to_string_lossy().to_string()).filter(|st| !st.trim().is_empty() && st != "preview");
    let raw_name = if !summary.name.trim().is_empty() && summary.name != "Frei0r Effect" {
        summary.name.trim().to_string()
    } else {
        hint_stem.unwrap_or_else(|| "Frei0r Effect".to_string())
    };
    let id = normalize_frei0r_id(&raw_name);
    let is_mixer = summary.plugin_type == F0R_PLUGIN_TYPE_MIXER2 || summary.plugin_type == F0R_PLUGIN_TYPE_MIXER3;
    let category = if is_mixer { "Frei0r Transitions".to_string() } else { "Frei0r C++ Plug-ins".to_string() };
    let version = if summary.major_version != 0 || summary.minor_version != 0 {
        format!("{}.{}", summary.major_version.max(0), summary.minor_version.max(0))
    } else {
        "1.0".to_string()
    };
    let mut seen = HashSet::new();
    let params = summary.params.iter().enumerate().map(|(idx, sp)| frei0r_spec_to_manifest_param(sp, idx, &mut seen)).collect();
    let description = if !summary.explanation.trim().is_empty() {
        summary.explanation.trim().to_string()
    } else {
        format!("Frei0r 1.x ({:?}/{:?})", summary.arch, summary.guest_os)
    };
    let manifest =
        PluginManifest { api: PLUGIN_API_VERSION, id, name: raw_name, category, version, author: summary.author.trim().to_string(), description, params };
    manifest.validate()?;
    Ok(manifest)
}

fn normalize_frei0r_id(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    let mut prev_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            slug.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep {
            slug.push('_');
            prev_sep = true;
        }
    }
    let trimmed = slug.trim_matches(['_', '.', '-']);
    let body = if trimmed.is_empty() { "plugin" } else { trimmed };
    if body.starts_with("frei0r.") { body.to_string() } else { format!("frei0r.{body}") }
}

fn sanitize_param_id(name: &str, index: usize, seen: &mut HashSet<String>) -> String {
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

fn frei0r_spec_to_manifest_param(spec: &Frei0rParamSpec, idx: usize, seen: &mut HashSet<String>) -> PluginParam {
    let id = sanitize_param_id(&spec.name, idx, seen);
    let name = if spec.name.trim().is_empty() { format!("Param {}", idx + 1) } else { spec.name.clone() };
    let kind = match spec.param_type {
        F0R_PARAM_BOOL => PluginParamKind::Checkbox { default: false },
        F0R_PARAM_COLOR => PluginParamKind::Color { default: [0.5, 0.5, 0.5, 1.0] },
        F0R_PARAM_POSITION => PluginParamKind::Point { default: [0.5, 0.5] },
        F0R_PARAM_DOUBLE => {
            PluginParamKind::Slider { default: 0.5, min: 0.0, max: 1.0, slider_min: Some(0.0), slider_max: Some(1.0), decimals: 2, integer: false }
        }
        _ => PluginParamKind::Slider { default: 0.5, min: 0.0, max: 1.0, slider_min: Some(0.0), slider_max: Some(1.0), decimals: 2, integer: false },
    };
    PluginParam { id, name, group: String::new(), kind }
}

fn unpremultiply_pixels(pixels: &[[f32; 4]]) -> Vec<[f32; 4]> {
    let mut out = Vec::with_capacity(pixels.len());
    for px in pixels {
        let a = if px[3].is_finite() { px[3].clamp(0.0, 1.0) } else { 0.0 };
        if a > 1e-6 {
            out.push([
                (if px[0].is_finite() { px[0] / a } else { 0.0 }).clamp(0.0, 1.0),
                (if px[1].is_finite() { px[1] / a } else { 0.0 }).clamp(0.0, 1.0),
                (if px[2].is_finite() { px[2] / a } else { 0.0 }).clamp(0.0, 1.0),
                a,
            ]);
        } else {
            out.push([0.0, 0.0, 0.0, 0.0]);
        }
    }
    out
}

fn premultiply_into_pixels(dst: &mut [[f32; 4]], src: &[[f32; 4]]) {
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        let a = if s[3].is_finite() { s[3].clamp(0.0, 1.0) } else { 0.0 };
        let r = if s[0].is_finite() { s[0].clamp(0.0, 1.0) } else { 0.0 };
        let g = if s[1].is_finite() { s[1].clamp(0.0, 1.0) } else { 0.0 };
        let b = if s[2].is_finite() { s[2].clamp(0.0, 1.0) } else { 0.0 };
        *d = [r * a, g * a, b * a, a];
    }
}
