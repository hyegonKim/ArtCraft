//! Real-time linear-light premultiplied `f32` implementations of the **Movavi Suite 2027** built-in
//! timeline video effects:
//! - `vertical_backdrop` (`EffectFixVertVideo`)
//! - `highlight_conceal` (`EffectCensored` / `EffectAim`)
//! - `capture_overlays` (`SCUtilCaptureOverlays` + Gecata Game HUD + Live Draw + `EffectPIPShape`)
//! - `movavi_video_denoise` (Quick AI Video Denoise: edge-preserving YCbCr bilateral grain filter)
//! - `movavi_bg_remove` (AI Video Background Removal without green screen + replacement backdrop)
//! - `camera_shake` (`EffectCameraShake` multi-harmonic handheld motion + safe auto-zoom)
//! - `tilt_shift` (`EffectTiltShift` miniature depth-of-field defocus + saturation boost)

use filmcraft_color::srgb_to_linear;
use filmcraft_project::EffectInstance;

use crate::effects::{FxCtx, b, choice, color, f, point, text};
use crate::image::Image;

#[inline]
fn set_px(img: &mut Image, x: usize, y: usize, px: [f32; 4]) {
    let i = (y * img.w + x) * 4;
    img.px[i..i + 4].copy_from_slice(&px);
}

/// Applies one of the built-in Movavi Suite video effects; returns `true` if `e.effect` matched.
pub fn apply(img: &mut Image, e: &EffectInstance, cx: &FxCtx) -> bool {
    match e.effect.as_str() {
        "vertical_backdrop" => {
            apply_vertical_backdrop(img, e, cx);
            true
        }
        "highlight_conceal" => {
            apply_highlight_conceal(img, e, cx);
            true
        }
        "capture_overlays" => {
            apply_capture_overlays(img, e, cx);
            true
        }
        "movavi_video_denoise" => {
            apply_video_denoise(img, e, cx);
            true
        }
        "movavi_bg_remove" => {
            apply_bg_remove(img, e, cx);
            true
        }
        "camera_shake" => {
            apply_camera_shake(img, e, cx);
            true
        }
        "tilt_shift" => {
            apply_tilt_shift(img, e, cx);
            true
        }
        "movavi_stabilize" => {
            apply_video_stabilize(img, e, cx);
            true
        }
        _ => false,
    }
}

fn apply_vertical_backdrop(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (seq_w, seq_h) = cx.env.map_or((1920u32, 1080u32), |env| env.sequence_size());
    let target_ar = match choice(e, "target_aspect") {
        1 => 16.0 / 9.0,
        2 => 9.0 / 16.0,
        3 => 1.0,
        _ => (seq_w.max(1) as f32) / (seq_h.max(1) as f32),
    };
    let cur_ar = (img.w.max(1) as f32) / (img.h.max(1) as f32);
    let src = img.clone();

    let (ow, oh) = if (cur_ar - target_ar).abs() < 0.03 {
        (img.w, img.h)
    } else if target_ar >= cur_ar {
        let h = img.h.max(1);
        let w = ((h as f32 * target_ar).round() as usize).clamp(1, 16_384);
        (w, h)
    } else {
        let w = img.w.max(1);
        let h = ((w as f32 / target_ar.max(0.05)).round() as usize).clamp(1, 16_384);
        (w, h)
    };

    let mut canvas = sample_cover_linear(&src, ow, oh);
    let rad = ((f(e, "blur_radius", cx) * cx.px_scale.max(0.25)).round() as usize).clamp(1, 96);
    separable_box_blur(&mut canvas, rad);
    separable_box_blur(&mut canvas, (rad / 2).max(1));

    let keep = (1.0 - (f(e, "darken", cx) / 100.0).clamp(0.0, 0.90)).clamp(0.08, 1.0);
    let vig = (f(e, "vignette", cx) / 100.0).clamp(0.0, 0.85);
    darken_and_vignette(&mut canvas, keep, vig);

    let shadow_strength = (f(e, "shadow", cx) / 100.0).clamp(0.0, 1.0);
    composite_fit_linear(&mut canvas, &src, shadow_strength);
    *img = canvas;
}

fn sample_cover_linear(src: &Image, ow: usize, oh: usize) -> Image {
    let mut out = Image::new(ow, oh);
    let sw = src.w.max(1) as f32;
    let sh = src.h.max(1) as f32;
    let scale = ((ow as f32) / sw).max((oh as f32) / sh);
    let crop_w = ((ow as f32) / scale).min(sw);
    let crop_h = ((oh as f32) / scale).min(sh);
    let ox = (sw - crop_w) * 0.5;
    let oy = (sh - crop_h) * 0.5;

    for y in 0..oh {
        let sy = oy + ((y as f32 + 0.5) / (oh as f32)) * crop_h;
        for x in 0..ow {
            let sx = ox + ((x as f32 + 0.5) / (ow as f32)) * crop_w;
            let mut px = src.sample_bilinear_clamped(sx, sy);
            px[3] = 1.0;
            set_px(&mut out, x, y, px);
        }
    }
    out
}

fn darken_and_vignette(img: &mut Image, keep: f32, vig: f32) {
    let (w, h) = (img.w, img.h);
    for y in 0..h {
        let ny = ((y as f32 + 0.5) / (h as f32)) * 2.0 - 1.0;
        for x in 0..w {
            let nx = ((x as f32 + 0.5) / (w as f32)) * 2.0 - 1.0;
            let mul = (keep * (1.0 - vig * (nx * nx + ny * ny) * 0.5)).clamp(0.0, 1.0);
            let i = (y * w + x) * 4;
            img.px[i] *= mul;
            img.px[i + 1] *= mul;
            img.px[i + 2] *= mul;
            img.px[i + 3] = 1.0;
        }
    }
}

