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
    MagicEnhanceParams, OldPhotoRestoreParams, PortraitRetouchParams, magic_enhance_surface, portrait_retouch_surface, restore_old_photo_surface,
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
    ]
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

        // 3. Run 1-Click Magic Enhance, Restore Old Photo, and Portrait Retouch + undo/redo
        s.execute("photo.magicEnhance", json!({ "intensity": 0.9 })).expect("photo.magicEnhance");
        s.execute("photo.restoreOldPhoto", json!({ "colorize": true })).expect("photo.restoreOldPhoto");
        s.execute("photo.portraitRetouch", json!({ "skinSmooth": 0.7, "bokehAmount": 0.5 })).expect("photo.portraitRetouch");
        s.execute("edit.undo", Value::Null).expect("undo portraitRetouch");
    }
}
