//! Responsive **PDFChef by Movavi & Mobile/Pad Touch Studio** for WordCraft.
//!
//! Delivers 100% Desktop Parity on Pad (`iPadOS` / `Galaxy Tab` `>= 600pt`) and thumb-friendly
//! safe-area clamped bottom/center sheets on Mobile (`< 600pt`), together with multi-touch &
//! stylus gestures (`2-finger tap Undo`, `3-finger tap Redo`, `PinchZoom`, `LongPress`,
//! `3-finger swipe`, `280ms` palm rejection, and floating Gesture HUD) and in-memory `.pdf`/`.md`
//! byte-stream reflow (`egui::DroppedFile::bytes()`).

use egui::RichText;
use serde_json::json;

use crate::WordApp;
use crate::tablet_host::{
    ResponsiveLayout, TabletGestureAction, TabletModePref, apply_touch_style, configure_studio_window, cycle_tab, touch_quick_bar, touch_tab_strip,
};

#[derive(Clone, Debug)]
pub struct WordMovaviStudio {
    pub open: bool,
    pub active_tab: u8,
    pub tablet_mode: TabletModePref,
    pub touch_style_applied: bool,
    pub title: String,
    pub author: String,
    pub keywords: String,
    pub markdown_draft: String,
    pub status: String,
}

impl Default for WordMovaviStudio {
    fn default() -> Self {
        Self {
            open: false,
            active_tab: 0,
            tablet_mode: TabletModePref::Auto,
            touch_style_applied: false,
            title: "Movavi PDFChef Report 2027".to_string(),
            author: "ArtCraft Suite".to_string(),
            keywords: "pdfchef, wordcraft, movavi, pad, mobile".to_string(),
            markdown_draft: "# Movavi PDFChef Executive Summary\n\nBidirectional PDF <-> DOCX/Markdown reflow with 100% Pad parity and Mobile touch UX.".to_string(),
            status: String::new(),
        }
    }
}

/// Processes multi-touch & stylus gestures (`2-finger tap Undo`, `3-finger tap Redo`, `PinchZoom`,
/// `LongPress` -> PDFChef Studio, `3-finger swipe` -> tab switch) and in-memory Mobile/Pad file drops.
pub fn tick_tablet_gestures(app: &mut WordApp, ctx: &egui::Context) {
    app.tablet_gestures.set_mode_pref(app.movavi_ui.tablet_mode);
    let actions = ctx.input(|i| app.tablet_gestures.ingest_egui_events(&i.events, i.time));
    let want_touch = app.tablet_gestures.is_touch_mode_active();
    if want_touch != app.movavi_ui.touch_style_applied {
        if want_touch {
            let dark = ctx.global_style().visuals.dark_mode;
            apply_touch_style(ctx, app.tablet_gestures.form_factor(), dark);
        } else {
            app.applied_theme = None;
            app.styled = false;
        }
        app.movavi_ui.touch_style_applied = want_touch;
    }

    for act in actions {
        match act {
            TabletGestureAction::Undo => {
                let _ = app.run("edit.undo", json!({}));
            }
            TabletGestureAction::Redo => {
                let _ = app.run("edit.redo", json!({}));
            }
            TabletGestureAction::PinchZoom { factor, .. } => {
                let cmd = if factor >= 1.0 { "view.zoomIn" } else { "view.zoomOut" };
                let _ = app.run(cmd, json!({}));
            }
            TabletGestureAction::TwoFingerPan { .. } => {}
            TabletGestureAction::LongPress { .. } => {
                app.movavi_ui.open = true;
            }
            TabletGestureAction::ThreeFingerSwipe { dir, .. } => {
                if app.movavi_ui.open {
                    cycle_tab(&mut app.movavi_ui.active_tab, 2, dir);
                }
            }
        }
    }

    claim_mobile_pdfchef_drops(app, ctx);
}

