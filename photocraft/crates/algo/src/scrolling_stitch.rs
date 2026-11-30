//! Movavi Screen Recorder 24.8 (`ScrollingScreenshotWindow`) automatic scrolling-viewport stitcher.
//!
//! Given `2..=N` sequential overlapping RGBA viewport captures (`width × height`):
//! 1. Automatically detects sticky top header rows, sticky bottom footer rows, and right-edge
//!    scrollbar track/thumb columns across consecutive frames;
//! 2. Estimates exact vertical scroll displacement `dy` per consecutive pair using fast 1D luma +
//!    gradient row signatures followed by 2D patch SAD + normalized cross-correlation (NCC)
//!    refinement;
//! 3. Composites all frames into one seamless full-page RGBA image with linear alpha feathering
//!    across every overlap band and clean scrollbar track de-ghosting.

use photocraft_color::PixelFormat;
use photocraft_geom::Rect;
use photocraft_raster::{Surface, from_rgba_into, to_rgba};
use serde::{Deserialize, Serialize};

/// One viewport frame (`width × height` interleaved straight-alpha RGBA in `0.0..=1.0`).
#[derive(Clone, Debug, PartialEq)]
pub struct ViewportFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<f32>,
}

impl ViewportFrame {
    pub fn new(width: u32, height: u32, rgba: Vec<f32>) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("viewport dimensions must be non-zero".into());
        }
        let expected =
            (width as usize).checked_mul(height as usize).and_then(|p| p.checked_mul(4)).ok_or_else(|| "viewport buffer size overflow".to_string())?;
        if rgba.len() != expected {
            return Err(format!("expected {expected} RGBA samples for {width}x{height}, got {}", rgba.len()));
        }
        Ok(Self { width, height, rgba })
    }
}

/// Tuning options for [`stitch_scrolling_frames`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScrollingStitchOptions {
    /// Minimum overlap height in pixels between consecutive captures.
    pub min_overlap_px: u32,
    /// Maximum fraction of viewport height (`0.0..=0.45`) assignable to sticky header or footer.
    pub max_sticky_fraction: f32,
    /// Per-channel L1 tolerance (`0.0..=0.1`) for static sticky header/footer detection.
    pub sticky_tolerance: f32,
    /// Whether to crop away the detected right-edge scrollbar margin from the stitched output.
    pub crop_scrollbar: bool,
}

impl Default for ScrollingStitchOptions {
    fn default() -> Self {
        Self { min_overlap_px: 16, max_sticky_fraction: 0.35, sticky_tolerance: 0.015, crop_scrollbar: false }
    }
}

/// Output image and diagnostic alignment metrics from [`stitch_scrolling_frames`].
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollingStitchResult {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<f32>,
    pub header_height: u32,
    pub footer_height: u32,
    pub scrollbar_margin: u32,
    /// Vertical downward scroll offset (`dy >= 0`) detected between each pair `(i, i + 1)`.
    pub displacements: Vec<u32>,
}

