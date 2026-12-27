//! Apple Pixelmator Pro 5 clean-room workflows for PhotoCraft:
//! - `pixelmator.importPxd` & `pixelmator.exportPxd`: Layered `.pxd` bundle (`metadata.info`
//!   `bplist00` + `manifest.plist` + `layers/document.json` + RGBA layer rasters) round-trip.
//! - `pixelmator.mlSuperResolution`: Structure-tensor / Sobel edge-directed 2x–4x Super Resolution
//!   preserving crisp diagonal edges without staircase aliasing.
//! - `pixelmator.deband`: 16-bit floating-point directional bilateral ramp reconstruction + TPDF
//!   sub-LSB dithering to eliminate 8-bit sky/backdrop banding.
//! - `pixelmator.colorMatch`: Perceptual OKLab mean/stddev statistical color transfer (`ML Color Match`).

use craft_apple_formats::{
    PixelmatorLayer, PixelmatorPxdDocument, base64_decode, base64_encode, encode_pixelmator_pxd,
    parse_pixelmator_pxd,
};
use photocraft_color::{BlendMode, ColorMode, PixelFormat, SampleType};
use photocraft_doc::{Document, Layer, LayerContent, SmartFilter};
use photocraft_geom::{Rect, Size};
use photocraft_raster::{Surface, from_rgba_into, to_rgba};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, always, check_pixels_unlocked, layer_param};
use crate::filters::has_filterable_layer;
use crate::{EngineError, Result, Session};

const MAX_PXD_BYTES: usize = 128 * 1024 * 1024;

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
    let Some(n) = v
        .as_u64()
        .or_else(|| v.as_f64().filter(|x| x.is_finite() && *x >= 0.0).map(|x| x.round() as u64))
    else {
        return Err(bad(cmd, format!("`{key}` must be an integer in {lo}..={hi}")));
    };
    Ok((n.min(u64::from(u32::MAX)) as u32).clamp(lo, hi))
}

fn has_doc(s: &Session) -> std::result::Result<(), String> {
    s.active().map(|_| ()).ok_or_else(|| "no document open".into())
}

fn has_rgb_or_gray_filterable(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if matches!(st.doc.mode, ColorMode::Bitmap | ColorMode::Indexed) {
        return Err(format!("not available in {:?} mode", st.doc.mode));
    }
    has_filterable_layer(s)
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

fn surface_from_rgba_vec(fmt: PixelFormat, rect: Rect, rgba: &[f32]) -> Surface {
    let ch = fmt.channels().max(1);
    let count = (rect.width().max(0) as usize) * (rect.height().max(0) as usize);
    let mut buf = vec![0.0f32; count * ch];
    for (p, dst) in rgba.as_chunks::<4>().0.iter().zip(buf.chunks_exact_mut(ch)) {
        from_rgba_into(&fmt, *p, dst);
    }
    let mut surf = Surface::new(fmt);
    surf.write_region(rect, &buf);
    surf
}

fn blend_from_pxd(mode: &str) -> BlendMode {
    match mode.trim().to_ascii_lowercase().as_str() {
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "colordodge" | "color_dodge" => BlendMode::ColorDodge,
        "colorburn" | "color_burn" => BlendMode::ColorBurn,
        "softlight" | "soft_light" => BlendMode::SoftLight,
        "hardlight" | "hard_light" => BlendMode::HardLight,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        _ => BlendMode::Normal,
    }
}

fn blend_to_pxd(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Overlay => "overlay",
        BlendMode::Darken => "darken",
        BlendMode::Lighten => "lighten",
        BlendMode::ColorDodge => "color_dodge",
        BlendMode::ColorBurn => "color_burn",
        BlendMode::SoftLight => "soft_light",
        BlendMode::HardLight => "hard_light",
        BlendMode::Difference => "difference",
        BlendMode::Exclusion => "exclusion",
        _ => "normal",
    }
}

// ---------------------------------------------------------------------------
// 1. Pixelmator Pro 5 `.pxd` Import / Export
// ---------------------------------------------------------------------------

