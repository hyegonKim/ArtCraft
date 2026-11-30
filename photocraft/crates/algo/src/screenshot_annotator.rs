//! Movavi Screen Recorder 24.8 (`PhotoKitShapeS` / `PhotoKitTextS`) Quick Screenshot Annotator.
//!
//! Pure-Rust anti-aliased vector-on-raster overlay renderer supporting:
//! - **Tapered `Shaped Arrow`** (thin tail linearly widening to neck + crisp triangular arrowhead +
//!   soft drop shadow, straight or curved via an optional quadratic Bezier control point),
//! - **Numbered Step Badge** (`1`, `2`, `3`, … filled accent circle with white border, drop shadow,
//!   and crisp vector-stroked / bitmap digit glyphs),
//! - **Magnifier Loupe Callout** (circular `2x`–`4x` zoomed lens region with specular rim & border),
//! - **Censor Blur / Pixelate Rectangle** (redacting passwords, emails, and PII in screenshots),
//! - **Highlighter Band** (multiply or alpha-blended marker band preserving dark text legibility).

use photocraft_geom::Rect;
use photocraft_raster::{Surface, from_rgba_into, to_rgba};
use serde::{Deserialize, Serialize};

/// Redaction style for [`AnnotationItem::CensorRect`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CensorMode {
    #[default]
    Pixelate,
    Blur,
}

/// One vector/raster callout overlay in Movavi `PhotoKit` screenshot annotation order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AnnotationItem {
    /// Movavi signature tapered arrow (`PhotoKitShapeS` shaped arrow).
    #[serde(rename_all = "camelCase")]
    ShapedArrow {
        start: [f32; 2],
        end: [f32; 2],
        #[serde(default)]
        control: Option<[f32; 2]>,
        #[serde(default = "default_accent_red")]
        color: [f32; 4],
        #[serde(default = "default_tail_width")]
        tail_width: f32,
        #[serde(default = "default_neck_width")]
        neck_width: f32,
        #[serde(default = "default_head_length")]
        head_length: f32,
        #[serde(default = "default_head_width")]
        head_width: f32,
        #[serde(default = "default_true")]
        shadow: bool,
    },
    /// Numbered step callout badge (`1`, `2`, `3`, …).
    #[serde(rename_all = "camelCase")]
    StepBadge {
        center: [f32; 2],
        #[serde(default = "default_badge_radius")]
        radius: f32,
        number: u32,
        #[serde(default = "default_accent_red")]
        fill_color: [f32; 4],
        #[serde(default = "default_white")]
        border_color: [f32; 4],
        #[serde(default = "default_border_width")]
        border_width: f32,
        #[serde(default = "default_white")]
        text_color: [f32; 4],
        #[serde(default = "default_true")]
        shadow: bool,
    },
    /// Circular zoomed magnifier loupe (`2x`–`4x`).
    #[serde(rename_all = "camelCase")]
    MagnifierLoupe {
        center: [f32; 2],
        #[serde(default)]
        source: Option<[f32; 2]>,
        #[serde(default = "default_loupe_radius")]
        radius: f32,
        #[serde(default = "default_loupe_zoom")]
        zoom: f32,
        #[serde(default = "default_white")]
        border_color: [f32; 4],
        #[serde(default = "default_loupe_border")]
        border_width: f32,
        #[serde(default = "default_true")]
        shadow: bool,
    },
    /// Sensitive-region censor rectangle (mosaic pixelate or Gaussian blur).
    #[serde(rename_all = "camelCase")]
    CensorRect {
        /// `[x, y, width, height]` in image pixels.
        rect: [f32; 4],
        #[serde(default)]
        mode: CensorMode,
        #[serde(default = "default_censor_strength")]
        strength: f32,
    },
    /// Semi-transparent / multiply marker highlighter rectangle.
    #[serde(rename_all = "camelCase")]
    Highlighter {
        /// `[x, y, width, height]` in image pixels.
        rect: [f32; 4],
        #[serde(default = "default_highlighter_yellow")]
        color: [f32; 4],
        #[serde(default = "default_true")]
        multiply: bool,
    },
}

