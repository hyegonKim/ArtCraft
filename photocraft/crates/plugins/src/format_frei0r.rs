//! Safe cross-platform Frei0r 1.x (`.frei0r` / `.dll` / `.so` / `.dylib`) C/C++ video & image
//! filter inspection and single-frame execution for PhotoCraft.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::manifest::{Area, Kind, Manifest, ParamSpec, Unit, printable_name, trim_name, valid_id};
use crate::native_vm::{
    CompanionLibrary, F0R_PARAM_BOOL, F0R_PARAM_COLOR, F0R_PARAM_DOUBLE, F0R_PARAM_POSITION, Frei0rHost, Frei0rParamSpec, Frei0rPluginSummary,
    Limits as VmLimits, PluginFormat, RgbaFrame, inspect_plugin_binary,
};
use crate::runtime::native_err;
use crate::{Error, Result};

const RESERVED_KEYS: [&str; 4] = ["id", "layer", "target", "channel"];

/// Returns `true` when `bytes` or `file_hint` identifies a Frei0r 1.x binary plug-in.
pub fn is_frei0r_candidate(bytes: &[u8], file_hint: Option<&str>) -> bool {
    if file_hint.and_then(PluginFormat::from_extension) == Some(PluginFormat::Frei0r) {
        return true;
    }
    inspect_plugin_binary(bytes, file_hint).is_ok_and(|d| d.plugin_format == PluginFormat::Frei0r)
}

/// Inspects a compiled 64-bit Frei0r binary plug-in (`f0r_get_plugin_info` + `f0r_get_param_info`)
/// with default VM limits and returns its [`Frei0rPluginSummary`].
pub fn inspect_frei0r(plugin_bytes: &[u8], file_hint: Option<&str>) -> Result<Frei0rPluginSummary> {
    inspect_frei0r_with_companions(plugin_bytes, Vec::new(), file_hint, VmLimits::default())
}

/// Inspects a compiled 64-bit Frei0r binary plug-in with explicit `companions` and `limits`.
pub fn inspect_frei0r_with_companions(
    plugin_bytes: &[u8],
    companions: Vec<CompanionLibrary>,
    file_hint: Option<&str>,
    limits: VmLimits,
) -> Result<Frei0rPluginSummary> {
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Frei0rHost::from_bytes_with_companions(plugin_bytes.to_vec(), companions, file_hint.or(Some("effect.frei0r")), limits)
    }));
    let host = run.map_err(|_| Error::Trap("the runtime panicked".into()))?.map_err(native_err)?;
    Ok(host.summary().clone())
}

/// Applies a compiled 64-bit Frei0r filter to interleaved straight-alpha `rgba` (`width * height * 4`
/// floats in `0.0..=1.0`) at `time_secs` with default VM limits.
pub fn apply_frei0r_filter(
    plugin_bytes: &[u8],
    file_hint: Option<&str>,
    width: u32,
    height: u32,
    rgba: &[f32],
    time_secs: f64,
    params: &BTreeMap<String, f64>,
) -> Result<Vec<f32>> {
    apply_frei0r_filter_with_companions(plugin_bytes, Vec::new(), file_hint, width, height, rgba, time_secs, params, VmLimits::default())
}

/// Applies a compiled 64-bit Frei0r filter with explicit `companions` and `limits`.
#[allow(clippy::too_many_arguments)]
pub fn apply_frei0r_filter_with_companions(
    plugin_bytes: &[u8],
    companions: Vec<CompanionLibrary>,
    file_hint: Option<&str>,
    width: u32,
    height: u32,
    rgba: &[f32],
    time_secs: f64,
    params: &BTreeMap<String, f64>,
    limits: VmLimits,
) -> Result<Vec<f32>> {
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err(Error::Params(format!("invalid Frei0r frame dimensions {width}x{height}")));
    }
    let px_count = (width as usize).checked_mul(height as usize).ok_or_else(|| Error::Limit("frame dimensions overflow".into()))?;
    let expected = px_count.checked_mul(4).ok_or_else(|| Error::Limit("frame sample count overflow".into()))?;
    if rgba.len() != expected {
        return Err(Error::Params(format!("expected {expected} RGBA f32 samples, got {}", rgba.len())));
    }
    let pixels: Vec<[f32; 4]> = rgba.as_chunks::<4>().0.to_vec();
    let frame = RgbaFrame::new(width, height, pixels).map_err(native_err)?;
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let host = Frei0rHost::from_bytes_with_companions(plugin_bytes.to_vec(), companions, file_hint.or(Some("effect.frei0r")), limits)?;
        host.render_filter(&frame, if time_secs.is_finite() { time_secs } else { 0.0 }, params)
    }));
    let out = run.map_err(|_| Error::Trap("the runtime panicked".into()))?.map_err(native_err)?;
    let mut flat = Vec::with_capacity(expected);
    for px in out.pixels {
        flat.extend_from_slice(&px);
    }
    Ok(flat)
}