#[inline]
fn px_luma(rgba: &[f32], idx4: usize) -> f32 {
    let r = rgba.get(idx4).copied().unwrap_or(0.0);
    let g = rgba.get(idx4 + 1).copied().unwrap_or(0.0);
    let b = rgba.get(idx4 + 2).copied().unwrap_or(0.0);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn row_mean_diff(a: &[f32], b: &[f32], w: usize, y: usize, x_end: usize) -> f32 {
    let cols = x_end.max(1).min(w);
    let mut sum = 0.0f32;
    let row_base = y * w * 4;
    for x in 0..cols {
        let i = row_base + x * 4;
        let dr = (a.get(i).copied().unwrap_or(0.0) - b.get(i).copied().unwrap_or(0.0)).abs();
        let dg = (a.get(i + 1).copied().unwrap_or(0.0) - b.get(i + 1).copied().unwrap_or(0.0)).abs();
        let db = (a.get(i + 2).copied().unwrap_or(0.0) - b.get(i + 2).copied().unwrap_or(0.0)).abs();
        sum += (dr + dg + db) / 3.0;
    }
    sum / cols as f32
}

fn detect_scrollbar_margin(frames: &[ViewportFrame], w: usize, h: usize) -> usize {
    if w < 24 || h < 16 || frames.len() < 2 {
        return 0;
    }
    let max_sb = (w / 6).clamp(4, 36);
    let y0 = h / 6;
    let y1 = (h * 5 / 6).max(y0 + 1);
    let span_h = (y1 - y0) as f32;

    // A scrollbar column near the right edge typically has:
    // (a) mostly uniform vertical background track in any single frame (low median vertical step), OR
    // (b) temporal changes concentrated only where the thumb moves while adjacent interior has different texture.
    // We check from the right edge inward for narrow low-horizontal-detail track columns that still change
    // vertically at thumb positions, bounded by a vertical separator or uniform track.
    let mut sb_cols = 0usize;
    for dist in 0..max_sb {
        let x = w - 1 - dist;
        let mut temporal_changed_rows = 0usize;
        let mut vertical_flat_steps = 0usize;
        for y in y0..y1 {
            let idx = (y * w + x) * 4;
            let l0 = px_luma(&frames[0].rgba, idx);
            let l1 = px_luma(&frames[1].rgba, idx);
            if (l0 - l1).abs() > 0.02 {
                temporal_changed_rows += 1;
            }
            if y + 1 < y1 {
                let l_next = px_luma(&frames[0].rgba, ((y + 1) * w + x) * 4);
                if (l0 - l_next).abs() < 0.006 {
                    vertical_flat_steps += 1;
                }
            }
        }
        let changed_frac = temporal_changed_rows as f32 / span_h;
        let flat_frac = vertical_flat_steps as f32 / (span_h - 1.0).max(1.0);
        // Classic scrollbar column: >= 55% vertically uniform track, yet thumb moved in 5%..85% of rows,
        // or static outer border/track (`changed_frac < 0.02` right next to a moving thumb).
        let is_thumb_col = flat_frac >= 0.55 && (0.04..=0.88).contains(&changed_frac);
        let is_track_border = flat_frac >= 0.80 && changed_frac <= 0.04 && dist < 24;
        if is_thumb_col || is_track_border {
            sb_cols = dist + 1;
        } else if sb_cols > 0 && dist > sb_cols + 2 {
            break;
        }
    }
    // Only accept a scrollbar margin if at least one column in that right strip actually had a moving thumb
    let mut had_moving_thumb = false;
    for dist in 0..sb_cols {
        let x = w - 1 - dist;
        let mut diff_rows = 0usize;
        for y in y0..y1 {
            let idx = (y * w + x) * 4;
            if (px_luma(&frames[0].rgba, idx) - px_luma(&frames[1].rgba, idx)).abs() > 0.02 {
                diff_rows += 1;
            }
        }
        let frac = diff_rows as f32 / span_h;
        if (0.04..=0.88).contains(&frac) {
            had_moving_thumb = true;
            break;
        }
    }
    if had_moving_thumb { sb_cols } else { 0 }
}

fn detect_sticky_bands(frames: &[ViewportFrame], w: usize, h: usize, x_end: usize, opts: &ScrollingStitchOptions) -> (usize, usize) {
    let max_band = ((h as f32 * opts.max_sticky_fraction.clamp(0.0, 0.45)).round() as usize).min(h / 3);
    if max_band == 0 || frames.len() < 2 {
        return (0, 0);
    }
    let tol = opts.sticky_tolerance.clamp(0.001, 0.1);

    // Check whether the interior actually changes between frames (otherwise whole frame is identical)
    let mut mid_changed = false;
    for y in max_band..(h - max_band).max(max_band + 1) {
        if frames.windows(2).any(|pair| row_mean_diff(&pair[0].rgba, &pair[1].rgba, w, y, x_end) > tol * 2.0) {
            mid_changed = true;
            break;
        }
    }
    if !mid_changed {
        return (0, 0);
    }

    let mut header = 0usize;
    for y in 0..max_band {
        let unchanged = frames.windows(2).all(|pair| row_mean_diff(&pair[0].rgba, &pair[1].rgba, w, y, x_end) <= tol);
        if unchanged {
            header = y + 1;
        } else {
            break;
        }
    }

    let mut footer = 0usize;
    for dist in 0..max_band {
        let y = h - 1 - dist;
        if y <= header {
            break;
        }
        let unchanged = frames.windows(2).all(|pair| row_mean_diff(&pair[0].rgba, &pair[1].rgba, w, y, x_end) <= tol);
        if unchanged {
            footer = dist + 1;
        } else {
            break;
        }
    }
    (header, footer)
}

#[derive(Clone, Debug)]
struct RowFeatures {
    luma: Vec<f32>,
    horiz_grad: Vec<f32>,
    detail: Vec<f32>,
}

fn compute_row_features(rgba: &[f32], w: usize, y0: usize, y1: usize, x_end: usize) -> RowFeatures {
    let cols = x_end.max(1).min(w);
    let rows = y1.saturating_sub(y0);
    let mut luma = Vec::with_capacity(rows);
    let mut horiz_grad = Vec::with_capacity(rows);
    let mut detail = Vec::with_capacity(rows);

    for y in y0..y1 {
        let base = y * w * 4;
        let mut sum_l = 0.0f32;
        let mut sum_l2 = 0.0f32;
        let mut sum_g = 0.0f32;
        let mut prev_l = px_luma(rgba, base);
        for x in 0..cols {
            let l = px_luma(rgba, base + x * 4);
            sum_l += l;
            sum_l2 += l * l;
            sum_g += (l - prev_l).abs();
            prev_l = l;
        }
        let inv = 1.0 / cols as f32;
        let mean = sum_l * inv;
        let var = (sum_l2 * inv - mean * mean).max(0.0);
        luma.push(mean);
        horiz_grad.push(sum_g * inv);
        detail.push(var.sqrt() + sum_g * inv);
    }
    RowFeatures { luma, horiz_grad, detail }
}

fn patch_sad_and_ncc(prev: &[f32], next: &[f32], w: usize, x_end: usize, y_start: usize, dy: usize, overlap: usize) -> (f32, f32) {
    let cols = x_end.max(1).min(w);
    let step_x = (cols / 64).max(1);
    let step_y = (overlap / 48).max(1);

    let mut sad_sum = 0.0f32;
    let mut count = 0usize;
    let mut sum_a = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut sum_aa = 0.0f64;
    let mut sum_bb = 0.0f64;
    let mut sum_ab = 0.0f64;

    let mut r = 0usize;
    while r < overlap {
        let yp = y_start + dy + r;
        let yn = y_start + r;
        let mut x = 0usize;
        while x < cols {
            let ip = (yp * w + x) * 4;
            let inx = (yn * w + x) * 4;
            let dr = (prev[ip] - next[inx]).abs();
            let dg = (prev[ip + 1] - next[inx + 1]).abs();
            let db = (prev[ip + 2] - next[inx + 2]).abs();
            sad_sum += (dr + dg + db) / 3.0;

            let la = f64::from(px_luma(prev, ip));
            let lb = f64::from(px_luma(next, inx));
            sum_a += la;
            sum_b += lb;
            sum_aa += la * la;
            sum_bb += lb * lb;
            sum_ab += la * lb;
            count += 1;
            x += step_x;
        }
        r += step_y;
    }
    if count == 0 {
        return (1.0, 0.0);
    }
    let n = count as f64;
    let mean_a = sum_a / n;
    let mean_b = sum_b / n;
    let var_a = (sum_aa / n - mean_a * mean_a).max(0.0);
    let var_b = (sum_bb / n - mean_b * mean_b).max(0.0);
    let denom = (var_a * var_b).sqrt();
    let ncc = if denom > 1e-8 { ((sum_ab / n - mean_a * mean_b) / denom).clamp(-1.0, 1.0) as f32 } else { 0.0 };
    (sad_sum / count as f32, ncc)
}

fn estimate_pair_displacement(prev: &ViewportFrame, next: &ViewportFrame, y_start: usize, y_end: usize, x_end: usize, min_overlap: usize) -> u32 {
    let w = prev.width as usize;
    let content_h = y_end.saturating_sub(y_start);
    let min_ov = min_overlap.clamp(4, content_h.saturating_sub(1).max(1));
    if content_h <= min_ov {
        return 0;
    }
    let max_dy = content_h - min_ov;

    // Check zero-scroll duplicate first
    let (sad0, _) = patch_sad_and_ncc(&prev.rgba, &next.rgba, w, x_end, y_start, 0, content_h);
    if sad0 < 0.0015 {
        return 0;
    }

    let fp = compute_row_features(&prev.rgba, w, y_start, y_end, x_end);
    let fnx = compute_row_features(&next.rgba, w, y_start, y_end, x_end);

    // Stage 1: score every candidate `dy` in `1..=max_dy` by weighted 1D luma + gradient signature error
    let mut candidates: Vec<(usize, f32)> = Vec::with_capacity(max_dy);
    for dy in 1..=max_dy {
        let overlap = content_h - dy;
        let mut weighted_err = 0.0f32;
        let mut weight_sum = 0.0f32;
        for r in 0..overlap {
            let w_row = 0.05 + fp.detail[dy + r].max(fnx.detail[r]);
            let dl = (fp.luma[dy + r] - fnx.luma[r]).abs();
            let dg = (fp.horiz_grad[dy + r] - fnx.horiz_grad[r]).abs();
            weighted_err += w_row * (dl + 1.5 * dg);
            weight_sum += w_row;
        }
        let score = weighted_err / weight_sum.max(1e-5);
        candidates.push((dy, score));
    }
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));

    // Stage 2: refine top 16 candidates with 2D RGB patch SAD + NCC
    let mut best_dy = candidates.first().map_or(0, |c| c.0);
    let mut best_cost = f32::MAX;
    for &(dy, sig_err) in candidates.iter().take(16) {
        let overlap = content_h - dy;
        let (sad, ncc) = patch_sad_and_ncc(&prev.rgba, &next.rgba, w, x_end, y_start, dy, overlap);
        // Combined objective: prioritize exact pixel SAD, reward high NCC, and mildly prefer larger overlap on ties
        let tie_penalty = (dy as f32 / content_h as f32) * 0.002;
        let cost = sad + 0.35 * sig_err - 0.04 * ncc + tie_penalty;
        if cost < best_cost {
            best_cost = cost;
            best_dy = dy;
        }
    }
    best_dy as u32
}

