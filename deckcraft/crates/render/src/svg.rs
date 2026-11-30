//! Clean-room Scalable Vector Graphics (`.svg` and gzipped `.svgz`) vector parser and rasterizer
//! rendered directly with `kurbo` + `vello_cpu` (`#![forbid(unsafe_code)]`, wasm32-ready, zero
//! external SVG crate dependencies).
//!
//! Supports `<svg viewBox width height preserveAspectRatio>`, `<g transform opacity>`, `<defs>`,
//! `<use>`, `<linearGradient>`, `<radialGradient>`, `<path d="...">` (`kurbo::BezPath::from_svg`),
//! `<rect>`, `<circle>`, `<ellipse>`, `<line>`, `<polyline>`, and `<polygon>`, with CSS/inline
//! `style="..."` cascading, `fill`/`fill-rule`/`fill-opacity`, `stroke`/`stroke-width`/caps/joins/
//! dashes/`stroke-opacity`, and 2D affine `transform` chains.

use std::collections::HashMap;
use std::sync::Arc;

use kurbo::{Affine, BezPath, Circle, Ellipse, Point, Rect, RoundedRect, Shape as _, Stroke};
use vello_cpu::{Pixmap, RenderContext, Resources, peniko};

const MAX_SIDE: u32 = 8192;
const MAX_SVG_BYTES: usize = 16 << 20;
const MAX_ELEMENTS: usize = 50_000;
const MAX_DEPTH: usize = 128;
const MAX_USE_DEPTH: usize = 16;

/// Returns `true` if `bytes` are an XML SVG document or a GZIP-compressed `.svgz` document.
pub fn is_svg(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > MAX_SVG_BYTES {
        return false;
    }
    if bytes.starts_with(&[0x1F, 0x8B, 0x08]) {
        // Decompress a small prefix to check whether the GZIP payload is an SVG document.
        return inflate_gzip(bytes, 8192).is_some_and(|head| looks_like_svg_xml(&head));
    }
    looks_like_svg_xml(bytes)
}

fn looks_like_svg_xml(bytes: &[u8]) -> bool {
    let prefix_len = bytes.len().min(8192);
    let Ok(head) = std::str::from_utf8(&bytes[..prefix_len]) else {
        // UTF-8 sequence may have been split at 8192 boundary; check lossy ASCII prefix
        let lossy = String::from_utf8_lossy(&bytes[..prefix_len]);
        return starts_with_svg_prolog(&lossy);
    };
    starts_with_svg_prolog(head)
}

fn starts_with_svg_prolog(text: &str) -> bool {
    let mut s = text.trim_start_matches('\u{feff}').trim_start();
    for _ in 0..16 {
        if let Some(rest) = s.strip_prefix("<?") {
            let Some((_, after)) = rest.split_once("?>") else { return false };
            s = after.trim_start();
        } else if let Some(rest) = s.strip_prefix("<!--") {
            let Some((_, after)) = rest.split_once("-->") else { return false };
            s = after.trim_start();
        } else if s.len() >= 9 && s[..9].eq_ignore_ascii_case("<!doctype") {
            let Some(after) = skip_doctype(&s[9..]) else { return false };
            s = after.trim_start();
        } else {
            break;
        }
    }
    if s.len() < 4 || !s[..4].eq_ignore_ascii_case("<svg") {
        return false;
    }
    s.as_bytes().get(4).is_none_or(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/' || *b == b':')
}

fn skip_doctype(mut s: &str) -> Option<&str> {
    let mut bracket_depth = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '>' if bracket_depth == 0 => {
                s = s.get(idx + 1..)?;
                return Some(s);
            }
            _ => {}
        }
    }
    None
}

/// Natural width and height of the SVG in 96-dpi CSS pixels.
pub fn natural_size(bytes: &[u8]) -> Option<(f64, f64)> {
    let xml = decode_svg_text(bytes)?;
    let root = parse_svg_tree(&xml)?;
    let (vw, vh, _) = resolve_svg_viewport(&root)?;
    Some((vw, vh))
}

/// Rasterizes an SVG / SVGZ into a premultiplied `vello_cpu::Pixmap` whose longer side is `side` px.
pub fn rasterize_pixmap(bytes: &[u8], side: u32) -> Option<Arc<Pixmap>> {
    let (w, h, px) = render_svg_premul(bytes, side)?;
    let data: Vec<vello_cpu::color::PremulRgba8> =
        px.as_chunks::<4>().0.iter().map(|p| vello_cpu::color::PremulRgba8 { r: p[0], g: p[1], b: p[2], a: p[3] }).collect();
    Some(Arc::new(Pixmap::from_parts(data, w, h)))
}

