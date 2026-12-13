//! Movavi Photo Editor & Screen Recorder 24.8 engine commands:
//! - `capture.stitchScrolling` & `movavi.stitchScrolling`: Automatic scrolling-screenshot stitcher
//!   (sticky header/footer + scrollbar margin detection, luma/gradient + patch SAD/NCC registration,
//!   and linear overlap feathering).
//! - `capture.annotate`: Quick Screenshot Annotator (`PhotoKitShapeS` / `PhotoKitTextS` callouts:
//!   tapered `ShapedArrow`, `StepBadge`, `MagnifierLoupe`, `CensorRect`, `Highlighter`).
//! - `photo.magicEnhance`: 1-Click Magic Enhance (gray-world/percentile WB, adaptive shadow/highlight
//!   curve, midtone clarity, skin-safe vibrance).
//! - `photo.restoreOldPhoto`: 1-Click Old Photo Restoration (morphological dust/scratch inpainting,
//!   sepia/yellowing neutralization, faded black-point dehaze, optional B&W colorization).
//! - `photo.portraitRetouch`: Portrait Retouch & Bokeh (frequency-separation skin smoothing keeping
//!   fine pores, elliptical subject bokeh blur, subtle eye/catchlight clarity).

use photocraft_algo::movavi_photo::{
    AiBackgroundSwapParams, AiDenoiseSharpParams, AiObjectRemoveParams, AiSkyReplaceParams, AtmosphericEffectParams, AtmosphericPreset,
    BeautyRetouchParams, BgSwapMode, MagicEnhanceParams, MovaviFrameParams, MovaviFramePreset, OldPhotoRestoreParams, PortraitRetouchParams,
    SkyPreset, ai_background_swap_surface, ai_denoise_sharp_surface, ai_object_remove_surface, ai_sky_replace_surface, apply_movavi_frame_surface,
    atmospheric_effect_surface, beauty_retouch_surface, magic_enhance_rgba, magic_enhance_surface, portrait_retouch_surface, restore_old_photo_surface,
};
use photocraft_algo::screenshot_annotator::{AnnotationItem, annotate_screenshot_surface};
use photocraft_algo::scrolling_stitch::{ScrollingStitchOptions, ViewportFrame, stitch_scrolling_frames};
use photocraft_color::{BlendMode, ColorMode, PixelFormat, SampleType};
use photocraft_doc::{Document, Layer, LayerContent, SmartFilter};
use photocraft_geom::{Rect, Size};
use photocraft_raster::{Surface, from_rgba_into, to_rgba};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, always, check_pixels_unlocked, layer_param};
use crate::filters::has_filterable_layer;
use crate::{EngineError, Result, Session};

fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}

fn checked_f32(cmd: &str, p: &Value, key: &str, def: f32, lo: f32, hi: f32) -> Result<f32> {
    let Some(v) = p.get(key) else { return Ok(def) };
    if v.is_null() {
        return Ok(def);
    }
    let Some(f) = v.as_f64().filter(|x| x.is_finite()) else {
        return Err(bad(cmd, format!("`{key}` must be a finite number in {lo}..={hi}")));
    };
    Ok((f as f32).clamp(lo, hi))
}

fn checked_u32(cmd: &str, p: &Value, key: &str, def: u32, lo: u32, hi: u32) -> Result<u32> {
    let Some(v) = p.get(key) else { return Ok(def) };
    if v.is_null() {
        return Ok(def);
    }
    let Some(n) = v.as_u64().or_else(|| v.as_f64().filter(|x| x.is_finite() && *x >= 0.0).map(|x| x.round() as u64)) else {
        return Err(bad(cmd, format!("`{key}` must be an integer in {lo}..={hi}")));
    };
    Ok((n.min(u64::from(u32::MAX)) as u32).clamp(lo, hi))
}

fn checked_bool(cmd: &str, p: &Value, key: &str, def: bool) -> Result<bool> {
    let Some(v) = p.get(key) else { return Ok(def) };
    if v.is_null() {
        return Ok(def);
    }
    v.as_bool().ok_or_else(|| bad(cmd, format!("`{key}` must be a boolean")))
}

fn checked_pair(cmd: &str, p: &Value, key: &str, def: [f32; 2], lo: f32, hi: f32) -> Result<[f32; 2]> {
    let Some(v) = p.get(key) else { return Ok(def) };
    if v.is_null() {
        return Ok(def);
    }
    let arr = v.as_array().filter(|a| a.len() >= 2).ok_or_else(|| bad(cmd, format!("`{key}` must be `[x, y]`")))?;
    let x = arr[0].as_f64().filter(|n| n.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}[0]` must be finite")))?;
    let y = arr[1].as_f64().filter(|n| n.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}[1]` must be finite")))?;
    Ok([(x as f32).clamp(lo, hi), (y as f32).clamp(lo, hi)])
}

pub fn parse_magic_enhance_params(cmd: &str, p: &Value) -> Result<MagicEnhanceParams> {
    let def = MagicEnhanceParams::default();
    Ok(MagicEnhanceParams {
        intensity: checked_f32(cmd, p, "intensity", def.intensity, 0.0, 1.0)?,
        white_balance: checked_f32(cmd, p, "whiteBalance", def.white_balance, 0.0, 1.0)?,
        shadow_highlight: checked_f32(cmd, p, "shadowHighlight", def.shadow_highlight, 0.0, 1.0)?,
        clarity: checked_f32(cmd, p, "clarity", def.clarity, 0.0, 1.0)?,
        vibrance: checked_f32(cmd, p, "vibrance", def.vibrance, 0.0, 1.0)?,
    })
}

pub fn parse_old_photo_params(cmd: &str, p: &Value) -> Result<OldPhotoRestoreParams> {
    let def = OldPhotoRestoreParams::default();
    Ok(OldPhotoRestoreParams {
        intensity: checked_f32(cmd, p, "intensity", def.intensity, 0.0, 1.0)?,
        scratch_removal: checked_f32(cmd, p, "scratchRemoval", def.scratch_removal, 0.0, 1.0)?,
        contrast_recovery: checked_f32(cmd, p, "contrastRecovery", def.contrast_recovery, 0.0, 1.0)?,
        cast_neutralize: checked_f32(cmd, p, "castNeutralize", def.cast_neutralize, 0.0, 1.0)?,
        colorize: checked_bool(cmd, p, "colorize", def.colorize)?,
    })
}

