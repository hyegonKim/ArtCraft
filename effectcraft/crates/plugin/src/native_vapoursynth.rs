//! Cross-platform VapourSynth R4 (`VapourSynthPluginInit2` / `VSAPI` v4 `createVideoFilter`)
//! C/C++ binary video filter adapter implementing [`effectcraft_effects::plugin::EffectPlugin`].

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use effectcraft_effects::plugin::{EffectPlugin, PLUGIN_API_VERSION, PluginFrame, PluginHost, PluginManifest, PluginParam, PluginParamKind, PluginParams};

use crate::native_vm::{CompanionLibrary, Limits, PluginFormat, RgbaFrame, SynthFilterSpec, VideoExtDllHost, VideoExtDllSummary};

/// Sandboxed, zero-JIT VapourSynth R4 (`VapourSynthPluginInit2`) C/C++ planar video filter plug-in.
pub struct NativeVapourSynthPlugin {
    manifest: PluginManifest,
    source: String,
    host: VideoExtDllHost,
    filter_name: Option<String>,
    param_names: Vec<String>,
}

impl NativeVapourSynthPlugin {
    /// Loads and initializes a 64-bit PE32+, Mach-O / Universal, or ELF64 VapourSynth R4 C/C++ plug-in.
    pub fn new(bytes: &[u8], file_hint: Option<&str>) -> Result<Self, String> {
        Self::new_with_companions(bytes, Vec::new(), file_hint)
    }

    /// Loads a VapourSynth R4 or Movavi C++ video plug-in together with explicit companion `.dll`/`.dylib`/`.so` modules.
    pub fn new_with_companions(bytes: &[u8], companions: Vec<CompanionLibrary>, file_hint: Option<&str>) -> Result<Self, String> {
        let host = VideoExtDllHost::from_bytes_with_companions(bytes.to_vec(), companions, file_hint, Limits::default()).map_err(|e| e.to_string())?;
        let summary = host.summary();
        if !matches!(summary.plugin_format, PluginFormat::VapourSynth | PluginFormat::MovaviModule) {
            return Err(format!("expected VapourSynth R4 or Movavi C++ plug-in, got {:?}", summary.plugin_format));
        }
        let first_filter = summary.registered_filters.first().cloned();
        let (manifest, param_names) = build_vs_manifest(summary, first_filter.as_ref(), file_hint)?;
        let source = file_hint.unwrap_or("native-vapoursynth").to_string();
        Ok(Self { manifest, source, host, filter_name: first_filter.map(|f| f.name), param_names })
    }

    /// Discovered VapourSynth R4 plugin metadata (`configPlugin` + `registerFunction`).
    pub fn summary(&self) -> &VideoExtDllSummary {
        self.host.summary()
    }

    fn extract_param_map(&self, flat: &[f64]) -> BTreeMap<String, f64> {
        let mut out = BTreeMap::new();
        for (idx, raw_name) in self.param_names.iter().enumerate() {
            if let Some(&val) = flat.get(idx)
                && val.is_finite()
            {
                out.insert(raw_name.clone(), val);
            }
        }
        out
    }

    fn render_at(&self, frame: &mut PluginFrame, params: &PluginParams, time: f64) -> Result<(), String> {
        if frame.width == 0 || frame.height == 0 || frame.pixels.is_empty() {
            return Ok(());
        }
        let unpre = unpremultiply_pixels(frame.pixels);
        let rgba_in = RgbaFrame::new(frame.width, frame.height, unpre).map_err(|e| e.to_string())?;
        let param_map = self.extract_param_map(params.flat);
        let frame_idx = if time.is_finite() && time >= 0.0 { (time * 24.0).round() as i32 } else { 0 };
        let out = self.host.render_filter(self.filter_name.as_deref(), &rgba_in, frame_idx, &param_map).map_err(|e| e.to_string())?;
        premultiply_into_pixels(frame.pixels, &out.pixels);
        Ok(())
    }
}