/// Rasterizes an SVG / SVGZ into a straight-RGBA [`image::RgbaImage`] whose longer side is `side` px.
pub fn rasterize(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    let (w, h, mut px) = render_svg_premul(bytes, side)?;
    for p in px.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in p.iter_mut().take(3) {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(u32::from(w), u32::from(h), px)
}

fn render_svg_premul(bytes: &[u8], side: u32) -> Option<(u16, u16, Vec<u8>)> {
    let xml = decode_svg_text(bytes)?;
    let root = parse_svg_tree(&xml)?;
    let (doc_w, doc_h, vb) = resolve_svg_viewport(&root)?;
    if !(doc_w > 0.0 && doc_h > 0.0 && doc_w.is_finite() && doc_h.is_finite()) {
        return None;
    }

    let target_side = f64::from(side.clamp(16, MAX_SIDE));
    let scale = target_side / doc_w.max(doc_h);
    let w = (doc_w * scale).round().clamp(1.0, f64::from(MAX_SIDE)) as u16;
    let h = (doc_h * scale).round().clamp(1.0, f64::from(MAX_SIDE)) as u16;

    let preserve_none = root.attr("preserveAspectRatio").is_some_and(|v| v.trim().eq_ignore_ascii_case("none"));
    let root_xfrm = viewport_transform(vb, f64::from(w), f64::from(h), preserve_none);

    let mut defs = Defs::default();
    collect_defs(&root, &mut defs, 0);

    let mut ctx = RenderContext::new_with(w, h, vello_cpu::RenderSettings { num_threads: 0, ..Default::default() });
    let clip = Rect::new(0.0, 0.0, f64::from(w), f64::from(h)).to_path(0.1);
    ctx.push_clip_layer(&clip);

    let base_state = PaintState::default();
    draw_node(&mut ctx, &root, &defs, &base_state, root_xfrm, 0, 0);

    ctx.set_fill_rule(peniko::Fill::NonZero);
    ctx.pop_layer();
    ctx.flush();

    let mut px = vec![0u8; usize::from(w) * usize::from(h) * 4];
    if let Some(pm) = vello_cpu::PixmapMut::new(w, h, &mut px) {
        ctx.render(pm, &mut Resources::new());
    }
    Some((w, h, px))
}

fn decode_svg_text(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_SVG_BYTES {
        return None;
    }
    if bytes.starts_with(&[0x1F, 0x8B, 0x08]) {
        let inflated = inflate_gzip(bytes, MAX_SVG_BYTES)?;
        let s = String::from_utf8(inflated).ok()?;
        return starts_with_svg_prolog(&s).then_some(s);
    }
    let s = std::str::from_utf8(bytes).ok()?;
    starts_with_svg_prolog(s).then_some(s.to_string())
}

// ============================================================================
// Pure-Rust bounded XML / SVG tree parser
// ============================================================================

#[derive(Clone, Debug, Default)]
struct SvgNode {
    tag: String,
    attrs: Vec<(String, String)>,
    children: Vec<SvgNode>,
}

impl SvgNode {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn parse_svg_tree(xml: &str) -> Option<SvgNode> {
    let bytes = xml.as_bytes();
    let mut pos = 0usize;
    let mut stack: Vec<SvgNode> = Vec::new();
    let mut root_svg: Option<SvgNode> = None;
    let mut elem_count = 0usize;

    while pos < bytes.len() {
        let Some(lt_rel) = bytes[pos..].iter().position(|&b| b == b'<') else {
            break;
        };
        pos += lt_rel;
        if pos + 1 >= bytes.len() {
            break;
        }
        // Comments `<!-- ... -->`
        if bytes.get(pos..pos + 4) == Some(b"<!--") {
            let after = find_bytes(&bytes[pos + 4..], b"-->")?;
            pos += 4 + after + 3;
            continue;
        }
        // CDATA `<![CDATA[ ... ]]>`
        if bytes.get(pos..pos + 9) == Some(b"<![CDATA[") {
            let after = find_bytes(&bytes[pos + 9..], b"]]>")?;
            pos += 9 + after + 3;
            continue;
        }
        // Processing instruction `<? ... ?>`
        if bytes.get(pos..pos + 2) == Some(b"<?") {
            let after = find_bytes(&bytes[pos + 2..], b"?>")?;
            pos += 2 + after + 2;
            continue;
        }
        // DOCTYPE / declaration `<! ... >`
        if bytes.get(pos..pos + 2) == Some(b"<!") {
            let rest = xml.get(pos + 2..)?;
            let after = skip_doctype(rest)?;
            pos = xml.len() - after.len();
            continue;
        }
        // Closing tag `</tag>`
        if bytes.get(pos..pos + 2) == Some(b"</") {
            let gt_rel = bytes[pos + 2..].iter().position(|&b| b == b'>')?;
            pos += 2 + gt_rel + 1;
            if let Some(node) = stack.pop() {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else if node.tag.eq_ignore_ascii_case("svg") {
                    root_svg = Some(node);
                    break;
                }
            }
            continue;
        }

        // Opening or self-closing tag `<tag attr="val" ...>`
        let (tag_end, self_closing, node) = parse_open_tag(xml, pos)?;
        pos = tag_end;
        elem_count += 1;
        if elem_count > MAX_ELEMENTS || stack.len() >= MAX_DEPTH {
            return None;
        }

        if stack.is_empty() && !node.tag.eq_ignore_ascii_case("svg") {
            continue;
        }

        if self_closing {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(node);
            } else if node.tag.eq_ignore_ascii_case("svg") {
                return Some(node);
            }
        } else {
            stack.push(node);
        }
    }

    if root_svg.is_none() {
        while let Some(node) = stack.pop() {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(node);
            } else if node.tag.eq_ignore_ascii_case("svg") {
                root_svg = Some(node);
            }
        }
    }
    root_svg
}

fn parse_open_tag(xml: &str, lt_pos: usize) -> Option<(usize, bool, SvgNode)> {
    let bytes = xml.as_bytes();
    let mut i = lt_pos + 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/' {
        i += 1;
    }
    if i == name_start {
        return None;
    }
    let raw_tag = xml.get(name_start..i)?;
    let local_tag = raw_tag.rsplit_once(':').map_or(raw_tag, |(_, local)| local).to_ascii_lowercase();

    let mut attrs: Vec<(String, String)> = Vec::new();
    let mut style_value: Option<String> = None;

    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'>' {
            i += 1;
            if let Some(style) = style_value {
                append_inline_style(&mut attrs, &style);
            }
            return Some((i, false, SvgNode { tag: local_tag, attrs, children: Vec::new() }));
        }
        if bytes.get(i..i + 2) == Some(b"/>") {
            i += 2;
            if let Some(style) = style_value {
                append_inline_style(&mut attrs, &style);
            }
            return Some((i, true, SvgNode { tag: local_tag, attrs, children: Vec::new() }));
        }

        let k_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        if i == k_start {
            i += 1;
            continue;
        }
        let raw_key = xml.get(k_start..i)?;
        let key = raw_key.rsplit_once(':').map_or(raw_key, |(_, local)| local).to_string();

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let quote = *bytes.get(i)?;
        let val = if quote == b'"' || quote == b'\'' {
            i += 1;
            let v_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let slice = xml.get(v_start..i)?;
            if i < bytes.len() {
                i += 1;
            }
            unescape_xml(slice)
        } else {
            let v_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/' {
                i += 1;
            }
            unescape_xml(xml.get(v_start..i)?)
        };

        if key.eq_ignore_ascii_case("style") {
            style_value = Some(val);
        } else {
            attrs.push((key, val));
        }
    }
}

fn append_inline_style(attrs: &mut Vec<(String, String)>, style: &str) {
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        let key = k.trim();
        let val = v.trim().trim_end_matches("!important").trim();
        if !key.is_empty() && !val.is_empty() {
            attrs.push((key.to_string(), val.to_string()));
        }
    }
}

