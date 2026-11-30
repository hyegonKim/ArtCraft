//! Native compiled C++ Adobe Illustrator `.aip` vector path filter and Photoshop `.8bf` raster
//! bitmap filter commands (`plugin.inspect_native`, `plugin.apply_aip`, `plugin.apply_8bf`),
//! powered by [`anicraft_plugins::native_vm`].

use std::collections::HashSet;
use std::sync::Arc;

use anicraft_doc::{
    Bitmap, BitmapId, ColorEffect, Element, ElementId, ElementKind, LayerId, MAX_BITMAP_EDGE, Paint, Shape, base64_decode, base64_encode, decode_png,
};
use anicraft_geom::{Affine, Path, PathCmd, Vec2};
use anicraft_plugins::native_vm::{AipBezierSegment, AipSubpath, PluginDescriptor};
use serde_json::{Value, json};

use crate::params::{opt_bool, opt_str, opt_u32, opt_u64, opt_u64_list};
use crate::{CommandSpec, EngineError, Result, Session};

/// Maximum native binary size accepted by `plugin.inspect_native`, `plugin.apply_aip`, and
/// `plugin.apply_8bf` (64 MiB).
const MAX_NATIVE_BINARY_BYTES: usize = 64 << 20;
const MAX_NATIVE_B64_CHARS: usize = MAX_NATIVE_BINARY_BYTES / 3 * 4 + 16;

pub fn specs() -> Vec<CommandSpec> {
    let c = |id, label, menu, shortcut, params, mutates, run| CommandSpec { id, label, menu, shortcut, params, mutates, run };
    vec![
        c(
            "plugin.inspect_native",
            "Inspect Native C++ Plug-in",
            "",
            None,
            "{path?: a .aip, .8bf, .bundle, .plugin, or .so binary, data_base64?: base64 binary, name?: file name hint} inspects a compiled C++ plug-in without changing the document",
            false,
            inspect_native as crate::RunFn,
        ),
        c(
            "plugin.apply_aip",
            "Apply Illustrator .aip Vector Filter…",
            "Commands",
            None,
            "{path?: a .aip or .bundle C++ vector filter, data_base64?: base64 binary, name?: file name hint, amount?: number, params?: {…}, ids?: [element id…]} transforms selected shape paths at the playhead as one undo step",
            true,
            apply_aip,
        ),
        c(
            "plugin.apply_8bf",
            "Apply Photoshop .8bf Bitmap Filter…",
            "Commands",
            None,
            "{path?: a .8bf, .plugin, or .so C++ raster filter, data_base64?: base64 binary, name?: file name hint, bitmap?: Library bitmap id, rgba_base64?: straight RGBA8 bytes (+ width, height), png_base64?: PNG bytes, add_to_library?: bool, bitmap_name?: string} filters a Library bitmap item or RGBA8/PNG payload as one undo step",
            true,
            apply_8bf,
        ),
    ]
}

fn plugin_err(e: anicraft_plugins::Error) -> EngineError {
    match e {
        anicraft_plugins::Error::Params(m) => EngineError::Param(m),
        e => EngineError::State(e.to_string()),
    }
}

fn opt_b64_str<'a>(p: &'a Value, snake: &str, camel: &str) -> Result<Option<&'a str>> {
    match opt_str(p, snake)? {
        Some(s) => Ok(Some(s)),
        None => opt_str(p, camel),
    }
}

fn load_native_binary(p: &Value) -> Result<(Vec<u8>, Option<String>)> {
    if let Some(b64) = opt_b64_str(p, "data_base64", "dataBase64")? {
        if b64.len() > MAX_NATIVE_B64_CHARS {
            return Err(EngineError::Param("param 'data_base64' exceeds the 64 MiB binary limit".into()));
        }
        let bytes = base64_decode(b64).ok_or_else(|| EngineError::Param("param 'data_base64' is not valid base64".into()))?;
        if bytes.len() > MAX_NATIVE_BINARY_BYTES {
            return Err(EngineError::Param("compiled plug-in binary exceeds the 64 MiB limit".into()));
        }
        let hint = opt_str(p, "name")?.map(str::to_string);
        return Ok((bytes, hint));
    }
    if let Some(raw_path) = opt_str(p, "path")?.filter(|s| !s.trim().is_empty()) {
        return read_native_file(raw_path);
    }
    Err(EngineError::Param("pass 'path' (a .aip or .8bf file) or 'data_base64' (the binary)".into()))
}