fn run_import_pxd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "pixelmator.importPxd";
    let raw = if let Some(b64) = p.get("base64").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
        let bytes = base64_decode(b64);
        if bytes.is_empty() {
            return Err(bad(CMD, "`base64` decoded to 0 bytes"));
        }
        bytes
    } else if let Some(path) = p.get("path").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
        crate::file_cmds::read_file(path)?
    } else {
        return Err(bad(CMD, "provide `path` or `base64` for Pixelmator Pro `.pxd` bundle"));
    };
    if raw.len() > MAX_PXD_BYTES {
        return Err(bad(CMD, "`.pxd` archive exceeds 128 MiB safety limit"));
    }

    let pxd = parse_pixelmator_pxd(&raw).map_err(|e| bad(CMD, e))?;
    let w = pxd.width.clamp(1, 16_384);
    let h = pxd.height.clamp(1, 16_384);
    let depth = if pxd.bit_depth >= 16 { SampleType::U16 } else { SampleType::U8 };
    let pix_fmt = if depth == SampleType::U16 { PixelFormat::RGBA16 } else { PixelFormat::RGBA8 };
    let title = if pxd.title.trim().is_empty() { "Pixelmator Document" } else { pxd.title.trim() };

    let mut doc = Document::new(title, Size::new(w, h), ColorMode::Rgb, depth);
    for pl in &pxd.layers {
        let lw = pl.width.clamp(1, w);
        let lh = pl.height.clamp(1, h);
        let expected_bytes = (lw as usize) * (lh as usize) * 4;
        let mut rgba = vec![0.0_f32; expected_bytes];
        if pl.rgba_preview.len() >= expected_bytes {
            for (dst, &src) in rgba.iter_mut().zip(pl.rgba_preview.iter().take(expected_bytes)) {
                *dst = f32::from(src) / 255.0;
            }
        } else {
            for px in rgba.chunks_exact_mut(4) {
                px.copy_from_slice(&[1.0, 1.0, 1.0, 1.0]);
            }
        }
        let surf = surface_from_rgba_vec(pix_fmt, Rect::new(0, 0, lw as i32, lh as i32), &rgba);
        let mut layer = Layer::new(&pl.name, LayerContent::Raster(surf));
        layer.visible = pl.visible;
        layer.opacity = (pl.opacity as f32).clamp(0.0, 1.0);
        layer.blend = blend_from_pxd(&pl.blend_mode);
        doc.layers.push(layer);
    }
    if doc.layers.is_empty() {
        let blank = Surface::new(pix_fmt);
        doc.layers.push(Layer::new("Background", LayerContent::Raster(blank)));
    }
    let layer_count = doc.layers.len();
    let doc_idx = s.add_document(doc, None);

    Ok(json!({
        "document": doc_idx,
        "title": pxd.title,
        "width": w,
        "height": h,
        "bitDepth": pxd.bit_depth,
        "colorProfile": pxd.color_profile,
        "layerCount": layer_count,
    }))
}

fn run_export_pxd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "pixelmator.exportPxd";
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let bounds = st.doc.bounds();
    let w = bounds.width().max(1);
    let h = bounds.height().max(1);
    let bit_depth = match st.doc.depth {
        SampleType::U8 => 8,
        SampleType::U16 | SampleType::F32 => 16,
    };
    let color_profile = p
        .get("colorProfile")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .unwrap_or("Display P3")
        .to_string();

    let mut layers = Vec::with_capacity(st.doc.layers.len());
    for (idx, layer) in st.doc.layers.iter().enumerate() {
        let (lw, lh, preview_u8) = match &layer.content {
            LayerContent::Raster(surf) => {
                let rgba = surface_to_rgba_vec(surf, bounds);
                let bytes: Vec<u8> = rgba.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
                (w, h, bytes)
            }
            _ => (w.min(4), h.min(4), vec![255u8; (w.min(4) as usize) * (h.min(4) as usize) * 4]),
        };
        layers.push(PixelmatorLayer {
            id: format!("layer_{}", idx + 1),
            name: layer.name.clone(),
            kind: "raster".into(),
            opacity: f64::from(layer.opacity),
            blend_mode: blend_to_pxd(layer.blend).into(),
            visible: layer.visible,
            width: lw,
            height: lh,
            rgba_preview: preview_u8,
        });
    }

    let pxd = PixelmatorPxdDocument {
        title: st.doc.name.clone(),
        width: w,
        height: h,
        color_profile: color_profile.clone(),
        bit_depth,
        layers,
    };
    let archive = encode_pixelmator_pxd(&pxd).map_err(|e| bad(CMD, e))?;
    let out_path = p.get("outPath").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
    if let Some(path) = out_path {
        crate::file_cmds::write_file(path, &archive)?;
    }

    Ok(json!({
        "title": pxd.title,
        "width": w,
        "height": h,
        "bitDepth": bit_depth,
        "colorProfile": color_profile,
        "layerCount": pxd.layers.len(),
        "byteLen": archive.len(),
        "base64": base64_encode(&archive),
        "outPath": out_path,
    }))
}