fn unescape_xml(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        if let Some(semi) = after_amp.find(';') {
            let ent = &after_amp[..semi];
            match ent {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    if let Some(ch) = u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                _ if ent.starts_with('#') => {
                    if let Some(ch) = ent[1..].parse::<u32>().ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                _ => {
                    out.push('&');
                    out.push_str(ent);
                    out.push(';');
                }
            }
            rest = &after_amp[semi + 1..];
        } else {
            out.push('&');
            rest = after_amp;
        }
    }
    out.push_str(rest);
    out
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ============================================================================
// Viewport, Transforms, Paint, Gradients & Shape Drawing
// ============================================================================

fn resolve_svg_viewport(root: &SvgNode) -> Option<(f64, f64, Rect)> {
    let vb = root.attr("viewBox").and_then(parse_viewbox);
    let w_attr = root.attr("width").and_then(|s| parse_length(s, vb.map(|r| r.width()).unwrap_or(100.0)));
    let h_attr = root.attr("height").and_then(|s| parse_length(s, vb.map(|r| r.height()).unwrap_or(100.0)));

    match (w_attr, h_attr, vb) {
        (Some(w), Some(h), Some(v)) if w > 0.0 && h > 0.0 => Some((w, h, v)),
        (Some(w), None, Some(v)) if w > 0.0 && v.width() > 0.0 => Some((w, w * v.height() / v.width(), v)),
        (None, Some(h), Some(v)) if h > 0.0 && v.height() > 0.0 => Some((h * v.width() / v.height(), h, v)),
        (_, _, Some(v)) if v.width() > 0.0 && v.height() > 0.0 => Some((v.width(), v.height(), v)),
        (Some(w), Some(h), None) if w > 0.0 && h > 0.0 => Some((w, h, Rect::new(0.0, 0.0, w, h))),
        _ => {
            if root.children.is_empty() {
                None
            } else {
                Some((100.0, 100.0, Rect::new(0.0, 0.0, 100.0, 100.0)))
            }
        }
    }
}

fn parse_viewbox(raw: &str) -> Option<Rect> {
    let nums = parse_number_list(raw);
    if nums.len() < 4 {
        return None;
    }
    let (vx, vy, vw, vh) = (nums[0], nums[1], nums[2], nums[3]);
    (vw > 0.0 && vh > 0.0 && vx.is_finite() && vy.is_finite() && vw.is_finite() && vh.is_finite()).then_some(Rect::new(vx, vy, vx + vw, vy + vh))
}

fn viewport_transform(vb: Rect, out_w: f64, out_h: f64, stretch: bool) -> Affine {
    let vw = vb.width().max(1e-9);
    let vh = vb.height().max(1e-9);
    if stretch {
        Affine::scale_non_uniform(out_w / vw, out_h / vh) * Affine::translate((-vb.x0, -vb.y0))
    } else {
        let s = (out_w / vw).min(out_h / vh);
        let dx = (out_w - vw * s) * 0.5;
        let dy = (out_h - vh * s) * 0.5;
        Affine::translate((dx, dy)) * Affine::scale(s) * Affine::translate((-vb.x0, -vb.y0))
    }
}

#[derive(Clone, Debug)]
enum PaintSpec {
    None,
    CurrentColor,
    Solid([u8; 4]),
    Url(String),
}

#[derive(Clone, Debug)]
struct PaintState {
    color: [u8; 4],
    fill: PaintSpec,
    fill_opacity: f64,
    even_odd: bool,
    stroke: PaintSpec,
    stroke_opacity: f64,
    stroke_width: f64,
    line_cap: kurbo::Cap,
    line_join: kurbo::Join,
    miter_limit: f64,
    dash_array: Vec<f64>,
    dash_offset: f64,
}

impl Default for PaintState {
    fn default() -> Self {
        Self {
            color: [0, 0, 0, 255],
            fill: PaintSpec::Solid([0, 0, 0, 255]),
            fill_opacity: 1.0,
            even_odd: false,
            stroke: PaintSpec::None,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            line_cap: kurbo::Cap::Butt,
            line_join: kurbo::Join::Miter,
            miter_limit: 4.0,
            dash_array: Vec::new(),
            dash_offset: 0.0,
        }
    }
}

impl PaintState {
    fn inherit(&self, node: &SvgNode) -> Self {
        let mut st = self.clone();
        if let Some(c) = node.attr("color")
            && !c.trim().eq_ignore_ascii_case("inherit")
            && let Some(rgba) = parse_color(c, self.color)
        {
            st.color = rgba;
        }
        if let Some(f) = node.attr("fill")
            && let Some(spec) = parse_paint_spec(f, st.color)
        {
            st.fill = spec;
        }
        if let Some(fo) = node.attr("fill-opacity").and_then(parse_unit_alpha) {
            st.fill_opacity = fo;
        }
        if let Some(fr) = node.attr("fill-rule") {
            match fr.trim().to_ascii_lowercase().as_str() {
                "evenodd" => st.even_odd = true,
                "nonzero" => st.even_odd = false,
                _ => {}
            }
        }
        if let Some(sk) = node.attr("stroke")
            && let Some(spec) = parse_paint_spec(sk, st.color)
        {
            st.stroke = spec;
        }
        if let Some(so) = node.attr("stroke-opacity").and_then(parse_unit_alpha) {
            st.stroke_opacity = so;
        }
        if let Some(sw) = node.attr("stroke-width").and_then(|s| parse_length(s, 100.0))
            && sw >= 0.0
        {
            st.stroke_width = sw;
        }
        if let Some(lc) = node.attr("stroke-linecap") {
            match lc.trim().to_ascii_lowercase().as_str() {
                "round" => st.line_cap = kurbo::Cap::Round,
                "square" => st.line_cap = kurbo::Cap::Square,
                "butt" => st.line_cap = kurbo::Cap::Butt,
                _ => {}
            }
        }
        if let Some(lj) = node.attr("stroke-linejoin") {
            match lj.trim().to_ascii_lowercase().as_str() {
                "round" => st.line_join = kurbo::Join::Round,
                "bevel" => st.line_join = kurbo::Join::Bevel,
                "miter" => st.line_join = kurbo::Join::Miter,
                _ => {}
            }
        }
        if let Some(ml) = node.attr("stroke-miterlimit").and_then(|s| s.trim().parse::<f64>().ok())
            && ml.is_finite()
            && ml >= 1.0
        {
            st.miter_limit = ml;
        }
        if let Some(da) = node.attr("stroke-dasharray") {
            let trimmed = da.trim();
            if trimmed.eq_ignore_ascii_case("none") {
                st.dash_array.clear();
            } else {
                let nums: Vec<f64> = parse_number_list(trimmed).into_iter().filter(|d| *d >= 0.0).collect();
                if nums.iter().sum::<f64>() > 0.0 {
                    st.dash_array = nums;
                } else {
                    st.dash_array.clear();
                }
            }
        }
        if let Some(doff) = node.attr("stroke-dashoffset").and_then(|s| parse_length(s, 100.0)) {
            st.dash_offset = doff;
        }
        st
    }
}

#[derive(Clone, Debug)]
struct GradStop {
    offset: f32,
    rgba: [u8; 4],
}

#[derive(Clone, Debug)]
enum SvgGradient {
    Linear { x1: f64, y1: f64, x2: f64, y2: f64, object_bbox: bool, stops: Vec<GradStop> },
    Radial { cx: f64, cy: f64, r: f64, object_bbox: bool, stops: Vec<GradStop> },
}

#[derive(Default)]
struct Defs {
    elements: HashMap<String, SvgNode>,
    gradients: HashMap<String, SvgGradient>,
}

fn collect_defs(node: &SvgNode, defs: &mut Defs, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    if let Some(id) = node.attr("id").filter(|s| !s.is_empty()) {
        match node.tag.as_str() {
            "lineargradient" => {
                if let Some(g) = parse_linear_gradient(node) {
                    defs.gradients.insert(id.to_string(), g);
                }
            }
            "radialgradient" => {
                if let Some(g) = parse_radial_gradient(node) {
                    defs.gradients.insert(id.to_string(), g);
                }
            }
            _ => {
                defs.elements.insert(id.to_string(), node.clone());
            }
        }
    }
    for child in &node.children {
        collect_defs(child, defs, depth + 1);
    }
}

fn parse_grad_stops(node: &SvgNode) -> Vec<GradStop> {
    let mut stops = Vec::new();
    for ch in &node.children {
        if ch.tag != "stop" {
            continue;
        }
        let off = ch
            .attr("offset")
            .and_then(|s| {
                let t = s.trim();
                if let Some(pct) = t.strip_suffix('%') {
                    pct.trim().parse::<f32>().ok().map(|v| (v / 100.0).clamp(0.0, 1.0))
                } else {
                    t.parse::<f32>().ok().map(|v| v.clamp(0.0, 1.0))
                }
            })
            .unwrap_or(0.0);
        let mut rgba = ch.attr("stop-color").and_then(|c| parse_color(c, [0, 0, 0, 255])).unwrap_or([0, 0, 0, 255]);
        if let Some(so) = ch.attr("stop-opacity").and_then(parse_unit_alpha) {
            rgba[3] = (f64::from(rgba[3]) * so).round().clamp(0.0, 255.0) as u8;
        }
        stops.push(GradStop { offset: off, rgba });
    }
    stops
}

fn parse_coord_or_pct(raw: Option<&str>, default: f64) -> f64 {
    let Some(t) = raw.map(str::trim) else { return default };
    if let Some(pct) = t.strip_suffix('%') {
        pct.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map_or(default, |v| v / 100.0)
    } else {
        t.parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(default)
    }
}

fn parse_linear_gradient(node: &SvgNode) -> Option<SvgGradient> {
    let stops = parse_grad_stops(node);
    if stops.is_empty() {
        return None;
    }
    let object_bbox = !node.attr("gradientUnits").is_some_and(|u| u.trim().eq_ignore_ascii_case("userSpaceOnUse"));
    Some(SvgGradient::Linear {
        x1: parse_coord_or_pct(node.attr("x1"), 0.0),
        y1: parse_coord_or_pct(node.attr("y1"), 0.0),
        x2: parse_coord_or_pct(node.attr("x2"), 1.0),
        y2: parse_coord_or_pct(node.attr("y2"), 0.0),
        object_bbox,
        stops,
    })
}

fn parse_radial_gradient(node: &SvgNode) -> Option<SvgGradient> {
    let stops = parse_grad_stops(node);
    if stops.is_empty() {
        return None;
    }
    let object_bbox = !node.attr("gradientUnits").is_some_and(|u| u.trim().eq_ignore_ascii_case("userSpaceOnUse"));
    Some(SvgGradient::Radial {
        cx: parse_coord_or_pct(node.attr("cx"), 0.5),
        cy: parse_coord_or_pct(node.attr("cy"), 0.5),
        r: parse_coord_or_pct(node.attr("r"), 0.5).max(1e-4),
        object_bbox,
        stops,
    })
}

fn draw_node(ctx: &mut RenderContext, node: &SvgNode, defs: &Defs, parent_state: &PaintState, parent_xfrm: Affine, depth: usize, use_depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    // Non-rendering container and metadata tags
    if matches!(
        node.tag.as_str(),
        "defs"
            | "clippath"
            | "mask"
            | "symbol"
            | "pattern"
            | "lineargradient"
            | "radialgradient"
            | "style"
            | "title"
            | "desc"
            | "metadata"
            | "script"
    ) {
        return;
    }
    if node.attr("display").is_some_and(|d| d.trim().eq_ignore_ascii_case("none")) {
        return;
    }

    let state = parent_state.inherit(node);
    let local_xfrm = node.attr("transform").map(parse_transform).unwrap_or(Affine::IDENTITY);
    let xfrm = parent_xfrm * local_xfrm;
    if !xfrm.is_finite() {
        return;
    }

    let elem_opacity = node.attr("opacity").and_then(parse_unit_alpha).unwrap_or(1.0);
    if elem_opacity <= 0.0 {
        return;
    }

    match node.tag.as_str() {
        "svg" | "g" | "a" => {
            let needs_layer = node.tag != "svg" && elem_opacity < 0.999;
            if needs_layer {
                ctx.set_transform(Affine::IDENTITY);
                ctx.push_layer(None, None, Some(elem_opacity as f32), None, None);
            }
            let child_xfrm = if node.tag == "svg" && depth > 0 {
                let x = node.attr("x").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
                let y = node.attr("y").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
                xfrm * Affine::translate((x, y))
            } else {
                xfrm
            };
            for child in &node.children {
                draw_node(ctx, child, defs, &state, child_xfrm, depth + 1, use_depth);
            }
            if needs_layer {
                ctx.pop_layer();
            }
        }
        "use" => {
            if use_depth >= MAX_USE_DEPTH {
                return;
            }
            let href = node.attr("href").map(str::trim).and_then(|h| h.strip_prefix('#'));
            let Some(target_id) = href else { return };
            let Some(target) = defs.elements.get(target_id) else { return };
            let x = node.attr("x").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let y = node.attr("y").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let u_xfrm = xfrm * Affine::translate((x, y));
            let layered = elem_opacity < 0.999;
            if layered {
                ctx.set_transform(Affine::IDENTITY);
                ctx.push_layer(None, None, Some(elem_opacity as f32), None, None);
            }
            if target.tag == "symbol" {
                for ch in &target.children {
                    draw_node(ctx, ch, defs, &state, u_xfrm, depth + 1, use_depth + 1);
                }
            } else {
                draw_node(ctx, target, defs, &state, u_xfrm, depth + 1, use_depth + 1);
            }
            if layered {
                ctx.pop_layer();
            }
        }
        _ => {
            if node.attr("visibility").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "hidden" | "collapse")) {
                return;
            }
            let Some((path, allow_fill)) = build_shape_path(node) else {
                return;
            };
            paint_shape(ctx, &path, allow_fill, &state, defs, xfrm, elem_opacity);
        }
    }
}