fn composite_fit_linear(dst: &mut Image, src: &Image, shadow_strength: f32) {
    let (ow, oh) = (dst.w, dst.h);
    let scale = ((ow as f32) / (src.w.max(1) as f32)).min((oh as f32) / (src.h.max(1) as f32));
    let fw = ((src.w as f32 * scale).round() as usize).clamp(1, ow);
    let fh = ((src.h as f32 * scale).round() as usize).clamp(1, oh);
    let x0 = (ow - fw) / 2;
    let y0 = (oh - fh) / 2;

    if shadow_strength > 0.01 {
        paint_fit_drop_shadow(dst, (x0, y0, fw, fh), shadow_strength);
    }

    for fy in 0..fh {
        let sy = ((fy as f32 + 0.5) / (fh as f32)) * (src.h as f32);
        for fx in 0..fw {
            let sx = ((fx as f32 + 0.5) / (fw as f32)) * (src.w as f32);
            let fg = src.sample_bilinear_clamped(sx, sy);
            let bg = dst.get(x0 + fx, y0 + fy);
            let fa = fg[3].clamp(0.0, 1.0);
            set_px(
                dst,
                x0 + fx,
                y0 + fy,
                [fg[0] + bg[0] * (1.0 - fa), fg[1] + bg[1] * (1.0 - fa), fg[2] + bg[2] * (1.0 - fa), (fa + bg[3] * (1.0 - fa)).clamp(0.0, 1.0)],
            );
        }
    }
}

fn paint_fit_drop_shadow(dst: &mut Image, (x0, y0, fw, fh): (usize, usize, usize, usize), shadow_strength: f32) {
    let (ow, oh) = (dst.w, dst.h);
    let pad = (ow.min(oh) / 42).clamp(2, 20);
    for y in y0.saturating_sub(pad)..(y0 + fh + pad).min(oh) {
        for x in x0.saturating_sub(pad)..(x0 + fw + pad).min(ow) {
            if x >= x0 && x < x0 + fw && y >= y0 && y < y0 + fh {
                continue;
            }
            let dx = if x < x0 { x0 - x } else { x.saturating_sub(x0 + fw - 1) };
            let dy = if y < y0 { y0 - y } else { y.saturating_sub(y0 + fh - 1) };
            let d = ((dx * dx + dy * dy) as f32).sqrt() / (pad as f32);
            if d < 1.0 {
                let shade = (1.0 - 0.55 * shadow_strength * (1.0 - d)).clamp(0.0, 1.0);
                let i = (y * ow + x) * 4;
                dst.px[i] *= shade;
                dst.px[i + 1] *= shade;
                dst.px[i + 2] *= shade;
            }
        }
    }
}

fn separable_box_blur(img: &mut Image, radius: usize) {
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 || radius == 0 {
        return;
    }
    let mut tmp = img.px.clone();
    for y in 0..h {
        for x in 0..w {
            let xl = x.saturating_sub(radius);
            let xh = (x + radius).min(w - 1);
            let inv = 1.0 / ((xh - xl + 1) as f32);
            let mut sum = [0.0f32; 4];
            for k in xl..=xh {
                let p = img.get(k, y);
                for c in 0..4 {
                    sum[c] += p[c];
                }
            }
            let di = (y * w + x) * 4;
            for c in 0..4 {
                tmp[di + c] = sum[c] * inv;
            }
        }
    }
    for y in 0..h {
        let yl = y.saturating_sub(radius);
        let yh = (y + radius).min(h - 1);
        let inv = 1.0 / ((yh - yl + 1) as f32);
        for x in 0..w {
            let mut sum = [0.0f32; 4];
            for k in yl..=yh {
                let si = (k * w + x) * 4;
                for c in 0..4 {
                    sum[c] += tmp[si + c];
                }
            }
            let di = (y * w + x) * 4;
            for c in 0..4 {
                img.px[di + c] = sum[c] * inv;
            }
        }
    }
}

fn apply_highlight_conceal(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 {
        return;
    }
    let mode = choice(e, "mode");
    let is_rect = choice(e, "shape") == 1;
    let center = point(e, "center", cx, img);
    let hx = ((f(e, "width", cx) / 100.0).clamp(0.02, 1.0) * (w as f32)) * 0.5;
    let hy = ((f(e, "height", cx) / 100.0).clamp(0.02, 1.0) * (h as f32)) * 0.5;
    let strength = (f(e, "strength", cx) / 100.0).clamp(0.05, 1.0);
    let feather = (f(e, "feather", cx) / 100.0).clamp(0.0, 0.5);
    let outline_lin = srgb_col_to_linear(color(e, "outline_color", cx));

    let alt_img = match mode {
        0 => {
            let block = ((strength * 32.0 * cx.px_scale.max(0.25)).round() as usize).clamp(2, 64);
            Some(pixelate_image(img, block))
        }
        1 => {
            let mut copy = img.clone();
            let rad = ((strength * 24.0 * cx.px_scale.max(0.25)).round() as usize).clamp(2, 64);
            separable_box_blur(&mut copy, rad);
            Some(copy)
        }
        _ => None,
    };

    let (cx_px, cy_px) = (center.x as f32, center.y as f32);
    for y in 0..h {
        for x in 0..w {
            let dx = ((x as f32 + 0.5) - cx_px).abs() / hx.max(1.0);
            let dy = ((y as f32 + 0.5) - cy_px).abs() / hy.max(1.0);
            let dist = if is_rect { dx.max(dy) } else { (dx * dx + dy * dy).sqrt() };
            let inside = smooth_step_inside(dist, feather);
            let cur = img.get(x, y);
            match mode {
                0 | 1 => {
                    if inside > 0.0
                        && let Some(ref alt) = alt_img
                    {
                        set_px(img, x, y, lerp4(cur, alt.get(x, y), inside));
                    }
                }
                2 => {
                    let dim = (1.0 - strength * 0.85 * (1.0 - inside)).clamp(0.0, 1.0);
                    set_px(img, x, y, [cur[0] * dim, cur[1] * dim, cur[2] * dim, cur[3]]);
                }
                _ => {
                    let stroke_norm = ((2.0 + strength * 6.0) * cx.px_scale.max(0.25)) / hx.min(hy).max(2.0);
                    let ring = (1.0 - ((dist - 1.0).abs() / stroke_norm.max(0.01)).clamp(0.0, 1.0)) * outline_lin[3];
                    if ring > 0.0 {
                        set_px(img, x, y, over_premul(cur, outline_lin, ring));
                    }
                }
            }
        }
    }
}