#[cfg(not(target_arch = "wasm32"))]
fn read_native_file(raw_path: &str) -> Result<(Vec<u8>, Option<String>)> {
    use std::io::Read;
    let path = std::path::Path::new(raw_path);
    let target = anicraft_plugins::native::resolve_bundle_executable(path).unwrap_or_else(|| path.to_path_buf());
    let meta = std::fs::metadata(&target)?;
    if !meta.is_file() {
        return Err(EngineError::Param(format!("'{}' is not a regular file", path.display())));
    }
    if meta.len() > MAX_NATIVE_BINARY_BYTES as u64 {
        return Err(EngineError::Param(format!("'{}' exceeds the 64 MiB binary limit", path.display())));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&target)?.take(MAX_NATIVE_BINARY_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_NATIVE_BINARY_BYTES {
        return Err(EngineError::Param(format!("'{}' exceeds the 64 MiB binary limit", path.display())));
    }
    let hint = target.to_str().map(str::to_string).or_else(|| Some(raw_path.to_string()));
    Ok((bytes, hint))
}

#[cfg(target_arch = "wasm32")]
fn read_native_file(_: &str) -> Result<(Vec<u8>, Option<String>)> {
    Err(EngineError::State("loading native plug-in files from disk is not available in the browser; pass 'data_base64'".into()))
}

fn display_name(desc: &PluginDescriptor, hint: Option<&str>, fallback: &str) -> String {
    let clean = |s: &str| -> String { s.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(64).collect() };
    let pipl_name = clean(&desc.pipl.name);
    if !pipl_name.is_empty() {
        return pipl_name;
    }
    if let Some(h) = hint {
        let fname = h.rsplit(['/', '\\']).next().unwrap_or(h);
        let stem = fname.rsplit_once('.').map_or(fname, |(st, _)| st);
        let s = clean(stem);
        if !s.is_empty() {
            return s;
        }
    }
    fallback.to_string()
}

fn extract_aip_scalar(p: &Value) -> f64 {
    let check_obj = |v: &Value| -> Option<f64> {
        let map = v.as_object()?;
        for key in ["amount", "value", "radius", "distance", "offset"] {
            if let Some(n) = map.get(key).and_then(Value::as_f64).filter(|x| x.is_finite()) {
                return Some(n);
            }
        }
        None
    };
    if let Some(params) = p.get("params")
        && let Some(n) = check_obj(params).or_else(|| params.as_object().and_then(|m| m.values().find_map(|v| v.as_f64().filter(|x| x.is_finite()))))
    {
        return n;
    }
    check_obj(p).unwrap_or(0.0)
}

fn inspect_native(s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, hint) = load_native_binary(p)?;
    let info = anicraft_plugins::inspect_native_plugin(&bytes, hint.as_deref(), s.plugins.limits()).map_err(plugin_err)?;
    let d = &info.descriptor;
    let name = display_name(d, hint.as_deref(), &d.entrypoint_symbol);
    Ok(json!({
        "format": d.plugin_format,
        "binary_format": d.binary_format,
        "arch": d.arch,
        "os": d.guest_os,
        "entrypoint": d.entrypoint_symbol,
        "name": name,
        "category": d.pipl.category,
        "match_name": d.pipl.match_name,
        "filters": info.filters,
        "effects": info.effects,
        "menus": info.menus,
        "exports_count": d.exported_symbols.len(),
    }))
}

fn is_smooth_anchor(seg: &AipBezierSegment) -> bool {
    let in_dx = seg.p[0] - seg.h_in[0];
    let in_dy = seg.p[1] - seg.h_in[1];
    let out_dx = seg.h_out[0] - seg.p[0];
    let out_dy = seg.h_out[1] - seg.p[1];
    let in_len = in_dx.hypot(in_dy);
    let out_len = out_dx.hypot(out_dy);
    if in_len < 1e-5 || out_len < 1e-5 {
        return false;
    }
    let cross = (in_dx * out_dy - in_dy * out_dx).abs() / (in_len * out_len);
    let dot = (in_dx * out_dx + in_dy * out_dy) / (in_len * out_len);
    cross < 1e-3 && dot > 0.995
}

