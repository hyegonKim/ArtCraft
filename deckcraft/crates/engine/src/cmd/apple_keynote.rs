//! Apple Keynote 16 clean-room workflows for DeckCraft:
//! - `keynote.importBundle` & `keynote.exportBundle`: Keynote 16 `.key` (PKZIP + Snappy `.iwa` +
//!   Protobuf archive) round-trip preserving slides, speaker notes, transitions, and positioned objects.
//! - `keynote.applyMagicMove`: Solves object-matched morph trajectories (`solve_keynote_magic_move`)
//!   between consecutive slides and sets Keynote Magic Move (`morph`) transition timing.
//! - `keynote.applyDynamicBackground`: Keynote 16 procedural Dynamic Wave / Aurora / Color-Shift
//!   multi-stop gradient backdrops.

use std::sync::Arc;

use craft_apple_formats::{
    IWorkAppKind, IWorkDocument, KeynoteObject, KeynoteSlide, base64_decode as apple_b64_decode,
    base64_encode as apple_b64_encode, encode_iwork_bundle, parse_iwork_bundle,
    solve_keynote_magic_move,
};
use deckcraft_geom::Xfrm;
use deckcraft_model::text::TextBody;
use deckcraft_model::{
    Background, Fill, LayoutType, PhType, Shape, ShapeId, ShapeKind, Slide, Transition, defaults,
};
use serde_json::{Value, json};

use super::{CommandSpec, NO_ID_SPACE, bad, bool_or, cmd, f64_param, has_doc, has_slide, str_param, usize_param};
use crate::{Result, Session};

const MAX_KEY_BYTES: usize = 128 * 1024 * 1024;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "keynote.importBundle",
            "Import Apple Keynote Presentation (.key)…",
            ["File", "Import"],
            None,
            "{path?: string, base64?: string, data?: string, replace?: bool} → {title, version, slideCount, iwaArchiveCount}",
            has_doc,
            import_keynote_bundle
        ),
        cmd!(
            query "keynote.exportBundle",
            "Export Apple Keynote Presentation (.key)…",
            ["File", "Export"],
            None,
            "{outPath?: string, title?: string} → {title, version, slideCount, byteLen, base64}",
            has_doc,
            export_keynote_bundle
        ),
        cmd!(
            "keynote.applyMagicMove",
            "Apply Keynote Magic Move",
            ["Transitions", "Transition to This Slide"],
            None,
            "{slideIndex?: usize, durationSec?: number, allPairs?: bool} → {pairsSolved, matchedObjects, durationMs, tracks}",
            has_slide,
            apply_magic_move
        ),
        cmd!(
            "keynote.applyDynamicBackground",
            "Keynote Dynamic Background",
            ["Design", "Customize"],
            None,
            "{preset?: wave|aurora|ribbon|colorShift|solar, phase?: number, slideIndex?: usize, all?: bool} → {preset, slidesUpdated, stops}",
            has_slide,
            apply_dynamic_background
        ),
    ]
}

fn slide_to_keynote(sl: &Slide, idx: usize) -> KeynoteSlide {
    let mut title = String::new();
    let mut body_lines = Vec::new();
    let mut objects = Vec::new();

    for (sh_i, sh) in sl.shapes.iter().enumerate() {
        let txt = sh.text.as_ref().map(|tb| tb.text()).unwrap_or_default();
        let trimmed = txt.trim();
        if title.is_empty() && sh.ph_type().is_some_and(|k| k.is_title()) && !trimmed.is_empty() {
            title = trimmed.to_string();
        } else if !trimmed.is_empty() {
            for line in trimmed.lines().map(str::trim).filter(|l| !l.is_empty()) {
                body_lines.push(line.to_string());
            }
        }
        let xf = sh.xfrm.unwrap_or_else(|| Xfrm::new(80.0, 80.0, 320.0, 120.0));
        let obj_name = if sh.name.trim().is_empty() {
            format!("Shape_{}", sh_i + 1)
        } else {
            sh.name.clone()
        };
        objects.push(KeynoteObject {
            id: obj_name.clone(),
            name: obj_name,
            text: trimmed.to_string(),
            x: xf.x,
            y: xf.y,
            width: xf.w.max(1.0),
            height: xf.h.max(1.0),
            rotation_deg: xf.rot,
            opacity: 1.0,
        });
    }
    if title.is_empty() {
        title = format!("Slide {}", idx + 1);
    }
    let speaker_notes = sl.notes.text();
    let transition = sl.transition.as_ref().map(|t| t.kind.clone());

    KeynoteSlide {
        title,
        body_lines,
        speaker_notes,
        transition,
        objects,
    }
}