fn pixelate_image(src: &Image, block: usize) -> Image {
    let mut out = src.clone();
    let (w, h) = (src.w, src.h);
    let mut by = 0usize;
    while by < h {
        let ye = (by + block).min(h);
        let mut bx = 0usize;
        while bx < w {
            let xe = (bx + block).min(w);
            let mut sum = [0.0f32; 4];
            let mut cnt = 0.0f32;
            for y in by..ye {
                for x in bx..xe {
                    let p = src.get(x, y);
                    for c in 0..4 {
                        sum[c] += p[c];
                    }
                    cnt += 1.0;
                }
            }
            let inv = 1.0 / cnt.max(1.0);
            let avg = [sum[0] * inv, sum[1] * inv, sum[2] * inv, sum[3] * inv];
            for y in by..ye {
                for x in bx..xe {
                    set_px(&mut out, x, y, avg);
                }
            }
            bx += block;
        }
        by += block;
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Movavi 2027 Quick AI Video Denoise (`movavi_video_denoise`)
// ---------------------------------------------------------------------------------------------

fn apply_video_denoise(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (w, h) = (img.w, img.h);
    if w < 3 || h < 3 {
        return;
    }
    let preset_mul = match choice(e, "preset") {
        1 => 1.35, // Smartphone High-ISO
        2 => 1.15, // Action Cam Grain
        _ => 1.0,
    };
    let luma_s = ((f(e, "luma_strength", cx) / 100.0) * preset_mul).clamp(0.0, 1.0);
    let chroma_s = ((f(e, "chroma_strength", cx) / 100.0) * preset_mul).clamp(0.0, 1.0);
    if luma_s <= 0.005 && chroma_s <= 0.005 {
        return;
    }
    let edge_p = (f(e, "edge_preserve", cx) / 100.0).clamp(0.05, 1.0);
    let sigma_y = (0.015 + 0.14 * luma_s) * (1.25 - 0.85 * edge_p);
    let sigma_c = (0.025 + 0.22 * chroma_s) * (1.20 - 0.65 * edge_p);
    let src = img.clone();
    let rad: isize = if (luma_s.max(chroma_s) * cx.px_scale.max(0.5)) > 0.55 { 2 } else { 1 };

    for y in 0..h {
        for x in 0..w {
            let c0 = src.get(x, y);
            if c0[3] <= 1e-4 {
                continue;
            }
            let (y0, cb0, cr0) = lin_to_ycbcr(c0);
            let (mut wy_sum, mut wc_sum) = (1.0f32, 1.0f32);
            let (mut y_acc, mut cb_acc, mut cr_acc) = (y0, cb0, cr0);
            for dy in -rad..=rad {
                let ny = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                for dx in -rad..=rad {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                    let nb = src.get(nx, ny);
                    let (yn, cbn, crn) = lin_to_ycbcr(nb);
                    let spatial = if dx.abs() + dy.abs() <= 1 { 0.85 } else { 0.55 };
                    let dy_diff = (yn - y0).abs();
                    let dc_diff = (cbn - cb0).abs() + (crn - cr0).abs();
                    let wy = spatial / (1.0 + (dy_diff / sigma_y.max(1e-4)).powi(2));
                    let wc = spatial / (1.0 + ((dc_diff + dy_diff * 0.5) / sigma_c.max(1e-4)).powi(2));
                    wy_sum += wy;
                    wc_sum += wc;
                    y_acc += yn * wy;
                    cb_acc += cbn * wc;
                    cr_acc += crn * wc;
                }
            }
            let yf = y0 * (1.0 - luma_s) + (y_acc / wy_sum) * luma_s;
            let cbf = cb0 * (1.0 - chroma_s) + (cb_acc / wc_sum) * chroma_s;
            let crf = cr0 * (1.0 - chroma_s) + (cr_acc / wc_sum) * chroma_s;
            set_px(img, x, y, ycbcr_to_lin(yf, cbf, crf, c0[3]));
        }
    }
}

fn lin_to_ycbcr(px: [f32; 4]) -> (f32, f32, f32) {
    let a = px[3].max(1e-5);
    let (r, g, b_ch) = (px[0] / a, px[1] / a, px[2] / a);
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b_ch;
    (y, b_ch - y, r - y)
}

fn ycbcr_to_lin(y: f32, cb: f32, cr: f32, a: f32) -> [f32; 4] {
    let r = (y + cr).max(0.0);
    let b_ch = (y + cb).max(0.0);
    let g = ((y - 0.2126 * r - 0.0722 * b_ch) / 0.7152).max(0.0);
    [r * a, g * a, b_ch * a, a]
}

// ---------------------------------------------------------------------------------------------
// Movavi 2027 AI Video Background Removal (`movavi_bg_remove`)
// ---------------------------------------------------------------------------------------------

fn apply_bg_remove(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (w, h) = (img.w, img.h);
    if w < 4 || h < 4 {
        return;
    }
    let mode = choice(e, "mode");
    let backdrop_mode = choice(e, "backdrop");
    let bd_col = srgb_col_to_linear(color(e, "backdrop_color", cx));
    let sens = (f(e, "sensitivity", cx) / 100.0).clamp(0.05, 1.0);
    let feather = (f(e, "feather", cx) / 100.0).clamp(0.02, 0.6);
    let spill = (f(e, "spill_suppress", cx) / 100.0).clamp(0.0, 1.0);

    let bg_mean = estimate_border_background_color(img);
    let blurred_bg = (backdrop_mode == 2).then(|| {
        let mut c = img.clone();
        separable_box_blur(&mut c, (12.0 * cx.px_scale.max(0.5)).round().max(3.0) as usize);
        c
    });

    let thresh = 0.08 + (1.0 - sens) * 0.42;
    for y in 0..h {
        let ny = ((y as f32 + 0.5) / (h as f32)) * 2.0 - 1.0;
        for x in 0..w {
            let nx = ((x as f32 + 0.5) / (w as f32)) * 2.0 - 1.0;
            let cur = img.get(x, y);
            let ca = cur[3].max(1e-5);
            let rgb = [cur[0] / ca, cur[1] / ca, cur[2] / ca];
            let color_dist = ((rgb[0] - bg_mean[0]).powi(2) + (rgb[1] - bg_mean[1]).powi(2) + (rgb[2] - bg_mean[2]).powi(2)).sqrt();
            let center_prior = match mode {
                0 => (1.0 - (nx * nx * 0.55 + ny * ny * 0.40)).clamp(0.0, 1.0) * 0.16,
                2 => 0.0,
                _ => (1.0 - (nx * nx * 0.35 + ny * ny * 0.25)).clamp(0.0, 1.0) * 0.08,
            };
            let fg_matte = (((color_dist + center_prior) - thresh) / feather.max(0.02)).clamp(0.0, 1.0);
            let clean_rgb = suppress_bg_spill(rgb, bg_mean, (1.0 - fg_matte) * spill);
            let fg_premul = [clean_rgb[0] * fg_matte * ca, clean_rgb[1] * fg_matte * ca, clean_rgb[2] * fg_matte * ca, fg_matte * ca];
            let out = composite_replacement_backdrop(fg_premul, backdrop_mode, bd_col, blurred_bg.as_ref(), (x, y, h));
            set_px(img, x, y, out);
        }
    }
}

fn estimate_border_background_color(img: &Image) -> [f32; 3] {
    let (w, h) = (img.w, img.h);
    let mut sum = [0.0f32; 3];
    let mut cnt = 0.0f32;
    for x in 0..w {
        for &y in &[0, h - 1] {
            let p = img.get(x, y);
            let a = p[3].max(1e-5);
            sum[0] += p[0] / a;
            sum[1] += p[1] / a;
            sum[2] += p[2] / a;
            cnt += 1.0;
        }
    }
    for y in 1..h.saturating_sub(1) {
        for &x in &[0, w - 1] {
            let p = img.get(x, y);
            let a = p[3].max(1e-5);
            sum[0] += p[0] / a;
            sum[1] += p[1] / a;
            sum[2] += p[2] / a;
            cnt += 1.0;
        }
    }
    let inv = 1.0 / cnt.max(1.0);
    [sum[0] * inv, sum[1] * inv, sum[2] * inv]
}

fn suppress_bg_spill(rgb: [f32; 3], bg: [f32; 3], weight: f32) -> [f32; 3] {
    let w = weight.clamp(0.0, 0.85);
    let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    let dom = if bg[1] >= bg[0] && bg[1] >= bg[2] {
        1
    } else if bg[2] >= bg[0] {
        2
    } else {
        0
    };
    let mut out = rgb;
    out[dom] = out[dom] * (1.0 - w) + luma.min(out[dom]) * w;
    out
}

fn composite_replacement_backdrop(
    fg: [f32; 4],
    backdrop_mode: u32,
    bd_col: [f32; 4],
    blurred_bg: Option<&Image>,
    (x, y, h): (usize, usize, usize),
) -> [f32; 4] {
    let fa = fg[3].clamp(0.0, 1.0);
    match backdrop_mode {
        1 => [
            fg[0] + bd_col[0] * bd_col[3] * (1.0 - fa),
            fg[1] + bd_col[1] * bd_col[3] * (1.0 - fa),
            fg[2] + bd_col[2] * bd_col[3] * (1.0 - fa),
            (fa + bd_col[3] * (1.0 - fa)).clamp(0.0, 1.0),
        ],
        2 => {
            let bg = blurred_bg.map_or([0.0, 0.0, 0.0, 1.0], |b_img| b_img.get(x, y));
            [fg[0] + bg[0] * (1.0 - fa), fg[1] + bg[1] * (1.0 - fa), fg[2] + bg[2] * (1.0 - fa), 1.0]
        }
        3 => {
            let gy = (y as f32) / (h.max(1) as f32);
            let grad = [bd_col[0] * (1.25 - 0.55 * gy), bd_col[1] * (1.15 - 0.45 * gy), bd_col[2] * (1.35 - 0.40 * gy)];
            [fg[0] + grad[0] * (1.0 - fa), fg[1] + grad[1] * (1.0 - fa), fg[2] + grad[2] * (1.0 - fa), 1.0]
        }
        _ => fg,
    }
}

// ---------------------------------------------------------------------------------------------
// Movavi Camera Shake (`camera_shake`) & Tilt-Shift (`tilt_shift`)
// ---------------------------------------------------------------------------------------------

fn apply_camera_shake(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (w, h) = (img.w, img.h);
    if w < 2 || h < 2 {
        return;
    }
    let amp = (f(e, "amplitude", cx) / 100.0).clamp(0.0, 1.0);
    if amp <= 1e-4 {
        return;
    }
    let freq = f(e, "frequency", cx).clamp(0.2, 30.0);
    let rot_amt = (f(e, "rotation_shake", cx) / 100.0).clamp(0.0, 1.0);
    let t = (cx.seconds as f32) * freq * std::f32::consts::TAU;

    let max_shift_x = (w as f32) * 0.065 * amp;
    let max_shift_y = (h as f32) * 0.065 * amp;
    let dx = max_shift_x * (0.65 * (t * 1.13).sin() + 0.35 * (t * 2.41 + 0.8).cos());
    let dy = max_shift_y * (0.60 * (t * 0.97 + 1.3).cos() + 0.40 * (t * 2.17).sin());
    let angle = (0.055 * amp * rot_amt) * (t * 1.37 + 0.4).sin();
    let zoom = if b(e, "zoom_safe") { 1.0 + 0.14 * amp + angle.abs() * 1.5 } else { 1.0 };

    let (ca, sa) = (angle.cos() / zoom, angle.sin() / zoom);
    let (cx_f, cy_f) = (w as f32 * 0.5, h as f32 * 0.5);
    let src = img.clone();
    for y in 0..h {
        let ry = (y as f32 + 0.5) - cy_f - dy;
        for x in 0..w {
            let rx = (x as f32 + 0.5) - cx_f - dx;
            let sx = cx_f + rx * ca - ry * sa;
            let sy = cy_f + rx * sa + ry * ca;
            set_px(img, x, y, src.sample_bilinear_clamped(sx, sy));
        }
    }
}

fn apply_tilt_shift(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (w, h) = (img.w, img.h);
    if w < 2 || h < 2 {
        return;
    }
    let focus_y = (f(e, "focus_y", cx) / 100.0).clamp(0.0, 1.0);
    let half_band = (f(e, "focus_width", cx) / 100.0).clamp(0.02, 0.9) * 0.5;
    let feather = (f(e, "feather", cx) / 100.0).clamp(0.01, 0.6);
    let rad = ((f(e, "blur_radius", cx) * cx.px_scale.max(0.25)).round() as usize).clamp(1, 64);
    let sat_boost = 1.0 + (f(e, "saturation_boost", cx) / 100.0).clamp(0.0, 1.0);

    let mut blurred = img.clone();
    separable_box_blur(&mut blurred, rad);
    separable_box_blur(&mut blurred, (rad / 2).max(1));

    for y in 0..h {
        let ny = (y as f32 + 0.5) / (h as f32);
        let dist = ((ny - focus_y).abs() - half_band).max(0.0);
        let blur_mix = (dist / feather).clamp(0.0, 1.0);
        for x in 0..w {
            let sharp = img.get(x, y);
            let defoc = blurred.get(x, y);
            let mut mixed = lerp4(sharp, defoc, blur_mix);
            if sat_boost > 1.001 && mixed[3] > 1e-4 {
                let lum = 0.2126 * mixed[0] + 0.7152 * mixed[1] + 0.0722 * mixed[2];
                mixed[0] = (lum + (mixed[0] - lum) * sat_boost).max(0.0);
                mixed[1] = (lum + (mixed[1] - lum) * sat_boost).max(0.0);
                mixed[2] = (lum + (mixed[2] - lum) * sat_boost).max(0.0);
            }
            set_px(img, x, y, mixed);
        }
    }
}

fn apply_video_stabilize(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (w, h) = (img.w, img.h);
    if w < 2 || h < 2 {
        return;
    }
    let smooth = (f(e, "smoothness", cx) / 100.0).clamp(0.0, 1.0);
    let max_crop = (f(e, "max_crop", cx) / 100.0).clamp(0.01, 0.25);
    let off_x_pct = (f(e, "offset_x", cx) / 100.0).clamp(-0.25, 0.25);
    let off_y_pct = (f(e, "offset_y", cx) / 100.0).clamp(-0.25, 0.25);
    let roll_comp = (f(e, "roll_comp", cx) / 100.0).clamp(0.0, 1.0);

    // Edge-safe crop zoom guarantees zero black borders for the applied translation & tilt compensation.
    let needed_zoom = 1.0 + 2.0 * (off_x_pct.abs().max(off_y_pct.abs())) + 0.02 * smooth;
    let zoom = needed_zoom.max(1.0 + max_crop * (0.35 + 0.65 * smooth)).clamp(1.0, 1.45);
    let inv_zoom = 1.0 / zoom;
    let dx = off_x_pct * (w as f32) * smooth;
    let dy = off_y_pct * (h as f32) * smooth;
    let tilt = -off_x_pct * 0.08 * roll_comp * smooth;
    let (ca, sa) = (tilt.cos() * inv_zoom, tilt.sin() * inv_zoom);
    let (cx_f, cy_f) = (w as f32 * 0.5, h as f32 * 0.5);

    let src = img.clone();
    for y in 0..h {
        let ry = (y as f32 + 0.5) - cy_f + dy;
        let row_shear = ((y as f32 / (h as f32)) - 0.5) * off_x_pct * (w as f32) * 0.12 * roll_comp;
        for x in 0..w {
            let rx = (x as f32 + 0.5) - cx_f + dx - row_shear;
            let sx = cx_f + rx * ca - ry * sa;
            let sy = cy_f + rx * sa + ry * ca;
            set_px(img, x, y, src.sample_bilinear_clamped(sx, sy));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Screen Capture Overlays + Gecata Game HUD + Live Drawing + `EffectPIPShape`
// ---------------------------------------------------------------------------------------------

fn apply_capture_overlays(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let scale = cx.px_scale.max(0.25);
    let cursor = point(e, "cursor_pos", cx, img);
    let (cx_px, cy_px) = (cursor.x as f32, cursor.y as f32);

    let halo_r = f(e, "halo_radius", cx) * scale;
    if halo_r > 1.0 {
        paint_filled_circle(img, cx_px, cy_px, halo_r, srgb_col_to_linear(color(e, "halo_color", cx)));
    }

    let ripple_pct = (f(e, "click_ripple", cx) / 100.0).clamp(0.0, 1.0);
    if ripple_pct > 0.01 && ripple_pct < 0.999 {
        let btn_col = match choice(e, "click_button") {
            1 => [0.28, 0.66, 1.0, 0.92],
            2 => [0.47, 0.90, 0.55, 0.92],
            _ => [1.0, 0.36, 0.36, 0.92],
        };
        let r = (8.0 + 44.0 * ripple_pct) * scale;
        let alpha = (1.0 - ripple_pct).clamp(0.0, 1.0);
        paint_ring(img, cx_px, cy_px, r, 2.5 * scale, srgb_col_to_linear([btn_col[0], btn_col[1], btn_col[2], btn_col[3] * alpha]));
    }

    if b(e, "show_arrow") {
        let start = point(e, "arrow_start", cx, img);
        paint_tapered_arrow(img, (start.x as f32, start.y as f32), (cx_px, cy_px), scale, srgb_col_to_linear(color(e, "arrow_color", cx)));
    }

    let draw_shape = choice(e, "live_draw_shape");
    if draw_shape > 0 {
        let p0 = point(e, "arrow_start", cx, img);
        let p1 = point(e, "draw_end", cx, img);
        paint_live_draw_shape(img, draw_shape, (p0.x as f32, p0.y as f32), (p1.x as f32, p1.y as f32), scale, srgb_col_to_linear(color(e, "arrow_color", cx)));
    }

    let step_num = f(e, "step_badge", cx).round() as u32;
    if step_num > 0 {
        paint_step_badge(img, cx_px + 22.0 * scale, cy_px - 22.0 * scale, 14.0 * scale, step_num);
    }

    let ks = text(e, "keystroke").trim();
    if !ks.is_empty() {
        paint_keystroke_hud(img, ks, scale);
    }

    if b(e, "gecata_hud") {
        let fps = f(e, "gecata_fps", cx).round().clamp(0.0, 999.0) as u32;
        let gpu = f(e, "gecata_gpu_load", cx).round().clamp(0.0, 100.0) as u32;
        let mbps = f(e, "gecata_bitrate", cx).clamp(0.0, 200.0);
        paint_gecata_game_hud(img, fps, gpu, mbps, scale);
    }

    let pip_shape = choice(e, "pip_shape");
    if pip_shape > 0 {
        let corner = choice(e, "pip_corner");
        let size_pct = (f(e, "pip_size", cx) / 100.0).clamp(0.08, 0.48);
        paint_webcam_pip_frame(img, pip_shape, corner, size_pct, scale);
    }
}

fn paint_gecata_game_hud(img: &mut Image, fps: u32, gpu: u32, mbps: f32, scale: f32) {
    let cell = (scale.round() as usize).clamp(1, 3);
    let pad_x = 8 * cell;
    let pad_y = 5 * cell;
    let dot_space = 10 * cell;
    let margin = 10 * cell;
    let avail_chars = img.w.saturating_sub(margin * 2 + pad_x * 2 + dot_space) / (6 * cell).max(1);
    if avail_chars < 8 {
        return;
    }
    let full = format!("GECATA {fps} FPS | GPU {gpu}% | {mbps:.1}M | REC");
    let hud_str = if full.len() <= avail_chars { full } else { format!("GECATA {fps} FPS | REC") };
    let chars: Vec<char> = hud_str.chars().take(avail_chars).collect();
    let box_w = chars.len() * 6 * cell + pad_x * 2 + dot_space;
    let box_h = 7 * cell + pad_y * 2;
    if margin + box_w >= img.w || margin + box_h >= img.h {
        return;
    }
    let bg = srgb_col_to_linear([0.07, 0.08, 0.12, 0.88]);
    let accent_top = srgb_col_to_linear([0.0, 0.86, 0.48, 0.95]);
    for y in margin..(margin + box_h) {
        let c = if y < margin + (2 * cell).max(1) { accent_top } else { bg };
        for x in margin..(margin + box_w) {
            set_px(img, x, y, over_premul(img.get(x, y), c, c[3]));
        }
    }
    let rec_col = srgb_col_to_linear([1.0, 0.22, 0.24, 1.0]);
    paint_filled_circle(img, (margin + pad_x + 3 * cell) as f32, (margin + box_h / 2) as f32, (3 * cell) as f32, rec_col);

    let emerald = srgb_col_to_linear([0.18, 0.96, 0.56, 1.0]);
    let white = [1.0, 1.0, 1.0, 1.0];
    for (idx, &ch) in chars.iter().enumerate() {
        let col = if idx < 14 { emerald } else { white };
        draw_5x7_char(img, (margin + pad_x + dot_space + idx * 6 * cell) as isize, (margin + pad_y) as isize, ch, cell, col);
    }
}

fn paint_live_draw_shape(img: &mut Image, shape: u32, (x0, y0): (f32, f32), (x1, y1): (f32, f32), scale: f32, col: [f32; 4]) {
    let min_x = (x0.min(x1).floor().max(0.0) as usize).min(img.w);
    let max_x = (x0.max(x1).ceil().max(0.0) as usize).min(img.w);
    let min_y = (y0.min(y1).floor().max(0.0) as usize).min(img.h);
    let max_y = (y0.max(y1).ceil().max(0.0) as usize).min(img.h);
    let stroke = (3.0 * scale).max(1.5) as usize;
    match shape {
        1 => {
            let fill = [col[0], col[1], col[2], (col[3] * 0.22).clamp(0.0, 0.5)];
            for y in min_y..max_y {
                for x in min_x..max_x {
                    let on_border = x < min_x + stroke || x + stroke >= max_x || y < min_y + stroke || y + stroke >= max_y;
                    let c = if on_border { col } else { fill };
                    set_px(img, x, y, over_premul(img.get(x, y), c, c[3]));
                }
            }
        }
        2 => {
            let cx = (x0 + x1) * 0.5;
            let cy = (y0 + y1) * 0.5;
            let r = ((x1 - x0).abs().max((y1 - y0).abs()) * 0.5).max(8.0 * scale);
            paint_ring(img, cx, cy, r, 2.2 * scale, col);
        }
        _ => {
            let y_bar = max_y.min(img.h.saturating_sub(1));
            for y in y_bar.saturating_sub(stroke)..=(y_bar + stroke).min(img.h.saturating_sub(1)) {
                for x in min_x..max_x {
                    set_px(img, x, y, over_premul(img.get(x, y), col, col[3]));
                }
            }
        }
    }
}

fn paint_webcam_pip_frame(img: &mut Image, pip_shape: u32, corner: u32, size_pct: f32, scale: f32) {
    let pw = ((img.w as f32 * size_pct).round() as usize).clamp(16, img.w / 2);
    let ph = if pip_shape == 1 || pip_shape == 3 { pw } else { (pw * 9 / 16).max(12) };
    let margin = ((16.0 * scale).round() as usize).min(img.w / 8).min(img.h / 8);
    if pw + margin >= img.w || ph + margin >= img.h {
        return;
    }
    let (x0, y0) = match corner {
        1 => (margin, img.h - ph - margin),
        2 => (img.w - pw - margin, margin),
        3 => (margin, margin),
        _ => (img.w - pw - margin, img.h - ph - margin),
    };
    let cx = x0 as f32 + pw as f32 * 0.5;
    let cy = y0 as f32 + ph as f32 * 0.5;
    let ring_col = srgb_col_to_linear([0.0, 0.68, 1.0, 0.95]);
    let slate = srgb_col_to_linear([0.11, 0.14, 0.20, 0.72]);
    let rad = (pw.min(ph) as f32) * 0.5;

    for y in y0..(y0 + ph) {
        for x in x0..(x0 + pw) {
            let dx = (x as f32 + 0.5) - cx;
            let dy = (y as f32 + 0.5) - cy;
            let dist = match pip_shape {
                1 => (dx * dx + dy * dy).sqrt() / rad.max(1.0),
                3 => ((dx.abs() * 0.866 + dy.abs() * 0.5).max(dy.abs())) / (rad * 0.92).max(1.0),
                _ => (dx.abs() / (pw as f32 * 0.5)).max(dy.abs() / (ph as f32 * 0.5)),
            };
            if dist <= 1.0 {
                let border_band = (1.0 - ((1.0 - dist) * rad / (2.5 * scale).max(1.5)).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                let base = over_premul(img.get(x, y), slate, slate[3] * 0.35);
                set_px(img, x, y, over_premul(base, ring_col, border_band * ring_col[3]));
            }
        }
    }
}

fn paint_filled_circle(img: &mut Image, cx: f32, cy: f32, r: f32, col: [f32; 4]) {
    let x0 = ((cx - r - 1.0).floor().max(0.0)) as usize;
    let x1 = ((cx + r + 1.0).ceil() as usize).min(img.w);
    let y0 = ((cy - r - 1.0).floor().max(0.0)) as usize;
    let y1 = ((cy + r + 1.0).ceil() as usize).min(img.h);
    for y in y0..y1 {
        for x in x0..x1 {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let cov = (r + 0.5 - d).clamp(0.0, 1.0) * col[3];
            if cov > 0.0 {
                set_px(img, x, y, over_premul(img.get(x, y), col, cov));
            }
        }
    }
}

fn paint_ring(img: &mut Image, cx: f32, cy: f32, r: f32, half_thick: f32, col: [f32; 4]) {
    let outer = r + half_thick + 1.0;
    let x0 = ((cx - outer).floor().max(0.0)) as usize;
    let x1 = ((cx + outer).ceil() as usize).min(img.w);
    let y0 = ((cy - outer).floor().max(0.0)) as usize;
    let y1 = ((cy + outer).ceil() as usize).min(img.h);
    for y in y0..y1 {
        for x in x0..x1 {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let cov = (half_thick + 0.5 - (d - r).abs()).clamp(0.0, 1.0) * col[3];
            if cov > 0.0 {
                set_px(img, x, y, over_premul(img.get(x, y), col, cov));
            }
        }
    }
}

fn paint_tapered_arrow(img: &mut Image, (sx, sy): (f32, f32), (ex, ey): (f32, f32), scale: f32, col: [f32; 4]) {
    let (dx, dy) = (ex - sx, ey - sy);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 4.0 {
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let (px, py) = (-uy, ux);
    let head_len = (22.0 * scale).min(len * 0.45);
    let head_half = 11.0 * scale;
    let shaft_len = (len - head_len).max(1.0);

    let min_x = (sx.min(ex) - head_half - 4.0).floor().max(0.0) as usize;
    let max_x = ((sx.max(ex) + head_half + 4.0).ceil() as usize).min(img.w);
    let min_y = (sy.min(ey) - head_half - 4.0).floor().max(0.0) as usize;
    let max_y = ((sy.max(ey) + head_half + 4.0).ceil() as usize).min(img.h);

    for y in min_y..max_y {
        for x in min_x..max_x {
            let rx = (x as f32 + 0.5) - sx;
            let ry = (y as f32 + 0.5) - sy;
            let along = rx * ux + ry * uy;
            let perp = (rx * px + ry * py).abs();
            let half_w = if along >= 0.0 && along <= shaft_len {
                (1.5 + 4.5 * (along / shaft_len)) * scale
            } else if along > shaft_len && along <= len {
                head_half * ((len - along) / head_len.max(1.0))
            } else {
                -1.0
            };
            if half_w > 0.0 {
                let cov = (half_w + 0.5 - perp).clamp(0.0, 1.0) * col[3];
                if cov > 0.0 {
                    set_px(img, x, y, over_premul(img.get(x, y), col, cov));
                }
            }
        }
    }
}

fn paint_step_badge(img: &mut Image, cx: f32, cy: f32, r: f32, number: u32) {
    let accent = srgb_col_to_linear([0.0, 0.56, 1.0, 1.0]);
    paint_filled_circle(img, cx, cy, r, accent);
    paint_ring(img, cx, cy, r, 1.2, [1.0, 1.0, 1.0, 1.0]);
    let label = number.min(99).to_string();
    let gw = 5usize;
    let total_w = label.len() * (gw + 1) - 1;
    let gx0 = (cx - (total_w as f32) * 0.5).round() as isize;
    let gy0 = (cy - 3.5).round() as isize;
    for (idx, ch) in label.chars().enumerate() {
        draw_5x7_char(img, gx0 + (idx * (gw + 1)) as isize, gy0, ch, 1, [1.0, 1.0, 1.0, 1.0]);
    }
}

fn paint_keystroke_hud(img: &mut Image, label: &str, scale: f32) {
    let cell = (scale.round() as usize).clamp(1, 3);
    let chars: Vec<char> = label.chars().take(28).collect();
    let text_w = chars.len() * 6 * cell;
    let text_h = 7 * cell;
    let pad_x = 8 * cell;
    let pad_y = 5 * cell;
    let box_w = text_w + pad_x * 2;
    let box_h = text_h + pad_y * 2;
    if box_w >= img.w || box_h >= img.h {
        return;
    }
    let x0 = (img.w - box_w) / 2;
    let y0 = img.h.saturating_sub(box_h + 12 * cell);
    let bg = srgb_col_to_linear([0.10, 0.11, 0.15, 0.86]);
    for y in y0..(y0 + box_h).min(img.h) {
        for x in x0..(x0 + box_w).min(img.w) {
            set_px(img, x, y, over_premul(img.get(x, y), bg, bg[3]));
        }
    }
    for (idx, &ch) in chars.iter().enumerate() {
        draw_5x7_char(img, (x0 + pad_x + idx * 6 * cell) as isize, (y0 + pad_y) as isize, ch, cell, [1.0, 1.0, 1.0, 1.0]);
    }
}

fn draw_5x7_char(img: &mut Image, x0: isize, y0: isize, ch: char, scale: usize, col: [f32; 4]) {
    let rows = glyph_5x7(ch.to_ascii_uppercase());
    for (ry, &bits) in rows.iter().enumerate() {
        for rx in 0..5usize {
            if ((bits >> (4 - rx)) & 1) == 0 {
                continue;
            }
            for sy in 0..scale {
                for sx in 0..scale {
                    let px = x0 + (rx * scale + sx) as isize;
                    let py = y0 + (ry * scale + sy) as isize;
                    if px >= 0 && py >= 0 && (px as usize) < img.w && (py as usize) < img.h {
                        set_px(img, px as usize, py as usize, col);
                    }
                }
            }
        }
    }
}

/// Complete 5×7 printable ASCII bitmap font (`A..=Z`, `0..=9`, modifiers & punctuation) so no
/// keystroke shortcut (`Ctrl+Alt+Shift+B`, `Win+G`, `Cmd+K`, `F1..F12`) renders as hollow boxes.
pub fn glyph_5x7(ch: char) -> [u8; 7] {
    if ch.is_ascii_uppercase() {
        return ALPHA_5X7[(ch as usize) - ('A' as usize)];
    }
    if ch.is_ascii_digit() {
        return DIGIT_5X7[(ch as usize) - ('0' as usize)];
    }
    if ch.is_ascii_lowercase() {
        return ALPHA_5X7[(ch.to_ascii_uppercase() as usize) - ('A' as usize)];
    }
    punct_5x7(ch)
}

const DIGIT_5X7: [[u8; 7]; 10] = [
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E], // 0
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E], // 1
    [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F], // 2
    [0x1F, 0x02, 0x04, 0x06, 0x01, 0x11, 0x0E], // 3
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02], // 4
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E], // 5
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E], // 6
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08], // 7
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E], // 8
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C], // 9
];

