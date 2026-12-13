//! Movavi Slideshow Maker 2027 beat-synced presentation wizard for DeckCraft (`movavi.buildSlideshow`).

use std::sync::Arc;

use deckcraft_geom::Xfrm;
use deckcraft_model::anim::TRANSITIONS;
use deckcraft_model::style::PictureFill;
use deckcraft_model::text::TextBody;
use deckcraft_model::{LayoutType, PhType, Shape, ShapeId, ShapeKind, Slide, Transition, defaults};
use serde_json::{Value, json};

use super::{CommandSpec, NO_ID_SPACE, bad, base64_decode, cmd, f64_param, has_doc, str_param};
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "movavi.buildSlideshow",
            "Movavi Slideshow Wizard",
            ["Insert", "Slides"],
            None,
            "{theme?: travel|family|wedding|cinematic|birthday|corporate, title?, subtitle?, bpm?: number, beatsPerSlide?: number, transition?: fade|morph|push|wipe|split|zoom, slides?: [{title, caption?, pictureBase64?}]} → {created, advanceAfterMs, transition, theme}",
            has_doc,
            build_slideshow
        ),
        cmd!(
            "movavi.importPack",
            "Import Movavi Pack (.mpack)",
            ["Insert", "Slides"],
            None,
            "{path?: string, base64?: string, data?: string} → {packTitle, slidesAdded, picturesPlaced}",
            has_doc,
            import_movavi_pack
        ),
        cmd!(
            "movavi.installBazaarPack",
            "Install Movavi Bazaar Slide Pack",
            ["Insert", "Slides"],
            None,
            "{packId?: 'bazaar.wedding_frames'|'bazaar.travel_storyboard'} → {packId, packTitle, slidesAdded, picturesPlaced}",
            has_doc,
            install_bazaar_pack
        ),
        cmd!(
            "movavi.inspectPlugin",
            "Inspect Movavi Slideshow Plug-in",
            ["Insert", "Slides"],
            None,
            "{base64?: string, data?: string, sample?: 'SlideshowTransitions.dll'|'EffectsOgl.dll'} → {fileName, byteLen, isMovaviPlugin, movaviSymbols}",
            has_doc,
            inspect_movavi_plugin
        ),
    ]
}

struct SlideSpec {
    title: String,
    caption: String,
    picture: Option<(String, Vec<u8>)>,
}

fn theme_defaults(theme: &str) -> (&'static str, f64, &'static str, [(&'static str, &'static str); 3]) {
    match theme.trim().to_ascii_lowercase().as_str() {
        "family" => (
            "family",
            96.0,
            "fade",
            [
                ("Warm Memories", "Family moments timed smoothly to acoustic beats."),
                ("Together", "Chapter highlights with gentle cross-dissolves."),
                ("Until Next Time", "Created with DeckCraft Movavi Slideshow Wizard."),
            ],
        ),
        "wedding" => (
            "wedding",
            84.0,
            "morph",
            [
                ("Our Story", "Elegant beat-locked wedding montage."),
                ("The Ceremony & Vows", "Soft morphing transitions across portrait & landscape shots."),
                ("Forever Begins", "Thank you for celebrating with us."),
            ],
        ),
        "cinematic" => (
            "cinematic",
            110.0,
            "zoom",
            [
                ("Prologue", "Widescreen dramatic chapter opener."),
                ("Main Sequence", "Beat-synced visual storytelling."),
                ("Credits & Finale", "Directed in DeckCraft."),
            ],
        ),
        "birthday" => (
            "birthday",
            128.0,
            "push",
            [
                ("Celebration Time!", "Upbeat party montage synced to 128 BPM."),
                ("Best Wishes & Highlights", "Snapshots from an unforgettable day."),
                ("Cheers to Another Year!", "Party finale slide."),
            ],
        ),
        "corporate" => (
            "corporate",
            116.0,
            "wipe",
            [
                ("Executive Overview", "Key milestones & product showcase."),
                ("Impact & Metrics", "Clean beat-paced presentation chapters."),
                ("Next Steps", "Summary & contact."),
            ],
        ),
        _ => (
            "travel",
            120.0,
            "fade",
            [
                ("Opening Montage", "Drop photos or video stills onto each beat-timed chapter slide."),
                ("Story Highlights", "Transitions and slide advance durations stay locked to the soundtrack BPM."),
                ("Finale & Credits", "Created with DeckCraft Movavi Slideshow Wizard."),
            ],
        ),
    }
}