fn build_shape_path(node: &SvgNode) -> Option<(BezPath, bool)> {
    match node.tag.as_str() {
        "path" => {
            let d = node.attr("d")?;
            let bp = BezPath::from_svg(d).ok()?;
            (!bp.elements().is_empty()).then_some((bp, true))
        }
        "rect" => {
            let x = node.attr("x").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let y = node.attr("y").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let w = node.attr("width").and_then(|s| parse_length(s, 100.0))?;
            let h = node.attr("height").and_then(|s| parse_length(s, 100.0))?;
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            let rx_opt = node.attr("rx").and_then(|s| parse_length(s, w)).filter(|v| *v >= 0.0);
            let ry_opt = node.attr("ry").and_then(|s| parse_length(s, h)).filter(|v| *v >= 0.0);
            let (rx, ry) = match (rx_opt, ry_opt) {
                (Some(rx), Some(ry)) => (rx.min(w * 0.5), ry.min(h * 0.5)),
                (Some(rx), None) => (rx.min(w * 0.5), rx.min(h * 0.5)),
                (None, Some(ry)) => (ry.min(w * 0.5), ry.min(h * 0.5)),
                (None, None) => (0.0, 0.0),
            };
            let rect = Rect::new(x, y, x + w, y + h);
            let bp = if rx > 0.0 && (rx - ry).abs() < 1e-6 {
                RoundedRect::from_rect(rect, rx).to_path(0.1)
            } else if rx > 0.0 || ry > 0.0 {
                let (x1, y1) = (x + w, y + h);
                let d = format!(
                    "M {} {} L {} {} A {rx} {ry} 0 0 1 {x1} {} L {x1} {} A {rx} {ry} 0 0 1 {} {y1} L {} {y1} A {rx} {ry} 0 0 1 {x} {} L {x} {} A {rx} {ry} 0 0 1 {} {y} Z",
                    x + rx,
                    y,
                    x1 - rx,
                    y,
                    y + ry,
                    y1 - ry,
                    x1 - rx,
                    x + rx,
                    y1 - ry,
                    y + ry,
                    x + rx,
                );
                BezPath::from_svg(&d).unwrap_or_else(|_| rect.to_path(0.1))
            } else {
                rect.to_path(0.1)
            };
            Some((bp, true))
        }
        "circle" => {
            let cx = node.attr("cx").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let cy = node.attr("cy").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let r = node.attr("r").and_then(|s| parse_length(s, 100.0))?;
            (r > 0.0).then(|| (Circle::new((cx, cy), r).to_path(0.1), true))
        }
        "ellipse" => {
            let cx = node.attr("cx").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let cy = node.attr("cy").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let rx = node.attr("rx").and_then(|s| parse_length(s, 100.0))?;
            let ry = node.attr("ry").and_then(|s| parse_length(s, 100.0))?;
            (rx > 0.0 && ry > 0.0).then(|| (Ellipse::new((cx, cy), (rx, ry), 0.0).to_path(0.1), true))
        }
        "line" => {
            let x1 = node.attr("x1").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let y1 = node.attr("y1").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let x2 = node.attr("x2").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let y2 = node.attr("y2").and_then(|s| parse_length(s, 100.0)).unwrap_or(0.0);
            let mut bp = BezPath::new();
            bp.move_to((x1, y1));
            bp.line_to((x2, y2));
            Some((bp, false))
        }
        "polyline" | "polygon" => {
            let pts_str = node.attr("points")?;
            let nums = parse_number_list(pts_str);
            if nums.len() < 4 {
                return None;
            }
            let mut bp = BezPath::new();
            for (idx, pair) in nums.as_chunks::<2>().0.iter().enumerate() {
                if idx == 0 {
                    bp.move_to((pair[0], pair[1]));
                } else {
                    bp.line_to((pair[0], pair[1]));
                }
            }
            if node.tag == "polygon" {
                bp.close_path();
            }
            Some((bp, true))
        }
        _ => None,
    }
}