/// Converts an [`anicraft_geom::Path`] (carrying points through `to_stage`) into Illustrator
/// `AIPathSegment` cubic Bezier contours.
pub(crate) fn path_to_aip_contours(path: &Path, to_stage: &Affine) -> Vec<AipSubpath> {
    let map_pt = |v: Vec2| -> [f64; 2] {
        let m = to_stage.apply(v);
        [f64::from(m.x), f64::from(m.y)]
    };
    let mut out: Vec<AipSubpath> = Vec::new();
    let mut cur: Vec<AipBezierSegment> = Vec::new();
    let mut closed = false;

    let finish_contour = |cur: &mut Vec<AipBezierSegment>, closed: &mut bool, out: &mut Vec<AipSubpath>| {
        if cur.is_empty() {
            *closed = false;
            return;
        }
        if *closed && cur.len() >= 2 {
            let same_seam = match (cur.first(), cur.last()) {
                (Some(first), Some(last)) => (first.p[0] - last.p[0]).hypot(first.p[1] - last.p[1]) <= 1e-4,
                _ => false,
            };
            if same_seam
                && let Some(last) = cur.pop()
                && let Some(first) = cur.first_mut()
            {
                first.h_in = last.h_in;
            }
        }
        for seg in cur.iter_mut() {
            seg.corner = !is_smooth_anchor(seg);
        }
        out.push(AipSubpath { closed: *closed, segments: std::mem::take(cur) });
        *closed = false;
    };

    for cmd in &path.cmds {
        match *cmd {
            PathCmd::MoveTo(v) => {
                finish_contour(&mut cur, &mut closed, &mut out);
                let p = map_pt(v);
                cur.push(AipBezierSegment { p, h_in: p, h_out: p, corner: true });
            }
            PathCmd::LineTo(v) => {
                let p1 = map_pt(v);
                if let Some(prev) = cur.last_mut() {
                    prev.h_out = prev.p;
                }
                cur.push(AipBezierSegment { p: p1, h_in: p1, h_out: p1, corner: true });
            }
            PathCmd::QuadTo(q, v) => {
                let sq = map_pt(q);
                let p1 = map_pt(v);
                let p0 = cur.last().map_or(p1, |s| s.p);
                let c1 = [p0[0] + (2.0 / 3.0) * (sq[0] - p0[0]), p0[1] + (2.0 / 3.0) * (sq[1] - p0[1])];
                let c2 = [p1[0] + (2.0 / 3.0) * (sq[0] - p1[0]), p1[1] + (2.0 / 3.0) * (sq[1] - p1[1])];
                if let Some(prev) = cur.last_mut() {
                    prev.h_out = c1;
                } else {
                    cur.push(AipBezierSegment { p: p0, h_in: p0, h_out: c1, corner: true });
                }
                cur.push(AipBezierSegment { p: p1, h_in: c2, h_out: p1, corner: false });
            }
            PathCmd::CubicTo(c1_v, c2_v, v) => {
                let c1 = map_pt(c1_v);
                let c2 = map_pt(c2_v);
                let p1 = map_pt(v);
                if let Some(prev) = cur.last_mut() {
                    prev.h_out = c1;
                } else {
                    cur.push(AipBezierSegment { p: c1, h_in: c1, h_out: c1, corner: true });
                }
                cur.push(AipBezierSegment { p: p1, h_in: c2, h_out: p1, corner: false });
            }
            PathCmd::Close => {
                closed = true;
                finish_contour(&mut cur, &mut closed, &mut out);
            }
        }
    }
    finish_contour(&mut cur, &mut closed, &mut out);
    out
}