fn default_accent_red() -> [f32; 4] {
    [1.0, 0.22, 0.24, 1.0]
}
fn default_white() -> [f32; 4] {
    [1.0, 1.0, 1.0, 1.0]
}
fn default_highlighter_yellow() -> [f32; 4] {
    [1.0, 0.94, 0.22, 0.55]
}
fn default_tail_width() -> f32 {
    2.5
}
fn default_neck_width() -> f32 {
    9.0
}
fn default_head_length() -> f32 {
    22.0
}
fn default_head_width() -> f32 {
    22.0
}
fn default_badge_radius() -> f32 {
    16.0
}
fn default_border_width() -> f32 {
    2.5
}
fn default_loupe_radius() -> f32 {
    44.0
}
fn default_loupe_zoom() -> f32 {
    2.5
}
fn default_loupe_border() -> f32 {
    3.0
}
fn default_censor_strength() -> f32 {
    10.0
}
fn default_true() -> bool {
    true
}

#[inline]
fn blend_over(dst: &mut [f32], src: [f32; 4], cov: f32) {
    let sa = (src[3] * cov).clamp(0.0, 1.0);
    if sa <= 1e-5 {
        return;
    }
    let da = dst[3].clamp(0.0, 1.0);
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-6 {
        return;
    }
    for c in 0..3 {
        dst[c] = (src[c] * sa + dst[c] * da * (1.0 - sa)) / out_a;
    }
    dst[3] = out_a;
}

#[inline]
fn sample_bilinear(rgba: &[f32], w: usize, h: usize, fx: f32, fy: f32) -> [f32; 4] {
    let x = fx.clamp(0.0, (w.saturating_sub(1)) as f32);
    let y = fy.clamp(0.0, (h.saturating_sub(1)) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w.saturating_sub(1));
    let y1 = (y0 + 1).min(h.saturating_sub(1));
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    let p00 = (y0 * w + x0) * 4;
    let p10 = (y0 * w + x1) * 4;
    let p01 = (y1 * w + x0) * 4;
    let p11 = (y1 * w + x1) * 4;
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = rgba[p00 + c] * (1.0 - tx) + rgba[p10 + c] * tx;
        let bot = rgba[p01 + c] * (1.0 - tx) + rgba[p11 + c] * tx;
        out[c] = top * (1.0 - ty) + bot * ty;
    }
    out
}

#[inline]
fn quad_bezier(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    [u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0], u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1]]
}

#[inline]
fn dist_to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> (f32, f32) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-8 {
        return (((p[0] - a[0]).hypot(p[1] - a[1])), 0.0);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    let proj_x = a[0] + t * dx;
    let proj_y = a[1] + t * dy;
    ((p[0] - proj_x).hypot(p[1] - proj_y), t)
}

#[inline]
fn point_in_triangle_sdf(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    let edge = |u: [f32; 2], v: [f32; 2]| (p[0] - u[0]) * (v[1] - u[1]) - (p[1] - u[1]) * (v[0] - u[0]);
    let e0 = edge(a, b);
    let e1 = edge(b, c);
    let e2 = edge(c, a);
    let inside = (e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0) || (e0 <= 0.0 && e1 <= 0.0 && e2 <= 0.0);
    let d0 = dist_to_segment(p, a, b).0;
    let d1 = dist_to_segment(p, b, c).0;
    let d2 = dist_to_segment(p, c, a).0;
    let min_d = d0.min(d1).min(d2);
    if inside { -min_d } else { min_d }
}

struct ArrowGeom {
    pts: Vec<[f32; 2]>,
    cum_len: Vec<f32>,
    shaft_len: f32,
    tip: [f32; 2],
    wing_l: [f32; 2],
    wing_r: [f32; 2],
    tail_r: f32,
    neck_r: f32,
    bbox: [i32; 4],
}