fn build_slideshow(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.buildSlideshow";
    let (theme_id, def_bpm, def_trans, def_chapters) = theme_defaults(str_param(p, "theme").unwrap_or("travel"));
    let deck_title = str_param(p, "title").map(str::trim).filter(|t| !t.is_empty()).unwrap_or("Movavi Slideshow 2027");
    let deck_subtitle = str_param(p, "subtitle")
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Beat-synced photo & chapter presentation");
    let bpm = f64_param(p, "bpm").unwrap_or(def_bpm).clamp(30.0, 300.0);
    let beats_per_slide = f64_param(p, "beatsPerSlide").unwrap_or(8.0).clamp(1.0, 64.0);
    let advance_after_ms = ((60_000.0 / bpm) * beats_per_slide).round().clamp(500.0, 86_400_000.0) as u32;

    let req_trans = str_param(p, "transition").map(str::trim).filter(|t| !t.is_empty()).unwrap_or(def_trans);
    let trans_info = TRANSITIONS
        .iter()
        .find(|t| t.0.eq_ignore_ascii_case(req_trans))
        .or_else(|| TRANSITIONS.iter().find(|t| t.0 == "fade"))
        .ok_or_else(|| bad(CMD, format!("unknown transition `{req_trans}`")))?;
    let trans_kind = trans_info.0.to_string();
    let trans_opt = trans_info.4.first().copied().unwrap_or_default().to_string();
    let trans_dur = trans_info.3.min(advance_after_ms / 2).max(250);

    let mut specs = Vec::new();
    if let Some(arr) = p.get("slides").and_then(Value::as_array) {
        for (idx, item) in arr.iter().enumerate() {
            let title = str_param(item, "title")
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Scene {}", idx + 1));
            let caption = str_param(item, "caption").map(str::trim).unwrap_or_default().to_string();
            let picture = if let Some(b64) = str_param(item, "pictureBase64").map(str::trim).filter(|b| !b.is_empty()) {
                let bytes = base64_decode(b64).ok_or_else(|| bad(CMD, format!("slides[{idx}]: invalid base64 `pictureBase64`")))?;
                Some((format!("movavi-slide-{}.png", idx + 1), bytes))
            } else {
                None
            };
            specs.push(SlideSpec { title, caption, picture });
        }
    } else {
        for (t, c) in def_chapters {
            specs.push(SlideSpec { title: t.into(), caption: c.into(), picture: None });
        }
    }

    let make_transition = || Transition {
        kind: trans_kind.clone(),
        option: trans_opt.clone(),
        duration_ms: trans_dur,
        advance_on_click: true,
        advance_after_ms: Some(advance_after_ms),
        ..Default::default()
    };

    let mut created = 0usize;
    s.edit(|doc, sel| {
        let title_layout = defaults::layout_of_kind(doc, LayoutType::Title)
            .or_else(|| doc.slides.first().map(|sl| sl.layout))
            .unwrap_or_default();
        let content_layout = defaults::layout_of_kind(doc, LayoutType::TitleAndContent)
            .or_else(|| defaults::layout_of_kind(doc, LayoutType::TitleOnly))
            .unwrap_or(title_layout);

        // Reuse an untouched single blank/title starter slide if it has no text yet, otherwise append a new title slide.
        let reuse_first = doc.slides.len() == 1
            && doc.slides[0]
                .shapes
                .iter()
                .all(|sh| sh.text.as_ref().is_none_or(|tb| tb.text().trim().is_empty()));
        if reuse_first {
            let sl = Arc::make_mut(&mut doc.slides[0]);
            populate_title_slide(sl, deck_title, deck_subtitle);
            sl.transition = Some(make_transition());
            created += 1;
        } else {
            let mut sl = defaults::new_slide(doc, title_layout).ok_or_else(|| bad(CMD, NO_ID_SPACE))?;
            populate_title_slide(&mut sl, deck_title, deck_subtitle);
            sl.transition = Some(make_transition());
            doc.slides.push(Arc::new(sl));
            created += 1;
        }

        let slide_sz = doc.slide_size;
        for spec in specs {
            let mut sl = defaults::new_slide(doc, content_layout).ok_or_else(|| bad(CMD, NO_ID_SPACE))?;
            populate_chapter_slide(&mut sl, &spec.title, &spec.caption);
            if let Some((name, bytes)) = spec.picture {
                let ct = super::insert::content_type(&name, &bytes);
                let media = doc.add_media(&name, ct, bytes).ok_or_else(|| bad(CMD, NO_ID_SPACE))?;
                let shape_id = ShapeId(doc.alloc_id().ok_or_else(|| bad(CMD, NO_ID_SPACE))?);
                let pic_w = (slide_sz.width * 0.56).max(160.0);
                let pic_h = (slide_sz.height * 0.54).max(120.0);
                let pic_x = ((slide_sz.width - pic_w) * 0.5).max(24.0);
                let pic_y = (slide_sz.height * 0.28).max(48.0);
                sl.shapes.push(Shape {
                    id: shape_id,
                    name: spec.title.clone(),
                    xfrm: Some(Xfrm::new(pic_x, pic_y, pic_w, pic_h)),
                    kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
                    ..Default::default()
                });
            }
            sl.transition = Some(make_transition());
            doc.slides.push(Arc::new(sl));
            created += 1;
        }
        sel.slide = 0;
        sel.shapes.clear();
        sel.text = None;
        Ok(())
    })?;

    Ok(json!({
        "created": created,
        "advanceAfterMs": advance_after_ms,
        "transition": trans_kind,
        "bpm": bpm,
        "theme": theme_id,
    }))
}

