//! Apple Photomator & Apple Photos `.aae` / Photographic Styles / EDR Gain-Map commands:
//! - `apple.importAae` & `apple.exportAae`: Non-destructive Apple Photos / iOS / Photomator `.aae`
//!   XML/bplist00 sidecar round-trip mapped onto [`DevelopSettings`].
//! - `apple.applyPhotographicStyle`: All 9 Apple Photographic Styles (`Standard`, `RichContrast`,
//!   `Vibrant`, `Warm`, `Cool`, `Amber`, `Gold`, `RoseGold`, `StarkBw`) plus 2D Tone/Undertone pad.
//! - `apple.computeHdrGainMap`: Apple EDR / ProRAW Smart HDR headroom activation + ISO 21496-1
//!   logarithmic HDR gain-map synthesis.

use craft_apple_formats::{
    AppleAaeSidecar, ApplePhotographicStyle, base64_decode, base64_encode, encode_apple_aae,
    parse_apple_aae,
};
use lightcraft_catalog::PhotoId;
use lightcraft_develop::{DevelopSettings, Hdr, Treatment, WbMode};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, has_active};
use crate::{Result, Session};

const MAX_AAE_BYTES: usize = 8 * 1024 * 1024;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "apple.importAae",
            "Import Apple Photos Sidecar (.aae)…",
            ["File"],
            None,
            "{path?: string, xml?: string, base64?: string, id?: PhotoId} → {id, formatIdentifier, formatVersion, photographicStyle}",
            has_active,
            run_import_aae
        ),
        cmd!(
            query "apple.exportAae",
            "Export Apple Photos Sidecar (.aae)…",
            ["File"],
            None,
            "{outPath?: string, photographicStyle?: string, id?: PhotoId} → {id, xml, base64, byteLen}",
            has_active,
            run_export_aae
        ),
        cmd!(
            "apple.applyPhotographicStyle",
            "Apply Apple Photographic Style",
            ["Develop"],
            None,
            "{style: 'standard'|'rich_contrast'|'vibrant'|'warm'|'cool'|'amber'|'gold'|'rose_gold'|'stark_bw', tone?: -1..=1, undertone?: -1..=1, intensity?: 0..=1} → {id, style, treatment, contrast, vibrance, temp}",
            has_active,
            run_apply_photographic_style
        ),
        cmd!(
            "apple.computeHdrGainMap",
            "Apple EDR & ISO 21496-1 HDR Gain Map",
            ["Develop"],
            None,
            "{headroomStops?: 1.0..=5.0 (3.0), enableHdrDevelop?: bool (true), sdrLuma?: [f64], hdrLuma?: [f64]} → {id, headroomStops, peakLinear, peakNits, gainMapU8}",
            always,
            run_compute_hdr_gain_map
        ),
    ]
}

fn target_photo(s: &Session, cmd_id: &str, p: &Value) -> Result<PhotoId> {
    if let Some(raw_id) = p.get("id").and_then(Value::as_u64) {
        let pid = PhotoId(raw_id);
        if s.catalog.photo(pid).is_some() {
            return Ok(pid);
        }
        return Err(bad(cmd_id, format!("unknown photo id {raw_id}")));
    }
    s.active().ok_or_else(|| bad(cmd_id, "no active photo"))
}