fn paint_shape(ctx: &mut RenderContext, path: &BezPath, allow_fill: bool, state: &PaintState, defs: &Defs, xfrm: Affine, elem_opacity: f64) {
    if path.elements().len() > 50_000 {
        return;
    }
    let bbox = path.bounding_box();
    ctx.set_transform(xfrm);

    if allow_fill {
        let fill_alpha = (state.fill_opacity * elem_opacity).clamp(0.0, 1.0);
        if fill_alpha > 0.0 && set_paint_from_spec(ctx, &state.fill, state.color, fill_alpha, bbox, defs) {
            ctx.set_fill_rule(if state.even_odd { peniko::Fill::EvenOdd } else { peniko::Fill::NonZero });
            ctx.fill_path(path);
        }
    }

    if state.stroke_width > 0.0 {
        let stroke_alpha = (state.stroke_opacity * elem_opacity).clamp(0.0, 1.0);
        if stroke_alpha > 0.0 && set_paint_from_spec(ctx, &state.stroke, state.color, stroke_alpha, bbox, defs) {
            let mut sk = Stroke::new(state.stroke_width).with_caps(state.line_cap).with_join(state.line_join).with_miter_limit(state.miter_limit);
            if !state.dash_array.is_empty() {
                sk = sk.with_dashes(state.dash_offset, state.dash_array.clone());
            }
            ctx.stroke_path_with(path, &sk);
        }
    }
}

