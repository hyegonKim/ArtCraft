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
    vec![cmd!(
        "movavi.buildSlideshow",
        "Movavi Slideshow Wizard",
        ["Insert", "Slides"],
        None,
        "{title?, subtitle?, bpm?: number, beatsPerSlide?: number, transition?: fade|morph|push|wipe|split|zoom, slides?: [{title, caption?, pictureBase64?}]} → {created, advanceAfterMs, transition}",
        has_doc,
        build_slideshow
    )]
}

struct SlideSpec {
    title: String,
    caption: String,
    picture: Option<(String, Vec<u8>)>,
}

fn build_slideshow(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.buildSlideshow";
    let deck_title = str_param(p, "title").map(str::trim).filter(|t| !t.is_empty()).unwrap_or("Movavi Slideshow 2027");
    let deck_subtitle = str_param(p, "subtitle")
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Beat-synced photo & chapter presentation");
    let bpm = f64_param(p, "bpm").unwrap_or(120.0).clamp(30.0, 300.0);
    let beats_per_slide = f64_param(p, "beatsPerSlide").unwrap_or(8.0).clamp(1.0, 64.0);
    let advance_after_ms = ((60_000.0 / bpm) * beats_per_slide).round().clamp(500.0, 86_400_000.0) as u32;

    let req_trans = str_param(p, "transition").map(str::trim).filter(|t| !t.is_empty()).unwrap_or("fade");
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
        specs.push(SlideSpec {
            title: "Opening Montage".into(),
            caption: "Drop photos or video stills onto each beat-timed chapter slide.".into(),
            picture: None,
        });
        specs.push(SlideSpec {
            title: "Story Highlights".into(),
            caption: "Transitions and slide advance durations stay locked to the soundtrack BPM.".into(),
            picture: None,
        });
        specs.push(SlideSpec {
            title: "Finale & Credits".into(),
            caption: "Created with DeckCraft Movavi Slideshow Wizard.".into(),
            picture: None,
        });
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
    fn movavi_build_slideshow_creates_beat_timed_slides_in_one_undo_step() {
        let mut s = Session::with_new();
        let png_1x1 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        let res = s
            .execute(
                "movavi.buildSlideshow",
                &json!({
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
    }
}