#[allow(clippy::too_many_arguments)]
fn build_arrow_geom(
    start: [f32; 2],
    end: [f32; 2],
    control: Option<[f32; 2]>,
    tail_width: f32,
    neck_width: f32,
    head_length: f32,
    head_width: f32,
    w: usize,
    h: usize,
) -> Option<ArrowGeom> {
    let ctrl = control.unwrap_or([(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5]);
    let steps = if control.is_some() { 48usize } else { 2usize };
    let mut raw_pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        raw_pts.push(quad_bezier(start, ctrl, end, i as f32 / steps as f32));
    }
    let mut raw_len = vec![0.0f32; raw_pts.len()];
    for i in 1..raw_pts.len() {
        let d = (raw_pts[i][0] - raw_pts[i - 1][0]).hypot(raw_pts[i][1] - raw_pts[i - 1][1]);
        raw_len[i] = raw_len[i - 1] + d;
    }
    let total_len = *raw_len.last().unwrap_or(&0.0);
    if total_len < 2.0 {
        return None;
    }

    let head_len = head_length.clamp(6.0, total_len * 0.75);
    let shaft_target = (total_len - head_len * 0.82).max(1.0);

    // Truncate polyline at `shaft_target` so the tapered shaft joins smoothly inside the arrowhead base
    let mut pts = Vec::new();
    let mut cum_len = Vec::new();
    pts.push(raw_pts[0]);
    cum_len.push(0.0);
    for i in 1..raw_pts.len() {
        if raw_len[i] >= shaft_target {
            let seg = (raw_len[i] - raw_len[i - 1]).max(1e-5);
            let frac = ((shaft_target - raw_len[i - 1]) / seg).clamp(0.0, 1.0);
            let p = [raw_pts[i - 1][0] + (raw_pts[i][0] - raw_pts[i - 1][0]) * frac, raw_pts[i - 1][1] + (raw_pts[i][1] - raw_pts[i - 1][1]) * frac];
            pts.push(p);
            cum_len.push(shaft_target);
            break;
        }
        pts.push(raw_pts[i]);
        cum_len.push(raw_len[i]);
    }

    // Tip tangent from end minus base point at `total_len - head_len`
    let base_dist = (total_len - head_len).max(0.0);
    let mut base_pt = raw_pts[0];
    for i in 1..raw_pts.len() {
        if raw_len[i] >= base_dist {
            let seg = (raw_len[i] - raw_len[i - 1]).max(1e-5);
            let frac = ((base_dist - raw_len[i - 1]) / seg).clamp(0.0, 1.0);
            base_pt = [raw_pts[i - 1][0] + (raw_pts[i][0] - raw_pts[i - 1][0]) * frac, raw_pts[i - 1][1] + (raw_pts[i][1] - raw_pts[i - 1][1]) * frac];
            break;
        }
    }
    let mut dx = end[0] - base_pt[0];
    let mut dy = end[1] - base_pt[1];
    let dn = dx.hypot(dy).max(1e-5);
    dx /= dn;
    dy /= dn;
    let nx = -dy;
    let ny = dx;
    let hw = head_width.max(neck_width * 1.4) * 0.5;
    let head_base = [end[0] - dx * head_len, end[1] - dy * head_len];
    let wing_l = [head_base[0] + nx * hw, head_base[1] + ny * hw];
    let wing_r = [head_base[0] - nx * hw, head_base[1] - ny * hw];

    let margin = hw.max(neck_width) + 8.0;
    let mut min_x = end[0].min(wing_l[0]).min(wing_r[0]);
    let mut max_x = end[0].max(wing_l[0]).max(wing_r[0]);
    let mut min_y = end[1].min(wing_l[1]).min(wing_r[1]);
    let mut max_y = end[1].max(wing_l[1]).max(wing_r[1]);
    for p in &pts {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let bbox = [
        ((min_x - margin).floor() as i32).clamp(0, w as i32 - 1),
        ((min_y - margin).floor() as i32).clamp(0, h as i32 - 1),
        ((max_x + margin).ceil() as i32).clamp(0, w as i32),
        ((max_y + margin).ceil() as i32).clamp(0, h as i32),
    ];

    Some(ArrowGeom {
        pts,
        cum_len,
        shaft_len: shaft_target,
        tip: end,
        wing_l,
        wing_r,
        tail_r: (tail_width.max(1.0)) * 0.5,
        neck_r: (neck_width.max(tail_width.max(1.0))) * 0.5,
        bbox,
    })
}

fn arrow_sdf(g: &ArrowGeom, p: [f32; 2]) -> f32 {
    let mut best = point_in_triangle_sdf(p, g.tip, g.wing_l, g.wing_r);
    for i in 0..g.pts.len().saturating_sub(1) {
        let (d, t_seg) = dist_to_segment(p, g.pts[i], g.pts[i + 1]);
        let arc = g.cum_len[i] + t_seg * (g.cum_len[i + 1] - g.cum_len[i]);
        let u = (arc / g.shaft_len.max(1e-5)).clamp(0.0, 1.0);
        let radius = g.tail_r + (g.neck_r - g.tail_r) * u;
        best = best.min(d - radius);
    }
    best
}

fn draw_shaped_arrow(rgba: &mut [f32], w: usize, g: &ArrowGeom, color: [f32; 4], shadow: bool) {
    if shadow {
        let shadow_col = [0.0, 0.0, 0.0, 0.34 * color[3].clamp(0.0, 1.0)];
        for y in g.bbox[1]..g.bbox[3] {
            for x in g.bbox[0]..g.bbox[2] {
                let p = [x as f32 + 0.5 - 2.0, y as f32 + 0.5 - 3.0];
                let d = arrow_sdf(g, p);
                let cov = (1.0 - (d / 3.2)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let idx = (y as usize * w + x as usize) * 4;
                    blend_over(&mut rgba[idx..idx + 4], shadow_col, cov * cov);
                }
            }
        }
    }
    for y in g.bbox[1]..g.bbox[3] {
        for x in g.bbox[0]..g.bbox[2] {
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            let d = arrow_sdf(g, p);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let idx = (y as usize * w + x as usize) * 4;
                blend_over(&mut rgba[idx..idx + 4], color, cov);
            }
        }
    }
}