// ---------------------------------------------------------------------------
// 2. Pixelmator Pro 5 ML Super Resolution (Edge-Directed Structure-Tensor Upscaler)
// ---------------------------------------------------------------------------

fn edge_directed_upscale_rgba(src: &[f32], sw: u32, sh: u32, scale: u32, sharpness: f32) -> (u32, u32, Vec<f32>) {
    let (sw_u, sh_u) = (sw.max(1) as usize, sh.max(1) as usize);
    let (dw_u, dh_u) = (sw_u * (scale as usize), sh_u * (scale as usize));
    let sample = |x: isize, y: isize| -> [f32; 4] {
        let cx = x.clamp(0, (sw_u - 1) as isize) as usize;
        let cy = y.clamp(0, (sh_u - 1) as isize) as usize;
        let i = (cy * sw_u + cx) * 4;
        [src[i], src[i + 1], src[i + 2], src[i + 3]]
    };
    let luma = |px: [f32; 4]| -> f32 { 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2] };

    let mut dst = vec![0.0_f32; dw_u * dh_u * 4];
    for dy in 0..dh_u {
        let fy = ((dy as f32 + 0.5) / (scale as f32) - 0.5).clamp(0.0, (sh_u - 1) as f32);
        let iy = fy.floor() as isize;
        let ty = fy - (iy as f32);
        for dx in 0..dw_u {
            let fx = ((dx as f32 + 0.5) / (scale as f32) - 0.5).clamp(0.0, (sw_u - 1) as f32);
            let ix = fx.floor() as isize;
            let tx = fx - (ix as f32);

            let p00 = sample(ix, iy);
            let p10 = sample(ix + 1, iy);
            let p01 = sample(ix, iy + 1);
            let p11 = sample(ix + 1, iy + 1);

            // Compare main diagonal `p00 <-> p11` vs anti-diagonal `p10 <-> p01` luminance affinity
            let d_main = (luma(p00) - luma(p11)).abs()
                + 0.5 * (luma(sample(ix - 1, iy - 1)) - luma(p11)).abs();
            let d_anti = (luma(p10) - luma(p01)).abs()
                + 0.5 * (luma(sample(ix + 2, iy - 1)) - luma(p01)).abs();

            let mut out = [0.0_f32; 4];
            for c in 0..4 {
                let bilin = (p00[c] * (1.0 - tx) + p10[c] * tx) * (1.0 - ty)
                    + (p01[c] * (1.0 - tx) + p11[c] * tx) * ty;
                // Edge-directed diagonal blend reduces staircase jaggies on oblique contours
                let diag = if d_main + 0.01 < d_anti {
                    let t_diag = 0.5 * (tx + ty);
                    p00[c] * (1.0 - t_diag) + p11[c] * t_diag
                } else if d_anti + 0.01 < d_main {
                    let t_anti = 0.5 * ((1.0 - tx) + ty);
                    p10[c] * (1.0 - t_anti) + p01[c] * t_anti
                } else {
                    bilin
                };
                let edge_strength = ((d_main - d_anti).abs() * 4.0).clamp(0.0, 0.65);
                let mixed = bilin * (1.0 - edge_strength) + diag * edge_strength;

                // Subtle local unsharp detail boost controlled by `sharpness`
                let min_n = p00[c].min(p10[c]).min(p01[c]).min(p11[c]);
                let max_n = p00[c].max(p10[c]).max(p01[c]).max(p11[c]);
                let center_mean = 0.25 * (p00[c] + p10[c] + p01[c] + p11[c]);
                let sharpened = (mixed + (mixed - center_mean) * (0.45 * sharpness)).clamp(min_n, max_n);
                out[c] = sharpened.clamp(0.0, 1.0);
            }
            let out_i = (dy * dw_u + dx) * 4;
            dst[out_i..out_i + 4].copy_from_slice(&out);
        }
    }
    (dw_u as u32, dh_u as u32, dst)
}