const ALPHA_5X7: [[u8; 7]; 26] = [
    [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11], // A
    [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E], // B
    [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E], // C
    [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E], // D
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F], // E
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10], // F
    [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0E], // G
    [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11], // H
    [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E], // I
    [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C], // J
    [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11], // K
    [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F], // L
    [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11], // M
    [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11], // N
    [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E], // O
    [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10], // P
    [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D], // Q
    [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11], // R
    [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E], // S
    [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04], // T
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E], // U
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04], // V
    [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11], // W
    [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11], // X
    [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04], // Y
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F], // Z
];

fn punct_5x7(ch: char) -> [u8; 7] {
    match ch {
        ' ' => [0; 7],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '?' => [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04],
        '(' | '[' => [0x06, 0x08, 0x08, 0x08, 0x08, 0x08, 0x06],
        ')' | ']' => [0x0C, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0C],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '*' => [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        _ => [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04],
    }
}

fn srgb_col_to_linear(c: [f32; 4]) -> [f32; 4] {
    [srgb_to_linear(c[0].clamp(0.0, 1.0)), srgb_to_linear(c[1].clamp(0.0, 1.0)), srgb_to_linear(c[2].clamp(0.0, 1.0)), c[3].clamp(0.0, 1.0)]
}

fn smooth_step_inside(dist: f32, feather: f32) -> f32 {
    if dist <= 1.0 - feather {
        1.0
    } else if dist >= 1.0 + feather {
        0.0
    } else {
        ((1.0 + feather - dist) / (2.0 * feather).max(1e-5)).clamp(0.0, 1.0)
    }
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let k = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k, a[3] + (b[3] - a[3]) * k]
}