/// Converts Illustrator `AIPathSegment` cubic Bezier contours back into an [`anicraft_geom::Path`]
/// using `from_stage`.
pub(crate) fn aip_contours_to_path(contours: &[AipSubpath], from_stage: &Affine) -> Path {
    let unmap = |pt: [f64; 2]| -> Vec2 {
        let clean = |v: f64| if v.is_finite() { v.clamp(-1e6, 1e6) as f32 } else { 0.0 };
        from_stage.apply(Vec2::new(clean(pt[0]), clean(pt[1])))
    };
    let mut cmds = Vec::new();
    for sp in contours {
        let Some(first) = sp.segments.first() else { continue };
        cmds.push(PathCmd::MoveTo(unmap(first.p)));
        let n = sp.segments.len();
        let edge_count = if sp.closed && n >= 2 { n } else { n.saturating_sub(1) };
        for i in 0..edge_count {
            let Some(a) = sp.segments.get(i) else { continue };
            let Some(b) = sp.segments.get((i + 1) % n) else { continue };
            let pa = unmap(a.p);
            let c1 = unmap(a.h_out);
            let c2 = unmap(b.h_in);
            let pb = unmap(b.p);
            let straight = (c1 - pa).length() <= 1e-4 && (c2 - pb).length() <= 1e-4;
            let is_closing = sp.closed && i + 1 == n;
            if straight {
                if !is_closing {
                    cmds.push(PathCmd::LineTo(pb));
                }
            } else {
                cmds.push(PathCmd::CubicTo(c1, c2, pb));
            }
        }
        if sp.closed {
            cmds.push(PathCmd::Close);
        }
    }
    Path { cmds }
}

fn resolve_target_shapes(s: &Session, explicit_ids: Option<&[u64]>) -> Vec<(LayerId, ElementId)> {
    if let Some(ids) = explicit_ids {
        let wanted: HashSet<ElementId> = ids.iter().copied().map(ElementId).collect();
        let mut out = Vec::new();
        let tl = s.timeline();
        for layer in &tl.layers {
            if layer.locked || !layer.visible || tl.locked_by_folder(layer.id) {
                continue;
            }
            for el in s.elements_on(layer.id) {
                if wanted.contains(&el.id) && matches!(el.kind, ElementKind::Shape(_)) {
                    out.push((layer.id, el.id));
                }
            }
        }
        return out;
    }
    let mut out = Vec::new();
    let tl = s.timeline();
    for (lid, eid) in s.selection.iter() {
        let Some(layer) = tl.layer(lid) else { continue };
        if layer.locked || !layer.visible || tl.locked_by_folder(lid) {
            continue;
        }
        if s.elements_on(lid).iter().any(|e| e.id == eid && matches!(e.kind, ElementKind::Shape(_))) {
            out.push((lid, eid));
        }
    }
    out
}