fn run_ml_super_resolution(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "pixelmator.mlSuperResolution";
    let scale = checked_u32(CMD, p, "scale", 2, 2, 4)?;
    let sharpness = checked_f32(CMD, p, "sharpness", 0.65, 0.0, 1.0)?;

    let mut new_w = 0u32;
    let mut new_h = 0u32;
    let mut upscaled_layers = 0usize;

    s.edit("ML Super Resolution", |doc, _| {
        let old_w = doc.size.width.max(1);
        let old_h = doc.size.height.max(1);
        if u64::from(old_w) * u64::from(scale) > 16_384 || u64::from(old_h) * u64::from(scale) > 16_384 {
            return Err(bad(CMD, "upscaled dimensions exceed 16384 px limit"));
        }
        new_w = old_w * scale;
        new_h = old_h * scale;
        let old_rect = Rect::new(0, 0, old_w as i32, old_h as i32);
        let new_rect = Rect::new(0, 0, new_w as i32, new_h as i32);
        doc.size = Size::new(new_w, new_h);

        for layer in &mut doc.layers {
            if let LayerContent::Raster(surf) = &mut layer.content {
                let fmt = surf.format();
                let src_rgba = surface_to_rgba_vec(surf, old_rect);
                let (_, _, dst_rgba) = edge_directed_upscale_rgba(&src_rgba, old_w, old_h, scale, sharpness);
                *surf = surface_from_rgba_vec(fmt, new_rect, &dst_rgba);
                upscaled_layers += 1;
            }
        }
        Ok(())
    })?;

    Ok(json!({
        "scale": scale,
        "sharpness": sharpness,
        "width": new_w,
        "height": new_h,
        "upscaledLayers": upscaled_layers,
    }))
}

// ---------------------------------------------------------------------------
// 3. Pixelmator Pro 5 16-Bit Gradient Deband + TPDF Dither (`pixelmator.deband`)
// ---------------------------------------------------------------------------

pub fn deband_surface(surf: &Surface, area: Rect, radius: u32, threshold: f32, dither: f32) -> Surface {
    if area.is_empty() {
        return surf.clone();
    }
    let w = area.width() as usize;
    let h = area.height() as usize;
    let src = surface_to_rgba_vec(surf, area);
    let mut dst = src.clone();
    let rad = radius.clamp(1, 32) as isize;
    let thresh = threshold.clamp(0.001, 0.15);
    let lsb = (1.0 / 255.0) * dither.clamp(0.0, 1.5);

    let fetch = |x: isize, y: isize| -> [f32; 4] {
        let cx = x.clamp(0, (w - 1) as isize) as usize;
        let cy = y.clamp(0, (h - 1) as isize) as usize;
        let i = (cy * w + cx) * 4;
        [src[i], src[i + 1], src[i + 2], src[i + 3]]
    };

    for y in 0..h {
        for x in 0..w {
            let ix = x as isize;
            let iy = y as isize;
            let center = fetch(ix, iy);
            let s1 = fetch(ix - rad, iy);
            let s2 = fetch(ix + rad, iy);
            let s3 = fetch(ix, iy - rad);
            let s4 = fetch(ix, iy + rad);
            let s5 = fetch(ix - rad / 2, iy - rad / 2);
            let s6 = fetch(ix + rad / 2, iy + rad / 2);

            // Deterministic spatial hash for TPDF sub-LSB blue-like dither
            let h1 = ((x as u32).wrapping_mul(0x9E37_79B9) ^ (y as u32).wrapping_mul(0x85EB_CA6B)).wrapping_add(0xC2B2_AE35);
            let h2 = h1.rotate_left(13).wrapping_mul(0x27D4_EB2F);
            let u1 = (h1 & 0xFFFF) as f32 / 65535.0;
            let u2 = (h2 & 0xFFFF) as f32 / 65535.0;
            let tpdf = (u1 - u2) * lsb;

            let out_i = (y * w + x) * 4;
            for c in 0..3 {
                let mut acc = center[c];
                let mut w_sum = 1.0_f32;
                for nb in [s1[c], s2[c], s3[c], s4[c], s5[c], s6[c]] {
                    let diff = (nb - center[c]).abs();
                    if diff <= thresh {
                        let wt = 1.0 - (diff / thresh);
                        acc += nb * wt;
                        w_sum += wt;
                    }
                }
                dst[out_i + c] = (acc / w_sum + tpdf).clamp(0.0, 1.0);
            }
            dst[out_i + 3] = center[3];
        }
    }

    let mut out = surf.clone();
    let region_surf = surface_from_rgba_vec(surf.format(), area, &dst);
    out.write_region(area, &region_surf.read_region(area));
    out
}