/// Crisp 5×7 bitmap patterns for digits `'0'..='9'`.
const DIGIT_5X7: [[u8; 7]; 10] = [
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110], // 0
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110], // 1
    [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111], // 2
    [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110], // 3
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010], // 4
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110], // 5
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110], // 6
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000], // 7
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110], // 8
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100], // 9
];

fn sample_digit_label(digits: &[u8], gx: f32, gy: f32) -> f32 {
    // Supersample 2×2 within the glyph grid (`total_cols = digits.len() * 6 - 1`, `rows = 7`)
    let total_cols = (digits.len() * 6).saturating_sub(1) as f32;
    if gx < -0.25 || gy < -0.25 || gx > total_cols + 0.25 || gy > 7.25 {
        return 0.0;
    }
    let mut hits = 0u32;
    for sy in [-0.2f32, 0.2] {
        for sx in [-0.2f32, 0.2] {
            let cx = gx + sx;
            let cy = gy + sy;
            if cx >= 0.0 && (0.0..7.0).contains(&cy) {
                let col_idx = cx.floor() as usize;
                let row_idx = cy.floor() as usize;
                let d_slot = col_idx / 6;
                let d_col = col_idx % 6;
                if d_col < 5
                    && let Some(&digit) = digits.get(d_slot)
                {
                    let mask = DIGIT_5X7[usize::from(digit.min(9))][row_idx];
                    if (mask >> (4 - d_col)) & 1 != 0 {
                        hits += 1;
                    }
                }
            }
        }
    }
    hits as f32 / 4.0
}