impl EffectPlugin for NativeVapourSynthPlugin {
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

fn build_vs_manifest(
    summary: &VideoExtDllSummary,
    first_filter: Option<&SynthFilterSpec>,
    file_hint: Option<&str>,
) -> Result<(PluginManifest, Vec<String>), String> {
    let is_movavi = summary.plugin_format == PluginFormat::MovaviModule;
    let hint_stem =
        file_hint.and_then(|s| Path::new(s).file_stem()).map(|st| st.to_string_lossy().to_string()).filter(|st| !st.trim().is_empty() && st != "preview");
    let raw_name = first_filter
        .map(|f| f.name.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| (!summary.description.trim().is_empty()).then(|| summary.description.trim().to_string()))
        .or(hint_stem)
        .unwrap_or_else(|| if is_movavi { "Movavi Video Filter".to_string() } else { "VapourSynth Filter".to_string() });
    let id = if is_movavi { normalize_movavi_id(&summary.plugin_namespace, &raw_name) } else { normalize_vs_id(&summary.plugin_namespace, &raw_name) };
    let mut seen = HashSet::new();
    let mut params = Vec::new();
    let mut param_names = Vec::new();
    if let Some(fspec) = first_filter {
        for (idx, part) in fspec.args.split(';').enumerate() {
            let Some((pname, ptype)) = part.split_once(':') else { continue };
            let pname = pname.trim();
            if pname.is_empty() || matches!(pname, "clip" | "clips" | "src" | "input") {
                continue;
            }
            let pt = ptype.trim().to_ascii_lowercase();
            if pt.starts_with("int") || pt.starts_with("float") {
                let is_int = pt.starts_with("int");
                let pid = sanitize_param_id(pname, idx, &mut seen);
                params.push(PluginParam {
                    id: pid,
                    name: pname.to_string(),
                    group: String::new(),
                    kind: PluginParamKind::Slider {
                        default: if is_movavi { 0.75 } else { 1.0 },
                        min: if is_movavi { 0.0 } else { -1000.0 },
                        max: if is_movavi { 1.0 } else { 1000.0 },
                        slider_min: Some(0.0),
                        slider_max: Some(if is_movavi { 1.0 } else { 100.0 }),
                        decimals: if is_int { 0 } else { 2 },
                        integer: is_int,
                    },
                });
                param_names.push(pname.to_string());
            }
        }
    }
    if is_movavi && params.is_empty() {
        params.push(PluginParam {
            id: "strength".to_string(),
            name: "Strength".to_string(),
            group: String::new(),
            kind: PluginParamKind::Slider {
                default: 0.75,
                min: 0.0,
                max: 1.0,
                slider_min: Some(0.0),
                slider_max: Some(1.0),
                decimals: 2,
                integer: false,
            },
        });
        param_names.push("strength".to_string());
    }
    let description = if !summary.description.trim().is_empty() {
        summary.description.trim().to_string()
    } else if is_movavi {
        format!("Movavi C++ Video Plug-in ({:?}/{:?}, W^X)", summary.arch, summary.guest_os)
    } else {
        format!("VapourSynth R4 ({:?}/{:?})", summary.arch, summary.guest_os)
    };
    let manifest = PluginManifest {
        api: PLUGIN_API_VERSION,
        id,
        name: raw_name,
        category: if is_movavi { "Movavi C++ Plug-ins".to_string() } else { "VapourSynth C++ Plug-ins".to_string() },
        version: if is_movavi { "2027.0".to_string() } else { "4.0".to_string() },
        author: summary.identifier.clone(),
        description,
        params,
    };
    manifest.validate()?;
    Ok((manifest, param_names))
}

fn normalize_movavi_id(ns: &str, name: &str) -> String {
    let base = normalize_vs_id(ns, name);
    let stripped = base.strip_prefix("vs.").unwrap_or(&base);
    if stripped.starts_with("movavi.") { stripped.to_string() } else { format!("movavi.{stripped}") }
}

fn normalize_vs_id(ns: &str, name: &str) -> String {
    let combined = if ns.trim().is_empty() { name.to_string() } else { format!("{}.{name}", ns.trim()) };
    let mut slug = String::with_capacity(combined.len());
    let mut prev_sep = false;
    for ch in combined.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            slug.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep {
            slug.push('_');
            prev_sep = true;
        }
    }
    let trimmed = slug.trim_matches(['_', '.', '-']);
    let body = if trimmed.is_empty() { "filter" } else { trimmed };
    if body.starts_with("vs.") { body.to_string() } else { format!("vs.{body}") }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod movavi_tests {
    #[test]
    fn loads_and_renders_movavi_dll_and_mobile_craftpkg_in_effectcraft() {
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
        let rtti = b".?AVEffectLightLeak@EffectsOgl@Movavi@@\0";
        img[0x0410..0x0410 + rtti.len()].copy_from_slice(rtti);

        let pkg = crate::native_vm::pack_portable_plugin_bundle("EffectsOgl.dll", &img, &[], &[]);
        let spec = crate::load_plugin_bytes(&pkg, "EffectsOgl.dll.craftpkg").expect("load Movavi .craftpkg");
        assert_eq!(spec.category, "Movavi C++ Plug-ins");
        assert!(!spec.params.is_empty());

        let px = vec![[0.25_f32, 0.35, 0.45, 1.0]; 16];
        let (manifest, frames) = crate::preview(&pkg, 4, 4, &px, &[0.0]).expect("preview Movavi .craftpkg");
        assert_eq!(manifest["category"], "Movavi C++ Plug-ins");
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].len(), 16);
    }
}