trait StrokeWithExt {
    fn stroke_path_with(&mut self, path: &BezPath, stroke: &Stroke);
}

impl StrokeWithExt for RenderContext {
    fn stroke_path_with(&mut self, path: &BezPath, stroke: &Stroke) {
        self.set_stroke(stroke.clone());
        self.stroke_path(path);
    }
}

fn set_paint_from_spec(ctx: &mut RenderContext, spec: &PaintSpec, current_color: [u8; 4], alpha: f64, bbox: Rect, defs: &Defs) -> bool {
    let apply_alpha = |c: [u8; 4]| -> peniko::Color {
        let a = (f64::from(c[3]) * alpha).round().clamp(0.0, 255.0) as u8;
        peniko::Color::from_rgba8(c[0], c[1], c[2], a)
    };

    match spec {
        PaintSpec::None => false,
        PaintSpec::CurrentColor => {
            ctx.set_paint(apply_alpha(current_color));
            true
        }
        PaintSpec::Solid(rgba) => {
            ctx.set_paint(apply_alpha(*rgba));
            true
        }
        PaintSpec::Url(id) => {
            let Some(grad) = defs.gradients.get(id) else {
                return false;
            };
            match grad {
                SvgGradient::Linear { x1, y1, x2, y2, object_bbox, stops } => {
                    let (p0, p1) = if *object_bbox {
                        (
                            Point::new(bbox.x0 + x1 * bbox.width(), bbox.y0 + y1 * bbox.height()),
                            Point::new(bbox.x0 + x2 * bbox.width(), bbox.y0 + y2 * bbox.height()),
                        )
                    } else {
                        (Point::new(*x1, *y1), Point::new(*x2, *y2))
                    };
                    let pstops: Vec<peniko::ColorStop> =
                        stops.iter().map(|s| peniko::ColorStop { offset: s.offset, color: apply_alpha(s.rgba).into() }).collect();
                    ctx.set_paint(peniko::Gradient::new_linear(p0, p1).with_stops(pstops.as_slice()));
                    true
                }
                SvgGradient::Radial { cx, cy, r, object_bbox, stops } => {
                    let (center, rad) = if *object_bbox {
                        let scale = bbox.width().max(bbox.height()).max(1e-6);
                        (Point::new(bbox.x0 + cx * bbox.width(), bbox.y0 + cy * bbox.height()), (*r * scale) as f32)
                    } else {
                        (Point::new(*cx, *cy), *r as f32)
                    };
                    let pstops: Vec<peniko::ColorStop> =
                        stops.iter().map(|s| peniko::ColorStop { offset: s.offset, color: apply_alpha(s.rgba).into() }).collect();
                    ctx.set_paint(peniko::Gradient::new_radial(center, rad.max(1e-4)).with_stops(pstops.as_slice()));
                    true
                }
            }
        }
    }
}

// ============================================================================
// CSS / SVG Value Parsers (Colors, Lengths, Transforms, Number Lists)
// ============================================================================

fn parse_paint_spec(raw: &str, current_color: [u8; 4]) -> Option<PaintSpec> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("inherit") {
        return None;
    }
    if t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("transparent") {
        return Some(PaintSpec::None);
    }
    if t.eq_ignore_ascii_case("currentColor") {
        return Some(PaintSpec::CurrentColor);
    }
    if t.len() > 5 && t[..4].eq_ignore_ascii_case("url(") {
        let rest = &t[4..];
        let (inside, fallback) = rest.split_once(')')?;
        let id = inside.trim().trim_matches(['"', '\'']).strip_prefix('#')?.to_string();
        if !id.is_empty() {
            return Some(PaintSpec::Url(id));
        }
        return parse_paint_spec(fallback, current_color);
    }
    parse_color(t, current_color).map(PaintSpec::Solid)
}

fn parse_color(raw: &str, current_color: [u8; 4]) -> Option<[u8; 4]> {
    let t = raw.trim();
    if t.eq_ignore_ascii_case("currentColor") {
        return Some(current_color);
    }
    if t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("transparent") {
        return Some([0, 0, 0, 0]);
    }
    if let Some(hex) = t.strip_prefix('#') {
        let h = hex.as_bytes();
        let nib = |b: u8| -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            }
        };
        return match h.len() {
            3 => Some([nib(h[0])? * 17, nib(h[1])? * 17, nib(h[2])? * 17, 255]),
            4 => Some([nib(h[0])? * 17, nib(h[1])? * 17, nib(h[2])? * 17, nib(h[3])? * 17]),
            6 => Some([(nib(h[0])? << 4) | nib(h[1])?, (nib(h[2])? << 4) | nib(h[3])?, (nib(h[4])? << 4) | nib(h[5])?, 255]),
            8 => {
                Some([(nib(h[0])? << 4) | nib(h[1])?, (nib(h[2])? << 4) | nib(h[3])?, (nib(h[4])? << 4) | nib(h[5])?, (nib(h[6])? << 4) | nib(h[7])?])
            }
            _ => None,
        };
    }

    let lower = t.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgba(").or_else(|| lower.strip_prefix("rgb(")).and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split([',', ' ', '/']).map(str::trim).filter(|s| !s.is_empty()).collect();
        if parts.len() >= 3 {
            let chan = |s: &str| -> Option<u8> {
                if let Some(pct) = s.strip_suffix('%') {
                    Some((pct.trim().parse::<f64>().ok()? * 2.55).round().clamp(0.0, 255.0) as u8)
                } else {
                    Some(s.parse::<f64>().ok()?.round().clamp(0.0, 255.0) as u8)
                }
            };
            let a = if let Some(&a_str) = parts.get(3) {
                if let Some(pct) = a_str.strip_suffix('%') {
                    (pct.trim().parse::<f64>().ok()? * 2.55).round().clamp(0.0, 255.0) as u8
                } else {
                    (a_str.parse::<f64>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8
                }
            } else {
                255
            };
            return Some([chan(parts[0])?, chan(parts[1])?, chan(parts[2])?, a]);
        }
    }

    let rgb = match lower.as_str() {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 128, 0],
        "lime" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "cyan" | "aqua" => [0, 255, 255],
        "magenta" | "fuchsia" => [255, 0, 255],
        "gray" | "grey" => [128, 128, 128],
        "darkgray" | "darkgrey" => [169, 169, 169],
        "dimgray" | "dimgrey" => [105, 105, 105],
        "lightgray" | "lightgrey" => [211, 211, 211],
        "silver" => [192, 192, 192],
        "maroon" => [128, 0, 0],
        "olive" => [128, 128, 0],
        "purple" => [128, 0, 128],
        "teal" => [0, 128, 128],
        "navy" => [0, 0, 128],
        "orange" => [255, 165, 0],
        "orangered" => [255, 69, 0],
        "tomato" => [255, 99, 71],
        "coral" => [255, 127, 80],
        "crimson" => [220, 20, 60],
        "gold" => [255, 215, 0],
        "pink" => [255, 192, 203],
        "hotpink" => [255, 105, 180],
        "brown" => [165, 42, 42],
        "indigo" => [75, 0, 130],
        "violet" => [238, 130, 238],
        "skyblue" => [135, 206, 235],
        "steelblue" => [70, 130, 180],
        "dodgerblue" => [30, 144, 255],
        "royalblue" => [65, 105, 225],
        "forestgreen" => [34, 139, 34],
        "seagreen" => [46, 139, 87],
        "limegreen" => [50, 205, 50],
        "turquoise" => [64, 224, 208],
        "slategray" | "slategrey" => [112, 128, 144],
        "darkred" => [139, 0, 0],
        "darkgreen" => [0, 100, 0],
        "darkblue" => [0, 0, 139],
        _ => return None,
    };
    Some([rgb[0], rgb[1], rgb[2], 255])
}

