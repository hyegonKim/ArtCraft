//! Movavi Photo Editor 1-Click Image Enhancement, Old Photo Restoration, Portrait Retouch & Bokeh,
//! and Before/After Split-Wipe comparison helpers.

use photocraft_geom::Rect;
use photocraft_raster::{Surface, from_rgba_into, to_rgba};
use serde::{Deserialize, Serialize};

/// Parameters for 1-Click `Magic Enhance` (`photo.magicEnhance`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MagicEnhanceParams {
    /// Overall enhancement blend (`0.0..=1.0`).
    pub intensity: f32,
    /// White-balance correction strength (`0.0..=1.0`).
    pub white_balance: f32,
    /// Adaptive shadow/highlight recovery strength (`0.0..=1.0`).
    pub shadow_highlight: f32,
    /// Midtone local clarity (`0.0..=1.0`).
    pub clarity: f32,
    /// Skin-tone-protected vibrance boost (`0.0..=1.0`).
    pub vibrance: f32,
}

impl Default for MagicEnhanceParams {
    fn default() -> Self {
        Self { intensity: 0.85, white_balance: 0.70, shadow_highlight: 0.75, clarity: 0.35, vibrance: 0.45 }
    }
}

/// Parameters for 1-Click `Old Photo Restoration` (`photo.restoreOldPhoto`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OldPhotoRestoreParams {
    /// Overall restoration intensity (`0.0..=1.0`).
    pub intensity: f32,
    /// Morphological dust/scratch/crease sensitivity (`0.0..=1.0`).
    pub scratch_removal: f32,
    /// Faded black-point and contrast dehaze recovery (`0.0..=1.0`).
    pub contrast_recovery: f32,
    /// Sepia / yellowing paper cast neutralization (`0.0..=1.0`).
    pub cast_neutralize: f32,
    /// Optional natural warm/foliage/sky tinting for monochrome or desaturated scans.
    pub colorize: bool,
}

impl Default for OldPhotoRestoreParams {
    fn default() -> Self {
        Self { intensity: 1.0, scratch_removal: 0.80, contrast_recovery: 0.80, cast_neutralize: 0.85, colorize: false }
    }
}

/// Parameters for `Portrait Retouch & Bokeh` (`photo.portraitRetouch`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PortraitRetouchParams {
    /// Edge-preserving frequency-separation skin smoothing (`0.0..=1.0`) retaining fine pore detail.
    pub skin_smooth: f32,
    /// Elliptical subject background bokeh blur strength (`0.0..=1.0`).
    pub bokeh_amount: f32,
    /// Subtle iris & catchlight micro-contrast boost (`0.0..=1.0`).
    pub eye_clarity: f32,
    /// Normalized subject focus center `[cx, cy]` in `0.0..=1.0`.
    pub focus_center: [f32; 2],
    /// Normalized elliptical inner sharp radii `[rx, ry]` in `0.05..=1.0`.
    pub focus_radii: [f32; 2],
}

impl Default for PortraitRetouchParams {
    fn default() -> Self {
        Self { skin_smooth: 0.65, bokeh_amount: 0.45, eye_clarity: 0.40, focus_center: [0.5, 0.44], focus_radii: [0.28, 0.36] }
    }
}

#[inline]
fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let s = if max > 1e-6 { d / max } else { 0.0 };
    if d <= 1e-6 {
        return (0.0, s, max);
    }
    let mut h = if (max - r).abs() < 1e-6 {
        60.0 * (((g - b) / d) % 6.0)
    } else if (max - g).abs() < 1e-6 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    (h, s, max)
}

/// Smooth `[0.0, 1.0]` weight identifying human skin-tone hue (`~6°..50°`) & moderate saturation,
/// used both to protect skin from oversaturation in `Magic Enhance` and to target skin in `Portrait Retouch`.
#[inline]
pub fn skin_tone_weight(r: f32, g: f32, b: f32) -> f32 {
    let (h, s, v) = rgb_to_hsv(r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
    if v < 0.08 || s < 0.06 || s > 0.78 {
        return 0.0;
    }
    // Circular distance from center skin hue 24 deg
    let mut dh = (h - 24.0).abs();
    if dh > 180.0 {
        dh = 360.0 - dh;
    }
    let hue_w = (1.0 - (dh - 12.0).max(0.0) / 22.0).clamp(0.0, 1.0);
    let sat_w = ((s - 0.06) / 0.12).clamp(0.0, 1.0) * ((0.78 - s) / 0.20).clamp(0.0, 1.0);
    let val_w = ((v - 0.08) / 0.14).clamp(0.0, 1.0);
    hue_w * sat_w * val_w
}

fn percentile_from_hist(hist: &[u32; 256], total: usize, q: f32) -> f32 {
    if total == 0 {
        return q;
    }
    let target = ((total as f32 * q.clamp(0.0, 1.0)).round() as usize).min(total.saturating_sub(1));
    let mut acc = 0usize;
    for (bin, &cnt) in hist.iter().enumerate() {
        acc += cnt as usize;
        if acc > target {
            return bin as f32 / 255.0;
        }
    }
    1.0
}

fn estimate_wb_and_levels(rgba: &[f32], px_count: usize) -> ([f32; 3], f32, f32) {
    let mut sum = [0.0f64; 3];
    let mut valid_wb = 0usize;
    let mut luma_hist = [0u32; 256];

    for i in 0..px_count {
        let base = i * 4;
        let r = rgba[base].clamp(0.0, 1.0);
        let g = rgba[base + 1].clamp(0.0, 1.0);
        let b = rgba[base + 2].clamp(0.0, 1.0);
        let y = luma(r, g, b);
        luma_hist[(y.clamp(0.0, 1.0) * 255.0).round() as usize] += 1;

        // Exclude deep shadows and near-clipped highlights from gray-world WB average
        if (0.06..=0.94).contains(&y) {
            sum[0] += f64::from(r);
            sum[1] += f64::from(g);
            sum[2] += f64::from(b);
            valid_wb += 1;
        }
    }

    let gains = if valid_wb >= 8 {
        let mr = (sum[0] / valid_wb as f64) as f32;
        let mg = (sum[1] / valid_wb as f64) as f32;
        let mb = (sum[2] / valid_wb as f64) as f32;
        let avg = (mr + mg + mb) / 3.0;
        [(avg / mr.max(0.05)).clamp(0.80, 1.25), (avg / mg.max(0.05)).clamp(0.85, 1.20), (avg / mb.max(0.05)).clamp(0.80, 1.25)]
    } else {
        [1.0, 1.0, 1.0]
    };

    let p_low = percentile_from_hist(&luma_hist, px_count, 0.02);
    let p_high = percentile_from_hist(&luma_hist, px_count, 0.985);
    (gains, p_low, p_high)
}

/// Applies Movavi-style 1-Click `Magic Enhance` in-place on interleaved RGBA pixels (`width × height`).
pub fn magic_enhance_rgba(rgba: &mut [f32], width: u32, height: u32, params: &MagicEnhanceParams) {
    let w = width as usize;
    let h = height as usize;
    let px_count = w.saturating_mul(h);
    if px_count == 0 || rgba.len() < px_count * 4 {
        return;
    }
    let mix = params.intensity.clamp(0.0, 1.0);
    if mix <= 1e-5 {
        return;
    }

    let orig = rgba[..px_count * 4].to_vec();
    let (wb_gains, p_low, p_high) = estimate_wb_and_levels(&orig, px_count);
    let wb_amt = params.white_balance.clamp(0.0, 1.0);
    let gains = [1.0 + (wb_gains[0] - 1.0) * wb_amt, 1.0 + (wb_gains[1] - 1.0) * wb_amt, 1.0 + (wb_gains[2] - 1.0) * wb_amt];

    // Gentle auto-levels anchor + local illumination map for adaptive shadow/highlight tone curve
    let black = (p_low * 0.65).min(0.18);
    let white = p_high.max(black + 0.35).clamp(0.75, 1.0);
    let inv_span = 1.0 / (white - black).max(0.2);

    let mut base_luma = Vec::with_capacity(px_count);
    for i in 0..px_count {
        let b = i * 4;
        let r = ((orig[b] * gains[0] - black) * inv_span).clamp(0.0, 1.0);
        let g = ((orig[b + 1] * gains[1] - black) * inv_span).clamp(0.0, 1.0);
        let bl = ((orig[b + 2] * gains[2] - black) * inv_span).clamp(0.0, 1.0);
        rgba[b] = r;
        rgba[b + 1] = g;
        rgba[b + 2] = bl;
        base_luma.push(luma(r, g, bl));
    }

    let mut halo_luma = base_luma.clone();
    let sigma_sh = ((w.min(h) as f32) * 0.04).clamp(2.0, 24.0);
    crate::fxutil::gauss_blur_n(&mut halo_luma, w, h, 1, sigma_sh);

    let mut fine_luma = base_luma.clone();
    crate::fxutil::gauss_blur_n(&mut fine_luma, w, h, 1, 1.8);

    let sh_amt = params.shadow_highlight.clamp(0.0, 1.0);
    let clar_amt = params.clarity.clamp(0.0, 1.0);
    let vib_amt = params.vibrance.clamp(0.0, 1.0);

    for i in 0..px_count {
        let idx = i * 4;
        let mut r = rgba[idx];
        let mut g = rgba[idx + 1];
        let mut b = rgba[idx + 2];

        let y = base_luma[i];
        let local_bg = halo_luma[i];

        // Adaptive shadow lift without clipping highlights
        let shadow_lift = sh_amt * 0.42 * (1.0 - local_bg).powi(2) * (1.0 - y);
        let highlight_roll = sh_amt * 0.18 * local_bg.powi(2) * y.powi(2);
        let detail = y - fine_luma[i];
        let mid_mask = 4.0 * y * (1.0 - y);
        let target_y = (y + shadow_lift - highlight_roll + clar_amt * 0.55 * mid_mask * detail).clamp(0.0, 1.0);

        let ratio = if y > 1e-4 { (target_y / y).clamp(0.25, 3.2) } else { 1.0 };
        r = (r * ratio).clamp(0.0, 1.0);
        g = (g * ratio).clamp(0.0, 1.0);
        b = (b * ratio).clamp(0.0, 1.0);

        // Skin-safe vibrance: protects warm skin tones (`skin_w` -> max 25% of boost) while enriching sky/foliage
        let skin_w = skin_tone_weight(r, g, b);
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let sat = if max_c > 1e-4 { (max_c - min_c) / max_c } else { 0.0 };
        let vib_gain = 1.0 + vib_amt * 0.65 * (1.0 - sat) * (1.0 - 0.78 * skin_w);
        let yn = luma(r, g, b);
        r = (yn + (r - yn) * vib_gain).clamp(0.0, 1.0);
        g = (yn + (g - yn) * vib_gain).clamp(0.0, 1.0);
        b = (yn + (b - yn) * vib_gain).clamp(0.0, 1.0);

        rgba[idx] = orig[idx] * (1.0 - mix) + r * mix;
        rgba[idx + 1] = orig[idx + 1] * (1.0 - mix) + g * mix;
        rgba[idx + 2] = orig[idx + 2] * (1.0 - mix) + b * mix;
    }
}

pub(crate) fn read_surface_rgba(src: &Surface, rect: Rect) -> Vec<f32> {
    let fmt = src.format();
    let ch = fmt.channels().max(1);
    let raw = src.read_region(rect);
    let mut out = Vec::with_capacity((rect.width() as usize) * (rect.height() as usize) * 4);
    for p in raw.chunks_exact(ch) {
        out.extend_from_slice(&to_rgba(&fmt, p));
    }
    out
}

pub(crate) fn write_surface_rgba(dst: &mut Surface, rect: Rect, rgba: &[f32]) {
    let fmt = dst.format();
    let ch = fmt.channels().max(1);
    let mut buf = vec![0.0f32; (rect.width() as usize) * (rect.height() as usize) * ch];
    for (p, d) in rgba.as_chunks::<4>().0.iter().zip(buf.chunks_exact_mut(ch)) {
        from_rgba_into(&fmt, *p, d);
    }
    dst.write_region(rect, &buf);
}

/// Surface wrapper for [`magic_enhance_rgba`].
pub fn magic_enhance_surface(surface: &Surface, bounds: Rect, params: &MagicEnhanceParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    magic_enhance_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

fn morph_gray_minmax(src: &[f32], w: usize, h: usize, radius: usize, dilate: bool) -> Vec<f32> {
    let mut tmp = vec![0.0f32; w * h];
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius + 1).min(w);
            let mut acc = src[row + x];
            for xx in x0..x1 {
                acc = if dilate { acc.max(src[row + xx]) } else { acc.min(src[row + xx]) };
            }
            tmp[row + x] = acc;
        }
    }
    for y in 0..h {
        let y0 = y.saturating_sub(radius);
        let y1 = (y + radius + 1).min(h);
        for x in 0..w {
            let mut acc = tmp[y * w + x];
            for yy in y0..y1 {
                acc = if dilate { acc.max(tmp[yy * w + x]) } else { acc.min(tmp[yy * w + x]) };
            }
            out[y * w + x] = acc;
        }
    }
    out
}