fn over_premul(dst: [f32; 4], src_straight_lin: [f32; 4], cov: f32) -> [f32; 4] {
    let a = cov.clamp(0.0, 1.0);
    [
        src_straight_lin[0] * a + dst[0] * (1.0 - a),
        src_straight_lin[1] * a + dst[1] * (1.0 - a),
        src_straight_lin[2] * a + dst[2] * (1.0 - a),
        (a + dst[3] * (1.0 - a)).clamp(0.0, 1.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::{apply, glyph_5x7, set_px};
    use crate::effects::FxCtx;
    use crate::image::Image;
    use filmcraft_color::WorkingSpace;
    use filmcraft_project::{Param, ParamValue, find_effect};
    use filmcraft_time::Tick;

    fn test_ctx(sec: f64) -> FxCtx<'static> {
        FxCtx {
            t: Tick::from_seconds_f64(sec),
            px_scale: 1.0,
            mask_scale: 1.0,
            seconds: sec,
            timecode: "00:00:00:00",
            clip_name: "Test",
            project: None,
            env: None,
            frame_rate: 30.0,
            working: WorkingSpace::Rec709,
        }
    }

    #[test]
    fn full_ascii_glyph_table_covers_every_letter_and_gecata_hud_renders() {
        for ch in 'A'..='Z' {
            let g = glyph_5x7(ch);
            assert!(g.iter().any(|&r| r != 0), "missing glyph for {ch}");
        }
        assert_ne!(glyph_5x7('B'), glyph_5x7('G'));
        assert_ne!(glyph_5x7('K'), glyph_5x7('W'));

        let mut img = Image::new(240, 140);
        for y in 0..140 {
            for x in 0..240 {
                set_px(&mut img, x, y, [0.05, 0.05, 0.06, 1.0]);
            }
        }
        let mut ov = find_effect("capture_overlays").unwrap().instance();
        ov.params.insert("gecata_hud".into(), Param::new(ParamValue::Bool(true)));
        ov.params.insert("pip_shape".into(), Param::new(ParamValue::Choice(1)));
        ov.params.insert("keystroke".into(), Param::new(ParamValue::Text("Ctrl+Shift+B".into())));
        assert!(apply(&mut img, &ov, &test_ctx(0.5)));
        let top_accent = img.get(16, 11);
        let rec_dot = img.get(21, 18);
        assert!(top_accent[1] > 0.4, "emerald Gecata top accent bar rendered: {top_accent:?}");
        assert!(rec_dot[0] > 0.6, "red REC indicator dot rendered: {rec_dot:?}");
    }

    #[test]
    fn movavi_2027_denoise_bg_remove_camera_shake_and_tilt_shift_apply_cleanly() {
        let mut noisy = Image::new(24, 24);
        for y in 0..24 {
            for x in 0..24 {
                let speckle = if (x + y) % 2 == 0 { 0.28 } else { 0.14 };
                set_px(&mut noisy, x, y, [0.20, speckle, 0.20, 1.0]);
            }
        }
        let before_diff = (noisy.get(10, 10)[1] - noisy.get(11, 10)[1]).abs();
        let den = find_effect("movavi_video_denoise").unwrap().instance();
        assert!(apply(&mut noisy, &den, &test_ctx(0.0)));
        let after_diff = (noisy.get(10, 10)[1] - noisy.get(11, 10)[1]).abs();
        assert!(after_diff < before_diff, "bilateral denoise reduced speckle");

        // AI Background Removal keys uniform border background while keeping distinct center subject
        let mut portrait = Image::new(32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let is_subject = (10..22).contains(&x) && (8..24).contains(&y);
                let px = if is_subject { [0.85, 0.45, 0.30, 1.0] } else { [0.05, 0.65, 0.15, 1.0] };
                set_px(&mut portrait, x, y, px);
            }
        }
        let bg_rm = find_effect("movavi_bg_remove").unwrap().instance();
        assert!(apply(&mut portrait, &bg_rm, &test_ctx(0.0)));
        assert!(portrait.get(1, 1)[3] < 0.15, "border background became transparent");
        assert!(portrait.get(16, 16)[3] > 0.85, "center subject kept opaque");

        // Camera shake, Tilt-shift & Movavi Video Stabilization (`VideoAnalyzer.dll`)
        let shake = find_effect("camera_shake").unwrap().instance();
        assert!(apply(&mut portrait, &shake, &test_ctx(0.35)));
        let tilt = find_effect("tilt_shift").unwrap().instance();
        assert!(apply(&mut portrait, &tilt, &test_ctx(0.35)));
        let mut stab = find_effect("movavi_stabilize").unwrap().instance();
        stab.params.insert("offset_x".into(), Param::new(ParamValue::Float(4.5)));
        stab.params.insert("offset_y".into(), Param::new(ParamValue::Float(-3.0)));
        assert!(apply(&mut portrait, &stab, &test_ctx(0.35)));
    }
}