fn claim_mobile_pdfchef_drops(app: &mut WordApp, ctx: &egui::Context) {
    let claimed: Vec<(String, Vec<u8>)> = ctx.input_mut(|i| {
        let mut out = Vec::new();
        let mut keep = Vec::with_capacity(i.raw.dropped_files.len());
        for f in i.raw.dropped_files.drain(..) {
            let name = f.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let lower = if name.is_empty() { f.path().to_string_lossy().to_ascii_lowercase() } else { name.to_ascii_lowercase() };
            let is_pdf_or_md = lower.ends_with(".pdf") || lower.ends_with(".md") || lower.ends_with(".markdown");
            if !f.path().exists()
                && is_pdf_or_md
                && let Ok(bytes) = f.bytes()
                && !bytes.is_empty()
            {
                let disp = if name.is_empty() { "dropped.pdf".to_string() } else { name };
                out.push((disp, bytes));
            } else {
                keep.push(f);
            }
        }
        i.raw.dropped_files = keep;
        out
    });

    for (file_name, bytes) in claimed {
        let lower = file_name.to_ascii_lowercase();
        let res = if lower.ends_with(".pdf") {
            let b64 = encode_base64(&bytes);
            app.execute("pdfchef.importReflow", json!({ "data": b64, "title": file_name }))
        } else {
            let md = String::from_utf8_lossy(&bytes).into_owned();
            app.execute("pdfchef.importReflow", json!({ "markdown": md, "title": file_name }))
        };
        match res {
            Ok(v) => {
                app.movavi_ui.status = format!(
                    "Reflowed `{}` ({} words, {} paragraphs)",
                    file_name,
                    v["words"].as_u64().unwrap_or(0),
                    v["paragraphs"].as_u64().unwrap_or(0),
                );
                app.movavi_ui.open = true;
                app.movavi_ui.active_tab = 0;
            }
            Err(e) => app.movavi_ui.status = e,
        }
    }
}

/// Draws the responsive **PDFChef & Touch Studio** floating/sheet window in WordCraft.
pub fn show_studio(app: &mut WordApp, ctx: &egui::Context) {
    let mut open = app.movavi_ui.open;
    if !open {
        return;
    }
    let layout = app.tablet_gestures.responsive_layout(ctx.content_rect().size());
    let win = configure_studio_window(
        egui::Window::new("PDFChef & Touch Studio").id(egui::Id::unique("wordcraft_movavi_studio")),
        ctx,
        &app.tablet_gestures,
        520.0,
    );
    win.open(&mut open).show(ctx, |ui| {
        let bar = touch_quick_bar(ui, &mut app.tablet_gestures, &mut app.movavi_ui.tablet_mode);
        if bar.undo {
            let _ = app.run("edit.undo", json!({}));
        } else if bar.redo {
            let _ = app.run("edit.redo", json!({}));
        }
        ui.separator();

        touch_tab_strip(
            ui,
            &mut app.movavi_ui.active_tab,
            &["PDFChef Reflow & Convert", "Mobile & Pad Touch UX"],
            app.tablet_gestures.is_touch_mode_active(),
        );
        ui.separator();

        egui::ScrollArea::vertical().id_salt("wc_movavi_body").auto_shrink([false, true]).show(ui, |ui| match app.movavi_ui.active_tab {
            0 => draw_reflow_tab(app, ui),
            _ => draw_touch_tab(app, ui, layout),
        });

        if !app.movavi_ui.status.is_empty() {
            ui.separator();
            ui.label(RichText::new(&app.movavi_ui.status).small());
        }
    });
    app.movavi_ui.open = open;
}