fn parse_unit_alpha(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if let Some(pct) = t.strip_suffix('%') {
        pct.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        t.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0))
    }
}

fn parse_length(raw: &str, basis: f64) -> Option<f64> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    let (num_str, factor) = if let Some(s) = lower.strip_suffix("px") {
        (s, 1.0)
    } else if let Some(s) = lower.strip_suffix("pt") {
        (s, 96.0 / 72.0)
    } else if let Some(s) = lower.strip_suffix("pc") {
        (s, 16.0)
    } else if let Some(s) = lower.strip_suffix("in") {
        (s, 96.0)
    } else if let Some(s) = lower.strip_suffix("cm") {
        (s, 96.0 / 2.54)
    } else if let Some(s) = lower.strip_suffix("mm") {
        (s, 96.0 / 25.4)
    } else if let Some(s) = lower.strip_suffix("em") {
        (s, 16.0)
    } else if let Some(s) = lower.strip_suffix('%') {
        (s, basis / 100.0)
    } else {
        (lower.as_str(), 1.0)
    };
    let val = num_str.trim().parse::<f64>().ok()?;
    let out = val * factor;
    out.is_finite().then_some(out)
}

fn parse_transform(raw: &str) -> Affine {
    let mut acc = Affine::IDENTITY;
    let mut rest = raw.trim();
    while let Some(open) = rest.find('(') {
        let fn_name = rest[..open].trim().trim_start_matches(',').trim().to_ascii_lowercase();
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(')') else { break };
        let args = parse_number_list(&after_open[..close]);
        rest = after_open[close + 1..].trim();

        let step = match fn_name.as_str() {
            "matrix" if args.len() >= 6 => Affine::new([args[0], args[1], args[2], args[3], args[4], args[5]]),
            "translate" if !args.is_empty() => Affine::translate((args[0], args.get(1).copied().unwrap_or(0.0))),
            "scale" if !args.is_empty() => {
                let sx = args[0];
                let sy = args.get(1).copied().unwrap_or(sx);
                Affine::scale_non_uniform(sx, sy)
            }
            "rotate" if !args.is_empty() => {
                let rad = args[0].to_radians();
                if args.len() >= 3 {
                    let (cx, cy) = (args[1], args[2]);
                    Affine::translate((cx, cy)) * Affine::rotate(rad) * Affine::translate((-cx, -cy))
                } else {
                    Affine::rotate(rad)
                }
            }
            "skewx" if !args.is_empty() => Affine::new([1.0, 0.0, args[0].to_radians().tan(), 1.0, 0.0, 0.0]),
            "skewy" if !args.is_empty() => Affine::new([1.0, args[0].to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            _ => Affine::IDENTITY,
        };
        if step.is_finite() {
            acc *= step;
        }
    }
    acc
}

fn parse_number_list(raw: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && out.len() < 100_000 {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        if matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let mut saw_dot = false;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_digit() {
                i += 1;
            } else if b == b'.' && !saw_dot {
                saw_dot = true;
                i += 1;
            } else if matches!(b, b'e' | b'E') {
                i += 1;
                if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
                    i += 1;
                }
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                break;
            } else {
                break;
            }
        }
        if i == start {
            i += 1;
            continue;
        }
        if let Some(tok) = raw.get(start..i)
            && let Ok(v) = tok.parse::<f64>()
            && v.is_finite()
        {
            out.push(v);
        }
    }
    out
}

// ============================================================================
// Pure-Rust RFC 1952 GZIP + RFC 1951 DEFLATE Decompressor (for `.svgz`)
// ============================================================================

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], start: usize) -> Self {
        Self { data, byte_pos: start, bit_pos: 0 }
    }

    fn read_bits(&mut self, count: u8) -> Option<u32> {
        let mut val = 0u32;
        for shift in 0..count {
            let byte = *self.data.get(self.byte_pos)?;
            let bit = u32::from((byte >> self.bit_pos) & 1);
            val |= bit << shift;
            self.bit_pos += 1;
            if self.bit_pos == 8 {
                self.bit_pos = 0;
                self.byte_pos += 1;
            }
        }
        Some(val)
    }

    fn align_byte(&mut self) {
        if self.bit_pos != 0 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
    }

    fn read_u16_le(&mut self) -> Option<u16> {
        self.align_byte();
        let s = self.data.get(self.byte_pos..self.byte_pos.checked_add(2)?)?;
        self.byte_pos += 2;
        Some(u16::from_le_bytes([s[0], s[1]]))
    }
}