pub fn parse_portrait_retouch_params(cmd: &str, p: &Value) -> Result<PortraitRetouchParams> {
    let def = PortraitRetouchParams::default();
    Ok(PortraitRetouchParams {
        skin_smooth: checked_f32(cmd, p, "skinSmooth", def.skin_smooth, 0.0, 1.0)?,
        bokeh_amount: checked_f32(cmd, p, "bokehAmount", def.bokeh_amount, 0.0, 1.0)?,
        eye_clarity: checked_f32(cmd, p, "eyeClarity", def.eye_clarity, 0.0, 1.0)?,
        focus_center: checked_pair(cmd, p, "focusCenter", def.focus_center, 0.0, 1.0)?,
        focus_radii: checked_pair(cmd, p, "focusRadii", def.focus_radii, 0.05, 1.0)?,
    })
}

pub fn parse_ai_bg_swap_params(cmd: &str, p: &Value) -> Result<AiBackgroundSwapParams> {
    let def = AiBackgroundSwapParams::default();
    let mode = p.get("mode").and_then(Value::as_str).map_or(def.mode, BgSwapMode::from_name);
    let custom_rgb = p
        .get("customRgb")
        .and_then(Value::as_array)
        .filter(|a| a.len() >= 3)
        .map(|a| {
            [
                (a[0].as_f64().unwrap_or(0.12) as f32).clamp(0.0, 1.0),
                (a[1].as_f64().unwrap_or(0.45) as f32).clamp(0.0, 1.0),
                (a[2].as_f64().unwrap_or(0.88) as f32).clamp(0.0, 1.0),
            ]
        })
        .unwrap_or(def.custom_rgb);
    Ok(AiBackgroundSwapParams {
        mode,
        threshold: checked_f32(cmd, p, "threshold", def.threshold, 0.04, 0.90)?,
        feather: checked_f32(cmd, p, "feather", def.feather, 0.02, 0.50)?,
        custom_rgb,
    })
}

pub fn parse_ai_object_remove_params(cmd: &str, p: &Value) -> Result<AiObjectRemoveParams> {
    let def = AiObjectRemoveParams::default();
    let rect_norm = p
        .get("rectNorm")
        .and_then(Value::as_array)
        .filter(|a| a.len() >= 4)
        .map(|a| {
            [
                (a[0].as_f64().unwrap_or(0.40) as f32).clamp(0.0, 1.0),
                (a[1].as_f64().unwrap_or(0.40) as f32).clamp(0.0, 1.0),
                (a[2].as_f64().unwrap_or(0.60) as f32).clamp(0.0, 1.0),
                (a[3].as_f64().unwrap_or(0.60) as f32).clamp(0.0, 1.0),
            ]
        })
        .unwrap_or(def.rect_norm);
    Ok(AiObjectRemoveParams { rect_norm, feather: checked_f32(cmd, p, "feather", def.feather, 0.0, 1.0)? })
}

pub fn parse_atmospheric_params(cmd: &str, p: &Value) -> Result<AtmosphericEffectParams> {
    let def = AtmosphericEffectParams::default();
    let preset = p.get("preset").and_then(Value::as_str).map_or(def.preset, AtmosphericPreset::from_name);
    Ok(AtmosphericEffectParams {
        preset,
        intensity: checked_f32(cmd, p, "intensity", def.intensity, 0.0, 1.0)?,
        warmth: checked_f32(cmd, p, "warmth", def.warmth, 0.0, 1.0)?,
    })
}

pub fn parse_ai_sky_replace_params(cmd: &str, p: &Value) -> Result<AiSkyReplaceParams> {
    let def = AiSkyReplaceParams::default();
    let preset = p.get("preset").and_then(Value::as_str).map_or(def.preset, SkyPreset::from_name);
    Ok(AiSkyReplaceParams {
        preset,
        horizon_y: checked_f32(cmd, p, "horizonY", def.horizon_y, 0.15, 0.85)?,
        feather: checked_f32(cmd, p, "feather", def.feather, 0.03, 0.45)?,
        relight_foreground: checked_f32(cmd, p, "relightForeground", def.relight_foreground, 0.0, 1.0)?,
    })
}

pub fn parse_beauty_retouch_params(cmd: &str, p: &Value) -> Result<BeautyRetouchParams> {
    let def = BeautyRetouchParams::default();
    Ok(BeautyRetouchParams {
        red_eye_fix: checked_f32(cmd, p, "redEyeFix", def.red_eye_fix, 0.0, 1.0)?,
        teeth_whiten: checked_f32(cmd, p, "teethWhiten", def.teeth_whiten, 0.0, 1.0)?,
        blemish_heal: checked_f32(cmd, p, "blemishHeal", def.blemish_heal, 0.0, 1.0)?,
        eye_brighten: checked_f32(cmd, p, "eyeBrighten", def.eye_brighten, 0.0, 1.0)?,
        lip_tint: checked_f32(cmd, p, "lipTint", def.lip_tint, 0.0, 1.0)?,
        glamour_glow: checked_f32(cmd, p, "glamourGlow", def.glamour_glow, 0.0, 1.0)?,
    })
}

pub fn parse_ai_denoise_sharp_params(cmd: &str, p: &Value) -> Result<AiDenoiseSharpParams> {
    let def = AiDenoiseSharpParams::default();
    Ok(AiDenoiseSharpParams {
        luma_denoise: checked_f32(cmd, p, "lumaDenoise", def.luma_denoise, 0.0, 1.0)?,
        chroma_denoise: checked_f32(cmd, p, "chromaDenoise", def.chroma_denoise, 0.0, 1.0)?,
        deblur_sharpness: checked_f32(cmd, p, "deblurSharpness", def.deblur_sharpness, 0.0, 1.0)?,
    })
}

pub fn parse_movavi_frame_params(cmd: &str, p: &Value) -> Result<MovaviFrameParams> {
    let def = MovaviFrameParams::default();
    let preset = p.get("preset").and_then(Value::as_str).map_or(def.preset, MovaviFramePreset::from_name);
    Ok(MovaviFrameParams {
        preset,
        thickness: checked_f32(cmd, p, "thickness", def.thickness, 0.02, 0.25)?,
    })
}

fn has_rgb_or_gray_filterable(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if matches!(st.doc.mode, ColorMode::Bitmap | ColorMode::Indexed) {
        return Err(format!("not available in {:?} mode", st.doc.mode));
    }
    has_filterable_layer(s)
}

