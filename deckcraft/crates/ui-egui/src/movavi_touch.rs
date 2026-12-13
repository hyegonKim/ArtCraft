//! Mobile & Pad Touch UI/UX (`2-finger tap Undo`, `3-finger tap Redo`, `PinchZoom`,
//! `3-finger swipe` slide navigation, `LongPress` -> `Movavi Slideshow Wizard`) for DeckCraft.

use serde_json::json;

use crate::SlideApp;
use crate::dialogs::Dialog;
use crate::tablet_host::{SwipeDirection, TabletGestureAction, TabletModePref, apply_touch_style};

#[derive(Clone, Debug)]
pub struct DeckTouchState {
    pub tablet_mode: TabletModePref,
    pub touch_style_applied: bool,
    pub last_plugin_status: String,
}

impl Default for DeckTouchState {
    fn default() -> Self {
        Self {
            tablet_mode: TabletModePref::Auto,
            touch_style_applied: false,
            last_plugin_status: String::new(),
        }
    }
}

pub fn tick_tablet_gestures(app: &mut SlideApp, ctx: &egui::Context) {
    app.tablet_gestures.set_mode_pref(app.movavi_touch.tablet_mode);
    let actions = ctx.input(|i| app.tablet_gestures.ingest_egui_events(&i.events, i.time));
    let want_touch = app.tablet_gestures.is_touch_mode_active();
    if want_touch != app.movavi_touch.touch_style_applied {
        if want_touch {
            let dark = ctx.global_style().visuals.dark_mode;
            apply_touch_style(ctx, app.tablet_gestures.form_factor(), dark);
        } else {
            app.restyle = true;
        }
        app.movavi_touch.touch_style_applied = want_touch;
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
                if app.session.active().is_some() && app.dialog.is_none() {
                    app.dialog = Some(Dialog::new("movaviSlideshow"));
                }
            }
            TabletGestureAction::ThreeFingerSwipe { dir, .. } => {
                if let Some(doc_state) = app.session.active_mut() {
                    let count = doc_state.doc.slides.len();
                    if count > 0 {
                        let cur = doc_state.selection.slide;
                        let next = match dir {
                            SwipeDirection::Right => cur.saturating_sub(1),
                            SwipeDirection::Left => (cur + 1).min(count - 1),
                        };
                        doc_state.selection.slide = next;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn deckcraft_touch_gestures_and_responsive_movavi_wizard_work_on_pad_and_mobile() {
        let mut app = SlideApp::new(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.dialog = Some(Dialog::new("movaviSlideshow"));

        let ctx = egui::Context::default();
        for (size, mode) in [([1024.0_f32, 768.0], TabletModePref::TabletTouch), ([390.0, 844.0], TabletModePref::MobileCompact)] {
            app.movavi_touch.tablet_mode = mode;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]))),
                    ..Default::default()
                },
                |ui| {
                    let c = ui.ctx().clone();
                    tick_tablet_gestures(&mut app, &c);
                    crate::dialogs::show(&mut app, &c);
                },
            );
            out.textures_delta.clear();
        }
        assert!(app.dialog.is_some());

        // Verify 1-tap Bazaar Slide Pack + 2-finger touch Undo
        app.run("movavi.installBazaarPack", json!({ "packId": "bazaar.wedding_frames" })).unwrap();
        assert_eq!(app.session.doc().unwrap().doc.slides.len(), 2);

        let mk_touch = |id: u64, phase: egui::TouchPhase, x: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos: egui::pos2(x, 120.0),
            force: Some(0.5),
        };
        let _ = ctx.run_ui(
            egui::RawInput {
                time: Some(1.0),
                events: vec![mk_touch(1, egui::TouchPhase::Start, 100.0), mk_touch(2, egui::TouchPhase::Start, 160.0)],
                ..Default::default()
            },
            |ui| tick_tablet_gestures(&mut app, ui.ctx()),
        );
        let _ = ctx.run_ui(
            egui::RawInput {
                time: Some(1.1),
                events: vec![mk_touch(1, egui::TouchPhase::End, 100.0), mk_touch(2, egui::TouchPhase::End, 160.0)],
                ..Default::default()
            },
            |ui| tick_tablet_gestures(&mut app, ui.ctx()),
        );
        assert_eq!(app.session.doc().unwrap().doc.slides.len(), 1, "2-finger tap should undo Bazaar slide pack");
    }
}