fn detect_dust_and_scratches(rgba: &[f32], w: usize, h: usize, sensitivity: f32) -> Vec<bool> {
    let px = w * h;
    let mut lum = Vec::with_capacity(px);
    for i in 0..px {
        lum.push(luma(rgba[i * 4], rgba[i * 4 + 1], rgba[i * 4 + 2]));
    }
    // Morphological opening (erode -> dilate) & closing (dilate -> erode) with radius 2 isolates 1..3 px dust/scratches
    let opened = morph_gray_minmax(&morph_gray_minmax(&lum, w, h, 2, false), w, h, 2, true);
    let closed = morph_gray_minmax(&morph_gray_minmax(&lum, w, h, 2, true), w, h, 2, false);

    let thresh = (0.28 - 0.19 * sensitivity.clamp(0.0, 1.0)).max(0.06);
    let mut mask = vec![false; px];
    for i in 0..px {
        let top_hat = lum[i] - opened[i];
        let black_hat = closed[i] - lum[i];
        if top_hat > thresh || black_hat > thresh {
            mask[i] = true;
        }
    }
    mask
}

fn inpaint_defect_mask(rgba: &mut [f32], w: usize, h: usize, defect_mask: &[bool]) {
    if !defect_mask.iter().any(|&m| m) {
        return;
    }
    let mut cur_mask = defect_mask.to_vec();
    let mut next_rgba = rgba.to_vec();
    for _pass in 0..8 {
        let mut next_mask = cur_mask.clone();
        let mut any_remaining = false;
        for y in 0..h {
            let y0 = y.saturating_sub(2);
            let y1 = (y + 3).min(h);
            for x in 0..w {
                let idx = y * w + x;
                if !cur_mask[idx] {
                    continue;
                }
                let x0 = x.saturating_sub(2);
                let x1 = (x + 3).min(w);
                let mut sum = [0.0f32; 3];
                let mut w_sum = 0.0f32;
                for yy in y0..y1 {
                    for xx in x0..x1 {
                        let nidx = yy * w + xx;
                        if !cur_mask[nidx] {
                            let d2 = ((xx as isize - x as isize).pow(2) + (yy as isize - y as isize).pow(2)).max(1) as f32;
                            let wt = 1.0 / d2;
                            sum[0] += rgba[nidx * 4] * wt;
                            sum[1] += rgba[nidx * 4 + 1] * wt;
                            sum[2] += rgba[nidx * 4 + 2] * wt;
                            w_sum += wt;
                        }
                    }
                }
                if w_sum > 0.0 {
                    next_rgba[idx * 4] = sum[0] / w_sum;
                    next_rgba[idx * 4 + 1] = sum[1] / w_sum;
                    next_rgba[idx * 4 + 2] = sum[2] / w_sum;
                    next_mask[idx] = false;
                } else {
                    any_remaining = true;
                }
            }
        }
        rgba.copy_from_slice(&next_rgba);
        cur_mask = next_mask;
        if !any_remaining {
            break;
        }
    }
}