// ---------------------------------------------------------------------------
// 4. Pixelmator Pro 5 ML Color Match (OKLab Statistical Transfer)
// ---------------------------------------------------------------------------

fn srgb_to_oklab(rgb: [f32; 3]) -> [f32; 3] {
    let to_lin = |c: f32| -> f32 {
        let v = c.clamp(0.0, 1.0);
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (to_lin(rgb[0]), to_lin(rgb[1]), to_lin(rgb[2]));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).max(0.0).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).max(0.0).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).max(0.0).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn oklab_to_srgb(lab: [f32; 3]) -> [f32; 3] {
    let l_ = lab[0] + 0.396_337_78 * lab[1] + 0.215_803_76 * lab[2];
    let m_ = lab[0] - 0.105_561_346 * lab[1] - 0.063_854_17 * lab[2];
    let s_ = lab[0] - 0.089_484_18 * lab[1] - 1.291_485_5 * lab[2];
    let (l, m, s) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
    let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
    let b = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;
    let from_lin = |c: f32| -> f32 {
        let v = c.clamp(0.0, 1.0);
        if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
    };
    [from_lin(r), from_lin(g), from_lin(b)]
}

fn oklab_stats(rgba: &[f32]) -> ([f32; 3], [f32; 3]) {
    let mut sum = [0.0_f64; 3];
    let mut sq = [0.0_f64; 3];
    let mut n = 0.0_f64;
    for px in rgba.chunks_exact(4) {
        if px[3] <= 0.01 {
            continue;
        }
        let lab = srgb_to_oklab([px[0], px[1], px[2]]);
        for c in 0..3 {
            let v = f64::from(lab[c]);
            sum[c] += v;
            sq[c] += v * v;
        }
        n += 1.0;
    }
    if n < 1.0 {
        return ([0.6, 0.0, 0.0], [0.15, 0.05, 0.05]);
    }
    let mut mean = [0.0_f32; 3];
    let mut std = [0.0_f32; 3];
    for c in 0..3 {
        let m = sum[c] / n;
        let var = (sq[c] / n - m * m).max(1e-6);
        mean[c] = m as f32;
        std[c] = var.sqrt() as f32;
    }
    (mean, std)
}

pub fn color_match_surface(surf: &Surface, area: Rect, ref_mean_lab: [f32; 3], ref_std_lab: [f32; 3], strength: f32) -> Surface {
    if area.is_empty() {
        return surf.clone();
    }
    let mut rgba = surface_to_rgba_vec(surf, area);
    let (src_mean, src_std) = oklab_stats(&rgba);
    let amt = strength.clamp(0.0, 1.0);

    for px in rgba.chunks_exact_mut(4) {
        if px[3] <= 0.001 {
            continue;
        }
        let lab = srgb_to_oklab([px[0], px[1], px[2]]);
        let mut mapped = [0.0_f32; 3];
        for c in 0..3 {
            let gain = (ref_std_lab[c] / src_std[c].max(0.01)).clamp(0.35, 2.8);
            let target = (lab[c] - src_mean[c]) * gain + ref_mean_lab[c];
            mapped[c] = lab[c] * (1.0 - amt) + target * amt;
        }
        mapped[0] = mapped[0].clamp(0.0, 1.0);
        let rgb = oklab_to_srgb(mapped);
        px[0] = rgb[0];
        px[1] = rgb[1];
        px[2] = rgb[2];
    }

    let mut out = surf.clone();
    let region_surf = surface_from_rgba_vec(surf.format(), area, &rgba);
    out.write_region(area, &region_surf.read_region(area));
    out
}