#[allow(clippy::too_many_arguments)]
fn composite_content_band(
    out: &mut [f32],
    written: &mut [bool],
    out_w: usize,
    frame: &ViewportFrame,
    y_start: usize,
    content_h: usize,
    dest_y0: usize,
    overlap_rows: usize,
    sb_margin: usize,
) {
    let src_w = frame.width as usize;
    let copy_cols = out_w.min(src_w);
    let clean_x_end = src_w.saturating_sub(sb_margin).min(copy_cols);

    for r in 0..content_h {
        let dy_out = dest_y0 + r;
        let sy = y_start + r;
        let alpha_new = if overlap_rows > 0 && r < overlap_rows { ((r as f32 + 0.5) / overlap_rows as f32).clamp(0.0, 1.0) } else { 1.0 };
        let dst_row = dy_out * out_w * 4;
        let src_row = sy * src_w * 4;

        for x in 0..copy_cols {
            let di = dst_row + x * 4;
            let si = src_row + x * 4;
            let is_sb = x >= clean_x_end;
            if !written[dy_out * out_w + x] {
                out[di..di + 4].copy_from_slice(&frame.rgba[si..si + 4]);
                written[dy_out * out_w + x] = true;
            } else if !is_sb {
                for c in 0..4 {
                    out[di + c] = out[di + c] * (1.0 - alpha_new) + frame.rgba[si + c] * alpha_new;
                }
            } else {
                // De-ghost moving scrollbar thumb in overlap/scroll region by keeping brighter track background
                let old_l = px_luma(out, di);
                let new_l = px_luma(&frame.rgba, si);
                if new_l > old_l {
                    out[di..di + 4].copy_from_slice(&frame.rgba[si..si + 4]);
                }
            }
        }
    }
}