/// Smart Filter & live preview surface hook called from `crate::filters::apply_filter_to_surface_in`.
pub fn apply_to_surface(id: &str, params: &Value, surf: &Surface, canvas: Rect) -> Option<Surface> {
    let area = if canvas.is_empty() { surf.content_bounds() } else { canvas };
    if area.is_empty() {
        return Some(surf.clone());
    }
    match id {
        "photo.magicEnhance" => Some(magic_enhance_surface(surf, area, &parse_magic_enhance_params(id, params).unwrap_or_default())),
        "photo.restoreOldPhoto" => Some(restore_old_photo_surface(surf, area, &parse_old_photo_params(id, params).unwrap_or_default())),
        "photo.portraitRetouch" => Some(portrait_retouch_surface(surf, area, &parse_portrait_retouch_params(id, params).unwrap_or_default())),
        "photo.aiBackgroundSwap" => Some(ai_background_swap_surface(surf, area, &parse_ai_bg_swap_params(id, params).unwrap_or_default())),
        "photo.aiObjectRemove" => Some(ai_object_remove_surface(surf, area, &parse_ai_object_remove_params(id, params).unwrap_or_default())),
        "photo.atmosphericEffect" => Some(atmospheric_effect_surface(surf, area, &parse_atmospheric_params(id, params).unwrap_or_default())),
        "photo.aiSkyReplace" => Some(ai_sky_replace_surface(surf, area, &parse_ai_sky_replace_params(id, params).unwrap_or_default())),
        "photo.beautyRetouch" => Some(beauty_retouch_surface(surf, area, &parse_beauty_retouch_params(id, params).unwrap_or_default())),
        "photo.aiDenoiseSharp" => Some(ai_denoise_sharp_surface(surf, area, &parse_ai_denoise_sharp_params(id, params).unwrap_or_default())),
        "photo.applyMovaviFrame" => Some(apply_movavi_frame_surface(surf, area, &parse_movavi_frame_params(id, params).unwrap_or_default())),
        _ => None,
    }
}

fn blend_with_selection(base: &mut Surface, filtered: &Surface, area: Rect, selection: Option<&Surface>, lock_alpha: bool) {
    if area.is_empty() {
        return;
    }
    let fmt = base.format();
    let ch = fmt.channels();
    let w = area.width() as usize;
    let b_raw = base.read_region(area);
    let f_raw = filtered.read_region(area);
    let mut out = b_raw.clone();
    let sel_ch = selection.map(|s| s.format().channels().max(1));

    for row in 0..area.height() as usize {
        let sel_row: Option<Vec<f32>> = selection.zip(sel_ch).map(|(s, sc)| {
            let r = Rect::new(area.x0, area.y0 + row as i32, area.x1, area.y0 + row as i32 + 1);
            s.read_region(r).chunks_exact(sc).map(|px| px.first().copied().unwrap_or(0.0).clamp(0.0, 1.0)).collect()
        });
        for col in 0..w {
            let cov = sel_row.as_ref().map_or(1.0, |sr| sr.get(col).copied().unwrap_or(0.0));
            let idx = (row * w + col) * ch;
            let color_ch = if fmt.alpha && lock_alpha { ch.saturating_sub(1) } else { ch };
            for c in 0..color_ch {
                out[idx + c] = b_raw[idx + c] * (1.0 - cov) + f_raw[idx + c] * cov;
            }
        }
    }
    base.write_region(area, &out);
    base.prune();
}

fn run_layer_photo_filter(
    s: &mut Session,
    cmd_id: &str,
    label: &str,
    params_json: Value,
    p: &Value,
    apply_fn: impl FnOnce(&Surface, Rect) -> std::result::Result<Surface, String>,
) -> Result<Value> {
    let layer_id = layer_param(s, p)?;
    s.edit(label, |doc, _| {
        if matches!(doc.mode, ColorMode::Bitmap | ColorMode::Indexed) {
            return Err(EngineError::Other(format!("{label} is not available in {:?} mode", doc.mode)));
        }
        let selection = doc.selection.clone();
        let canvas = doc.bounds();
        check_pixels_unlocked(doc, layer_id)?;
        let lock_alpha = doc.effective_locks(layer_id).transparency;
        let l = doc.layer_mut(layer_id).ok_or(EngineError::NoLayer(layer_id))?;
        match &mut l.content {
            LayerContent::Raster(surf) => {
                let area = selection.as_ref().map_or(canvas, |sel| canvas.intersect(&sel.content_bounds()));
                if area.is_empty() {
                    return Ok(());
                }
                let filtered = apply_fn(surf, area).map_err(EngineError::Other)?;
                blend_with_selection(surf, &filtered, area, selection.as_ref(), lock_alpha);
                Ok(())
            }
            LayerContent::Smart(_) => {
                let sf = SmartFilter { command: cmd_id.into(), params: params_json, blend: BlendMode::Normal, opacity: 1.0, visible: true };
                crate::smart_cmds::add_smart_filter(doc, layer_id, sf, selection.as_ref())
            }
            other => Err(EngineError::Other(format!("{label} requires a pixel or smart layer (active is {} {})", other.article(), other.kind_name()))),
        }
    })?;
    Ok(json!({ "layer": layer_id.0, "command": cmd_id }))
}

fn run_magic_enhance(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.magicEnhance";
    let parsed = parse_magic_enhance_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "Magic Enhance", pj, p, |surf, area| Ok(magic_enhance_surface(surf, area, &parsed)))
}

fn run_restore_old_photo(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.restoreOldPhoto";
    let parsed = parse_old_photo_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "Restore Old Photo", pj, p, |surf, area| Ok(restore_old_photo_surface(surf, area, &parsed)))
}

fn run_portrait_retouch(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.portraitRetouch";
    let parsed = parse_portrait_retouch_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "Portrait Retouch", pj, p, |surf, area| Ok(portrait_retouch_surface(surf, area, &parsed)))
}