fn apply_style_to_settings(
    d: &mut DevelopSettings,
    style: ApplePhotographicStyle,
    tone_pad: f64,
    undertone_pad: f64,
    intensity: f64,
) {
    let (base_contrast, base_vibrance, base_warmth, base_tint, mono) = style.adjustments();
    let amt = intensity.clamp(0.0, 1.0);
    if mono {
        d.treatment = Treatment::Bw;
        d.color.saturation = 0.0;
        d.color.vibrance = 0.0;
    } else {
        d.treatment = Treatment::Color;
        d.color.vibrance = ((base_vibrance + undertone_pad * 0.20) * 100.0 * amt).clamp(-100.0, 100.0);
    }
    d.light.contrast = ((base_contrast + tone_pad * 0.35) * 100.0 * amt).clamp(-100.0, 100.0);
    d.curve.lights = (base_contrast * 35.0 * amt).clamp(-100.0, 100.0);
    d.curve.darks = ((-base_contrast + tone_pad * 0.25) * 40.0 * amt).clamp(-100.0, 100.0);

    let warmth_total = (base_warmth + undertone_pad * 0.35) * amt;
    let tint_total = (base_tint + undertone_pad * 0.10) * amt;
    if warmth_total.abs() > 1e-4 || tint_total.abs() > 1e-4 {
        d.wb.mode = WbMode::Custom;
        d.wb.temp = (6500.0 + warmth_total * 2400.0).clamp(2000.0, 50_000.0);
        d.wb.tint = (tint_total * 100.0).clamp(-150.0, 150.0);
    } else if style == ApplePhotographicStyle::Standard && tone_pad.abs() <= 1e-4 && undertone_pad.abs() <= 1e-4 {
        d.wb = Default::default();
        d.light.contrast = 0.0;
        d.color.vibrance = 0.0;
        d.curve.lights = 0.0;
        d.curve.darks = 0.0;
    }
}

fn run_import_aae(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "apple.importAae";
    let id = target_photo(s, CMD, p)?;
    let raw = if let Some(xml) = p.get("xml").and_then(Value::as_str).filter(|v| !v.trim().is_empty()) {
        xml.as_bytes().to_vec()
    } else if let Some(b64) = p.get("base64").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
        let bytes = base64_decode(b64);
        if bytes.is_empty() {
            return Err(bad(CMD, "`base64` decoded to 0 bytes"));
        }
        bytes
    } else if let Some(path) = p.get("path").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
        std::fs::read(path).map_err(|e| bad(CMD, format!("{path}: {e}")))?
    } else {
        return Err(bad(CMD, "provide `path`, `xml`, or `base64` for Apple `.aae` sidecar"));
    };
    if raw.len() > MAX_AAE_BYTES {
        return Err(bad(CMD, "`.aae` sidecar exceeds 8 MiB limit"));
    }

    let aae = parse_apple_aae(&raw).map_err(|e| bad(CMD, e))?;
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();

    if let Some(ref style_name) = aae.photographic_style
        && let Some(style) = ApplePhotographicStyle::from_name(style_name)
    {
        apply_style_to_settings(&mut d, style, 0.0, 0.0, 1.0);
    }
    d.light.exposure = aae.exposure_ev.clamp(-5.0, 5.0);
    if aae.contrast.abs() > 1e-6 {
        d.light.contrast = (aae.contrast * 100.0).clamp(-100.0, 100.0);
    }
    d.light.highlights = (aae.highlights * 100.0).clamp(-100.0, 100.0);
    d.light.shadows = (aae.shadows * 100.0).clamp(-100.0, 100.0);
    if aae.vibrance.abs() > 1e-6 {
        d.color.vibrance = (aae.vibrance * 100.0).clamp(-100.0, 100.0);
    }
    if aae.warmth.abs() > 1e-6 || aae.tint.abs() > 1e-6 {
        d.wb.mode = WbMode::Custom;
        d.wb.temp = (6500.0 + aae.warmth * 2400.0).clamp(2000.0, 50_000.0);
        d.wb.tint = (aae.tint * 100.0).clamp(-150.0, 150.0);
    }

    s.set_develop(id, d, "Import Apple .aae Sidecar")?;

    Ok(json!({
        "id": id.0,
        "formatIdentifier": aae.format_identifier,
        "formatVersion": aae.format_version,
        "photographicStyle": aae.photographic_style,
        "exposureEv": aae.exposure_ev,
    }))
}