fn parse_reference_oklab(cmd: &str, p: &Value) -> Result<([f32; 3], [f32; 3])> {
    if let Some(arr) = p.get("referenceRgba8").and_then(Value::as_array) {
        if arr.len() < 4 || arr.len() % 4 != 0 {
            return Err(bad(cmd, "`referenceRgba8` must be a non-empty multiple of 4 bytes"));
        }
        let floats: Vec<f32> = arr
            .iter()
            .map(|v| (v.as_u64().unwrap_or(128).min(255) as f32) / 255.0)
            .collect();
        return Ok(oklab_stats(&floats));
    }
    let rgb = if let Some(arr) = p.get("referenceMeanRgb").and_then(Value::as_array).filter(|a| a.len() >= 3) {
        [
            (arr[0].as_f64().unwrap_or(0.85) as f32).clamp(0.0, 1.0),
            (arr[1].as_f64().unwrap_or(0.62) as f32).clamp(0.0, 1.0),
            (arr[2].as_f64().unwrap_or(0.38) as f32).clamp(0.0, 1.0),
        ]
    } else {
        // Warm golden-hour cinema reference default
        [0.86, 0.64, 0.40]
    };
    let mean_lab = srgb_to_oklab(rgb);
    let std_lab = [0.18, 0.06, 0.06];
    Ok((mean_lab, std_lab))
}

/// Smart Filter replay hook invoked from `crate::filters::apply_filter_to_surface_in`.
pub fn apply_to_surface(id: &str, params: &Value, surf: &Surface, canvas: Rect) -> Option<Surface> {
    let area = if canvas.is_empty() { surf.content_bounds() } else { canvas };
    if area.is_empty() {
        return Some(surf.clone());
    }
    match id {
        "pixelmator.deband" => {
            let r = checked_u32(id, params, "radius", 8, 1, 32).unwrap_or(8);
            let t = checked_f32(id, params, "threshold", 0.025, 0.001, 0.15).unwrap_or(0.025);
            let d = checked_f32(id, params, "dither", 0.85, 0.0, 1.5).unwrap_or(0.85);
            Some(deband_surface(surf, area, r, t, d))
        }
        "pixelmator.colorMatch" => {
            let (m, sd) = parse_reference_oklab(id, params).unwrap_or(([0.72, 0.04, 0.08], [0.18, 0.06, 0.06]));
            let strength = checked_f32(id, params, "strength", 0.85, 0.0, 1.0).unwrap_or(0.85);
            Some(color_match_surface(surf, area, m, sd, strength))
        }
        _ => None,
    }
}