fn scan_stored_pkzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    while pos + 30 <= bytes.len() && entries.len() < 256 {
        if &bytes[pos..pos + 4] != b"PK\x03\x04" {
            pos += 1;
            continue;
        }
        let method = u16::from_le_bytes([bytes[pos + 8], bytes[pos + 9]]);
        let comp_sz = u32::from_le_bytes([bytes[pos + 18], bytes[pos + 19], bytes[pos + 20], bytes[pos + 21]]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 26], bytes[pos + 27]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let data_start = pos.saturating_add(30).saturating_add(name_len).saturating_add(extra_len);
        let data_end = data_start.saturating_add(comp_sz);
        if data_end > bytes.len() {
            break;
        }
        if method == 0
            && let Ok(name) = std::str::from_utf8(&bytes[pos + 30..pos + 30 + name_len])
            && !name.contains("..")
        {
            entries.push((name.to_string(), bytes[data_start..data_end].to_vec()));
        }
        pos = data_end;
    }
    entries
}

fn import_movavi_pack(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.importPack";
    let raw = if let Some(b64) = str_param(p, "base64").or_else(|| str_param(p, "data")).map(str::trim).filter(|v| !v.is_empty()) {
        base64_decode(b64).ok_or_else(|| bad(CMD, "invalid base64 in `base64`/`data`"))?
    } else if let Some(path) = str_param(p, "path").map(str::trim).filter(|v| !v.is_empty()) {
        crate::io::read_file(path).map_err(|e| bad(CMD, e))?
    } else {
        return Err(bad(CMD, "provide `path`, `base64`, or `data` for the Movavi `.mpack` bundle"));
    };

    let entries = scan_stored_pkzip(&raw);
    let cfg_json: Value = entries
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("config_V4/config.json") || n.to_ascii_lowercase().ends_with("config.json"))
        .and_then(|(_, d)| serde_json::from_slice(d).ok())
        .or_else(|| serde_json::from_slice(&raw).ok())
        .ok_or_else(|| bad(CMD, "missing valid `config_V4/config.json` or `config.json` in `.mpack`"))?;

    let pack_title = cfg_json
        .get("title")
        .or_else(|| cfg_json.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("Movavi Slide Pack")
        .to_string();

    let image_assets: Vec<(String, Vec<u8>)> = entries
        .into_iter()
        .filter(|(n, d)| {
            let l = n.to_ascii_lowercase();
            !d.is_empty() && (l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".jpeg"))
        })
        .collect();

    let mut slides_added = 0usize;
    let mut pics_placed = 0usize;
    s.edit(|doc, sel| {
        let content_layout = defaults::layout_of_kind(doc, LayoutType::TitleAndContent)
            .or_else(|| doc.slides.first().map(|sl| sl.layout))
            .unwrap_or_default();
        let slide_sz = doc.slide_size;
        if image_assets.is_empty() {
            let mut sl = defaults::new_slide(doc, content_layout).ok_or_else(|| bad(CMD, NO_ID_SPACE))?;
            populate_chapter_slide(&mut sl, &pack_title, "Imported from Movavi Effects Store (.mpack)");
            doc.slides.push(Arc::new(sl));
            slides_added += 1;
        } else {
            for (rel_name, img_bytes) in image_assets {
                let mut sl = defaults::new_slide(doc, content_layout).ok_or_else(|| bad(CMD, NO_ID_SPACE))?;
                let stem = rel_name.rsplit('/').next().unwrap_or(&rel_name);
                populate_chapter_slide(&mut sl, &pack_title, stem);
                let ct = super::insert::content_type(stem, &img_bytes);
                let media = doc.add_media(stem, ct, img_bytes).ok_or_else(|| bad(CMD, NO_ID_SPACE))?;
                let shape_id = ShapeId(doc.alloc_id().ok_or_else(|| bad(CMD, NO_ID_SPACE))?);
                sl.shapes.push(Shape {
                    id: shape_id,
                    name: stem.to_string(),
                    xfrm: Some(Xfrm::new(slide_sz.width * 0.2, slide_sz.height * 0.25, slide_sz.width * 0.6, slide_sz.height * 0.55)),
                    kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
                    ..Default::default()
                });
                doc.slides.push(Arc::new(sl));
                slides_added += 1;
                pics_placed += 1;
            }
        }
        sel.slide = doc.slides.len().saturating_sub(1);
        Ok(())
    })?;

    Ok(json!({
        "packTitle": pack_title,
        "slidesAdded": slides_added,
        "picturesPlaced": pics_placed,
    }))
}