fn populate_keynote_slide(doc: &mut deckcraft_model::Presentation, sl: &mut Slide, ks: &KeynoteSlide) -> std::result::Result<(), ()> {
    let mut set_title = false;
    let mut set_body = false;
    let joined_body = ks.body_lines.join("\n");
    for sh in &mut sl.shapes {
        if !set_title && sh.ph_type().is_some_and(|k| k.is_title()) {
            sh.text = Some(TextBody::from_text(&ks.title));
            set_title = true;
        } else if !set_body
            && !joined_body.is_empty()
            && sh.ph_type().is_some_and(|k| matches!(k, PhType::Body | PhType::Obj | PhType::SubTitle))
        {
            sh.text = Some(TextBody::from_text(&joined_body));
            set_body = true;
        }
    }
    if !ks.speaker_notes.trim().is_empty() {
        sl.notes = TextBody::from_text(&ks.speaker_notes);
    }
    if let Some(ref tr_name) = ks.transition {
        let kind = if tr_name.contains("magic") || tr_name.eq_ignore_ascii_case("morph") {
            "morph"
        } else {
            "fade"
        };
        sl.transition = Some(Transition {
            kind: kind.into(),
            duration_ms: 1000,
            advance_on_click: true,
            ..Default::default()
        });
    }

    // Add explicit non-placeholder Keynote objects so Magic Move preserves geometry & IDs
    for obj in &ks.objects {
        if obj.text == ks.title {
            continue;
        }
        let Some(raw_id) = doc.alloc_id() else { return Err(()) };
        let mut xf = Xfrm::new(obj.x, obj.y, obj.width.max(16.0), obj.height.max(16.0));
        xf.rot = obj.rotation_deg;
        sl.shapes.push(Shape {
            id: ShapeId(raw_id),
            name: obj.name.clone(),
            xfrm: Some(xf),
            kind: ShapeKind::Shape,
            text: (!obj.text.is_empty()).then(|| TextBody::from_text(&obj.text)),
            ..Default::default()
        });
    }
    Ok(())
}