fn apply_natural_bw_colorize(rgba: &mut [f32], w: usize, h: usize) {
    let hf = h.max(1) as f32;
    for y in 0..h {
        let vy = y as f32 / hf;
        let sky_weight = (1.0 - (vy / 0.48)).clamp(0.0, 1.0);
        let ground_weight = ((vy - 0.55) / 0.45).clamp(0.0, 1.0);
        for x in 0..w {
            let i = (y * w + x) * 4;
            let lum = luma(rgba[i], rgba[i + 1], rgba[i + 2]).clamp(0.0, 1.0);
            let mid = (4.0 * lum * (1.0 - lum)).sqrt();

            // Upper bright tones -> natural atmospheric sky blue; midtones -> warm skin/sandstone; lower darker tones -> foliage/earth
            let sky_tint = [lum * 0.90, lum * 0.97, (lum * 1.12).min(1.0)];
            let warm_mid = [(lum * 1.09).min(1.0), lum * 0.99, lum * 0.89];
            let foliage_tint = [lum * 0.93, (lum * 1.05).min(1.0), lum * 0.90];

            let w_sky = sky_weight * (0.35 + 0.65 * lum) * 0.55;
            let w_fol = ground_weight * (1.0 - 0.55 * lum) * 0.45;
            let subject_band = (1.0 - sky_weight * 0.90 - ground_weight * 0.75).clamp(0.0, 1.0);
            let w_warm = subject_band * mid * 0.45;

            let mut r = lum;
            let mut g = lum;
            let mut b = lum;
            r = r * (1.0 - w_sky) + sky_tint[0] * w_sky;
            g = g * (1.0 - w_sky) + sky_tint[1] * w_sky;
            b = b * (1.0 - w_sky) + sky_tint[2] * w_sky;

            r = r * (1.0 - w_fol) + foliage_tint[0] * w_fol;
            g = g * (1.0 - w_fol) + foliage_tint[1] * w_fol;
            b = b * (1.0 - w_fol) + foliage_tint[2] * w_fol;

            r = r * (1.0 - w_warm) + warm_mid[0] * w_warm;
            g = g * (1.0 - w_warm) + warm_mid[1] * w_warm;
            b = b * (1.0 - w_warm) + warm_mid[2] * w_warm;

            rgba[i] = r.clamp(0.0, 1.0);
            rgba[i + 1] = g.clamp(0.0, 1.0);
            rgba[i + 2] = b.clamp(0.0, 1.0);
        }
    }
}

/// Applies Movavi-style `Old Photo Restoration` in-place on interleaved RGBA pixels (`width × height`).
pub fn restore_old_photo_rgba(rgba: &mut [f32], width: u32, height: u32, params: &OldPhotoRestoreParams) {
    let w = width as usize;
    let h = height as usize;
    let px_count = w.saturating_mul(h);
    if px_count == 0 || rgba.len() < px_count * 4 {
        return;
    }
    let mix = params.intensity.clamp(0.0, 1.0);
    if mix <= 1e-5 {
        return;
    }
    let orig = rgba[..px_count * 4].to_vec();

    // 1. Dust, scratch & crease impulse detection + neighborhood diffusion inpainting
    if params.scratch_removal > 0.01 && w >= 5 && h >= 5 {
        let mask = detect_dust_and_scratches(rgba, w, h, params.scratch_removal);
        inpaint_defect_mask(rgba, w, h, &mask);
    }

    // 2. Sepia / yellowing paper cast neutralization + faded black-point dehaze recovery
    let (wb_gains, p_low, p_high) = estimate_wb_and_levels(rgba, px_count);
    let cast = params.cast_neutralize.clamp(0.0, 1.0);
    // Old prints often have strong R>G>B sepia bias beyond conservative gray-world clamp; allow wider blue recovery
    let mut sum_c = [0.0f64; 3];
    for i in 0..px_count {
        sum_c[0] += f64::from(rgba[i * 4]);
        sum_c[1] += f64::from(rgba[i * 4 + 1]);
        sum_c[2] += f64::from(rgba[i * 4 + 2]);
    }
    let mean_r = (sum_c[0] / px_count as f64) as f32;
    let mean_g = (sum_c[1] / px_count as f64) as f32;
    let mean_b = (sum_c[2] / px_count as f64) as f32;
    let mean_all = (mean_r + mean_g + mean_b) / 3.0;
    let sepia_gains =
        [(mean_all / mean_r.max(0.05)).clamp(0.65, 1.45), (mean_all / mean_g.max(0.05)).clamp(0.75, 1.35), (mean_all / mean_b.max(0.05)).clamp(0.65, 1.65)];
    let _ = wb_gains;
    let gains = [1.0 + (sepia_gains[0] - 1.0) * cast, 1.0 + (sepia_gains[1] - 1.0) * cast, 1.0 + (sepia_gains[2] - 1.0) * cast];

    let cr = params.contrast_recovery.clamp(0.0, 1.0);
    let black = p_low * 0.90 * cr;
    let white = 1.0 - (1.0 - p_high) * 0.85 * cr;
    let span = (white - black).max(0.18);

    for i in 0..px_count {
        let idx = i * 4;
        for c in 0..3 {
            let balanced = rgba[idx + c] * gains[c];
            rgba[idx + c] = ((balanced - black) / span).clamp(0.0, 1.0);
        }
    }

    // 3. Optional subtle B&W colorization
    if params.colorize {
        apply_natural_bw_colorize(rgba, w, h);
    }

    if mix < 0.999 {
        for i in 0..px_count {
            let idx = i * 4;
            for c in 0..3 {
                rgba[idx + c] = orig[idx + c] * (1.0 - mix) + rgba[idx + c] * mix;
            }
        }
    }
}

/// Surface wrapper for [`restore_old_photo_rgba`].
pub fn restore_old_photo_surface(surface: &Surface, bounds: Rect, params: &OldPhotoRestoreParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    restore_old_photo_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

/// Applies Movavi-style `Portrait Retouch & Bokeh` in-place on interleaved RGBA pixels (`width × height`):
/// - Frequency-separation skin smoothing (`low + edge-guarded mid + preserved fine pore detail`),
/// - Elliptical subject bokeh background blur with specular warmth,
/// - Subtle eye / catchlight clarity boost in the subject upper-face region.
pub fn portrait_retouch_rgba(rgba: &mut [f32], width: u32, height: u32, params: &PortraitRetouchParams) {
    let w = width as usize;
    let h = height as usize;
    let px_count = w.saturating_mul(h);
    if px_count == 0 || rgba.len() < px_count * 4 {
        return;
    }

    let orig = rgba[..px_count * 4].to_vec();
    let mut rgb = Vec::with_capacity(px_count * 3);
    for i in 0..px_count {
        rgb.push(orig[i * 4]);
        rgb.push(orig[i * 4 + 1]);
        rgb.push(orig[i * 4 + 2]);
    }

    // Fine pore scale (`sigma = 1.1`) vs mid-frequency blemish scale (`sigma = 5.5`)
    let mut fine_blur = rgb.clone();
    crate::fxutil::gauss_blur_n(&mut fine_blur, w, h, 3, 1.1);
    let mut mid_blur = rgb.clone();
    crate::fxutil::gauss_blur_n(&mut mid_blur, w, h, 3, 5.5);

    let bokeh_amt = params.bokeh_amount.clamp(0.0, 1.0);
    let mut bokeh_rgb = rgb.clone();
    if bokeh_amt > 0.01 {
        let sigma_bokeh = (2.0 + bokeh_amt * ((w.min(h) as f32) * 0.06).clamp(3.0, 22.0)).max(2.0);
        // Specular highlight pre-lift for creamy circular-like bokeh highlights
        for px in bokeh_rgb.as_chunks_mut::<3>().0 {
            let y = luma(px[0], px[1], px[2]);
            if y > 0.78 {
                let boost = 1.0 + 0.35 * ((y - 0.78) / 0.22);
                px[0] *= boost;
                px[1] *= boost;
                px[2] *= boost;
            }
        }
        crate::fxutil::gauss_blur_n(&mut bokeh_rgb, w, h, 3, sigma_bokeh);
    }

    let smooth = params.skin_smooth.clamp(0.0, 1.0);
    let eye_clar = params.eye_clarity.clamp(0.0, 1.0);
    let cx = params.focus_center[0].clamp(0.0, 1.0);
    let cy = params.focus_center[1].clamp(0.0, 1.0);
    let rx = params.focus_radii[0].clamp(0.08, 1.0);
    let ry = params.focus_radii[1].clamp(0.08, 1.0);

    for y in 0..h {
        let ny = (y as f32 + 0.5) / h.max(1) as f32;
        for x in 0..w {
            let nx = (x as f32 + 0.5) / w.max(1) as f32;
            let i = y * w + x;
            let i3 = i * 3;
            let i4 = i * 4;

            let r0 = rgb[i3];
            let g0 = rgb[i3 + 1];
            let b0 = rgb[i3 + 2];

            // 1. Frequency-separation skin smoothing: attenuate mid-frequency blotches on skin, keep fine pores!
            let skin_w = skin_tone_weight(r0, g0, b0);
            let edge_diff = (luma(r0, g0, b0) - luma(mid_blur[i3], mid_blur[i3 + 1], mid_blur[i3 + 2])).abs();
            let edge_guard = (1.0 - edge_diff / 0.18).clamp(0.0, 1.0);
            let mid_keep = 1.0 - (smooth * 0.85 * skin_w * edge_guard);

            let mut out_rgb = [0.0f32; 3];
            for c in 0..3 {
                let low = mid_blur[i3 + c];
                let mid = fine_blur[i3 + c] - low;
                let high_pore = rgb[i3 + c] - fine_blur[i3 + c];
                out_rgb[c] = (low + mid * mid_keep + high_pore * (1.0 - 0.15 * smooth * skin_w)).clamp(0.0, 1.0);
            }

            // 2. Eye & catchlight clarity boost in upper-subject region (non-skin high-contrast iris/catchlights)
            let dx_f = (nx - cx) / rx;
            let dy_f = (ny - cy) / ry;
            let ellip_d = dx_f.hypot(dy_f);
            if eye_clar > 0.01 && ellip_d < 0.85 && ny <= cy + ry * 0.15 {
                let non_skin = 1.0 - skin_w * 0.8;
                let k_eye = eye_clar * 0.65 * non_skin * (1.0 - ellip_d / 0.85);
                for c in 0..3 {
                    let detail = rgb[i3 + c] - fine_blur[i3 + c];
                    out_rgb[c] = (out_rgb[c] + k_eye * detail).clamp(0.0, 1.0);
                }
            }

            // 3. Elliptical subject bokeh mask (`ellip_d <= 1.0` sharp subject, smooth ramp to `1.85` background)
            if bokeh_amt > 0.01 {
                let t = ((ellip_d - 1.0) / 0.85).clamp(0.0, 1.0);
                let bg_mask = t * t * (3.0 - 2.0 * t);
                for c in 0..3 {
                    let bk = bokeh_rgb[i3 + c].clamp(0.0, 1.0);
                    out_rgb[c] = out_rgb[c] * (1.0 - bg_mask) + bk * bg_mask;
                }
            }

            rgba[i4] = out_rgb[0];
            rgba[i4 + 1] = out_rgb[1];
            rgba[i4 + 2] = out_rgb[2];
        }
    }
}

/// Surface wrapper for [`portrait_retouch_rgba`].
pub fn portrait_retouch_surface(surface: &Surface, bounds: Rect, params: &PortraitRetouchParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    portrait_retouch_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

/// Backdrop replacement mode for Movavi Photo Editor 2027 `AI Background Swap`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BgSwapMode {
    Transparent,
    #[default]
    Blur,
    StudioWhite,
    StudioDark,
    CustomColor,
}

impl BgSwapMode {
    pub fn from_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "").as_str() {
            "transparent" | "cutout" | "alpha" => Self::Transparent,
            "studiowhite" | "white" => Self::StudioWhite,
            "studiodark" | "dark" | "slate" => Self::StudioDark,
            "customcolor" | "color" | "solid" => Self::CustomColor,
            _ => Self::Blur,
        }
    }
}