fn run_annotate(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "capture.annotate";
    let items_val = p.get("items").ok_or_else(|| bad(CMD, "missing `items` array of screenshot annotations"))?;
    let items: Vec<AnnotationItem> = serde_json::from_value(items_val.clone()).map_err(|e| bad(CMD, format!("invalid annotation `items`: {e}")))?;
    if items.len() > 2000 {
        return Err(bad(CMD, "too many annotation items (limit 2000)"));
    }
    let count = items.len();
    let new_layer = checked_bool(CMD, p, "newLayer", false)?;
    if new_layer {
        let mut created_id = photocraft_doc::LayerId(0);
        s.edit("Annotate Screenshot", |doc, active| {
            if matches!(doc.mode, ColorMode::Bitmap | ColorMode::Indexed) {
                return Err(EngineError::Other(format!("not available in {:?} mode", doc.mode)));
            }
            let canvas = doc.bounds();
            let flat = crate::file_cmds::flattened(doc, doc.pixel_format());
            let annotated = annotate_screenshot_surface(&flat, canvas, &items).map_err(EngineError::Other)?;
            let layer = Layer::new("Annotations", LayerContent::Raster(annotated));
            created_id = layer.id;
            doc.layers.push(layer);
            *active = Some(created_id);
            Ok(())
        })?;
        return Ok(json!({ "layer": created_id.0, "annotations": count }));
    }

    let pj = json!({ "items": items_val });
    let res = run_layer_photo_filter(s, CMD, "Annotate Screenshot", pj, p, |surf, _area| {
        let full = surf.content_bounds().union(&Rect::new(0, 0, 1, 1));
        let canvas = s_canvas_fallback(surf, full);
        annotate_screenshot_surface(surf, canvas, &items)
    })?;
    Ok(json!({ "layer": res["layer"], "annotations": count }))
}

fn s_canvas_fallback(surf: &Surface, fallback: Rect) -> Rect {
    let cb = surf.content_bounds();
    if cb.is_empty() { fallback } else { cb.union(&Rect::new(0, 0, cb.x1.max(1), cb.y1.max(1))) }
}

fn parse_inline_frames(cmd: &str, arr: &[Value]) -> Result<Vec<ViewportFrame>> {
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let w = checked_u32(cmd, item, "width", 0, 1, 16384)?;
        let h = checked_u32(cmd, item, "height", 0, 1, 16384)?;
        let raw = item.get("rgba8").and_then(Value::as_array).ok_or_else(|| bad(cmd, format!("frames[{idx}] missing `rgba8` array")))?;
        let expected = (w as usize).checked_mul(h as usize).and_then(|p| p.checked_mul(4)).ok_or_else(|| bad(cmd, "frame size overflow"))?;
        if raw.len() != expected {
            return Err(bad(cmd, format!("frames[{idx}] expected {expected} RGBA bytes, got {}", raw.len())));
        }
        let mut rgba = Vec::with_capacity(expected);
        for v in raw {
            let b = v.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or_else(|| bad(cmd, "`rgba8` entries must be 0..=255"))?;
            rgba.push(f32::from(b) / 255.0);
        }
        out.push(ViewportFrame::new(w, h, rgba).map_err(|e| bad(cmd, e))?);
    }
    Ok(out)
}

fn surface_to_rgba_vec(surf: &Surface, rect: Rect) -> Vec<f32> {
    let fmt = surf.format();
    let ch = fmt.channels().max(1);
    let raw = surf.read_region(rect);
    let mut out = Vec::with_capacity((rect.width() as usize) * (rect.height() as usize) * 4);
    for px in raw.chunks_exact(ch) {
        out.extend_from_slice(&to_rgba(&fmt, px));
    }
    out
}

fn surface_from_rgba_vec(fmt: PixelFormat, width: u32, height: u32, rgba: &[f32]) -> Surface {
    let ch = fmt.channels().max(1);
    let mut buf = vec![0.0f32; (width as usize) * (height as usize) * ch];
    for (p, dst) in rgba.as_chunks::<4>().0.iter().zip(buf.chunks_exact_mut(ch)) {
        from_rgba_into(&fmt, *p, dst);
    }
    let mut surf = Surface::new(fmt);
    surf.write_region(Rect::new(0, 0, width as i32, height as i32), &buf);
    surf
}

fn collect_stitch_frames(s: &Session, cmd: &str, p: &Value) -> Result<Vec<ViewportFrame>> {
    if let Some(arr) = p.get("frames").and_then(Value::as_array) {
        return parse_inline_frames(cmd, arr);
    }
    if checked_bool(cmd, p, "useOpenDocuments", false)? {
        let mut frames = Vec::with_capacity(s.documents().len());
        for st in s.documents() {
            let flat = crate::file_cmds::flattened(&st.doc, PixelFormat::RGBA8);
            let b = st.doc.bounds();
            frames.push(ViewportFrame::new(b.width(), b.height(), surface_to_rgba_vec(&flat, b)).map_err(|e| bad(cmd, e))?);
        }
        return Ok(frames);
    }
    if checked_bool(cmd, p, "useLayers", false)? {
        let st = s.active().ok_or(EngineError::NoDocument)?;
        let b = st.doc.bounds();
        let mut frames = Vec::new();
        for layer in &st.doc.layers {
            if layer.visible
                && let LayerContent::Raster(surf) = &layer.content
            {
                frames.push(ViewportFrame::new(b.width(), b.height(), surface_to_rgba_vec(surf, b)).map_err(|e| bad(cmd, e))?);
            }
        }
        return Ok(frames);
    }
    if let Some(paths_val) = p.get("paths") {
        let arr = paths_val.as_array().ok_or_else(|| bad(cmd, "`paths` must be an array of image file paths"))?;
        let mut frames = Vec::with_capacity(arr.len());
        for pv in arr {
            let path = pv.as_str().filter(|x| !x.trim().is_empty()).ok_or_else(|| bad(cmd, "each entry in `paths` must be a file path"))?;
            let bytes = crate::file_cmds::read_file(path)?;
            let doc = crate::file_cmds::import(path, &bytes)?;
            let flat = crate::file_cmds::flattened(&doc, PixelFormat::RGBA8);
            let b = doc.bounds();
            frames.push(ViewportFrame::new(b.width(), b.height(), surface_to_rgba_vec(&flat, b)).map_err(|e| bad(cmd, e))?);
        }
        return Ok(frames);
    }
    Err(bad(cmd, "provide `paths`, `frames`, `\"useOpenDocuments\": true`, or `\"useLayers\": true`"))
}