fn import_keynote_bundle(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "keynote.importBundle";
    let raw = if let Some(b64) = str_param(p, "base64")
        .or_else(|| str_param(p, "data"))
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let bytes = apple_b64_decode(b64);
        if bytes.is_empty() {
            return Err(bad(CMD, "invalid or empty base64 in `base64`/`data`"));
        }
        bytes
    } else if let Some(path) = str_param(p, "path").map(str::trim).filter(|v| !v.is_empty()) {
        crate::io::read_file(path).map_err(|e| bad(CMD, e))?
    } else {
        return Err(bad(CMD, "provide `path`, `base64`, or `data` for Apple Keynote `.key` bundle"));
    };
    if raw.len() > MAX_KEY_BYTES {
        return Err(bad(CMD, "`.key` bundle exceeds 128 MiB limit"));
    }

    let parsed = parse_iwork_bundle(&raw, Some(IWorkAppKind::Keynote)).map_err(|e| bad(CMD, e))?;
    let replace = bool_or(p, "replace", true);
    let slides_src = if parsed.slides.is_empty() {
        vec![KeynoteSlide {
            title: parsed.title.clone(),
            body_lines: parsed.extracted_paragraphs.clone(),
            speaker_notes: String::new(),
            transition: None,
            objects: Vec::new(),
        }]
    } else {
        parsed.slides.clone()
    };

    let mut slide_count = 0usize;
    s.edit(|doc, sel| {
        let content_layout = defaults::layout_of_kind(doc, LayoutType::TitleAndContent)
            .or_else(|| doc.slides.first().map(|sl| sl.layout))
            .unwrap_or_default();
        if replace {
            doc.slides.clear();
        }
        for ks in &slides_src {
            let mut sl = defaults::new_slide(doc, content_layout).ok_or_else(|| bad(CMD, NO_ID_SPACE))?;
            populate_keynote_slide(doc, &mut sl, ks).map_err(|()| bad(CMD, NO_ID_SPACE))?;
            doc.slides.push(Arc::new(sl));
            slide_count += 1;
        }
        sel.slide = 0;
        sel.shapes.clear();
        sel.text = None;
        Ok(())
    })?;

    Ok(json!({
        "title": parsed.title,
        "version": parsed.version,
        "slideCount": slide_count,
        "iwaArchiveCount": parsed.iwa_archive_count,
    }))
}

fn export_keynote_bundle(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "keynote.exportBundle";
    let st = s.doc()?;
    let slides: Vec<KeynoteSlide> = st
        .doc
        .slides
        .iter()
        .enumerate()
        .map(|(i, sl)| slide_to_keynote(sl, i))
        .collect();
    let title = str_param(p, "title")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .or_else(|| slides.first().map(|s0| s0.title.clone()))
        .unwrap_or_else(|| "Keynote Presentation".into());
    let extracted_paragraphs: Vec<String> = slides
        .iter()
        .flat_map(|sl| std::iter::once(sl.title.clone()).chain(sl.body_lines.iter().cloned()))
        .collect();

    let iwork = IWorkDocument {
        kind: IWorkAppKind::Keynote,
        title: title.clone(),
        version: "16.0".into(),
        iwa_archive_count: slides.len().saturating_add(1),
        extracted_paragraphs,
        slides,
        sheets: Vec::new(),
        has_preview_jpg: false,
    };
    let archive = encode_iwork_bundle(&iwork).map_err(|e| bad(CMD, e))?;
    if let Some(out_path) = str_param(p, "outPath").map(str::trim).filter(|v| !v.is_empty()) {
        std::fs::write(out_path, &archive).map_err(|e| bad(CMD, format!("{out_path}: {e}")))?;
    }

    Ok(json!({
        "title": title,
        "version": "16.0",
        "slideCount": iwork.slides.len(),
        "iwaArchiveCount": iwork.iwa_archive_count,
        "byteLen": archive.len(),
        "base64": apple_b64_encode(&archive),
    }))
}

fn apply_magic_move(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "keynote.applyMagicMove";
    let dur_sec = f64_param(p, "durationSec").unwrap_or(1.25).clamp(0.2, 10.0);
    let dur_ms = (dur_sec * 1000.0).round() as u32;
    let all_pairs = bool_or(p, "allPairs", false);
    let explicit_idx = usize_param(p, "slideIndex");

    let mut pairs_solved = 0usize;
    let mut matched_total = 0usize;
    let mut all_tracks = Vec::new();

    s.edit(|doc, sel| {
        if doc.slides.len() < 2 {
            return Err(bad(CMD, "Keynote Magic Move requires at least 2 slides"));
        }
        let start_range = if all_pairs {
            0..(doc.slides.len() - 1)
        } else {
            let idx = explicit_idx.unwrap_or(sel.slide).min(doc.slides.len() - 2);
            idx..(idx + 1)
        };

        for i in start_range {
            let k_from = slide_to_keynote(&doc.slides[i], i);
            let k_to = slide_to_keynote(&doc.slides[i + 1], i + 1);
            let tracks = solve_keynote_magic_move(&k_from, &k_to, dur_sec);
            matched_total += tracks.len();
            pairs_solved += 1;
            for t in tracks {
                all_tracks.push(json!({
                    "fromSlide": i,
                    "toSlide": i + 1,
                    "objectKey": t.object_key,
                    "fromPos": t.from_pos,
                    "toPos": t.to_pos,
                    "scaleX": t.scale_x,
                    "scaleY": t.scale_y,
                    "deltaRotationDeg": t.delta_rotation_deg,
                    "durationSec": t.duration_sec,
                }));
            }
            // Keynote Magic Move sits on the outgoing -> incoming boundary (DeckCraft incoming slide transition = "morph")
            let dst = Arc::make_mut(&mut doc.slides[i + 1]);
            dst.transition = Some(Transition {
                kind: "morph".into(),
                option: "objects".into(),
                duration_ms: dur_ms,
                advance_on_click: true,
                ..Default::default()
            });
        }
        Ok(())
    })?;

    Ok(json!({
        "pairsSolved": pairs_solved,
        "matchedObjects": matched_total,
        "durationMs": dur_ms,
        "tracks": all_tracks,
    }))
}