/// Parameters for `photo.aiBackgroundSwap` (`Movavi Photo Editor 2027` green-screen-free matting).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AiBackgroundSwapParams {
    pub mode: BgSwapMode,
    pub threshold: f32,
    pub feather: f32,
    pub custom_rgb: [f32; 3],
}

impl Default for AiBackgroundSwapParams {
    fn default() -> Self {
        Self { mode: BgSwapMode::Blur, threshold: 0.28, feather: 0.16, custom_rgb: [0.12, 0.45, 0.88] }
    }
}

/// Green-screen-free border-sampled + portrait-prior alpha matting & backdrop replacement.
pub fn ai_background_swap_rgba(rgba: &mut [f32], width: u32, height: u32, params: &AiBackgroundSwapParams) {
    let w = width as usize;
    let h = height as usize;
    let px_count = w.saturating_mul(h);
    if w < 2 || h < 2 || rgba.len() < px_count * 4 {
        return;
    }
    let mut bg = [0.0_f64; 3];
    let mut border_n = 0_usize;
    for y in 0..h {
        for x in 0..w {
            if x == 0 || x + 1 == w || y == 0 || y + 1 == h {
                let i = (y * w + x) * 4;
                bg[0] += f64::from(rgba[i]);
                bg[1] += f64::from(rgba[i + 1]);
                bg[2] += f64::from(rgba[i + 2]);
                border_n += 1;
            }
        }
    }
    let bg_ref = if border_n > 0 {
        [(bg[0] / border_n as f64) as f32, (bg[1] / border_n as f64) as f32, (bg[2] / border_n as f64) as f32]
    } else {
        [0.5, 0.5, 0.5]
    };

    let mut blurred_rgb = Vec::new();
    if params.mode == BgSwapMode::Blur {
        blurred_rgb.reserve(px_count * 3);
        for i in 0..px_count {
            blurred_rgb.extend_from_slice(&rgba[i * 4..i * 4 + 3]);
        }
        let sigma = ((w.min(h) as f32) * 0.05).clamp(2.5, 20.0);
        crate::fxutil::gauss_blur_n(&mut blurred_rgb, w, h, 3, sigma);
    }

    let thresh = params.threshold.clamp(0.04, 0.90);
    let feather = params.feather.clamp(0.02, 0.50);
    for y in 0..h {
        let ny = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let nx = (x as f32 + 0.5) / w as f32;
            let idx = (y * w + x) * 4;
            let dr = rgba[idx] - bg_ref[0];
            let dg = rgba[idx + 1] - bg_ref[1];
            let db = rgba[idx + 2] - bg_ref[2];
            let color_dist = (dr * dr + dg * dg + db * db).sqrt();
            let center_d = ((nx - 0.5) / 0.42).hypot((ny - 0.52) / 0.48);
            let prior = (1.15 - center_d).clamp(0.0, 1.0) * 0.14;
            let t = ((color_dist + prior - thresh) / feather).clamp(0.0, 1.0);
            let fg_a = t * t * (3.0 - 2.0 * t);

            match params.mode {
                BgSwapMode::Transparent => {
                    rgba[idx + 3] *= fg_a;
                }
                other => {
                    let back = match other {
                        BgSwapMode::Blur => {
                            let b3 = (y * w + x) * 3;
                            [blurred_rgb[b3], blurred_rgb[b3 + 1], blurred_rgb[b3 + 2]]
                        }
                        BgSwapMode::StudioWhite => [0.96, 0.97, 0.98],
                        BgSwapMode::StudioDark => [0.10, 0.11, 0.15],
                        BgSwapMode::CustomColor | BgSwapMode::Transparent => params.custom_rgb,
                    };
                    for c in 0..3 {
                        rgba[idx + c] = (rgba[idx + c] * fg_a + back[c].clamp(0.0, 1.0) * (1.0 - fg_a)).clamp(0.0, 1.0);
                    }
                }
            }
        }
    }
}

pub fn ai_background_swap_surface(surface: &Surface, bounds: Rect, params: &AiBackgroundSwapParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    ai_background_swap_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

/// Parameters for `photo.aiObjectRemove` (`Movavi Photo Editor` unwanted object / wire / blemish inpainting).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AiObjectRemoveParams {
    /// Normalized bounding box `[x0, y0, x1, y1]` in `0.0..=1.0` to erase and reconstruct.
    pub rect_norm: [f32; 4],
    /// Boundary feathering (`0.0..=1.0`).
    pub feather: f32,
}

impl Default for AiObjectRemoveParams {
    fn default() -> Self {
        Self { rect_norm: [0.40, 0.40, 0.60, 0.60], feather: 0.25 }
    }
}