fn run_export_aae(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "apple.exportAae";
    let id = target_photo(s, CMD, p)?;
    let d = s.develop_of(id).unwrap_or_default();
    let warmth = if d.wb.mode == WbMode::Custom {
        ((d.wb.temp - 6500.0) / 2400.0).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let tint = if d.wb.mode == WbMode::Custom {
        (d.wb.tint / 100.0).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let style_hint = p
        .get("photographicStyle")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| (d.treatment == Treatment::Bw).then(|| "stark_bw".into()));

    let aae = AppleAaeSidecar {
        format_identifier: "com.apple.photo".into(),
        format_version: "1.10".into(),
        exposure_ev: d.light.exposure,
        contrast: (d.light.contrast / 100.0).clamp(-1.0, 1.0),
        highlights: (d.light.highlights / 100.0).clamp(-1.0, 1.0),
        shadows: (d.light.shadows / 100.0).clamp(-1.0, 1.0),
        vibrance: (d.color.vibrance / 100.0).clamp(-1.0, 1.0),
        warmth,
        tint,
        photographic_style: style_hint,
    };
    let xml = encode_apple_aae(&aae).map_err(|e| bad(CMD, e))?;
    let bytes = xml.as_bytes();
    if let Some(out_path) = p.get("outPath").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
        std::fs::write(out_path, bytes).map_err(|e| bad(CMD, format!("{out_path}: {e}")))?;
    }

    Ok(json!({
        "id": id.0,
        "formatIdentifier": aae.format_identifier,
        "formatVersion": aae.format_version,
        "byteLen": bytes.len(),
        "base64": base64_encode(bytes),
        "xml": xml,
    }))
}

fn run_apply_photographic_style(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "apple.applyPhotographicStyle";
    let id = target_photo(s, CMD, p)?;
    let style_str = p
        .get("style")
        .and_then(Value::as_str)
        .ok_or_else(|| bad(CMD, "missing `style` (e.g. 'rich_contrast', 'vibrant', 'warm', 'cool', 'amber', 'gold', 'rose_gold', 'stark_bw')"))?;
    let style = ApplePhotographicStyle::from_name(style_str)
        .ok_or_else(|| bad(CMD, format!("unknown Apple Photographic Style `{style_str}`")))?;
    let tone = p.get("tone").and_then(Value::as_f64).filter(|x| x.is_finite()).unwrap_or(0.0).clamp(-1.0, 1.0);
    let undertone = p.get("undertone").and_then(Value::as_f64).filter(|x| x.is_finite()).unwrap_or(0.0).clamp(-1.0, 1.0);
    let intensity = p.get("intensity").and_then(Value::as_f64).filter(|x| x.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0);

    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    apply_style_to_settings(&mut d, style, tone, undertone, intensity);
    let (treatment, contrast, vibrance, temp) = (d.treatment, d.light.contrast, d.color.vibrance, d.wb.temp);
    s.set_develop(id, d, "Apple Photographic Style")?;

    Ok(json!({
        "id": id.0,
        "style": style_str,
        "treatment": match treatment { Treatment::Color => "color", Treatment::Bw => "bw" },
        "contrast": contrast,
        "vibrance": vibrance,
        "temp": temp,
    }))
}