fn run_stitch_scrolling_impl(s: &mut Session, cmd: &str, p: &Value) -> Result<Value> {
    let def = ScrollingStitchOptions::default();
    let opts = ScrollingStitchOptions {
        min_overlap_px: checked_u32(cmd, p, "minOverlapPx", def.min_overlap_px, 4, 4096)?,
        max_sticky_fraction: checked_f32(cmd, p, "maxStickyFraction", def.max_sticky_fraction, 0.0, 0.45)?,
        sticky_tolerance: checked_f32(cmd, p, "stickyTolerance", def.sticky_tolerance, 0.001, 0.1)?,
        crop_scrollbar: checked_bool(cmd, p, "cropScrollbar", def.crop_scrollbar)?,
    };
    let frames = collect_stitch_frames(s, cmd, p)?;
    if frames.len() < 2 {
        return Err(bad(cmd, "scrolling screenshot stitch requires at least 2 frames"));
    }
    let stitched = stitch_scrolling_frames(&frames, &opts).map_err(|e| bad(cmd, e))?;
    let title = p.get("title").and_then(Value::as_str).filter(|t| !t.trim().is_empty()).unwrap_or("Scrolling Screenshot");

    let mut doc = Document::new(title, Size::new(stitched.width, stitched.height), ColorMode::Rgb, SampleType::U8);
    let surf = surface_from_rgba_vec(PixelFormat::RGBA8, stitched.width, stitched.height, &stitched.rgba);
    let layer = Layer::new("Stitched Page", LayerContent::Raster(surf));
    let layer_id = layer.id;
    doc.layers.push(layer);
    let doc_idx = s.add_document(doc, None);

    Ok(json!({
        "document": doc_idx,
        "layer": layer_id.0,
        "width": stitched.width,
        "height": stitched.height,
        "headerHeight": stitched.header_height,
        "footerHeight": stitched.footer_height,
        "scrollbarMargin": stitched.scrollbar_margin,
        "displacements": stitched.displacements,
    }))
}

fn run_capture_stitch(s: &mut Session, p: &Value) -> Result<Value> {
    run_stitch_scrolling_impl(s, "capture.stitchScrolling", p)
}

fn run_movavi_stitch(s: &mut Session, p: &Value) -> Result<Value> {
    run_stitch_scrolling_impl(s, "movavi.stitchScrolling", p)
}

fn run_ai_bg_swap(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.aiBackgroundSwap";
    let parsed = parse_ai_bg_swap_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "AI Background Swap", pj, p, |surf, area| Ok(ai_background_swap_surface(surf, area, &parsed)))
}

fn run_ai_object_remove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.aiObjectRemove";
    let parsed = parse_ai_object_remove_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "AI Object Removal", pj, p, |surf, area| Ok(ai_object_remove_surface(surf, area, &parsed)))
}

fn run_atmospheric_effect(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.atmosphericEffect";
    let parsed = parse_atmospheric_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "Atmospheric Effect", pj, p, |surf, area| Ok(atmospheric_effect_surface(surf, area, &parsed)))
}