/// Harmonic boundary-diffusion object removal inside `params.rect_norm`.
pub fn ai_object_remove_rgba(rgba: &mut [f32], width: u32, height: u32, params: &AiObjectRemoveParams) {
    let w = width as usize;
    let h = height as usize;
    if w < 4 || h < 4 || rgba.len() < w * h * 4 {
        return;
    }
    let x0 = ((params.rect_norm[0].min(params.rect_norm[2]).clamp(0.0, 1.0) * w as f32).floor() as usize).clamp(1, w - 2);
    let x1 = ((params.rect_norm[0].max(params.rect_norm[2]).clamp(0.0, 1.0) * w as f32).ceil() as usize).clamp(x0 + 1, w - 1);
    let y0 = ((params.rect_norm[1].min(params.rect_norm[3]).clamp(0.0, 1.0) * h as f32).floor() as usize).clamp(1, h - 2);
    let y1 = ((params.rect_norm[1].max(params.rect_norm[3]).clamp(0.0, 1.0) * h as f32).ceil() as usize).clamp(y0 + 1, h - 1);

    let orig = rgba[..w * h * 4].to_vec();
    // Seed interior with bilinear interpolation from the 4 surrounding boundary edges
    let rw = (x1 - x0).max(1) as f32;
    let rh = (y1 - y0).max(1) as f32;
    for y in y0..y1 {
        let ty = (y - y0) as f32 / rh;
        for x in x0..x1 {
            let tx = (x - x0) as f32 / rw;
            let left = (y * w + (x0 - 1)) * 4;
            let right = (y * w + x1) * 4;
            let top = ((y0 - 1) * w + x) * 4;
            let bot = (y1 * w + x) * 4;
            let dst = (y * w + x) * 4;
            for c in 0..3 {
                let horiz = orig[left + c] * (1.0 - tx) + orig[right + c] * tx;
                let vert = orig[top + c] * (1.0 - ty) + orig[bot + c] * ty;
                rgba[dst + c] = 0.5 * (horiz + vert);
            }
        }
    }
    // 12-iteration Jacobi harmonic relaxation for seamless gradient continuity
    let mut scratch = rgba[..w * h * 4].to_vec();
    for _ in 0..12 {
        for y in y0..y1 {
            for x in x0..x1 {
                let dst = (y * w + x) * 4;
                let l = (y * w + x - 1) * 4;
                let r = (y * w + x + 1) * 4;
                let u = ((y - 1) * w + x) * 4;
                let d = ((y + 1) * w + x) * 4;
                for c in 0..3 {
                    scratch[dst + c] = 0.25 * (rgba[l + c] + rgba[r + c] + rgba[u + c] + rgba[d + c]);
                }
            }
        }
        for y in y0..y1 {
            let row_slice = (y * w + x0) * 4..(y * w + x1) * 4;
            rgba[row_slice.clone()].copy_from_slice(&scratch[row_slice]);
        }
    }
    let feather_px = (params.feather.clamp(0.0, 1.0) * rw.min(rh) * 0.35).max(1.0);
    for y in y0..y1 {
        for x in x0..x1 {
            let edge_d = ((x - x0).min(x1 - 1 - x).min(y - y0).min(y1 - 1 - y)) as f32 + 0.5;
            let alpha = (edge_d / feather_px).clamp(0.0, 1.0);
            let dst = (y * w + x) * 4;
            for c in 0..3 {
                rgba[dst + c] = orig[dst + c] * (1.0 - alpha) + rgba[dst + c] * alpha;
            }
        }
    }
}

pub fn ai_object_remove_surface(surface: &Surface, bounds: Rect, params: &AiObjectRemoveParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    ai_object_remove_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

/// Atmospheric overlay preset in Movavi Photo Editor (`photo.atmosphericEffect`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AtmosphericPreset {
    #[default]
    LightLeaks,
    SunRays,
    Fog,
    BokehLights,
    FilmDust,
}

impl AtmosphericPreset {
    pub fn from_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "").as_str() {
            "sunrays" | "rays" | "sun" => Self::SunRays,
            "fog" | "mist" | "haze" => Self::Fog,
            "bokehlights" | "bokeh" => Self::BokehLights,
            "filmdust" | "dust" | "vintage" => Self::FilmDust,
            _ => Self::LightLeaks,
        }
    }
}

/// Parameters for `photo.atmosphericEffect`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AtmosphericEffectParams {
    pub preset: AtmosphericPreset,
    pub intensity: f32,
    pub warmth: f32,
}

impl Default for AtmosphericEffectParams {
    fn default() -> Self {
        Self { preset: AtmosphericPreset::LightLeaks, intensity: 0.55, warmth: 0.65 }
    }
}

/// Procedural screen-blended Movavi Atmospheric Effects (`LightLeaks`, `SunRays`, `Fog`, `BokehLights`, `FilmDust`).
pub fn atmospheric_effect_rgba(rgba: &mut [f32], width: u32, height: u32, params: &AtmosphericEffectParams) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }
    let amt = params.intensity.clamp(0.0, 1.0);
    if amt <= 1e-4 {
        return;
    }
    let warm = params.warmth.clamp(0.0, 1.0);
    for y in 0..h {
        let ny = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let nx = (x as f32 + 0.5) / w as f32;
            let overlay = match params.preset {
                AtmosphericPreset::LightLeaks => {
                    let g1 = ((1.0 - nx) * 0.8 + (1.0 - ny) * 0.45 - 0.35).clamp(0.0, 1.0).powi(2);
                    let g2 = (nx * 0.6 + ny * 0.5 - 0.45).clamp(0.0, 1.0).powi(3);
                    [g1 * (0.75 + 0.25 * warm) + g2 * 0.4, g1 * 0.35 * warm + g2 * 0.15, g2 * (0.65 - 0.35 * warm)]
                }
                AtmosphericPreset::SunRays => {
                    let dx = nx - 0.12;
                    let dy = ny - 0.08;
                    let dist = dx.hypot(dy);
                    let angle = dy.atan2(dx);
                    let rays = (0.5 + 0.5 * (angle * 14.0).sin()).powi(3);
                    let falloff = (1.25 - dist).clamp(0.0, 1.0).powi(2);
                    let v = rays * falloff * 0.65;
                    [v * (0.95 + 0.05 * warm), v * (0.78 + 0.12 * warm), v * (0.55 - 0.20 * warm)]
                }
                AtmosphericPreset::Fog => {
                    let mist = (0.25 + 0.65 * ny).clamp(0.0, 1.0) * 0.48;
                    [mist * (0.92 + 0.05 * warm), mist * 0.94, mist * (0.98 - 0.06 * warm)]
                }
                AtmosphericPreset::BokehLights => {
                    let mut acc = [0.0_f32; 3];
                    for &(cx, cy, rad, tint) in &[
                        (0.18_f32, 0.28_f32, 0.11_f32, [1.0, 0.65, 0.25]),
                        (0.76, 0.24, 0.14, [0.95, 0.45, 0.55]),
                        (0.84, 0.72, 0.12, [0.35, 0.75, 1.0]),
                        (0.28, 0.78, 0.09, [1.0, 0.85, 0.40]),
                    ] {
                        let d = (nx - cx).hypot((ny - cy) * (h as f32 / w.max(1) as f32));
                        if d < rad {
                            let ring = 0.35 + 0.65 * (d / rad).powi(2);
                            let soft = ((rad - d) / (rad * 0.22)).clamp(0.0, 1.0);
                            let k = ring * soft * 0.42;
                            acc[0] += k * tint[0];
                            acc[1] += k * tint[1];
                            acc[2] += k * tint[2];
                        }
                    }
                    acc
                }
                AtmosphericPreset::FilmDust => {
                    let hash = ((x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663)) % 997;
                    let speck = if hash < 4 { 0.42 } else { 0.0 };
                    let vig = ((nx - 0.5).hypot(ny - 0.5) * 0.28).clamp(0.0, 0.22);
                    [speck + vig * warm * 0.3, speck + vig * warm * 0.2, speck]
                }
            };
            let idx = (y * w + x) * 4;
            for (c, &ov_c) in overlay.iter().enumerate() {
                let base = rgba[idx + c].clamp(0.0, 1.0);
                let ov = (ov_c * amt).clamp(0.0, 1.0);
                // Screen blend: 1 - (1 - base) * (1 - ov)
                rgba[idx + c] = (1.0 - (1.0 - base) * (1.0 - ov)).clamp(0.0, 1.0);
            }
        }
    }
}

pub fn atmospheric_effect_surface(surface: &Surface, bounds: Rect, params: &AtmosphericEffectParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    atmospheric_effect_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

/// Pure-Rust Before/After Split-Wipe comparison compositor (`split_x` in `0.0..=1.0`).
/// Left of `split_x` shows `before_rgba`, right of `split_x` shows `after_rgba`, with a crisp
/// 2-pixel vertical divider line (`divider_color`).
pub fn split_wipe_rgba(before_rgba: &[f32], after_rgba: &[f32], width: u32, height: u32, split_x: f32, divider_color: [f32; 4]) -> Result<Vec<f32>, String> {
    let w = width as usize;
    let h = height as usize;
    let expected = w.checked_mul(h).and_then(|p| p.checked_mul(4)).ok_or_else(|| "split wipe dimensions overflow".to_string())?;
    if before_rgba.len() != expected || after_rgba.len() != expected {
        return Err(format!("expected {expected} RGBA samples for both before and after buffers"));
    }
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }
    let split_col = ((split_x.clamp(0.0, 1.0) * w as f32).round() as usize).min(w);
    let mut out = vec![0.0f32; expected];
    let div_a = divider_color[3].clamp(0.0, 1.0);

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let idx = (row + x) * 4;
            let src = if x < split_col { &before_rgba[idx..idx + 4] } else { &after_rgba[idx..idx + 4] };
            out[idx..idx + 4].copy_from_slice(src);
            if div_a > 0.0 && split_col > 0 && split_col < w && x.abs_diff(split_col) <= 1 {
                for c in 0..3 {
                    out[idx + c] = out[idx + c] * (1.0 - div_a) + divider_color[c] * div_a;
                }
                out[idx + 3] = 1.0;
            }
        }
    }
    Ok(out)
}