fn run_compute_hdr_gain_map(s: &mut Session, p: &Value) -> Result<Value> {
    let headroom = p
        .get("headroomStops")
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .unwrap_or(Hdr::DEFAULT_MAX_EV)
        .clamp(1.0, Hdr::MAX_EV_LIMIT);
    let enable_hdr = p.get("enableHdrDevelop").and_then(Value::as_bool).unwrap_or(true);

    let mut updated_id = None;
    if enable_hdr && let Some(id) = s.active() {
        let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
        d.hdr.enabled = true;
        d.hdr.max_ev = headroom;
        d.profile.camera_local_tone = true;
        s.set_develop(id, d, "Enable Apple EDR HDR Headroom")?;
        updated_id = Some(id.0);
    }

    // Synthesize ISO 21496-1 / Apple Adaptive HDR log2 gain map samples
    let sdr: Vec<f64> = p
        .get("sdrLuma")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .filter(|v: &Vec<f64>| !v.is_empty())
        .unwrap_or_else(|| vec![0.18, 0.50, 0.85, 0.98]);
    let peak_linear = headroom.exp2();
    let hdr: Vec<f64> = p
        .get("hdrLuma")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .filter(|v: &Vec<f64>| v.len() == sdr.len())
        .unwrap_or_else(|| {
            sdr.iter()
                .map(|&l| if l > 0.75 { l + (l - 0.75) * (peak_linear - 1.0) * 3.2 } else { l })
                .collect()
        });

    let eps = 1.0 / 1024.0;
    let gain_map_u8: Vec<u8> = sdr
        .iter()
        .zip(hdr.iter())
        .map(|(&ls, &lh)| {
            let ratio = ((lh.max(0.0) + eps) / (ls.max(0.0) + eps)).max(1.0);
            let log2_gain = ratio.log2();
            let norm = (log2_gain / headroom.max(0.01)).clamp(0.0, 1.0);
            (norm * 255.0).round() as u8
        })
        .collect();

    // ITU-R BT.2408 reference diffuse white = 203 cd/m²
    let peak_nits = (203.0 * peak_linear * 10.0).round() / 10.0;

    Ok(json!({
        "id": updated_id,
        "isoStandard": "ISO 21496-1",
        "headroomStops": headroom,
        "peakLinear": (peak_linear * 1000.0).round() / 1000.0,
        "peakNits": peak_nits,
        "gainMapU8": gain_map_u8,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_aae_sidecar_photographic_styles_and_edr_hdr_gain_map_work() {
        let mut s = Session::with_demo();
        let active = s.active().expect("demo has active photo");

        // 1. Apply Apple Photographic Style (`amber` + 2D tone/undertone pad, then `stark_bw`)
        let amber = s
            .execute(
                "apple.applyPhotographicStyle",
                &json!({ "style": "amber", "tone": 0.25, "undertone": 0.20, "intensity": 0.9 }),
            )
            .expect("applyPhotographicStyle amber");
        assert_eq!(amber["treatment"], "color");
        assert!(amber["contrast"].as_f64().unwrap() > 10.0);
        assert!(amber["temp"].as_f64().unwrap() > 6700.0);

        // 2. Export `.aae` sidecar, reset, and re-import `.aae`
        s.execute("develop.set", &json!({ "control": "light.exposure", "value": 0.65 }))
            .expect("set exposure");
        let exported = s
            .execute("apple.exportAae", &json!({ "photographicStyle": "amber" }))
            .expect("exportAae");
        assert!(exported["byteLen"].as_u64().unwrap() > 100);
        assert!(exported["xml"].as_str().unwrap().contains("adjustmentFormatIdentifier"));

        s.execute("develop.reset", &json!({})).expect("reset develop");
        assert!((s.develop_of(active).unwrap().light.exposure).abs() < 1e-6);

        let imported = s
            .execute("apple.importAae", &json!({ "base64": exported["base64"] }))
            .expect("importAae");
        assert_eq!(imported["photographicStyle"], "amber");
        assert!((s.develop_of(active).unwrap().light.exposure - 0.65).abs() < 1e-3);

        // 3. Stark B&W Photographic Style switches treatment to B&W
        let bw = s
            .execute("apple.applyPhotographicStyle", &json!({ "style": "stark_bw" }))
            .expect("stark_bw");
        assert_eq!(bw["treatment"], "bw");
        assert_eq!(s.develop_of(active).unwrap().treatment, Treatment::Bw);

        // 4. Apple EDR / ISO 21496-1 HDR Gain Map synthesis
        let hdr = s
            .execute(
                "apple.computeHdrGainMap",
                &json!({
                    "headroomStops": 3.0,
                    "enableHdrDevelop": true,
                    "sdrLuma": [0.20, 0.50, 0.90, 1.00],
                    "hdrLuma": [0.20, 0.50, 2.80, 8.00]
                }),
            )
            .expect("computeHdrGainMap");
        assert_eq!(hdr["isoStandard"], "ISO 21496-1");
        assert_eq!(hdr["peakLinear"], 8.0);
        let gm = hdr["gainMapU8"].as_array().unwrap();
        assert_eq!(gm[0].as_u64().unwrap(), 0);
        assert_eq!(gm[3].as_u64().unwrap(), 255);
        assert!(s.develop_of(active).unwrap().hdr.enabled);
    }
}