fn draw_reflow_tab(app: &mut WordApp, ui: &mut egui::Ui) {
    ui.label(RichText::new("PDFChef by Movavi <-> WordCraft Bidirectional Reflow").strong());
    egui::Grid::new("wc_pdfchef_meta").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        ui.label("Document Title:");
        ui.text_edit_singleline(&mut app.movavi_ui.title);
        ui.end_row();
        ui.label("Author:");
        ui.text_edit_singleline(&mut app.movavi_ui.author);
        ui.end_row();
        ui.label("Keywords:");
        ui.text_edit_singleline(&mut app.movavi_ui.keywords);
        ui.end_row();
    });
    ui.add_space(4.0);
    ui.label("Markdown / PDFChef Draft:");
    ui.add(egui::TextEdit::multiline(&mut app.movavi_ui.markdown_draft).desired_rows(4));
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(RichText::new("Import Draft via PDFChef Reflow").strong()).clicked() {
            let res = app.execute(
                "pdfchef.importReflow",
                json!({
                    "markdown": app.movavi_ui.markdown_draft.clone(),
                    "title": app.movavi_ui.title.clone(),
                    "author": app.movavi_ui.author.clone(),
                    "keywords": app.movavi_ui.keywords.clone(),
                }),
            );
            app.movavi_ui.status = match res {
                Ok(v) => format!(
                    "Imported `{}` ({} words, {} paragraphs)",
                    v["title"].as_str().unwrap_or("Document"),
                    v["words"].as_u64().unwrap_or(0),
                    v["paragraphs"].as_u64().unwrap_or(0),
                ),
                Err(e) => e,
            };
        }
        if ui.button("Bazaar Executive Brief Template").clicked() {
            let res = app.execute(
                "pdfchef.importReflow",
                json!({
                    "markdown": "# Executive Brief (Movavi Bazaar Pack)\n\n## Key Highlights\n\n- 100% Pad Desktop Parity (iPadOS & Galaxy Tab)\n- Zero-JIT W^X Plug-in Security\n- Instant PDF <-> DOCX Reflow",
                    "title": "Movavi Bazaar Executive Brief",
                    "author": app.movavi_ui.author.clone(),
                    "keywords": "bazaar, executive, pdfchef",
                }),
            );
            app.movavi_ui.status = match res {
                Ok(v) => format!("Loaded Bazaar Executive Brief ({} words)", v["words"].as_u64().unwrap_or(0)),
                Err(e) => e,
            };
        }
    });
    ui.separator();
    ui.label(RichText::new("1-Tap PDFChef Multi-Format Export").strong());
    ui.horizontal_wrapped(|ui| {
        for (fmt, label) in [("pdf", "Convert to PDF"), ("docx", "Convert to DOCX"), ("md", "Convert to Markdown"), ("txt", "Convert to Plain Text")] {
            if ui.button(label).clicked() {
                match app.execute("pdfchef.convertDocument", json!({ "format": fmt })) {
                    Ok(v) => {
                        app.movavi_ui.status = format!(
                            "Exported {} ({} bytes, {} words)",
                            v["format"].as_str().unwrap_or(fmt).to_ascii_uppercase(),
                            v["bytes"].as_u64().unwrap_or(0),
                            v["words"].as_u64().unwrap_or(0),
                        );
                    }
                    Err(e) => app.movavi_ui.status = e,
                }
            }
        }
    });
}

fn draw_touch_tab(app: &mut WordApp, ui: &mut egui::Ui, layout: ResponsiveLayout) {
    ui.label(RichText::new(format!("Active Layout: {}", layout.badge())).strong());
    ui.label("• Pad (iPadOS / Galaxy Tab >= 600pt): 100% Desktop Parity — full Ribbon, Rulers, Navigation/Styles Panes, and 44pt Apple HIG / 48dp Material 3 touch targets.");
    ui.label("• Mobile Compact (< 600pt): Safe-area clamped bottom/center sheet, scrollable pill tabs, and 48pt thumb controls.");
    ui.separator();
    ui.label(RichText::new("Multi-Touch & Stylus Gestures").strong());
    ui.label("• 2-Finger Tap -> Undo (`edit.undo`)   • 3-Finger Tap -> Redo (`edit.redo`)");
    ui.label("• 2-Finger Pinch -> Page Zoom In / Out");
    ui.label("• 1-Finger Long-Press (0.45s) -> Open PDFChef & Touch Studio");
    ui.label("• 3-Finger Horizontal Swipe -> Switch Studio Tabs");
    ui.label(format!(
        "• Stylus Status: {} (280ms Palm Rejection while Apple Pencil / S-Pen is active)",
        if app.tablet_gestures.last_stylus().is_some() { "Active" } else { "Standby" }
    ));
}