// ─── Movavi Photo Editor 2027: AI Sky Replacement, Beauty Retouch, AI Denoise/Deblur & Frames ──

/// Built-in sky atmospheres in Movavi Photo Editor (`photo.aiSkyReplace`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkyPreset {
    #[default]
    Sunset,
    GoldenHour,
    SunnyClouds,
    DramaticStorm,
    StarryNight,
    Aurora,
}

impl SkyPreset {
    pub fn from_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "").as_str() {
            "goldenhour" | "golden" => Self::GoldenHour,
            "sunnyclouds" | "sunny" | "day" => Self::SunnyClouds,
            "dramaticstorm" | "storm" => Self::DramaticStorm,
            "starrynight" | "night" | "stars" => Self::StarryNight,
            "aurora" | "northernlights" => Self::Aurora,
            _ => Self::Sunset,
        }
    }

    fn colors(self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        // (zenith_rgb, horizon_rgb, foreground_cast_rgb)
        match self {
            Self::Sunset => ([0.22, 0.18, 0.48], [0.98, 0.52, 0.24], [1.06, 0.96, 0.88]),
            Self::GoldenHour => ([0.28, 0.48, 0.78], [0.99, 0.78, 0.42], [1.05, 1.01, 0.90]),
            Self::SunnyClouds => ([0.16, 0.50, 0.92], [0.70, 0.88, 0.99], [1.00, 1.01, 1.03]),
            Self::DramaticStorm => ([0.14, 0.18, 0.26], [0.44, 0.48, 0.54], [0.93, 0.95, 1.00]),
            Self::StarryNight => ([0.03, 0.05, 0.14], [0.12, 0.20, 0.36], [0.84, 0.90, 1.08]),
            Self::Aurora => ([0.04, 0.14, 0.22], [0.18, 0.84, 0.58], [0.90, 1.05, 0.98]),
        }
    }
}

/// Parameters for `photo.aiSkyReplace`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AiSkyReplaceParams {
    pub preset: SkyPreset,
    pub horizon_y: f32,
    pub feather: f32,
    pub relight_foreground: f32,
}

impl Default for AiSkyReplaceParams {
    fn default() -> Self {
        Self { preset: SkyPreset::Sunset, horizon_y: 0.52, feather: 0.18, relight_foreground: 0.45 }
    }
}

pub fn ai_sky_replace_rgba(rgba: &mut [f32], width: u32, height: u32, params: &AiSkyReplaceParams) {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }
    let (zenith, horizon, fg_cast) = params.preset.colors();
    let hy = params.horizon_y.clamp(0.15, 0.85);
    let fth = params.feather.clamp(0.03, 0.45);
    let relight = params.relight_foreground.clamp(0.0, 1.0);

    for y in 0..h {
        let ny = (y as f32 + 0.5) / (h as f32);
        let prior = (1.0 - ((ny - (hy - fth * 0.5)) / fth.max(1e-3)).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let t_sky = (ny / hy.max(0.05)).clamp(0.0, 1.0);
        for x in 0..w {
            let nx = (x as f32 + 0.5) / (w as f32);
            let idx = (y * w + x) * 4;
            let (r, g, b) = (rgba[idx].clamp(0.0, 1.0), rgba[idx + 1].clamp(0.0, 1.0), rgba[idx + 2].clamp(0.0, 1.0));
            let lum = luma(r, g, b);
            // Sky chromaticity: bright overcast or blue/cyan dominance, avoiding warm dark foreground objects
            let blue_sky = ((b - r * 0.72) * 2.2).clamp(0.0, 1.0);
            let overcast = ((lum - 0.52) * 2.4 * (1.0 - (r - b).abs() * 2.0)).clamp(0.0, 1.0);
            let sky_prob = (prior * (0.35 + 0.65 * blue_sky.max(overcast))).clamp(0.0, 1.0);

            // Procedural cloud / star / aurora detail
            let cloud_wave = ((nx * 9.5 + ny * 3.2).sin() * (nx * 4.3 - ny * 6.1).cos()).max(0.0) * 0.14;
            let star_sparkle = if matches!(params.preset, SkyPreset::StarryNight) && ((x * 73 + y * 137) % 197 == 0) { 0.55 } else { 0.0 };
            let sky_r = (zenith[0] * (1.0 - t_sky) + horizon[0] * t_sky + cloud_wave + star_sparkle).clamp(0.0, 1.0);
            let sky_g = (zenith[1] * (1.0 - t_sky) + horizon[1] * t_sky + cloud_wave + star_sparkle).clamp(0.0, 1.0);
            let sky_b = (zenith[2] * (1.0 - t_sky) + horizon[2] * t_sky + cloud_wave + star_sparkle).clamp(0.0, 1.0);

            let fg_weight = (1.0 - sky_prob) * relight * 0.35;
            let relit_r = (r * (1.0 - fg_weight + fg_weight * fg_cast[0])).clamp(0.0, 1.0);
            let relit_g = (g * (1.0 - fg_weight + fg_weight * fg_cast[1])).clamp(0.0, 1.0);
            let relit_b = (b * (1.0 - fg_weight + fg_weight * fg_cast[2])).clamp(0.0, 1.0);

            rgba[idx] = relit_r * (1.0 - sky_prob) + sky_r * sky_prob;
            rgba[idx + 1] = relit_g * (1.0 - sky_prob) + sky_g * sky_prob;
            rgba[idx + 2] = relit_b * (1.0 - sky_prob) + sky_b * sky_prob;
        }
    }
}

pub fn ai_sky_replace_surface(surface: &Surface, bounds: Rect, params: &AiSkyReplaceParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    ai_sky_replace_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

/// Parameters for Movavi Photo Editor's full `Beauty & Makeup Retouch` (`photo.beautyRetouch`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BeautyRetouchParams {
    pub red_eye_fix: f32,
    pub teeth_whiten: f32,
    pub blemish_heal: f32,
    pub eye_brighten: f32,
    pub lip_tint: f32,
    pub glamour_glow: f32,
}

impl Default for BeautyRetouchParams {
    fn default() -> Self {
        Self { red_eye_fix: 0.90, teeth_whiten: 0.65, blemish_heal: 0.70, eye_brighten: 0.45, lip_tint: 0.30, glamour_glow: 0.25 }
    }
}