fn apply_aip(s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, hint) = load_native_binary(p)?;
    let scalar = extract_aip_scalar(p);
    let explicit_ids = opt_u64_list(p, "ids")?;
    // Validate the .aip binary upfront so malformed binaries fail even when nothing is selected.
    let pre_info = anicraft_plugins::inspect_native_plugin(&bytes, hint.as_deref(), s.plugins.limits()).map_err(plugin_err)?;

    let targets = resolve_target_shapes(s, explicit_ids.as_deref());
    if targets.is_empty() {
        return Err(EngineError::State("select one or more vector shapes on the stage first".into()));
    }

    struct ShapeSlice {
        layer: LayerId,
        element: ElementId,
        from_stage: Affine,
        span: std::ops::Range<usize>,
    }

    let mut all_contours: Vec<AipSubpath> = Vec::new();
    let mut slices: Vec<ShapeSlice> = Vec::with_capacity(targets.len());

    // Ensure editable keyframes exist on every target layer and collect stage-space Bezier contours.
    let saved_layer = s.layer;
    for &(lid, eid) in &targets {
        s.layer = lid;
        let kf = s.editable_keyframe()?;
        let Some(el) = kf.elements.iter().find(|e| e.id == eid) else { continue };
        let ElementKind::Shape(sh) = &el.kind else { continue };
        let (to_stage, from_stage) = match el.transform.inverse() {
            Some(inv) => (el.transform, inv),
            None => (Affine::IDENTITY, Affine::IDENTITY),
        };
        let start = all_contours.len();
        all_contours.extend(path_to_aip_contours(&sh.path, &to_stage));
        slices.push(ShapeSlice { layer: lid, element: eid, from_stage, span: start..all_contours.len() });
    }
    s.layer = saved_layer;

    if all_contours.is_empty() {
        return Err(EngineError::State("the selected shapes have no Bezier contours to filter".into()));
    }

    let total_in = all_contours.len();
    let anicraft_plugins::AipContoursOutput { mut kept, added, descriptor: desc } =
        anicraft_plugins::apply_aip_contours(&bytes, hint.as_deref(), &all_contours, scalar, s.plugins.limits()).map_err(plugin_err)?;

    let mut updated_ids: Vec<u64> = Vec::new();
    let mut total_out = 0usize;
    let mut template_shape: Option<(LayerId, Shape)> = None;

    for slice in &slices {
        s.layer = slice.layer;
        let kf = s.editable_keyframe()?;
        let sub_kept: Vec<AipSubpath> = kept.get_mut(slice.span.clone()).into_iter().flatten().filter_map(Option::take).collect();
        total_out += sub_kept.len();
        if sub_kept.is_empty() {
            if let Some(old) = kf.elements.iter().find(|e| e.id == slice.element)
                && let ElementKind::Shape(sh) = &old.kind
            {
                template_shape = Some((slice.layer, sh.clone()));
            }
            kf.elements.retain(|e| e.id != slice.element);
        } else {
            let new_path = aip_contours_to_path(&sub_kept, &slice.from_stage);
            for el in kf.elements_mut_where(|id| id == slice.element) {
                if let ElementKind::Shape(sh) = &mut el.kind {
                    template_shape = Some((slice.layer, sh.clone()));
                    sh.path = Arc::new(new_path.clone());
                    sh.warp = None;
                    updated_ids.push(el.id.0);
                }
            }
        }
    }

    if !added.is_empty() {
        total_out += added.len();
        let extra_path = aip_contours_to_path(&added, &Affine::IDENTITY);
        if !extra_path.cmds.is_empty() {
            let (target_lid, mut base_sh) = template_shape.unwrap_or_else(|| (saved_layer, Shape::filled(Path::new(), s.style.fill_paint())));
            base_sh.path = Arc::new(extra_path);
            base_sh.warp = None;
            let new_id = ElementId(s.doc.alloc_id());
            s.layer = target_lid;
            let kf = s.editable_keyframe()?;
            kf.elements.push(Arc::new(Element {
                id: new_id,
                name: String::new(),
                transform: Affine::IDENTITY,
                color: ColorEffect::default(),
                kind: ElementKind::Shape(base_sh),
            }));
            s.selection.insert(target_lid, new_id);
            updated_ids.push(new_id.0);
        }
    }
    s.layer = saved_layer;

    let plugin_name = display_name(&desc, hint.as_deref(), &pre_info.descriptor.entrypoint_symbol);
    s.step_label = Some(plugin_name.clone());
    Ok(json!({
        "shapes": updated_ids,
        "contours_in": total_in,
        "contours_out": total_out,
        "plugin": plugin_name,
        "format": "illustrator_aip",
        "arch": desc.arch,
    }))
}

fn selected_bitmap_id(s: &Session) -> Option<BitmapId> {
    for (lid, eid) in s.selection.iter() {
        for el in s.elements_on(lid) {
            if el.id == eid
                && let ElementKind::Shape(sh) = &el.kind
                && let Some(Paint::Bitmap { bitmap, .. }) = &sh.fill
            {
                return Some(*bitmap);
            }
        }
    }
    None
}