fn dynamic_palette(preset: &str, phase: f64) -> (&'static str, f64, [(&'static str, f64); 4]) {
    let shift = (phase.rem_euclid(1.0) * 0.12).clamp(0.0, 0.12);
    match preset.trim().to_ascii_lowercase().as_str() {
        "aurora" => (
            "aurora",
            125.0,
            [
                ("#071324", 0.0),
                ("#0E4D64", 0.32 + shift),
                ("#18A999", 0.68 + shift * 0.5),
                ("#1B2A4A", 1.0),
            ],
        ),
        "ribbon" => (
            "ribbon",
            145.0,
            [
                ("#160F29", 0.0),
                ("#5C2751", 0.34 + shift),
                ("#C84B31", 0.70 + shift * 0.5),
                ("#241623", 1.0),
            ],
        ),
        "colorshift" | "color_shift" => (
            "colorShift",
            110.0,
            [
                ("#1D2671", 0.0),
                ("#6A3093", 0.36 + shift),
                ("#C33764", 0.72 + shift * 0.5),
                ("#1F1C2C", 1.0),
            ],
        ),
        "solar" => (
            "solar",
            135.0,
            [
                ("#1F1108", 0.0),
                ("#8C2D19", 0.35 + shift),
                ("#E07A22", 0.72 + shift * 0.5),
                ("#2B170B", 1.0),
            ],
        ),
        _ => (
            "wave",
            130.0,
            [
                ("#081A33", 0.0),
                ("#124580", 0.35 + shift),
                ("#2B7FD3", 0.68 + shift * 0.5),
                ("#0D264C", 1.0),
            ],
        ),
    }
}