fn sanitize_slug(s: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if matches!(ch, '.' | '-') && !prev_sep {
            out.push(ch);
            prev_sep = true;
        } else if !prev_sep {
            out.push('_');
            prev_sep = true;
        }
    }
    while out.ends_with(['_', '.', '-']) {
        out.pop();
    }
    out
}

fn sanitize_param_key(raw: &str, idx: usize, used: &[String]) -> String {
    let mut base = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            base.push(ch);
        } else if !base.is_empty() && !base.ends_with('_') {
            base.push('_');
        }
    }
    while base.starts_with('_') {
        base.remove(0);
    }
    while base.ends_with('_') {
        base.pop();
    }
    if base.is_empty() || base.as_bytes().first().is_some_and(u8::is_ascii_digit) || RESERVED_KEYS.contains(&base.as_str()) {
        base = format!("param_{idx}");
    }
    if base.len() > 56 {
        base.truncate(56);
    }
    let mut candidate = base.clone();
    let mut suffix = 2usize;
    while used.contains(&candidate) || RESERVED_KEYS.contains(&candidate.as_str()) {
        candidate = format!("{base}_{suffix}");
        suffix += 1;
    }
    candidate
}

fn frei0r_param_to_spec(spec: &Frei0rParamSpec) -> Option<ParamSpec> {
    match spec.param_type {
        F0R_PARAM_BOOL => Some(ParamSpec::Bool { default: false }),
        F0R_PARAM_DOUBLE | F0R_PARAM_COLOR | F0R_PARAM_POSITION => Some(ParamSpec::Number { min: 0.0, max: 1.0, default: 0.5, unit: Unit::None }),
        _ => None,
    }
}

pub(crate) fn synthesize_frei0r_manifest(summary: &Frei0rPluginSummary, file_hint: Option<&str>) -> Result<(Manifest, BTreeMap<String, String>)> {
    let stem = file_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.rsplit(['/', '\\']).next().unwrap_or(s))
        .map(|f| f.rsplit_once('.').map_or(f, |(st, _)| st).trim())
        .filter(|s| !s.is_empty());

    let slug = [summary.name.as_str()].into_iter().chain(stem).map(sanitize_slug).find(|s| !s.is_empty()).unwrap_or_else(|| "effect".to_string());
    let mut id = format!("frei0r.{slug}");
    if id.len() > 64 {
        id.truncate(64);
        while id.ends_with(['_', '.', '-']) {
            id.pop();
        }
    }
    if !valid_id(&id) {
        id = "frei0r.effect".to_string();
    }

    let raw_name = if !summary.name.trim().is_empty() { summary.name.as_str() } else { stem.unwrap_or("Frei0r Effect") };
    let clipped_name: String = trim_name(raw_name).chars().take(64).collect();
    let final_trimmed = trim_name(&clipped_name);
    let name = if printable_name(final_trimmed) { final_trimmed.to_owned() } else { "Frei0r Effect".to_owned() };

    let version = if summary.major_version != 0 || summary.minor_version != 0 {
        format!("{}.{}.0", summary.major_version.max(0), summary.minor_version.max(0))
    } else {
        "1.0.0".to_string()
    };

    let mut description = if !summary.explanation.trim().is_empty() {
        summary.explanation.trim().to_string()
    } else {
        format!("Native {:?} {:?} Frei0r filter", summary.guest_os, summary.arch)
    };
    if description.len() > 256 {
        description = description.chars().take(256).collect();
    }
    let author: String = summary.author.trim().chars().take(64).collect();

    let mut params = Vec::new();
    let mut used_keys = Vec::new();
    let mut key_map = BTreeMap::new();
    for p in summary.params.iter().take(crate::manifest::MAX_PARAMS) {
        let Some(pspec) = frei0r_param_to_spec(p) else {
            continue;
        };
        let key = sanitize_param_key(&p.name, p.index, &used_keys);
        used_keys.push(key.clone());
        key_map.insert(key.clone(), p.name.clone());
        params.push((key, pspec));
    }

    let man = Manifest { id, name, version, kind: Kind::Filter, description, author, params, overlap: 0, area: Area::Canvas };
    man.validate()?;
    Ok((man, key_map))
}

pub(crate) fn resolved_to_frei0r_params(resolved: &Map<String, Value>, key_map: &BTreeMap<String, String>) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for (manifest_key, raw_name) in key_map {
        let Some(val) = resolved.get(manifest_key) else {
            continue;
        };
        if let Some(b) = val.as_bool() {
            out.insert(raw_name.clone(), if b { 1.0 } else { 0.0 });
        } else if let Some(n) = val.as_f64().filter(|v| v.is_finite()) {
            out.insert(raw_name.clone(), n.clamp(0.0, 1.0));
        }
    }
    out
}