/// Automatically stitches `2..=N` sequential scrolling RGBA viewport captures into a seamless
/// full-page image.
pub fn stitch_scrolling_frames(frames: &[ViewportFrame], opts: &ScrollingStitchOptions) -> Result<ScrollingStitchResult, String> {
    if frames.len() < 2 {
        return Err("scrolling stitch requires at least 2 viewport frames".into());
    }
    let w = frames[0].width as usize;
    let h = frames[0].height as usize;
    for (idx, f) in frames.iter().enumerate() {
        if f.width as usize != w || f.height as usize != h {
            return Err(format!("frame {idx} dimensions {}x{} do not match initial {}x{}", f.width, f.height, w, h));
        }
        if f.rgba.len() != w * h * 4 {
            return Err(format!("frame {idx} has invalid RGBA sample length"));
        }
    }

    let sb_margin = detect_scrollbar_margin(frames, w, h);
    let x_end = w.saturating_sub(sb_margin).max(1);
    let (header, footer) = detect_sticky_bands(frames, w, h, x_end, opts);
    let y_start = header;
    let y_end = h.saturating_sub(footer);
    let content_h = y_end.saturating_sub(y_start);
    if content_h < 4 {
        return Err("scrollable content band between sticky header and footer is too small".into());
    }

    let mut displacements = Vec::with_capacity(frames.len() - 1);
    let mut total_scroll = 0usize;
    for pair in frames.windows(2) {
        let dy = estimate_pair_displacement(&pair[0], &pair[1], y_start, y_end, x_end, opts.min_overlap_px as usize);
        displacements.push(dy);
        total_scroll = total_scroll.saturating_add(dy as usize);
    }

    let out_w = if opts.crop_scrollbar && sb_margin < w { w - sb_margin } else { w };
    let out_h = header.saturating_add(content_h).saturating_add(total_scroll).saturating_add(footer);
    let total_samples = out_w.checked_mul(out_h).and_then(|p| p.checked_mul(4)).ok_or_else(|| "stitched output dimensions overflow".to_string())?;
    let mut out = vec![0.0f32; total_samples];
    let mut written = vec![false; out_w * out_h];

    // 1. Copy sticky top header from first frame
    for y in 0..header {
        for x in 0..out_w {
            let di = (y * out_w + x) * 4;
            let si = (y * w + x) * 4;
            out[di..di + 4].copy_from_slice(&frames[0].rgba[si..si + 4]);
            written[y * out_w + x] = true;
        }
    }

    // 2. Composite scrolling content bands with linear feathering across overlap
    let mut cursor_y = header;
    composite_content_band(&mut out, &mut written, out_w, &frames[0], y_start, content_h, cursor_y, 0, sb_margin);
    for (idx, &dy) in displacements.iter().enumerate() {
        let dy_usize = dy as usize;
        if dy_usize == 0 {
            continue;
        }
        cursor_y += dy_usize;
        let overlap = content_h.saturating_sub(dy_usize);
        composite_content_band(&mut out, &mut written, out_w, &frames[idx + 1], y_start, content_h, cursor_y, overlap, sb_margin);
    }

    // 3. Copy sticky bottom footer from last frame
    if let Some(last) = frames.last() {
        let footer_dest_y0 = out_h.saturating_sub(footer);
        for r in 0..footer {
            let sy = (h - footer) + r;
            let dy_out = footer_dest_y0 + r;
            for x in 0..out_w {
                let di = (dy_out * out_w + x) * 4;
                let si = (sy * w + x) * 4;
                out[di..di + 4].copy_from_slice(&last.rgba[si..si + 4]);
            }
        }
    }

    Ok(ScrollingStitchResult {
        width: out_w as u32,
        height: out_h as u32,
        rgba: out,
        header_height: header as u32,
        footer_height: footer as u32,
        scrollbar_margin: sb_margin as u32,
        displacements,
    })
}