fn apply_8bf(s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, hint) = load_native_binary(p)?;
    let raw_rgba_b64 = opt_b64_str(p, "rgba_base64", "rgbaBase64")?;
    let raw_png_b64 = opt_b64_str(p, "png_base64", "pngBase64")?;

    // Mode 1: Inline RGBA8 or PNG payload
    if raw_rgba_b64.is_some() || raw_png_b64.is_some() {
        let (width, height, src_rgba) = if let Some(png_b64) = raw_png_b64 {
            let png_bytes = base64_decode(png_b64).ok_or_else(|| EngineError::Param("param 'png_base64' is not valid base64".into()))?;
            let px = decode_png(&png_bytes).ok_or_else(|| EngineError::Param("param 'png_base64' is not a readable PNG image".into()))?;
            (px.width, px.height, px.rgba)
        } else {
            let rgba_b64 = raw_rgba_b64.unwrap_or("");
            let width = opt_u32(p, "width")?.ok_or_else(|| EngineError::Param("param 'width' is required with 'rgba_base64'".into()))?;
            let height = opt_u32(p, "height")?.ok_or_else(|| EngineError::Param("param 'height' is required with 'rgba_base64'".into()))?;
            if width == 0 || height == 0 || width > MAX_BITMAP_EDGE || height > MAX_BITMAP_EDGE {
                return Err(EngineError::Param(format!("bitmap dimensions must be between 1 and {MAX_BITMAP_EDGE}")));
            }
            let decoded = base64_decode(rgba_b64).ok_or_else(|| EngineError::Param("param 'rgba_base64' is not valid base64".into()))?;
            let expected = (width as usize).saturating_mul(height as usize).saturating_mul(4);
            if decoded.len() != expected {
                return Err(EngineError::Param(format!("expected {expected} RGBA8 bytes for {width}x{height}, got {}", decoded.len())));
            }
            (width, height, decoded)
        };

        let (out_rgba, desc) =
            anicraft_plugins::apply_8bf_rgba8(&bytes, hint.as_deref(), width, height, &src_rgba, s.plugins.limits()).map_err(plugin_err)?;
        let plugin_name = display_name(&desc, hint.as_deref(), "Photoshop .8bf Filter");
        let changed = out_rgba != src_rgba;

        let add_lib = opt_bool(p, "add_to_library")?.unwrap_or(false) || opt_str(p, "bitmap_name")?.is_some();
        let temp_id = if add_lib { BitmapId(s.doc.alloc_id()) } else { BitmapId(0) };
        let bmp_label = opt_str(p, "bitmap_name")?.filter(|n| !n.trim().is_empty()).unwrap_or(&plugin_name);
        let out_bmp = Bitmap::from_rgba(temp_id, bmp_label, width, height, out_rgba.clone())
            .ok_or_else(|| EngineError::State("filtered RGBA8 output could not be encoded as PNG".into()))?;
        let png_b64 = base64_encode(&out_bmp.png);
        let added_bitmap_id = if add_lib {
            let id = out_bmp.id.0;
            s.doc.bitmaps.push(Arc::new(out_bmp));
            s.step_label = Some(plugin_name.clone());
            Some(id)
        } else {
            None
        };

        return Ok(json!({
            "bitmap": added_bitmap_id,
            "width": width,
            "height": height,
            "changed": changed,
            "rgba_base64": base64_encode(&out_rgba),
            "png_base64": png_b64,
            "plugin": plugin_name,
            "format": "photoshop_8bf",
            "arch": desc.arch,
        }));
    }

    // Mode 2: Library Bitmap item (by explicit `bitmap` id or selected bitmap-filled shape)
    let bmp_id = opt_u64(p, "bitmap")?.map(BitmapId).or_else(|| selected_bitmap_id(s)).ok_or_else(|| {
        EngineError::Param("pass 'bitmap' (a Library bitmap id), select a bitmap on the stage, or pass 'rgba_base64' / 'png_base64'".into())
    })?;

    let bmp_idx = s
        .doc
        .bitmaps
        .iter()
        .position(|b| b.id == bmp_id)
        .ok_or_else(|| EngineError::State(format!("no bitmap with id {} in the Library", bmp_id.0)))?;

    let existing = s.doc.bitmaps.get(bmp_idx).cloned().ok_or_else(|| EngineError::State("missing bitmap".into()))?;
    let px = existing.pixels().ok_or_else(|| EngineError::State(format!("bitmap '{}' could not be decoded", existing.name)))?;

    let (out_rgba, desc) =
        anicraft_plugins::apply_8bf_rgba8(&bytes, hint.as_deref(), px.width, px.height, &px.rgba, s.plugins.limits()).map_err(plugin_err)?;
    let plugin_name = display_name(&desc, hint.as_deref(), "Photoshop .8bf Filter");
    let changed = out_rgba != px.rgba;

    if changed {
        let mut updated = Bitmap::from_rgba(existing.id, existing.name.clone(), px.width, px.height, out_rgba)
            .ok_or_else(|| EngineError::State("filtered bitmap could not be encoded as PNG".into()))?;
        updated.smoothing = existing.smoothing;
        if let Some(slot) = s.doc.bitmaps.get_mut(bmp_idx) {
            *slot = Arc::new(updated);
        }
        s.step_label = Some(plugin_name.clone());
    }

    Ok(json!({
        "bitmap": bmp_id.0,
        "name": existing.name,
        "width": px.width,
        "height": px.height,
        "changed": changed,
        "plugin": plugin_name,
        "format": "photoshop_8bf",
        "arch": desc.arch,
    }))
}