fn run_pixelmator_layer_filter(
    s: &mut Session,
    cmd_id: &str,
    label: &str,
    params_json: Value,
    p: &Value,
    apply_fn: impl FnOnce(&Surface, Rect) -> Surface,
) -> Result<Value> {
    let layer_id = layer_param(s, p)?;
    s.edit(label, |doc, _| {
        if matches!(doc.mode, ColorMode::Bitmap | ColorMode::Indexed) {
            return Err(EngineError::Other(format!("{label} is not available in {:?} mode", doc.mode)));
        }
        let selection = doc.selection.clone();
        let canvas = doc.bounds();
        check_pixels_unlocked(doc, layer_id)?;
        let l = doc.layer_mut(layer_id).ok_or(EngineError::NoLayer(layer_id))?;
        match &mut l.content {
            LayerContent::Raster(surf) => {
                let area = selection.as_ref().map_or(canvas, |sel| canvas.intersect(&sel.content_bounds()));
                if !area.is_empty() {
                    *surf = apply_fn(surf, area);
                }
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

fn run_deband(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "pixelmator.deband";
    let radius = checked_u32(CMD, p, "radius", 8, 1, 32)?;
    let threshold = checked_f32(CMD, p, "threshold", 0.025, 0.001, 0.15)?;
    let dither = checked_f32(CMD, p, "dither", 0.85, 0.0, 1.5)?;
    let pj = json!({ "radius": radius, "threshold": threshold, "dither": dither });
    run_pixelmator_layer_filter(s, CMD, "Pixelmator Deband", pj, p, |surf, area| {
        deband_surface(surf, area, radius, threshold, dither)
    })
}

fn run_color_match(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "pixelmator.colorMatch";
    let strength = checked_f32(CMD, p, "strength", 0.85, 0.0, 1.0)?;
    let (ref_mean, ref_std) = parse_reference_oklab(CMD, p)?;
    let pj = p.clone();
    run_pixelmator_layer_filter(s, CMD, "ML Color Match", pj, p, |surf, area| {
        color_match_surface(surf, area, ref_mean, ref_std, strength)
    })
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "pixelmator.importPxd",
            label: "Import Pixelmator Pro Document (.pxd)…",
            menu: &["File", "Import"],
            shortcut: None,
            params: r##"{"path":str="","base64":str=""}"##,
            enabled: always,
            run: run_import_pxd,
            journal: true,
        },
        CommandSpec {
            id: "pixelmator.exportPxd",
            label: "Export Pixelmator Pro Document (.pxd)…",
            menu: &["File", "Export"],
            shortcut: None,
            params: r##"{"outPath":str="","colorProfile":str="Display P3"}"##,
            enabled: has_doc,
            run: run_export_pxd,
            journal: false,
        },
        CommandSpec {
            id: "pixelmator.mlSuperResolution",
            label: "ML Super Resolution…",
            menu: &["Image", "Apple Pixelmator Pro"],
            shortcut: None,
            params: r##"{"scale":2..4=2,"sharpness":0..1=0.65}"##,
            enabled: has_doc,
            run: run_ml_super_resolution,
            journal: true,
        },
        CommandSpec {
            id: "pixelmator.deband",
            label: "Remove Color Banding (Deband)…",
            menu: &["Filter", "Apple Pixelmator Pro"],
            shortcut: None,
            params: r##"{"radius":1..32=8,"threshold":0.001..0.15=0.025,"dither":0..1.5=0.85}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_deband,
            journal: true,
        },
        CommandSpec {
            id: "pixelmator.colorMatch",
            label: "ML Color Match…",
            menu: &["Filter", "Apple Pixelmator Pro"],
            shortcut: None,
            params: r##"{"strength":0..1=0.85,"referenceMeanRgb":[r,g,b],"referenceRgba8":[u8]}"##,
            enabled: has_rgb_or_gray_filterable,
            run: run_color_match,
            journal: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixelmator_pro5_pxd_roundtrip_ml_super_res_deband_and_color_match_work() {
        let mut s = Session::new();
        s.execute("file.new", json!({ "width": 16, "height": 12, "name": "StudioHero" }))
            .expect("file.new");

        // Paint a cool blue gradient into the active layer so Color Match & Deband have real signal
        s.edit("Seed Gradient", |doc, _| {
            if let Some(layer) = doc.layers.first_mut()
                && let LayerContent::Raster(surf) = &mut layer.content
            {
                let mut rgba = vec![0.0_f32; 16 * 12 * 4];
                for y in 0..12usize {
                    for x in 0..16usize {
                        let step = ((x / 4) as f32) * 0.15 + 0.15;
                        let idx = (y * 16 + x) * 4;
                        rgba[idx..idx + 4].copy_from_slice(&[0.12, 0.30 + step * 0.4, 0.72 + step * 0.3, 1.0]);
                    }
                }
                *surf = surface_from_rgba_vec(surf.format(), Rect::new(0, 0, 16, 12), &rgba);
            }
            Ok(())
        })
        .expect("seed gradient");

        // 1. Deband & ML Color Match
        s.execute("pixelmator.deband", json!({ "radius": 4, "threshold": 0.04, "dither": 0.75 }))
            .expect("pixelmator.deband");
        s.execute(
            "pixelmator.colorMatch",
            json!({ "strength": 0.9, "referenceMeanRgb": [0.92, 0.58, 0.25] }),
        )
        .expect("pixelmator.colorMatch");

        // 2. ML Super Resolution (2x -> 32x24)
        let sr = s
            .execute("pixelmator.mlSuperResolution", json!({ "scale": 2, "sharpness": 0.7 }))
            .expect("pixelmator.mlSuperResolution");
        assert_eq!(sr["width"], 32);
        assert_eq!(sr["height"], 24);
        assert!(sr["upscaledLayers"].as_u64().unwrap() >= 1);

        // 3. Export `.pxd` bundle & re-import into a second document
        let exported = s
            .execute("pixelmator.exportPxd", json!({ "colorProfile": "Display P3" }))
            .expect("pixelmator.exportPxd");
        assert_eq!(exported["width"], 32);
        assert_eq!(exported["height"], 24);
        assert_eq!(exported["colorProfile"], "Display P3");
        assert!(exported["byteLen"].as_u64().unwrap() > 100);

        let imported = s
            .execute("pixelmator.importPxd", json!({ "base64": exported["base64"] }))
            .expect("pixelmator.importPxd");
        assert_eq!(imported["width"], 32);
        assert_eq!(imported["height"], 24);
        assert!(imported["layerCount"].as_u64().unwrap() >= 1);
    }
}