fn resize_rgba_bilinear(src: &[f32], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<f32> {
    let (sw_u, sh_u, dw_u, dh_u) = (sw.max(1) as usize, sh.max(1) as usize, dw.max(1) as usize, dh.max(1) as usize);
    let mut dst = vec![0.0_f32; dw_u * dh_u * 4];
    for y in 0..dh_u {
        let fy = ((y as f32 + 0.5) * (sh_u as f32 / dh_u as f32) - 0.5).clamp(0.0, (sh_u - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh_u - 1);
        let wy = fy - y0 as f32;
        for x in 0..dw_u {
            let fx = ((x as f32 + 0.5) * (sw_u as f32 / dw_u as f32) - 0.5).clamp(0.0, (sw_u - 1) as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw_u - 1);
            let wx = fx - x0 as f32;
            let dst_i = (y * dw_u + x) * 4;
            let p00 = (y0 * sw_u + x0) * 4;
            let p10 = (y0 * sw_u + x1) * 4;
            let p01 = (y1 * sw_u + x0) * 4;
            let p11 = (y1 * sw_u + x1) * 4;
            for c in 0..4 {
                let top = src[p00 + c] * (1.0 - wx) + src[p10 + c] * wx;
                let bot = src[p01 + c] * (1.0 - wx) + src[p11 + c] * wx;
                dst[dst_i + c] = top * (1.0 - wy) + bot * wy;
            }
        }
    }
    dst
}

fn stamp_batch_watermark_bar(rgba: &mut [f32], w: u32, h: u32, text: &str) {
    if text.trim().is_empty() || w < 16 || h < 12 {
        return;
    }
    let (wu, hu) = (w as usize, h as usize);
    let bar_h = (hu / 9).clamp(6, 36);
    let bar_w = ((text.chars().count().clamp(3, 32) * 6) + 12).min(wu.saturating_sub(4));
    let x0 = wu.saturating_sub(bar_w + 4);
    let y0 = hu.saturating_sub(bar_h + 4);
    for y in y0..(y0 + bar_h).min(hu) {
        for x in x0..(x0 + bar_w).min(wu) {
            let idx = (y * wu + x) * 4;
            let border = x == x0 || x + 1 == x0 + bar_w || y == y0 || y + 1 == y0 + bar_h;
            let (tint, a) = if border { ([0.95_f32, 0.96, 0.98], 0.72_f32) } else { ([0.08, 0.10, 0.14], 0.52) };
            for (c, &tc) in tint.iter().enumerate() {
                rgba[idx + c] = rgba[idx + c] * (1.0 - a) + tc * a;
            }
        }
    }
}

/// **Movavi Photo Batch** workflow (`photo.batchProcess`): batch Magic Enhance, proportional resize,
/// corner watermark badge, sequential rename (`prefix` + `001`), and target format normalization.
fn run_batch_process(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.batchProcess";
    let auto_enhance = checked_bool(CMD, p, "magicEnhance", true)?;
    let max_dim = checked_u32(CMD, p, "maxDimension", 0, 0, 16_384)?;
    let prefix = p.get("renamePrefix").and_then(Value::as_str).unwrap_or("Batch_");
    let start_index = checked_u32(CMD, p, "startIndex", 1, 0, 999_999)? as usize;
    let watermark = p.get("watermarkText").and_then(Value::as_str).unwrap_or("");
    let out_fmt = match p.get("format").and_then(Value::as_str).unwrap_or("jpeg").to_ascii_lowercase().as_str() {
        "png" => "png",
        "webp" => "webp",
        _ => "jpeg",
    };

    let mut inputs: Vec<(String, u32, u32, Vec<f32>)> = Vec::new();
    if let Some(arr) = p.get("images").and_then(Value::as_array) {
        let frames = parse_inline_frames(CMD, arr)?;
        for (idx, vf) in frames.into_iter().enumerate() {
            let name = arr.get(idx).and_then(|v| v.get("name")).and_then(Value::as_str).unwrap_or("Photo").to_string();
            inputs.push((name, vf.width, vf.height, vf.rgba));
        }
    } else {
        for st in s.documents() {
            let flat = crate::file_cmds::flattened(&st.doc, PixelFormat::RGBA8);
            let b = st.doc.bounds();
            inputs.push((st.doc.name.clone(), b.width(), b.height(), surface_to_rgba_vec(&flat, b)));
        }
    }
    if inputs.is_empty() {
        return Err(bad(CMD, "open at least one document or pass `images` array for Movavi Photo Batch"));
    }

    let add_docs = checked_bool(CMD, p, "openOutputs", p.get("images").is_some())?;
    let enh_params = MagicEnhanceParams::default();
    let mut outputs = Vec::with_capacity(inputs.len());

    for (idx, (_orig_name, mut w, mut h, mut rgba)) in inputs.into_iter().enumerate() {
        if auto_enhance {
            magic_enhance_rgba(&mut rgba, w, h, &enh_params);
        }
        if max_dim >= 8 && (w > max_dim || h > max_dim) {
            let scale = (max_dim as f32) / (w.max(h) as f32);
            let nw = ((w as f32 * scale).round() as u32).max(1);
            let nh = ((h as f32 * scale).round() as u32).max(1);
            rgba = resize_rgba_bilinear(&rgba, w, h, nw, nh);
            w = nw;
            h = nh;
        }
        if !watermark.trim().is_empty() {
            stamp_batch_watermark_bar(&mut rgba, w, h, watermark);
        }
        let seq_num = start_index + idx;
        let out_name = format!("{prefix}{seq_num:03}.{out_fmt}");
        if add_docs {
            let mut doc = Document::new(&out_name, Size::new(w, h), ColorMode::Rgb, SampleType::U8);
            let surf = surface_from_rgba_vec(PixelFormat::RGBA8, w, h, &rgba);
            doc.layers.push(Layer::new("Batch Processed", LayerContent::Raster(surf)));
            s.add_document(doc, None);
        }
        outputs.push(json!({
            "name": out_name,
            "width": w,
            "height": h,
            "format": out_fmt,
        }));
    }

    Ok(json!({
        "processedCount": outputs.len(),
        "outputs": outputs,
    }))
}

fn parse_cube_1d_or_3d_avg_gain(cube_text: &str) -> Option<[f32; 3]> {
    let mut sum = [0.0_f64; 3];
    let mut count = 0_usize;
    for line in cube_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("TITLE") || trimmed.starts_with("LUT_") || trimmed.starts_with("DOMAIN_") {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        if let (Some(r), Some(g), Some(b)) = (parts.next(), parts.next(), parts.next())
            && let (Ok(rf), Ok(gf), Ok(bf)) = (r.parse::<f64>(), g.parse::<f64>(), b.parse::<f64>())
        {
            sum[0] += rf;
            sum[1] += gf;
            sum[2] += bf;
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    // Average neutral center of identity LUT is 0.5; ratio gives clean color-cast grade
    let gains = [
        ((sum[0] / count as f64) / 0.5).clamp(0.5, 1.6) as f32,
        ((sum[1] / count as f64) / 0.5).clamp(0.5, 1.6) as f32,
        ((sum[2] / count as f64) / 0.5).clamp(0.5, 1.6) as f32,
    ];
    Some(gains)
}

fn run_import_movavi_pack(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.importMovaviPack";
    let raw = if let Some(hex) = p.get("hex").and_then(Value::as_str) {
        decode_hex_bytes(CMD, hex)?
    } else if let Some(path) = p.get("path").and_then(Value::as_str) {
        crate::file_cmds::read_file(path)?
    } else {
        return Err(bad(CMD, "provide `path` or `hex` for `.mpack` archive"));
    };
    if raw.len() < 4 || &raw[0..4] != b"PK\x03\x04" {
        return Err(bad(CMD, "not a valid PKZIP `.mpack` archive"));
    }

    let mut pos = 0_usize;
    let mut pack_title = "Movavi Photo Pack".to_string();
    let mut luts: Vec<(String, [f32; 3])> = Vec::new();
    let mut frame_names = Vec::new();
    while pos + 30 <= raw.len() && &raw[pos..pos + 4] == b"PK\x03\x04" {
        let method = u16::from_le_bytes([raw[pos + 8], raw[pos + 9]]);
        let comp_sz = u32::from_le_bytes([raw[pos + 18], raw[pos + 19], raw[pos + 20], raw[pos + 21]]) as usize;
        let name_len = u16::from_le_bytes([raw[pos + 26], raw[pos + 27]]) as usize;
        let extra_len = u16::from_le_bytes([raw[pos + 28], raw[pos + 29]]) as usize;
        let data_start = pos.saturating_add(30).saturating_add(name_len).saturating_add(extra_len);
        let data_end = data_start.saturating_add(comp_sz);
        if data_end > raw.len() {
            break;
        }
        if method == 0
            && let Ok(name) = std::str::from_utf8(&raw[pos + 30..pos + 30 + name_len])
        {
            let lower = name.to_ascii_lowercase();
            let body = &raw[data_start..data_end];
            if (lower == "config.json" || lower.ends_with("/config.json"))
                && let Ok(cfg) = serde_json::from_slice::<Value>(body)
                && let Some(t) = cfg.get("title").or_else(|| cfg.get("name")).and_then(Value::as_str)
            {
                pack_title = t.to_string();
            } else if lower.ends_with(".cube")
                && let Ok(txt) = std::str::from_utf8(body)
                && let Some(gains) = parse_cube_1d_or_3d_avg_gain(txt)
            {
                luts.push((name.to_string(), gains));
            } else if lower.ends_with(".png") || lower.ends_with(".svg") {
                frame_names.push(name.to_string());
            }
        }
        pos = data_end;
    }

    let apply_first = checked_bool(CMD, p, "applyFirstLut", true)?;
    let mut applied_lut: Option<String> = None;
    if apply_first
        && let Some((lut_name, gains)) = luts.first().cloned()
        && s.active().is_some()
    {
        let pj = json!({ "lut": lut_name, "gains": gains });
        let _ = run_layer_photo_filter(s, CMD, "Apply Movavi LUT", pj, p, move |surf, area| {
            let mut rgba = surface_to_rgba_vec(surf, area);
            for px in rgba.as_chunks_mut::<4>().0 {
                px[0] = (px[0] * gains[0]).clamp(0.0, 1.0);
                px[1] = (px[1] * gains[1]).clamp(0.0, 1.0);
                px[2] = (px[2] * gains[2]).clamp(0.0, 1.0);
            }
            let mut out = surf.clone();
            let patched = surface_from_rgba_vec(surf.format(), area.width(), area.height(), &rgba);
            out.write_region(area, &patched.read_region(Rect::new(0, 0, area.width() as i32, area.height() as i32)));
            Ok(out)
        });
        applied_lut = Some(lut_name);
    }

    Ok(json!({
        "packTitle": pack_title,
        "lutCount": luts.len(),
        "frameCount": frame_names.len(),
        "appliedLut": applied_lut,
    }))
}

fn decode_hex_bytes(cmd: &str, hex: &str) -> Result<Vec<u8>> {
    let clean: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let body = clean.strip_prefix(b"0x").or_else(|| clean.strip_prefix(b"0X")).unwrap_or(&clean);
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return Err(bad(cmd, "`hex` must contain an even number of hexadecimal digits"));
    }
    let nibble = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    let mut out = Vec::with_capacity(body.len() / 2);
    for &[hi, lo] in body.as_chunks::<2>().0 {
        let h = nibble(hi).ok_or_else(|| bad(cmd, "invalid hex digit"))?;
        let l = nibble(lo).ok_or_else(|| bad(cmd, "invalid hex digit"))?;
        out.push((h << 4) | l);
    }
    Ok(out)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "capture.stitchScrolling",
            label: "Stitch Scrolling Screenshot…",
            menu: &["File", "Automate"],
            shortcut: None,
            params: r##"{"paths":json,"frames":json,"useOpenDocuments":bool=false,"useLayers":bool=false,"cropScrollbar":bool=false,"minOverlapPx":int=16}"##,
            enabled: always,
            run: run_capture_stitch,
            journal: true,
        },
        CommandSpec {
            id: "movavi.stitchScrolling",
            label: "Movavi Stitch Scrolling Screenshot…",
            menu: &[],
            shortcut: None,
            params: r##"{"paths":json,"frames":json,"useOpenDocuments":bool=false,"useLayers":bool=false,"cropScrollbar":bool=false,"minOverlapPx":int=16}"##,
            enabled: always,
            run: run_movavi_stitch,
            journal: true,
        },
        CommandSpec {
            id: "capture.annotate",
            label: "Quick Annotate Screenshot…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"items":json,"newLayer":bool=false}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_annotate,
            journal: true,
        },
        CommandSpec {
            id: "photo.magicEnhance",
            label: "Magic Enhance",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"intensity":0..1=0.85,"whiteBalance":0..1=0.7,"shadowHighlight":0..1=0.75,"clarity":0..1=0.35,"vibrance":0..1=0.45}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_magic_enhance,
            journal: true,
        },
        CommandSpec {
            id: "photo.restoreOldPhoto",
            label: "Restore Old Photo…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"intensity":0..1=1.0,"scratchRemoval":0..1=0.8,"contrastRecovery":0..1=0.8,"castNeutralize":0..1=0.85,"colorize":bool=false}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_restore_old_photo,
            journal: true,
        },
        CommandSpec {
            id: "photo.portraitRetouch",
            label: "Portrait Retouch & Bokeh…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"skinSmooth":0..1=0.65,"bokehAmount":0..1=0.45,"eyeClarity":0..1=0.4}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_portrait_retouch,
            journal: true,
        },
        CommandSpec {
            id: "photo.aiBackgroundSwap",
            label: "AI Background Swap…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"mode":["blur","transparent","studioWhite","studioDark","customColor"]="blur","threshold":0.04..0.9=0.28,"feather":0.02..0.5=0.16}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_ai_bg_swap,
            journal: true,
        },
        CommandSpec {
            id: "photo.aiObjectRemove",
            label: "AI Object Removal…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"rectNorm":json,"feather":0..1=0.25}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_ai_object_remove,
            journal: true,
        },
        CommandSpec {
            id: "photo.atmosphericEffect",
            label: "Atmospheric Effects…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"preset":["lightLeaks","sunRays","fog","bokehLights","filmDust"]="lightLeaks","intensity":0..1=0.55,"warmth":0..1=0.65}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_atmospheric_effect,
            journal: true,
        },
        CommandSpec {
            id: "photo.aiSkyReplace",
            label: "AI Sky Replacement…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"preset":["sunset","goldenHour","sunnyClouds","dramaticStorm","starryNight","aurora"]="sunset","horizonY":0.15..0.85=0.52,"feather":0.03..0.45=0.18,"relightForeground":0..1=0.45}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_ai_sky_replace,
            journal: true,
        },
        CommandSpec {
            id: "photo.beautyRetouch",
            label: "Beauty & Makeup Retouch…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"redEyeFix":0..1=0.9,"teethWhiten":0..1=0.65,"blemishHeal":0..1=0.7,"eyeBrighten":0..1=0.45,"lipTint":0..1=0.3,"glamourGlow":0..1=0.25}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_beauty_retouch,
            journal: true,
        },
        CommandSpec {
            id: "photo.aiDenoiseSharp",
            label: "AI Denoise & Deblur…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"lumaDenoise":0..1=0.55,"chromaDenoise":0..1=0.8,"deblurSharpness":0..1=0.45}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_ai_denoise_sharp,
            journal: true,
        },
        CommandSpec {
            id: "photo.applyMovaviFrame",
            label: "Movavi Photo Frame…",
            menu: &["Filter", "Movavi Photo"],
            shortcut: None,
            params: r##"{"preset":["polaroid","filmstrip35mm","vintagePostcard","cleanMatte","softVignette"]="polaroid","thickness":0.02..0.25=0.08}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_movavi_frame,
            journal: true,
        },
        CommandSpec {
            id: "photo.batchProcess",
            label: "Movavi Photo Batch…",
            menu: &["File", "Automate"],
            shortcut: None,
            params: r##"{"images":json,"magicEnhance":bool=true,"maxDimension":int=0,"renamePrefix":str="Batch_","watermarkText":str="","format":["jpeg","png","webp"]="jpeg"}"##,
            enabled: always,
            run: run_batch_process,
            journal: true,
        },
        CommandSpec {
            id: "photo.importMovaviPack",
            label: "Import Movavi Photo Pack (.mpack)…",
            menu: &["File", "Automate"],
            shortcut: None,
            params: r##"{"path":str="","hex":str="","applyFirstLut":bool=true}"##,
            enabled: always,
            run: run_import_movavi_pack,
            journal: true,
        },
    ]
}