struct HuffTable {
    counts: [u16; 16],
    first_code: [u32; 16],
    first_sym: [usize; 16],
    syms: Vec<u16>,
}

impl HuffTable {
    fn build(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if usize::from(len) >= 16 {
                return None;
            }
            if len > 0 {
                counts[usize::from(len)] = counts[usize::from(len)].saturating_add(1);
            }
        }
        let mut first_code = [0u32; 16];
        let mut first_sym = [0usize; 16];
        let mut code = 0u32;
        let mut sym_idx = 0usize;
        for bits in 1..16 {
            code = (code + u32::from(counts[bits - 1])) << 1;
            first_code[bits] = code;
            first_sym[bits] = sym_idx;
            sym_idx += usize::from(counts[bits]);
        }
        let mut offsets = first_sym;
        let mut syms = vec![0u16; sym_idx];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let slot = offsets[usize::from(len)];
                if let Some(entry) = syms.get_mut(slot) {
                    *entry = sym as u16;
                }
                offsets[usize::from(len)] += 1;
            }
        }
        Some(Self { counts, first_code, first_sym, syms })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Option<u16> {
        let mut code = 0u32;
        for bits in 1..16 {
            code = (code << 1) | br.read_bits(1)?;
            let count = u32::from(self.counts[bits]);
            if let Some(rel) = code.checked_sub(self.first_code[bits])
                && rel < count
            {
                return self.syms.get(self.first_sym[bits] + rel as usize).copied();
            }
        }
        None
    }
}

fn inflate_gzip(bytes: &[u8], max_out: usize) -> Option<Vec<u8>> {
    if bytes.len() < 18 || bytes.get(..3) != Some(&[0x1F, 0x8B, 0x08]) {
        return None;
    }
    let flg = *bytes.get(3)?;
    let mut pos = 10usize;
    if (flg & 0x04) != 0 {
        let xlen_slice = bytes.get(pos..pos.checked_add(2)?)?;
        let xlen = usize::from(u16::from_le_bytes([xlen_slice[0], xlen_slice[1]]));
        pos = pos.checked_add(2)?.checked_add(xlen)?;
    }
    if (flg & 0x08) != 0 {
        let nul = bytes.get(pos..)?.iter().position(|&b| b == 0)?;
        pos = pos.checked_add(nul + 1)?;
    }
    if (flg & 0x10) != 0 {
        let nul = bytes.get(pos..)?.iter().position(|&b| b == 0)?;
        pos = pos.checked_add(nul + 1)?;
    }
    if (flg & 0x02) != 0 {
        pos = pos.checked_add(2)?;
    }
    if pos >= bytes.len() {
        return None;
    }

    const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
    const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
    const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

    let mut br = BitReader::new(bytes, pos);
    let mut out = Vec::new();

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                let len = usize::from(br.read_u16_le()?);
                let nlen = usize::from(br.read_u16_le()?);
                if (len ^ 0xFFFF) != nlen {
                    return None;
                }
                let slice = br.data.get(br.byte_pos..br.byte_pos.checked_add(len)?)?;
                br.byte_pos += len;
                let take = slice.len().min(max_out.saturating_sub(out.len()));
                out.extend_from_slice(&slice[..take]);
                if out.len() >= max_out {
                    return Some(out);
                }
            }
            1 | 2 => {
                let (lit_table, dist_table) = if btype == 1 {
                    let mut lit_lens = [0u8; 288];
                    lit_lens[..144].fill(8);
                    lit_lens[144..256].fill(9);
                    lit_lens[256..280].fill(7);
                    lit_lens[280..288].fill(8);
                    let dist_lens = [5u8; 32];
                    (HuffTable::build(&lit_lens)?, HuffTable::build(&dist_lens)?)
                } else {
                    let hlit = br.read_bits(5)? as usize + 257;
                    let hdist = br.read_bits(5)? as usize + 1;
                    let hclen = br.read_bits(4)? as usize + 4;
                    let mut cl_lens = [0u8; 19];
                    for i in 0..hclen {
                        cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
                    }
                    let cl_table = HuffTable::build(&cl_lens)?;
                    let total = hlit + hdist;
                    let mut combined = Vec::with_capacity(total);
                    while combined.len() < total {
                        let sym = cl_table.decode(&mut br)?;
                        match sym {
                            0..=15 => combined.push(sym as u8),
                            16 => {
                                let prev = *combined.last()?;
                                let rep = br.read_bits(2)? as usize + 3;
                                for _ in 0..rep {
                                    if combined.len() < total {
                                        combined.push(prev);
                                    }
                                }
                            }
                            17 => {
                                let rep = br.read_bits(3)? as usize + 3;
                                for _ in 0..rep {
                                    if combined.len() < total {
                                        combined.push(0);
                                    }
                                }
                            }
                            18 => {
                                let rep = br.read_bits(7)? as usize + 11;
                                for _ in 0..rep {
                                    if combined.len() < total {
                                        combined.push(0);
                                    }
                                }
                            }
                            _ => return None,
                        }
                    }
                    (HuffTable::build(&combined[..hlit])?, HuffTable::build(&combined[hlit..])?)
                };

                loop {
                    let sym = lit_table.decode(&mut br)?;
                    if sym < 256 {
                        out.push(sym as u8);
                        if out.len() >= max_out {
                            return Some(out);
                        }
                    } else if sym == 256 {
                        break;
                    } else {
                        let lidx = usize::from(sym - 257);
                        let base_len = usize::from(*LEN_BASE.get(lidx)?);
                        let extra_len = br.read_bits(*LEN_EXTRA.get(lidx)?)? as usize;
                        let length = base_len + extra_len;

                        let dsym = usize::from(dist_table.decode(&mut br)?);
                        let base_dist = usize::from(*DIST_BASE.get(dsym)?);
                        let extra_dist = br.read_bits(*DIST_EXTRA.get(dsym)?)? as usize;
                        let dist = base_dist + extra_dist;
                        if dist == 0 || dist > out.len() {
                            return None;
                        }
                        for _ in 0..length {
                            let src = out.len() - dist;
                            let b = *out.get(src)?;
                            out.push(b);
                            if out.len() >= max_out {
                                return Some(out);
                            }
                        }
                    }
                }
            }
            _ => return None,
        }

        if bfinal == 1 {
            break;
        }
    }

    Some(out)
}