#[allow(clippy::too_many_arguments)]
fn draw_step_badge(
    rgba: &mut [f32],
    w: usize,
    h: usize,
    center: [f32; 2],
    radius: f32,
    number: u32,
    fill_color: [f32; 4],
    border_color: [f32; 4],
    border_width: f32,
    text_color: [f32; 4],
    shadow: bool,
) {
    let r = radius.max(6.0);
    let bw = border_width.clamp(0.0, r * 0.45);
    let outer_r = r + bw;
    let pad = outer_r + 6.0;
    let x0 = ((center[0] - pad).floor() as i32).clamp(0, w as i32 - 1);
    let y0 = ((center[1] - pad).floor() as i32).clamp(0, h as i32 - 1);
    let x1 = ((center[0] + pad).ceil() as i32).clamp(0, w as i32);
    let y1 = ((center[1] + pad).ceil() as i32).clamp(0, h as i32);

    let digits: Vec<u8> = number.to_string().bytes().map(|b| b.saturating_sub(b'0').min(9)).collect();
    let grid_w = (digits.len() * 6).saturating_sub(1).max(5) as f32;
    let grid_h = 7.0f32;
    let cell_px = ((r * 1.15) / grid_w.max(grid_h)).max(1.0);

    for y in y0..y1 {
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let idx = (y as usize * w + x as usize) * 4;

            if shadow {
                let sd = (px - (center[0] + 1.8)).hypot(py - (center[1] + 2.6)) - outer_r;
                let scov = (1.0 - sd / 3.5).clamp(0.0, 1.0);
                if scov > 0.0 {
                    blend_over(&mut rgba[idx..idx + 4], [0.0, 0.0, 0.0, 0.32], scov * scov);
                }
            }

            let d = (px - center[0]).hypot(py - center[1]);
            if bw > 0.0 {
                let bcov = (0.5 - (d - outer_r)).clamp(0.0, 1.0);
                if bcov > 0.0 {
                    blend_over(&mut rgba[idx..idx + 4], border_color, bcov);
                }
            }
            let fcov = (0.5 - (d - r)).clamp(0.0, 1.0);
            if fcov > 0.0 {
                blend_over(&mut rgba[idx..idx + 4], fill_color, fcov);
                let gx = (px - center[0]) / cell_px + grid_w * 0.5;
                let gy = (py - center[1]) / cell_px + grid_h * 0.5;
                let tcov = sample_digit_label(&digits, gx, gy);
                if tcov > 0.0 {
                    blend_over(&mut rgba[idx..idx + 4], text_color, tcov * fcov);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_magnifier_loupe(
    rgba: &mut [f32],
    snapshot: &[f32],
    w: usize,
    h: usize,
    center: [f32; 2],
    source: [f32; 2],
    radius: f32,
    zoom: f32,
    border_color: [f32; 4],
    border_width: f32,
    shadow: bool,
) {
    let r = radius.max(8.0);
    let bw = border_width.clamp(1.0, r * 0.35);
    let outer_r = r + bw;
    let z = zoom.clamp(1.25, 6.0);
    let pad = outer_r + 7.0;
    let x0 = ((center[0] - pad).floor() as i32).clamp(0, w as i32 - 1);
    let y0 = ((center[1] - pad).floor() as i32).clamp(0, h as i32 - 1);
    let x1 = ((center[0] + pad).ceil() as i32).clamp(0, w as i32);
    let y1 = ((center[1] + pad).ceil() as i32).clamp(0, h as i32);

    for y in y0..y1 {
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let idx = (y as usize * w + x as usize) * 4;

            if shadow {
                let sd = (px - (center[0] + 2.5)).hypot(py - (center[1] + 3.5)) - outer_r;
                let scov = (1.0 - sd / 4.0).clamp(0.0, 1.0);
                if scov > 0.0 {
                    blend_over(&mut rgba[idx..idx + 4], [0.0, 0.0, 0.0, 0.35], scov * scov);
                }
            }

            let d = (px - center[0]).hypot(py - center[1]);
            let lens_cov = (0.5 - (d - r)).clamp(0.0, 1.0);
            if lens_cov > 0.0 {
                let sx = source[0] + (px - center[0]) / z;
                let sy = source[1] + (py - center[1]) / z;
                let mut zoomed = sample_bilinear(snapshot, w, h, sx, sy);
                zoomed[3] = 1.0;
                blend_over(&mut rgba[idx..idx + 4], zoomed, lens_cov);
            }

            let ring_cov = (0.5 - (d - outer_r)).clamp(0.0, 1.0) * (0.5 + (d - r)).clamp(0.0, 1.0);
            if ring_cov > 0.0 {
                blend_over(&mut rgba[idx..idx + 4], border_color, ring_cov);
            }
        }
    }
}

fn clamp_box(rect: [f32; 4], w: usize, h: usize) -> Option<[usize; 4]> {
    let x0 = (rect[0].min(rect[0] + rect[2]).floor() as i32).clamp(0, w as i32) as usize;
    let y0 = (rect[1].min(rect[1] + rect[3]).floor() as i32).clamp(0, h as i32) as usize;
    let x1 = (rect[0].max(rect[0] + rect[2]).ceil() as i32).clamp(0, w as i32) as usize;
    let y1 = (rect[1].max(rect[1] + rect[3]).ceil() as i32).clamp(0, h as i32) as usize;
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
}

fn apply_censor_rect(rgba: &mut [f32], w: usize, h: usize, rect: [f32; 4], mode: CensorMode, strength: f32) {
    let Some([x0, y0, x1, y1]) = clamp_box(rect, w, h) else {
        return;
    };
    match mode {
        CensorMode::Pixelate => {
            let block = (strength.round() as usize).clamp(4, 64);
            let mut by = y0;
            while by < y1 {
                let by1 = (by + block).min(y1);
                let mut bx = x0;
                while bx < x1 {
                    let bx1 = (bx + block).min(x1);
                    let mut sum = [0.0f32; 4];
                    let mut n = 0usize;
                    for y in by..by1 {
                        for x in bx..bx1 {
                            let i = (y * w + x) * 4;
                            for c in 0..4 {
                                sum[c] += rgba[i + c];
                            }
                            n += 1;
                        }
                    }
                    let inv = 1.0 / n.max(1) as f32;
                    let avg = [sum[0] * inv, sum[1] * inv, sum[2] * inv, sum[3] * inv];
                    for y in by..by1 {
                        for x in bx..bx1 {
                            let i = (y * w + x) * 4;
                            rgba[i..i + 4].copy_from_slice(&avg);
                        }
                    }
                    bx = bx1;
                }
                by = by1;
            }
        }
        CensorMode::Blur => {
            let rw = x1 - x0;
            let rh = y1 - y0;
            let mut sub = vec![0.0f32; rw * rh * 4];
            for y in 0..rh {
                for x in 0..rw {
                    let si = ((y0 + y) * w + (x0 + x)) * 4;
                    let di = (y * rw + x) * 4;
                    sub[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
                }
            }
            crate::fxutil::gauss_blur_n(&mut sub, rw, rh, 4, strength.clamp(2.0, 48.0));
            for y in 0..rh {
                for x in 0..rw {
                    let di = ((y0 + y) * w + (x0 + x)) * 4;
                    let si = (y * rw + x) * 4;
                    rgba[di..di + 4].copy_from_slice(&sub[si..si + 4]);
                }
            }
        }
    }
}

fn apply_highlighter(rgba: &mut [f32], w: usize, h: usize, rect: [f32; 4], color: [f32; 4], multiply: bool) {
    let Some([x0, y0, x1, y1]) = clamp_box(rect, w, h) else {
        return;
    };
    let alpha = color[3].clamp(0.0, 1.0);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = (y * w + x) * 4;
            if multiply {
                for c in 0..3 {
                    let mul = rgba[i + c] * color[c].clamp(0.0, 1.0);
                    rgba[i + c] = rgba[i + c] * (1.0 - alpha) + mul * alpha;
                }
            } else {
                blend_over(&mut rgba[i..i + 4], color, 1.0);
            }
        }
    }
}

/// Renders an ordered list of Movavi `PhotoKit` screenshot annotations onto interleaved RGBA pixels.
pub fn annotate_screenshot_rgba(rgba: &mut [f32], width: u32, height: u32, items: &[AnnotationItem]) -> Result<(), String> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return Ok(());
    }
    let expected = w.checked_mul(h).and_then(|p| p.checked_mul(4)).ok_or_else(|| "image dimensions overflow".to_string())?;
    if rgba.len() != expected {
        return Err(format!("expected {expected} RGBA samples, got {}", rgba.len()));
    }

    // Snapshot clean base image so MagnifierLoupe zooms crisp underlying screenshot pixels
    let base_snapshot = rgba.to_vec();

    for item in items {
        match item {
            AnnotationItem::ShapedArrow { start, end, control, color, tail_width, neck_width, head_length, head_width, shadow } => {
                if let Some(geom) = build_arrow_geom(*start, *end, *control, *tail_width, *neck_width, *head_length, *head_width, w, h) {
                    draw_shaped_arrow(rgba, w, &geom, *color, *shadow);
                }
            }
            AnnotationItem::StepBadge { center, radius, number, fill_color, border_color, border_width, text_color, shadow } => {
                draw_step_badge(rgba, w, h, *center, *radius, *number, *fill_color, *border_color, *border_width, *text_color, *shadow);
            }
            AnnotationItem::MagnifierLoupe { center, source, radius, zoom, border_color, border_width, shadow } => {
                draw_magnifier_loupe(rgba, &base_snapshot, w, h, *center, source.unwrap_or(*center), *radius, *zoom, *border_color, *border_width, *shadow);
            }
            AnnotationItem::CensorRect { rect, mode, strength } => {
                apply_censor_rect(rgba, w, h, *rect, *mode, *strength);
            }
            AnnotationItem::Highlighter { rect, color, multiply } => {
                apply_highlighter(rgba, w, h, *rect, *color, *multiply);
            }
        }
    }
    Ok(())
}