pub fn beauty_retouch_rgba(rgba: &mut [f32], width: u32, height: u32, params: &BeautyRetouchParams) {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }
    let src = rgba.to_vec();
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 4;
            let (mut r, mut g, mut b) = (src[idx].clamp(0.0, 1.0), src[idx + 1].clamp(0.0, 1.0), src[idx + 2].clamp(0.0, 1.0));
            let (hue, sat, val) = rgb_to_hsv(r, g, b);

            // 1. Red-Eye Removal: intense red pupil reflex (`r > 1.75 * max(g, b)` & low g/b)
            let gb_max = g.max(b).max(1e-4);
            if params.red_eye_fix > 0.01 && r > 0.28 && r / gb_max > 1.75 && sat > 0.45 && (hue < 18.0 || hue > 342.0) {
                let dark = (0.35 * g + 0.45 * b).clamp(0.04, 0.28);
                let k = params.red_eye_fix.clamp(0.0, 1.0);
                r = r * (1.0 - k) + dark * k;
                g = g * (1.0 - k * 0.4) + dark * (k * 0.4);
                b = b * (1.0 - k * 0.3) + dark * (k * 0.3);
            }

            // 2. Blemish & Spot Healing on skin tones (3x3 local average suppresses isolated pimple/spot outliers)
            let sk = skin_tone_weight(r, g, b);
            if sk > 0.05 && params.blemish_heal > 0.01 && x > 0 && y > 0 && x + 1 < w && y + 1 < h {
                let mut mean = [0.0f32; 3];
                for dy in 0..3 {
                    for dx in 0..3 {
                        let ni = ((y + dy - 1) * w + (x + dx - 1)) * 4;
                        mean[0] += src[ni];
                        mean[1] += src[ni + 1];
                        mean[2] += src[ni + 2];
                    }
                }
                mean[0] /= 9.0;
                mean[1] /= 9.0;
                mean[2] /= 9.0;
                let heal = (sk * params.blemish_heal.clamp(0.0, 1.0) * 0.75).clamp(0.0, 0.85);
                r = r * (1.0 - heal) + mean[0] * heal;
                g = g * (1.0 - heal) + mean[1] * heal;
                b = b * (1.0 - heal) + mean[2] * heal;
            }

            // 3. Teeth Whitening: bright warm ivory tones (`val > 0.52`, low-moderate saturation, yellow hue `28..68`)
            if params.teeth_whiten > 0.01 && val > 0.50 && (0.04..=0.34).contains(&sat) && (26.0..=70.0).contains(&hue) {
                let tw = params.teeth_whiten.clamp(0.0, 1.0) * ((val - 0.50) / 0.35).clamp(0.0, 1.0);
                let neutral = (luma(r, g, b) + 0.09 * tw).clamp(0.0, 1.0);
                r = r * (1.0 - tw * 0.65) + neutral * (tw * 0.65);
                g = g * (1.0 - tw * 0.65) + neutral * (tw * 0.65);
                b = b * (1.0 - tw * 0.78) + neutral * (tw * 0.78);
            }

            // 4. Lip Tint: rose/coral hue (`335..360` or `0..16`, moderate brightness)
            if params.lip_tint > 0.01 && (0.18..=0.72).contains(&val) && (0.18..=0.68).contains(&sat) && (hue >= 332.0 || hue <= 15.0) {
                let lt = params.lip_tint.clamp(0.0, 1.0) * 0.25;
                r = (r + lt * 0.35).clamp(0.0, 1.0);
                g = (g * (1.0 - lt * 0.18)).clamp(0.0, 1.0);
                b = (b + lt * 0.10).clamp(0.0, 1.0);
            }

            // 5. Eye Brightening & Glamour Soft Glow
            if params.eye_brighten > 0.01 && sat < 0.22 && val > 0.45 {
                let eb = params.eye_brighten.clamp(0.0, 1.0) * 0.07;
                r = (r + eb).clamp(0.0, 1.0);
                g = (g + eb).clamp(0.0, 1.0);
                b = (b + eb).clamp(0.0, 1.0);
            }
            if params.glamour_glow > 0.01 {
                let gl = params.glamour_glow.clamp(0.0, 1.0) * 0.12 * luma(r, g, b);
                r = (1.0 - (1.0 - r) * (1.0 - gl)).clamp(0.0, 1.0);
                g = (1.0 - (1.0 - g) * (1.0 - gl)).clamp(0.0, 1.0);
                b = (1.0 - (1.0 - b) * (1.0 - gl)).clamp(0.0, 1.0);
            }

            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
        }
    }
}

pub fn beauty_retouch_surface(surface: &Surface, bounds: Rect, params: &BeautyRetouchParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    beauty_retouch_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

/// Parameters for Movavi Photo Editor's `AI Denoise & Motion Deblur` (`photo.aiDenoiseSharp`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AiDenoiseSharpParams {
    pub luma_denoise: f32,
    pub chroma_denoise: f32,
    pub deblur_sharpness: f32,
}

impl Default for AiDenoiseSharpParams {
    fn default() -> Self {
        Self { luma_denoise: 0.55, chroma_denoise: 0.80, deblur_sharpness: 0.45 }
    }
}

pub fn ai_denoise_sharp_rgba(rgba: &mut [f32], width: u32, height: u32, params: &AiDenoiseSharpParams) {
    let (w, h) = (width as usize, height as usize);
    if w < 3 || h < 3 || rgba.len() < w * h * 4 {
        return;
    }
    let src = rgba.to_vec();
    let sigma_l = (0.04 + 0.18 * params.luma_denoise.clamp(0.0, 1.0)).max(1e-3);
    let sigma_c = (0.06 + 0.30 * params.chroma_denoise.clamp(0.0, 1.0)).max(1e-3);
    let sharp = params.deblur_sharpness.clamp(0.0, 1.0);

    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let idx = (y * w + x) * 4;
            let (r0, g0, b0) = (src[idx], src[idx + 1], src[idx + 2]);
            let y0 = luma(r0, g0, b0);

            let (mut wy_sum, mut wc_sum) = (0.0f32, 0.0f32);
            let (mut y_acc, mut cb_acc, mut cr_acc, mut lap_y) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for dy in 0..3 {
                for dx in 0..3 {
                    let ni = ((y + dy - 1) * w + (x + dx - 1)) * 4;
                    let yn = luma(src[ni], src[ni + 1], src[ni + 2]);
                    let cbn = src[ni + 2] - yn;
                    let crn = src[ni] - yn;
                    let dy_diff = (yn - y0).abs();
                    let wy = (-dy_diff * dy_diff / (2.0 * sigma_l * sigma_l)).exp();
                    let wc = (-dy_diff * dy_diff / (2.0 * sigma_c * sigma_c)).exp();
                    y_acc += yn * wy;
                    wy_sum += wy;
                    cb_acc += cbn * wc;
                    cr_acc += crn * wc;
                    wc_sum += wc;
                    lap_y += yn;
                }
            }
            let y_den = y_acc / wy_sum.max(1e-5);
            let cb_den = cb_acc / wc_sum.max(1e-5);
            let cr_den = cr_acc / wc_sum.max(1e-5);
            let detail = y0 - (lap_y / 9.0);
            let y_out = (y_den + detail * sharp * 1.15).clamp(0.0, 1.0);
            let r_out = (y_out + cr_den).clamp(0.0, 1.0);
            let b_out = (y_out + cb_den).clamp(0.0, 1.0);
            let g_out = ((y_out - 0.2126 * r_out - 0.0722 * b_out) / 0.7152).clamp(0.0, 1.0);
            rgba[idx] = r_out;
            rgba[idx + 1] = g_out;
            rgba[idx + 2] = b_out;
        }
    }
}

pub fn ai_denoise_sharp_surface(surface: &Surface, bounds: Rect, params: &AiDenoiseSharpParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    ai_denoise_sharp_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

/// Decorative border presets in Movavi Photo Editor (`photo.applyMovaviFrame`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MovaviFramePreset {
    #[default]
    Polaroid,
    Filmstrip35mm,
    VintagePostcard,
    CleanMatte,
    SoftVignette,
}

impl MovaviFramePreset {
    pub fn from_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "").as_str() {
            "filmstrip35mm" | "filmstrip" | "35mm" => Self::Filmstrip35mm,
            "vintagepostcard" | "postcard" | "vintage" => Self::VintagePostcard,
            "cleanmatte" | "matte" | "gallery" => Self::CleanMatte,
            "softvignette" | "vignette" => Self::SoftVignette,
            _ => Self::Polaroid,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MovaviFrameParams {
    pub preset: MovaviFramePreset,
    pub thickness: f32,
}

impl Default for MovaviFrameParams {
    fn default() -> Self {
        Self { preset: MovaviFramePreset::Polaroid, thickness: 0.08 }
    }
}

pub fn apply_movavi_frame_rgba(rgba: &mut [f32], width: u32, height: u32, params: &MovaviFrameParams) {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }
    let t = params.thickness.clamp(0.02, 0.25);
    for y in 0..h {
        let ny = (y as f32 + 0.5) / (h as f32);
        for x in 0..w {
            let nx = (x as f32 + 0.5) / (w as f32);
            let idx = (y * w + x) * 4;
            match params.preset {
                MovaviFramePreset::Polaroid => {
                    if nx < t || nx > 1.0 - t || ny < t || ny > 1.0 - t * 2.4 {
                        rgba[idx..idx + 4].copy_from_slice(&[0.97, 0.96, 0.93, 1.0]);
                    }
                }
                MovaviFramePreset::Filmstrip35mm => {
                    let band = t * 1.4;
                    if ny < band || ny > 1.0 - band {
                        let hole_x = (nx * 12.0).fract();
                        let in_hole = (0.25..=0.68).contains(&hole_x) && (ny > band * 0.25 && ny < band * 0.75 || ny > 1.0 - band * 0.75 && ny < 1.0 - band * 0.25);
                        let col = if in_hole { [0.92, 0.92, 0.90, 1.0] } else { [0.07, 0.07, 0.08, 1.0] };
                        rgba[idx..idx + 4].copy_from_slice(&col);
                    }
                }
                MovaviFramePreset::VintagePostcard => {
                    if nx < t || nx > 1.0 - t || ny < t || ny > 1.0 - t {
                        rgba[idx..idx + 4].copy_from_slice(&[0.91, 0.85, 0.73, 1.0]);
                    }
                }
                MovaviFramePreset::CleanMatte => {
                    if nx < t || nx > 1.0 - t || ny < t || ny > 1.0 - t {
                        rgba[idx..idx + 4].copy_from_slice(&[0.99, 0.99, 0.99, 1.0]);
                    }
                }
                MovaviFramePreset::SoftVignette => {
                    let dx = (nx - 0.5) * 2.0;
                    let dy = (ny - 0.5) * 2.0;
                    let r2 = dx * dx + dy * dy;
                    let shade = (1.0 - (r2 - 0.45).max(0.0) * (1.5 + t * 4.0)).clamp(0.18, 1.0);
                    rgba[idx] *= shade;
                    rgba[idx + 1] *= shade;
                    rgba[idx + 2] *= shade;
                }
            }
        }
    }
}