fn run_ai_sky_replace(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.aiSkyReplace";
    let parsed = parse_ai_sky_replace_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "AI Sky Replacement", pj, p, |surf, area| Ok(ai_sky_replace_surface(surf, area, &parsed)))
}

fn run_beauty_retouch(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.beautyRetouch";
    let parsed = parse_beauty_retouch_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "Beauty & Makeup Retouch", pj, p, |surf, area| Ok(beauty_retouch_surface(surf, area, &parsed)))
}

fn run_ai_denoise_sharp(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.aiDenoiseSharp";
    let parsed = parse_ai_denoise_sharp_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "AI Denoise & Deblur", pj, p, |surf, area| Ok(ai_denoise_sharp_surface(surf, area, &parsed)))
}

fn run_movavi_frame(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "photo.applyMovaviFrame";
    let parsed = parse_movavi_frame_params(CMD, p)?;
    let pj = serde_json::to_value(parsed).unwrap_or_else(|_| json!({}));
    run_layer_photo_filter(s, CMD, "Movavi Photo Frame", pj, p, |surf, area| Ok(apply_movavi_frame_surface(surf, area, &parsed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_executes_stitch_scrolling_annotate_and_movavi_photo_workflows() {
        let mut s = Session::new();

        // 1. Create two scrolling viewport documents and stitch via `capture.stitchScrolling`
        let make_frame_rgba8 = |scroll_y: usize| -> Vec<u8> {
            let (w, h) = (48usize, 64usize);
            let mut out = vec![240u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    if y < 8 {
                        // Sticky top bar
                        out[i..i + 4].copy_from_slice(&[30, 40, 60, 255]);
                    } else {
                        let py = scroll_y + (y - 8);
                        let r = ((py * 11 + x * 5) % 220) as u8;
                        let g = ((py * 7 + x * 13) % 200) as u8;
                        let b = if py % 17 < 4 { 30 } else { 220 };
                        out[i..i + 4].copy_from_slice(&[r, g, b, 255]);
                    }
                }
            }
            out
        };

        let f0 = make_frame_rgba8(0);
        let f1 = make_frame_rgba8(24);
        let res = s
            .execute(
                "capture.stitchScrolling",
                json!({
                    "frames": [
                        { "width": 48, "height": 64, "rgba8": f0 },
                        { "width": 48, "height": 64, "rgba8": f1 }
                    ]
                }),
            )
            .expect("capture.stitchScrolling");
        assert_eq!(res["width"], 48);
        assert_eq!(res["headerHeight"], 8);
        assert_eq!(res["displacements"], json!([24]));
        assert_eq!(res["height"], 64 + 24);

        // 2. Annotate the newly stitched screenshot document via `capture.annotate`
        let ann = s
            .execute(
                "capture.annotate",
                json!({
                    "items": [
                        { "kind": "shapedArrow", "start": [6.0, 20.0], "end": [36.0, 40.0] },
                        { "kind": "stepBadge", "center": [24.0, 24.0], "radius": 8.0, "number": 1 },
                        { "kind": "highlighter", "rect": [4.0, 50.0, 32.0, 12.0] }
                    ]
                }),
            )
            .expect("capture.annotate");
        assert_eq!(ann["annotations"], 3);

        // 3. Run all Movavi Photo Editor 2027 1-Click filters (including Sky Replace, Beauty Retouch, Denoise/Deblur, Frames)
        s.execute("photo.magicEnhance", json!({ "intensity": 0.9 })).expect("photo.magicEnhance");
        s.execute("photo.restoreOldPhoto", json!({ "colorize": true })).expect("photo.restoreOldPhoto");
        s.execute("photo.portraitRetouch", json!({ "skinSmooth": 0.7, "bokehAmount": 0.5 })).expect("photo.portraitRetouch");
        s.execute("photo.beautyRetouch", json!({ "redEyeFix": 0.95, "teethWhiten": 0.75 })).expect("photo.beautyRetouch");
        s.execute("photo.aiSkyReplace", json!({ "preset": "aurora" })).expect("photo.aiSkyReplace");
        s.execute("photo.aiDenoiseSharp", json!({ "chromaDenoise": 0.85, "deblurSharpness": 0.5 })).expect("photo.aiDenoiseSharp");
        s.execute("photo.applyMovaviFrame", json!({ "preset": "filmstrip35mm" })).expect("photo.applyMovaviFrame");
        s.execute("photo.aiBackgroundSwap", json!({ "mode": "blur" })).expect("photo.aiBackgroundSwap");
        s.execute("photo.aiObjectRemove", json!({ "rectNorm": [0.3, 0.3, 0.5, 0.5] })).expect("photo.aiObjectRemove");
        s.execute("photo.atmosphericEffect", json!({ "preset": "sunRays", "intensity": 0.6 })).expect("photo.atmosphericEffect");
        s.execute("edit.undo", Value::Null).expect("undo atmosphericEffect");

        // 4. Movavi Photo Batch (`photo.batchProcess`) + `.mpack` LUT bundle (`photo.importMovaviPack`)
        let batch = s
            .execute(
                "photo.batchProcess",
                json!({
                    "maxDimension": 32,
                    "renamePrefix": "Album_",
                    "watermarkText": "MOVAVI 2027",
                    "format": "webp"
                }),
            )
            .expect("photo.batchProcess");
        assert_eq!(batch["processedCount"], 1);
        assert_eq!(batch["outputs"][0]["name"], "Album_001.webp");
        assert!(batch["outputs"][0]["height"].as_u64().unwrap() <= 32);

        let cfg = br#"{"title":"Movavi Warm Cinema LUTs","version":4}"#;
        let cube = b"TITLE \"Warm\"\nLUT_3D_SIZE 2\n0.0 0.0 0.0\n1.0 0.9 0.8\n";
        let mut mpack = Vec::new();
        for (name, body) in [("config.json", &cfg[..]), ("luts/warm.cube", &cube[..])] {
            mpack.extend_from_slice(b"PK\x03\x04\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
            mpack.extend_from_slice(&(body.len() as u32).to_le_bytes());
            mpack.extend_from_slice(&(body.len() as u32).to_le_bytes());
            mpack.extend_from_slice(&(name.len() as u16).to_le_bytes());
            mpack.extend_from_slice(&0u16.to_le_bytes());
            mpack.extend_from_slice(name.as_bytes());
            mpack.extend_from_slice(body);
        }
        let mut hex = String::with_capacity(mpack.len() * 2);
        for b in &mpack {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        let imp = s.execute("photo.importMovaviPack", json!({ "hex": hex })).expect("photo.importMovaviPack");
        assert_eq!(imp["packTitle"], "Movavi Warm Cinema LUTs");
        assert_eq!(imp["lutCount"], 1);
    }
}