/// Applies `items` onto `surface` over `bounds`, returning the annotated [`Surface`].
pub fn annotate_screenshot_surface(surface: &Surface, bounds: Rect, items: &[AnnotationItem]) -> Result<Surface, String> {
    if bounds.is_empty() {
        return Ok(surface.clone());
    }
    let fmt = surface.format();
    let ch = fmt.channels().max(1);
    let raw = surface.read_region(bounds);
    let mut rgba = Vec::with_capacity((bounds.width() as usize) * (bounds.height() as usize) * 4);
    for p in raw.chunks_exact(ch) {
        rgba.extend_from_slice(&to_rgba(&fmt, p));
    }
    annotate_screenshot_rgba(&mut rgba, bounds.width(), bounds.height(), items)?;
    let mut out_buf = vec![0.0f32; (bounds.width() as usize) * (bounds.height() as usize) * ch];
    for (p, d) in rgba.as_chunks::<4>().0.iter().zip(out_buf.chunks_exact_mut(ch)) {
        from_rgba_into(&fmt, *p, d);
    }
    let mut out = surface.clone();
    out.write_region(bounds, &out_buf);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_arrow_badge_loupe_censor_and_highlighter_on_screenshot() {
        let (w, h) = (200u32, 160u32);
        let mut rgba = vec![0.95f32; (w * h * 4) as usize];
        // Put high-contrast dark text-like stripes in censor & highlighter zones + fine detail under loupe
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                if (20..60).contains(&y) && (20..100).contains(&x) && (x % 4 < 2) {
                    rgba[i] = 0.05;
                    rgba[i + 1] = 0.05;
                    rgba[i + 2] = 0.05;
                }
                if (100..130).contains(&y) && (20..100).contains(&x) && (x % 6 < 2) {
                    rgba[i] = 0.08;
                    rgba[i + 1] = 0.08;
                    rgba[i + 2] = 0.08;
                }
                if (60..90).contains(&y) && (130..160).contains(&x) && ((x + y) % 2 == 0) {
                    rgba[i] = 0.1;
                    rgba[i + 1] = 0.3;
                    rgba[i + 2] = 0.9;
                }
                rgba[i + 3] = 1.0;
            }
        }
        let orig = rgba.clone();

        let items = vec![
            AnnotationItem::CensorRect { rect: [20.0, 20.0, 80.0, 40.0], mode: CensorMode::Pixelate, strength: 8.0 },
            AnnotationItem::Highlighter { rect: [20.0, 100.0, 80.0, 30.0], color: [1.0, 0.95, 0.2, 0.6], multiply: true },
            AnnotationItem::ShapedArrow {
                start: [30.0, 75.0],
                end: [120.0, 75.0],
                control: Some([75.0, 55.0]),
                color: [1.0, 0.2, 0.2, 1.0],
                tail_width: 3.0,
                neck_width: 10.0,
                head_length: 20.0,
                head_width: 22.0,
                shadow: true,
            },
            AnnotationItem::StepBadge {
                center: [160.0, 32.0],
                radius: 15.0,
                number: 1,
                fill_color: [0.95, 0.2, 0.25, 1.0],
                border_color: [1.0, 1.0, 1.0, 1.0],
                border_width: 2.5,
                text_color: [1.0, 1.0, 1.0, 1.0],
                shadow: true,
            },
            AnnotationItem::MagnifierLoupe {
                center: [145.0, 115.0],
                source: Some([145.0, 75.0]),
                radius: 24.0,
                zoom: 3.0,
                border_color: [1.0, 1.0, 1.0, 1.0],
                border_width: 3.0,
                shadow: true,
            },
        ];

        annotate_screenshot_rgba(&mut rgba, w, h, &items).expect("annotate screenshot");

        // 1. Censor region flattened the 2px alternating stripe contrast
        let c0 = (30 * w as usize + 30) * 4;
        let c1 = (30 * w as usize + 32) * 4;
        assert!((rgba[c0] - rgba[c1]).abs() < 1e-4, "8x8 mosaic block must unify adjacent stripe pixels");
        assert!((orig[c0] - orig[c1]).abs() > 0.5, "original had sharp dark/light stripe");

        // 2. Multiply highlighter tinted white background yellow while keeping dark ink dark
        let hi_dark = (110 * w as usize + 24) * 4; // 24 % 6 == 0 -> dark ink
        let hi_bg = (110 * w as usize + 27) * 4; // 27 % 6 == 3 -> white paper
        assert!(rgba[hi_dark + 2] < 0.12, "dark text remains legible under multiply highlighter");
        assert!(rgba[hi_bg] > 0.90 && rgba[hi_bg + 2] < 0.60, "white paper tinted bright yellow: {:?}", &rgba[hi_bg..hi_bg + 3]);

        // 3. Step badge center has crisp white '1' digit and red fill around it
        let badge_digit = (32 * w as usize + 160) * 4;
        let badge_fill = (32 * w as usize + 151) * 4;
        assert!(rgba[badge_digit] > 0.85 && rgba[badge_digit + 1] > 0.85, "digit '1' rendered white");
        assert!(rgba[badge_fill] > 0.80 && rgba[badge_fill + 1] < 0.35, "badge fill rendered red");

        // 4. Magnifier loupe copied blue checkerboard from (145, 75) down into (145, 115)
        let loupe_center = (115 * w as usize + 145) * 4;
        assert!(rgba[loupe_center + 2] > 0.5 && (rgba[loupe_center] - orig[loupe_center]).abs() > 0.2, "loupe magnified source region");
    }
}