fn read_surface_rgba(src: &Surface, rect: Rect) -> Vec<f32> {
    let fmt = src.format();
    let ch = fmt.channels().max(1);
    let raw = src.read_region(rect);
    let mut out = Vec::with_capacity((rect.width() as usize) * (rect.height() as usize) * 4);
    for p in raw.chunks_exact(ch) {
        out.extend_from_slice(&to_rgba(&fmt, p));
    }
    out
}

fn write_surface_rgba(dst: &mut Surface, rect: Rect, rgba: &[f32]) {
    let fmt = dst.format();
    let ch = fmt.channels().max(1);
    let mut buf = vec![0.0f32; (rect.width() as usize) * (rect.height() as usize) * ch];
    for (p, d) in rgba.as_chunks::<4>().0.iter().zip(buf.chunks_exact_mut(ch)) {
        from_rgba_into(&fmt, *p, d);
    }
    dst.write_region(rect, &buf);
}

/// Convenience wrapper stitching `2..=N` [`Surface`] captures of bounds `bounds` into a new [`Surface`].
pub fn stitch_scrolling_surfaces(
    surfaces: &[Surface],
    bounds: Rect,
    format: PixelFormat,
    opts: &ScrollingStitchOptions,
) -> Result<(Surface, ScrollingStitchResult), String> {
    if bounds.is_empty() {
        return Err("viewport bounds are empty".into());
    }
    let w = bounds.width();
    let h = bounds.height();
    let mut frames = Vec::with_capacity(surfaces.len());
    for s in surfaces {
        frames.push(ViewportFrame::new(w, h, read_surface_rgba(s, bounds))?);
    }
    let res = stitch_scrolling_frames(&frames, opts)?;
    let mut out_surf = Surface::new(format);
    let out_rect = Rect::new(0, 0, res.width as i32, res.height as i32);
    write_surface_rgba(&mut out_surf, out_rect, &res.rgba);
    Ok((out_surf, res))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_virtual_page(page_w: usize, page_h: usize) -> Vec<f32> {
        let mut page = vec![0.96f32; page_w * page_h * 4];
        for y in 0..page_h {
            for x in 0..page_w {
                let i = (y * page_w + x) * 4;
                // Distinct non-periodic text-like blocks, cards, and gradients down the page
                let card = (y / 37) % 5;
                let line = (y % 19 < 4) && (x >= 16 && x < page_w - 28) && ((x + y * 7) % 13 != 0);
                let accent_box = (24..72).contains(&x) && (y % 61 < 22);
                if line {
                    page[i] = 0.14;
                    page[i + 1] = 0.16;
                    page[i + 2] = 0.20;
                } else if accent_box {
                    page[i] = 0.20 + 0.15 * card as f32;
                    page[i + 1] = 0.45;
                    page[i + 2] = 0.85 - 0.10 * card as f32;
                } else {
                    let shade = 0.94 - 0.03 * ((y / 53) % 3) as f32;
                    page[i] = shade;
                    page[i + 1] = shade;
                    page[i + 2] = (shade + 0.02).min(1.0);
                }
                page[i + 3] = 1.0;
            }
        }
        page
    }

    #[allow(clippy::too_many_arguments)]
    fn capture_viewport(
        page: &[f32],
        page_w: usize,
        page_h: usize,
        vp_h: usize,
        scroll_y: usize,
        header_h: usize,
        footer_h: usize,
        sb_w: usize,
    ) -> ViewportFrame {
        let mut rgba = vec![0.0f32; page_w * vp_h * 4];
        let content_h = vp_h - header_h - footer_h;
        // Sticky top navbar
        for y in 0..header_h {
            for x in 0..page_w {
                let i = (y * page_w + x) * 4;
                rgba[i..i + 4].copy_from_slice(&[0.12, 0.15, 0.22, 1.0]);
            }
        }
        // Scrolled page content
        for r in 0..content_h {
            let py = (scroll_y + r).min(page_h - 1);
            let dy = header_h + r;
            for x in 0..page_w {
                let di = (dy * page_w + x) * 4;
                let si = (py * page_w + x) * 4;
                rgba[di..di + 4].copy_from_slice(&page[si..si + 4]);
            }
        }
        // Sticky bottom status bar
        for r in 0..footer_h {
            let dy = vp_h - footer_h + r;
            for x in 0..page_w {
                let i = (dy * page_w + x) * 4;
                rgba[i..i + 4].copy_from_slice(&[0.18, 0.20, 0.24, 1.0]);
            }
        }
        // Right-edge scrollbar track + moving thumb
        if sb_w > 0 {
            let max_scroll = page_h.saturating_sub(content_h).max(1);
            let thumb_h = (content_h / 4).max(10);
            let thumb_y = header_h + ((content_h - thumb_h) * scroll_y) / max_scroll;
            for y in header_h..(vp_h - footer_h) {
                let in_thumb = y >= thumb_y && y < thumb_y + thumb_h;
                let col = if in_thumb { [0.45, 0.48, 0.54, 1.0] } else { [0.90, 0.91, 0.93, 1.0] };
                for x in (page_w - sb_w)..page_w {
                    let i = (y * page_w + x) * 4;
                    rgba[i..i + 4].copy_from_slice(&col);
                }
            }
        }
        ViewportFrame::new(page_w as u32, vp_h as u32, rgba).unwrap()
    }

    #[test]
    fn stitches_scrolling_viewports_with_sticky_header_footer_and_scrollbar() {
        let (page_w, page_h, vp_h) = (160, 420, 180);
        let (header_h, footer_h, sb_w) = (20, 16, 10);
        // Content window per frame is 180 - 20 - 16 = 144 px tall.
        // Scroll steps: 0 -> 85 (+85) -> 175 (+90) -> 260 (+85)
        let page = render_virtual_page(page_w, page_h);
        let scrolls = [0usize, 85, 175, 260];
        let frames: Vec<ViewportFrame> = scrolls.iter().map(|&sy| capture_viewport(&page, page_w, page_h, vp_h, sy, header_h, footer_h, sb_w)).collect();

        let res = stitch_scrolling_frames(&frames, &ScrollingStitchOptions::default()).expect("stitch scrolling frames");
        assert_eq!(res.header_height, header_h as u32);
        assert_eq!(res.footer_height, footer_h as u32);
        assert!(res.scrollbar_margin >= sb_w as u32, "detected scrollbar margin: {}", res.scrollbar_margin);
        assert_eq!(res.displacements, vec![85, 90, 85]);
        let expected_h = header_h + (vp_h - header_h - footer_h) + 85 + 90 + 85 + footer_h;
        assert_eq!(res.height, expected_h as u32);
        assert_eq!(res.width, page_w as u32);

        // Verify content accuracy inside stitched body (excluding scrollbar)
        for sample_scroll_y in [10usize, 100, 210, 350] {
            let stitched_y = header_h + sample_scroll_y;
            let x = 40usize;
            let di = (stitched_y * page_w + x) * 4;
            let si = (sample_scroll_y * page_w + x) * 4;
            for c in 0..3 {
                assert!(
                    (res.rgba[di + c] - page[si + c]).abs() < 0.02,
                    "mismatch at page y={sample_scroll_y} ch={c}: got {}, expected {}",
                    res.rgba[di + c],
                    page[si + c]
                );
            }
        }
    }
}