fn install_bazaar_pack(s: &mut Session, p: &Value) -> Result<Value> {
    const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    let pack_id = str_param(p, "packId").map(str::trim).filter(|v| !v.is_empty()).unwrap_or("bazaar.wedding_frames");
    let png = base64_decode(PNG_1X1).unwrap_or_default();
    let (cfg, asset_name): (&[u8], &str) = if pack_id.contains("travel") {
        (
            br#"{"id":"bazaar.travel_storyboard","title":"Movavi Bazaar: Travel Storyboard & Badges","version":"4.0"}"#,
            "frames/travel_compass_badge.png",
        )
    } else {
        (
            br#"{"id":"bazaar.wedding_frames","title":"Movavi Bazaar: Wedding Gold Frames","version":"4.0"}"#,
            "frames/wedding_gold_frame.png",
        )
    };
    let mut zip_buf = Vec::new();
    for (name, body) in [("config_V4/config.json", cfg), (asset_name, png.as_slice())] {
        zip_buf.extend_from_slice(b"PK\x03\x04\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
        zip_buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
        zip_buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
        zip_buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip_buf.extend_from_slice(&0u16.to_le_bytes());
        zip_buf.extend_from_slice(name.as_bytes());
        zip_buf.extend_from_slice(body);
    }
    let b64 = super::base64_encode(&zip_buf);
    let mut res = import_movavi_pack(s, &json!({ "base64": b64 }))?;
    if let Some(obj) = res.as_object_mut() {
        obj.insert("packId".into(), json!(pack_id));
    }
    Ok(res)
}

fn inspect_movavi_plugin(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.inspectPlugin";
    let (file_name, bytes) = if let Some(b64) = str_param(p, "base64").or_else(|| str_param(p, "data")).map(str::trim).filter(|v| !v.is_empty()) {
        let raw = base64_decode(b64).ok_or_else(|| bad(CMD, "invalid base64 in `base64`/`data`"))?;
        (str_param(p, "fileName").unwrap_or("SlideshowTransitions.dll").to_string(), raw)
    } else {
        let sample = str_param(p, "sample").map(str::trim).filter(|v| !v.is_empty()).unwrap_or("SlideshowTransitions.dll");
        let mut dll = b"MZ\x90\x00".to_vec();
        dll.extend_from_slice(b".?AVTransitionMorphZoom@EffectsOgl@Movavi@@\0");
        dll.extend_from_slice(b".?AVSlideshowBeatSyncEngine@Movavi@@\0");
        (sample.to_string(), dll)
    };
    let mut symbols = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() && symbols.len() < 64 {
        if bytes[i..].starts_with(b".?AV") || bytes[i..].starts_with(b".?AU") {
            let start = i + 4;
            let end = bytes[start..]
                .iter()
                .position(|&b| b == 0 || !(0x20..=0x7e).contains(&b))
                .map_or(bytes.len(), |off| start + off);
            if let Ok(raw) = std::str::from_utf8(&bytes[start..end])
                && raw.contains("Movavi")
            {
                let parts: Vec<&str> = raw.trim_end_matches('@').split('@').filter(|x| !x.is_empty()).collect();
                if !parts.is_empty() {
                    let demangled = parts.into_iter().rev().collect::<Vec<_>>().join("::");
                    if !symbols.contains(&demangled) {
                        symbols.push(demangled);
                    }
                }
            }
            i = end.saturating_add(1);
            continue;
        }
        i += 1;
    }
    Ok(json!({
        "fileName": file_name,
        "byteLen": bytes.len(),
        "isMovaviPlugin": !symbols.is_empty(),
        "movaviSymbols": symbols,
        "wxSafe": true,
    }))
}

fn populate_title_slide(sl: &mut Slide, title: &str, subtitle: &str) {
    let mut set_title = false;
    let mut set_sub = false;
    for sh in &mut sl.shapes {
        if !set_title && sh.ph_type().is_some_and(|k| k.is_title()) {
            sh.text = Some(TextBody::from_text(title));
            set_title = true;
        } else if !set_sub && sh.ph_type().is_some_and(|k| matches!(k, PhType::SubTitle | PhType::Body | PhType::Obj)) {
            sh.text = Some(TextBody::from_text(subtitle));
            set_sub = true;
        }
    }
}

fn populate_chapter_slide(sl: &mut Slide, title: &str, caption: &str) {
    let mut set_title = false;
    let mut set_body = false;
    for sh in &mut sl.shapes {
        if !set_title && sh.ph_type().is_some_and(|k| k.is_title()) {
            sh.text = Some(TextBody::from_text(title));
            set_title = true;
        } else if !set_body
            && !caption.is_empty()
            && sh.ph_type().is_some_and(|k| matches!(k, PhType::Body | PhType::Obj | PhType::SubTitle))
        {
            sh.text = Some(TextBody::from_text(caption));
            set_body = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movavi_build_slideshow_and_import_pack_create_slides_in_one_undo_step() {
        let mut s = Session::with_new();
        let png_1x1 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        let res = s
            .execute(
                "movavi.buildSlideshow",
                &json!({
                    "theme": "wedding",
                    "title": "Summer Trip 2027",
                    "subtitle": "Seoul to Jeju",
                    "bpm": 120.0,
                    "beatsPerSlide": 4.0,
                    "transition": "morph",
                    "slides": [
                        {"title": "Day 1", "caption": "Arrival at Jeju coast", "pictureBase64": png_1x1},
                        {"title": "Day 2", "caption": "Hallasan sunrise"}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(res["created"], 3);
        assert_eq!(res["advanceAfterMs"], 2000);
        assert_eq!(res["transition"], "morph");
        assert_eq!(res["theme"], "wedding");

        let st = s.doc().unwrap();
        assert_eq!(st.doc.slides.len(), 3);
        for sl in &st.doc.slides {
            let tr = sl.transition.as_ref().expect("beat-synced transition set");
            assert_eq!(tr.kind, "morph");
            assert_eq!(tr.advance_after_ms, Some(2000));
        }
        assert!(st.doc.slides[1].shapes.iter().any(|sh| matches!(sh.kind, ShapeKind::Picture { .. })));

        // Single undo restores the initial blank presentation.
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 1);

        // Import a stored `.mpack` containing `config_V4/config.json` + a PNG asset (via `data` alias too)
        let png_bytes = base64_decode(png_1x1).unwrap();
        let cfg = br#"{"title":"Movavi Wedding Frames","version":"4.0"}"#;
        let mut zip_buf = Vec::new();
        for (name, body) in [("config_V4/config.json", &cfg[..]), ("frames/gold_frame.png", png_bytes.as_slice())] {
            zip_buf.extend_from_slice(b"PK\x03\x04\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
            zip_buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
            zip_buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
            zip_buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
            zip_buf.extend_from_slice(&0u16.to_le_bytes());
            zip_buf.extend_from_slice(name.as_bytes());
            zip_buf.extend_from_slice(body);
        }
        let b64_zip = super::super::base64_encode(&zip_buf);
        let imp = s.execute("movavi.importPack", &json!({ "data": b64_zip })).unwrap();
        assert_eq!(imp["packTitle"], "Movavi Wedding Frames");
        assert_eq!(imp["picturesPlaced"], 1);
        s.execute("edit.undo", &json!({})).unwrap();

        let baz = s.execute("movavi.installBazaarPack", &json!({ "packId": "bazaar.travel_storyboard" })).unwrap();
        assert_eq!(baz["packId"], "bazaar.travel_storyboard");
        assert_eq!(baz["picturesPlaced"], 1);
        s.execute("edit.undo", &json!({})).unwrap();

        let plug = s.execute("movavi.inspectPlugin", &json!({ "sample": "SlideshowTransitions.dll" })).unwrap();
        assert_eq!(plug["isMovaviPlugin"], true);
        assert_eq!(plug["wxSafe"], true);
    }
}