pub fn apply_movavi_frame_surface(surface: &Surface, bounds: Rect, params: &MovaviFrameParams) -> Surface {
    if bounds.is_empty() {
        return surface.clone();
    }
    let mut rgba = read_surface_rgba(surface, bounds);
    apply_movavi_frame_rgba(&mut rgba, bounds.width(), bounds.height(), params);
    let mut out = surface.clone();
    write_surface_rgba(&mut out, bounds, &rgba);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_enhance_lifts_shadows_balances_color_and_protects_skin_tones() {
        let (w, h) = (32u32, 32u32);
        let mut rgba = vec![0.0f32; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                if x < 16 {
                    // Warm skin-tone patch
                    rgba[i..i + 4].copy_from_slice(&[0.72, 0.52, 0.42, 1.0]);
                } else if y < 16 {
                    // Dark underexposed foliage shadow
                    rgba[i..i + 4].copy_from_slice(&[0.08, 0.14, 0.09, 1.0]);
                } else {
                    // Muted sky blue + bright highlight
                    let v = if x > 28 { 0.92 } else { 0.50 };
                    rgba[i..i + 4].copy_from_slice(&[v * 0.7, v * 0.85, v, 1.0]);
                }
            }
        }
        let orig = rgba.clone();
        magic_enhance_rgba(&mut rgba, w, h, &MagicEnhanceParams::default());

        // Shadow foliage lifted meaningfully
        let sh_idx = (8 * w as usize + 24) * 4;
        let y_before = luma(orig[sh_idx], orig[sh_idx + 1], orig[sh_idx + 2]);
        let y_after = luma(rgba[sh_idx], rgba[sh_idx + 1], rgba[sh_idx + 2]);
        assert!(y_after > y_before + 0.02, "dark shadows lifted: {y_before} -> {y_after}");

        // Skin saturation protected (never blown out past 0.60)
        let sk_idx = (16 * w as usize + 8) * 4;
        let (_, sat_after, _) = rgb_to_hsv(rgba[sk_idx], rgba[sk_idx + 1], rgba[sk_idx + 2]);
        assert!(sat_after < 0.60, "skin tone protected from oversaturation: sat={sat_after}");
    }

    #[test]
    fn old_photo_restoration_inpaints_scratches_neutralizes_sepia_and_colorizes() {
        let (w, h) = (40u32, 40u32);
        let mut rgba = vec![0.0f32; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let base = 0.25 + 0.45 * (y as f32 / h as f32);
                // Faded sepia yellow-brown cast
                rgba[i] = (base * 1.18).min(0.92);
                rgba[i + 1] = base * 1.02;
                rgba[i + 2] = base * 0.74;
                rgba[i + 3] = 1.0;
            }
        }
        // Inject a bright white vertical scratch at x = 20
        for y in 5..35usize {
            let i = (y * w as usize + 20) * 4;
            rgba[i..i + 3].copy_from_slice(&[0.99, 0.99, 0.99]);
        }

        let mut restored = rgba.clone();
        restore_old_photo_rgba(&mut restored, w, h, &OldPhotoRestoreParams { colorize: false, ..OldPhotoRestoreParams::default() });

        let scratch_px = (20 * w as usize + 20) * 4;
        let neighbor_px = (20 * w as usize + 17) * 4;
        assert!(
            (restored[scratch_px] - restored[neighbor_px]).abs() < 0.08,
            "thin scratch inpainted smoothly: scratch={} neighbor={}",
            restored[scratch_px],
            restored[neighbor_px]
        );
        // Cast reduced: R-B gap shrinks substantially compared to sepia input
        let gap_before = rgba[neighbor_px] - rgba[neighbor_px + 2];
        let gap_after = (restored[neighbor_px] - restored[neighbor_px + 2]).abs();
        assert!(gap_after < gap_before * 0.5, "sepia cast neutralized: {gap_before} -> {gap_after}");

        // Colorize option adds natural sky tint at top
        let mut colorized = rgba;
        restore_old_photo_rgba(&mut colorized, w, h, &OldPhotoRestoreParams { colorize: true, ..OldPhotoRestoreParams::default() });
        let sky_px = (4 * w as usize + 10) * 4;
        assert!(colorized[sky_px + 2] > colorized[sky_px], "top region tinted subtle sky blue");
    }

    #[test]
    fn portrait_retouch_smooths_skin_blotches_and_blurs_background_bokeh() {
        let (w, h) = (48u32, 48u32);
        let mut rgba = vec![0.0f32; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let in_face = ((x as f32 - 24.0) / 12.0).hypot((y as f32 - 21.0) / 15.0) < 0.9;
                if in_face {
                    let blotch = if ((x / 3) + (y / 3)) % 2 == 0 { 0.04 } else { -0.04 };
                    rgba[i..i + 4].copy_from_slice(&[0.76 + blotch, 0.56 + blotch, 0.45 + blotch, 1.0]);
                } else {
                    // Sharp high-contrast background checkerboard at edges
                    let bg = if (x + y) % 2 == 0 { 0.85 } else { 0.15 };
                    rgba[i..i + 4].copy_from_slice(&[bg, bg, bg, 1.0]);
                }
            }
        }
        portrait_retouch_rgba(&mut rgba, w, h, &PortraitRetouchParams { skin_smooth: 0.85, bokeh_amount: 0.80, ..PortraitRetouchParams::default() });

        // Outer corner checkerboard blurred smoothly toward 0.5
        let bg0 = (2 * w as usize + 2) * 4;
        let bg1 = (2 * w as usize + 3) * 4;
        assert!((rgba[bg0] - rgba[bg1]).abs() < 0.12, "background bokeh blurred sharp checkerboard: {} vs {}", rgba[bg0], rgba[bg1]);

        // Split-wipe helper check
        let before = vec![0.1f32; 16 * 8 * 4];
        let after = vec![0.9f32; 16 * 8 * 4];
        let split = split_wipe_rgba(&before, &after, 16, 8, 0.5, [1.0, 1.0, 1.0, 1.0]).expect("split wipe");
        assert!((split[2 * 4] - 0.1).abs() < 1e-5, "left half shows before");
        assert!((split[13 * 4] - 0.9).abs() < 1e-5, "right half shows after");
        assert!((split[8 * 4] - 1.0).abs() < 1e-5, "divider line drawn at split column");
    }

    #[test]
    fn ai_background_swap_object_remove_and_atmospheric_effects_transform_pixels() {
        let (w, h) = (32u32, 32u32);
        let mut img = vec![0.0_f32; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                if (10..22).contains(&x) && (8..24).contains(&y) {
                    img[i..i + 4].copy_from_slice(&[0.85, 0.35, 0.25, 1.0]);
                } else {
                    img[i..i + 4].copy_from_slice(&[0.10, 0.70, 0.20, 1.0]);
                }
            }
        }
        let mut cutout = img.clone();
        ai_background_swap_rgba(&mut cutout, w, h, &AiBackgroundSwapParams { mode: BgSwapMode::Transparent, ..Default::default() });
        assert!(cutout[3] < 0.2, "border background alpha matted out");
        assert!(cutout[(16 * w as usize + 16) * 4 + 3] > 0.85, "center subject alpha preserved");

        let mut inpainted = vec![0.3_f32; (w * h * 4) as usize];
        for px in inpainted.as_chunks_mut::<4>().0 {
            px[3] = 1.0;
        }
        // Bright blemish at (16, 16)
        inpainted[(16 * w as usize + 16) * 4..((16 * w as usize + 16) * 4 + 3)].copy_from_slice(&[1.0, 1.0, 1.0]);
        ai_object_remove_rgba(&mut inpainted, w, h, &AiObjectRemoveParams { rect_norm: [0.40, 0.40, 0.60, 0.60], feather: 0.2 });
        assert!((inpainted[(16 * w as usize + 16) * 4] - 0.3).abs() < 0.05, "object inpainted seamlessly");

        let mut atmo = inpainted;
        atmospheric_effect_rgba(&mut atmo, w, h, &AtmosphericEffectParams { preset: AtmosphericPreset::SunRays, intensity: 0.8, warmth: 0.8 });
        assert!(atmo[(2 * w as usize + 3) * 4] > 0.35, "sun rays brighten top-left");
    }
}