fn encode_base64(bytes: &[u8]) -> String {
    const LUT: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(LUT[(b0 >> 2) as usize] as char);
        out.push(LUT[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { LUT[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { LUT[(b2 & 0x3f) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn wordcraft_movavi_studio_renders_on_pad_and_mobile_and_handles_touch_gestures() {
        let mut app = WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), crate::Services::default());
        let toggled = app.execute("ui.movaviStudio", json!({ "open": true, "tab": 0 })).unwrap();
        assert_eq!(toggled["open"], true);
        assert!(app.movavi_ui.open);

        let ctx = egui::Context::default();
        for (size, mode) in [([1024.0_f32, 768.0], TabletModePref::TabletTouch), ([390.0, 844.0], TabletModePref::MobileCompact)] {
            app.movavi_ui.tablet_mode = mode;
            for tab in 0..=1u8 {
                app.movavi_ui.active_tab = tab;
                let out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]))),
                        ..Default::default()
                    },
                    |ui| {
                        let c = ui.ctx().clone();
                        tick_tablet_gestures(&mut app, &c);
                        show_studio(&mut app, &c);
                    },
                );
                out.drop_without_applying_deltas();
            }
        }

        // Verify typing + 2-finger tap Undo + 3-finger tap Redo
        app.run("text.insert", json!({ "text": "Movavi Pad Parity" })).unwrap();
        assert!(app.session.doc.word_count() >= 3);

        let mk_touch = |id: u64, phase: egui::TouchPhase, x: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos: egui::pos2(x, 120.0),
            force: Some(0.5),
        };
        ctx.run_ui(
            egui::RawInput {
                time: Some(1.0),
                events: vec![mk_touch(1, egui::TouchPhase::Start, 100.0), mk_touch(2, egui::TouchPhase::Start, 160.0)],
                ..Default::default()
            },
            |ui| tick_tablet_gestures(&mut app, ui.ctx()),
        )
        .drop_without_applying_deltas();
        ctx.run_ui(
            egui::RawInput {
                time: Some(1.1),
                events: vec![mk_touch(1, egui::TouchPhase::End, 100.0), mk_touch(2, egui::TouchPhase::End, 160.0)],
                ..Default::default()
            },
            |ui| tick_tablet_gestures(&mut app, ui.ctx()),
        )
        .drop_without_applying_deltas();
        assert_eq!(app.session.doc.word_count(), 0, "2-finger tap should undo inserted text");

        ctx.run_ui(
            egui::RawInput {
                time: Some(2.0),
                events: vec![
                    mk_touch(3, egui::TouchPhase::Start, 100.0),
                    mk_touch(4, egui::TouchPhase::Start, 150.0),
                    mk_touch(5, egui::TouchPhase::Start, 200.0),
                ],
                ..Default::default()
            },
            |ui| tick_tablet_gestures(&mut app, ui.ctx()),
        )
        .drop_without_applying_deltas();
        ctx.run_ui(
            egui::RawInput {
                time: Some(2.12),
                events: vec![
                    mk_touch(3, egui::TouchPhase::End, 100.0),
                    mk_touch(4, egui::TouchPhase::End, 150.0),
                    mk_touch(5, egui::TouchPhase::End, 200.0),
                ],
                ..Default::default()
            },
            |ui| tick_tablet_gestures(&mut app, ui.ctx()),
        )
        .drop_without_applying_deltas();
        assert!(app.session.doc.word_count() >= 3, "3-finger tap should redo inserted text");
    }
}