fn apply_dynamic_background(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "keynote.applyDynamicBackground";
    let preset_req = str_param(p, "preset").unwrap_or("wave");
    let phase = f64_param(p, "phase").unwrap_or(0.0);
    let all = bool_or(p, "all", false);
    let explicit_idx = usize_param(p, "slideIndex");

    let (canonical, angle, stops) = dynamic_palette(preset_req, phase);
    let stops_json: Vec<Value> = stops.iter().map(|&(hex, pos)| json!([pos.clamp(0.0, 1.0), hex])).collect();
    let grad_val = json!({
        "angle": angle,
        "stops": stops_json,
    });
    let mut grad = crate::cmd::shape::gradient_param(&grad_val)
        .ok_or_else(|| bad(CMD, "failed to build Keynote Dynamic Background gradient"))?;
    grad.rotate_with_shape = false;

    let mut updated = 0usize;
    s.edit(|doc, sel| {
        if doc.slides.is_empty() {
            return Err(bad(CMD, "presentation has no slides"));
        }
        let range = if all {
            0..doc.slides.len()
        } else {
            let idx = explicit_idx.unwrap_or(sel.slide).min(doc.slides.len() - 1);
            idx..(idx + 1)
        };
        for i in range {
            let sl = Arc::make_mut(&mut doc.slides[i]);
            sl.background = Some(Background::Fill { fill: Fill::Gradient(grad.clone()) });
            updated += 1;
        }
        Ok(())
    })?;

    Ok(json!({
        "preset": canonical,
        "slidesUpdated": updated,
        "stops": stops.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keynote16_bundle_roundtrip_magic_move_and_dynamic_background_work() {
        let mut s = Session::with_new();

        // Build a 2-slide Keynote 16 `.key` bundle with an object that moves + scales between Slide 1 & Slide 2
        let s1 = KeynoteSlide {
            title: "Keynote 16 Launch".into(),
            body_lines: vec!["Apple Creator Studio".into()],
            speaker_notes: "Opening cue".into(),
            transition: None,
            objects: vec![KeynoteObject {
                id: "HeroCard".into(),
                name: "HeroCard".into(),
                text: "M5 Max Engine".into(),
                x: 80.0,
                y: 120.0,
                width: 240.0,
                height: 120.0,
                rotation_deg: 0.0,
                opacity: 1.0,
            }],
        };
        let s2 = KeynoteSlide {
            title: "Keynote 16 Launch".into(),
            body_lines: vec!["Expanded Hero State".into()],
            speaker_notes: "Second cue".into(),
            transition: Some("magic_move".into()),
            objects: vec![KeynoteObject {
                id: "HeroCard".into(),
                name: "HeroCard".into(),
                text: "M5 Max Engine".into(),
                x: 340.0,
                y: 180.0,
                width: 480.0,
                height: 240.0,
                rotation_deg: 12.0,
                opacity: 1.0,
            }],
        };
        let key_doc = IWorkDocument {
            kind: IWorkAppKind::Keynote,
            title: "Creator Studio Keynote".into(),
            version: "16.0".into(),
            iwa_archive_count: 3,
            extracted_paragraphs: vec!["Keynote 16 Launch".into()],
            slides: vec![s1, s2],
            sheets: Vec::new(),
            has_preview_jpg: false,
        };
        let key_bytes = encode_iwork_bundle(&key_doc).expect("encode .key");

        // 1. Import `.key` bundle
        let imp = s
            .execute("keynote.importBundle", &json!({ "base64": apple_b64_encode(&key_bytes) }))
            .expect("keynote.importBundle");
        assert_eq!(imp["slideCount"], 2);
        assert!(imp["iwaArchiveCount"].as_u64().unwrap() >= 2);

        // 2. Solve Keynote Magic Move across Slide 0 -> Slide 1
        let mm = s
            .execute("keynote.applyMagicMove", &json!({ "slideIndex": 0, "durationSec": 1.5 }))
            .expect("keynote.applyMagicMove");
        assert_eq!(mm["pairsSolved"], 1);
        assert!(mm["matchedObjects"].as_u64().unwrap() >= 1);
        assert_eq!(mm["durationMs"], 1500);
        let tr = s.doc().unwrap().doc.slides[1].transition.as_ref().expect("morph transition");
        assert_eq!(tr.kind, "morph");
        assert_eq!(tr.duration_ms, 1500);

        // 3. Apply Keynote Dynamic Background (`aurora`) across all slides
        let bg = s
            .execute("keynote.applyDynamicBackground", &json!({ "preset": "aurora", "phase": 0.35, "all": true }))
            .expect("keynote.applyDynamicBackground");
        assert_eq!(bg["preset"], "aurora");
        assert_eq!(bg["slidesUpdated"], 2);

        // 4. Export back to `.key` bundle
        let exp = s
            .execute("keynote.exportBundle", &json!({ "title": "Exported Keynote 16" }))
            .expect("keynote.exportBundle");
        assert_eq!(exp["slideCount"], 2);
        assert!(exp["byteLen"].as_u64().unwrap() > 120);
    }
}
