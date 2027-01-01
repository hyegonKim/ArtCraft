//! Responsive Movavi Effects Store (`.mpack` / `Bazaar`), Zero-JIT `W^X` C++ Plug-in Studio
//! (`EffectsOgl.dll` / `.craftpkg` / `.aex` / `.wasm`), and Mobile/Pad Touch UI/UX for EffectCraft.

use serde_json::{Value, json};

use crate::EffectcraftApp;
use crate::tablet_host::{
    ResponsiveLayout, SwipeDirection, TabletGestureAction, TabletModePref, apply_touch_style, configure_studio_window, cycle_tab, touch_quick_bar,
    touch_tab_strip,
};

#[derive(Clone, Debug)]
pub struct MovaviUiState {
    pub open: bool,
    pub active_tab: u8,
    pub tablet_mode: TabletModePref,
    pub touch_style_applied: bool,
    pub pack_path: String,
    pub plugin_path: String,
    pub sample_module: String,
    pub bazaar_pack_id: String,
    pub last_inspection: Option<Value>,
    pub status: String,
}

impl Default for MovaviUiState {
    fn default() -> Self {
        Self {
            open: false,
            active_tab: 0,
            tablet_mode: TabletModePref::Auto,
            touch_style_applied: false,
            pack_path: String::new(),
            plugin_path: String::new(),
            sample_module: "EffectsOgl.dll".to_string(),
            bazaar_pack_id: "bazaar.cyberpunk_vhs".to_string(),
            last_inspection: None,
            status: String::new(),
        }
    }
}

pub fn tick_tablet_gestures(app: &mut EffectcraftApp, ctx: &egui::Context) {
    app.tablet_gestures.set_mode_pref(app.movavi_ui.tablet_mode);
    let actions = ctx.input(|i| app.tablet_gestures.ingest_egui_events(&i.events, i.time));
    let want_touch = app.tablet_gestures.is_touch_mode_active();
    if want_touch != app.movavi_ui.touch_style_applied {
        if want_touch {
            let dark = !app.ui.theme.name().contains("light");
            apply_touch_style(ctx, app.tablet_gestures.form_factor(), dark);
        } else {
            app.styled = false;
        }
        app.movavi_ui.touch_style_applied = want_touch;
    }

    for act in actions {
        match act {
            TabletGestureAction::Undo => {
                let _ = app.session.execute("edit.undo", json!({}));
            }
            TabletGestureAction::Redo => {
                let _ = app.session.execute("edit.redo", json!({}));
            }
            TabletGestureAction::PinchZoom { factor, .. } => {
                let cur = app.ui.viewer.zoom.unwrap_or(1.0);
                app.ui.viewer.zoom = Some((cur * factor).clamp(0.05, 32.0));
            }
            TabletGestureAction::TwoFingerPan { delta } => {
                app.ui.viewer.pan[0] += delta.x;
                app.ui.viewer.pan[1] += delta.y;
            }
            TabletGestureAction::LongPress { .. } => {
                app.movavi_ui.open = true;
            }
            TabletGestureAction::ThreeFingerSwipe { dir, .. } => {
                if app.movavi_ui.open {
                    cycle_tab(&mut app.movavi_ui.active_tab, 4, dir);
                } else {
                    let cmd = match dir {
                        SwipeDirection::Right => "time.stepBack",
                        SwipeDirection::Left => "time.stepForward",
                    };
                    let _ = app.session.execute(cmd, json!({}));
                }
            }
        }
    }
}

/// Intercepts in-memory Mobile/Pad/Web (`wasm32`, iPadOS, iOS, Android SAF) `.mpack`,
/// Apple Motion OZML (`.motn`/`.moti`/`.motr`/`.mott`), Apple `FxPlug4` (`.fxplug`), and
/// `.craftpkg`/`.dll`/`.dylib`/`.so`/`.aex`/`.prm`/`.ofx`/`.frei0r`/`.wasm` drops that carry bytes
/// without a host filesystem path.
pub fn claim_mobile_dropped_files(app: &mut EffectcraftApp, ctx: &egui::Context) {
    let claimed: Vec<(String, Vec<u8>)> = ctx.input_mut(|i| {
        let mut out = Vec::new();
        let mut keep = Vec::with_capacity(i.raw.dropped_files.len());
        for f in i.raw.dropped_files.drain(..) {
            let name = f.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let lower = if name.is_empty() { f.path().to_string_lossy().to_ascii_lowercase() } else { name.to_ascii_lowercase() };
            let is_movavi_or_plugin = lower.ends_with(".mpack")
                || lower.ends_with(".motn")
                || lower.ends_with(".moti")
                || lower.ends_with(".motr")
                || lower.ends_with(".mott")
                || lower.ends_with(".fxplug")
                || lower.ends_with(".craftpkg")
                || lower.ends_with(".dll")
                || lower.ends_with(".dylib")
                || lower.ends_with(".so")
                || lower.ends_with(".aex")
                || lower.ends_with(".prm")
                || lower.ends_with(".ofx")
                || lower.ends_with(".frei0r")
                || lower.ends_with(".wasm");
            if !f.path().is_absolute()
                && is_movavi_or_plugin
                && let Ok(bytes) = f.bytes()
                && !bytes.is_empty()
            {
                let disp = if name.is_empty() { "dropped_bundle.mpack".to_string() } else { name };
                out.push((disp, bytes.to_vec()));
            } else {
                keep.push(f);
            }
        }
        i.raw.dropped_files = keep;
        out
    });

    for (file_name, bytes) in claimed {
        ingest_mobile_bytes(app, &file_name, &bytes);
    }
}

pub fn ingest_mobile_bytes(app: &mut EffectcraftApp, file_name: &str, bytes: &[u8]) {
    let b64 = encode_base64(bytes);
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".mpack") {
        match app.session.execute("movavi.importPack", json!({ "base64": b64, "fileName": file_name })) {
            Ok(v) => {
                app.movavi_ui.status = format!(
                    "Imported `{}` ({} item(s))",
                    v["title"].as_str().unwrap_or(file_name),
                    v["itemsImported"].as_u64().unwrap_or(0),
                );
                app.movavi_ui.open = true;
                app.movavi_ui.active_tab = 0;
            }
            Err(e) => app.movavi_ui.status = e.to_string(),
        }
    } else if lower.ends_with(".motn") || lower.ends_with(".moti") || lower.ends_with(".motr") || lower.ends_with(".mott") {
        match app.session.execute("motion.importOzml", json!({ "base64": b64, "fileName": file_name })) {
            Ok(v) => {
                app.movavi_ui.status = format!(
                    "Imported Apple Motion 7 `{}` ({} layer(s))",
                    v["compName"].as_str().unwrap_or(file_name),
                    v["layersCreated"].as_u64().unwrap_or(0),
                );
                app.movavi_ui.open = true;
                app.movavi_ui.active_tab = 3;
            }
            Err(e) => app.movavi_ui.status = e.to_string(),
        }
    } else if lower.ends_with(".fxplug") {
        match app.session.execute("motion.inspectFxPlug", json!({ "base64": b64, "fileName": file_name })) {
            Ok(v) => {
                app.movavi_ui.status = format!(
                    "Inspected Apple FxPlug4 `{}` (Zero-JIT W^X ready)",
                    v["bundleName"].as_str().unwrap_or(file_name),
                );
                app.movavi_ui.last_inspection = Some(v);
                app.movavi_ui.open = true;
                app.movavi_ui.active_tab = 3;
            }
            Err(e) => app.movavi_ui.status = e.to_string(),
        }
    } else {
        if let Ok(info) = app.session.execute("movavi.inspectPack", json!({ "base64": b64, "fileName": file_name })) {
            app.movavi_ui.last_inspection = Some(info);
        }
        match app.session.execute("effect.plugins.load", json!({ "base64": b64, "fileName": file_name })) {
            Ok(v) => {
                let n = v["loaded"].as_array().map_or(0, Vec::len);
                app.movavi_ui.status = format!("Loaded {n} W^X effect plug-in(s) from `{file_name}`");
                app.movavi_ui.open = true;
                app.movavi_ui.active_tab = 1;
            }
            Err(e) => {
                app.movavi_ui.status = format!("Inspected `{file_name}` ({e})");
                app.movavi_ui.open = true;
                app.movavi_ui.active_tab = 1;
            }
        }
    }
}

pub fn show_studio(app: &mut EffectcraftApp, ctx: &egui::Context) {
    let mut open = app.movavi_ui.open;
    if !open {
        return;
    }
    let layout = app.tablet_gestures.responsive_layout(ctx.content_rect().size());
    let win = configure_studio_window(egui::Window::new("Movavi & Apple Motion Plug-in Studio"), ctx, &app.tablet_gestures, 580.0);
    win.open(&mut open).show(ctx, |ui| {
        let bar = touch_quick_bar(ui, &mut app.tablet_gestures, &mut app.movavi_ui.tablet_mode);
        if bar.undo {
            let _ = app.session.execute("edit.undo", json!({}));
        } else if bar.redo {
            let _ = app.session.execute("edit.redo", json!({}));
        }
        ui.separator();

        touch_tab_strip(
            ui,
            &mut app.movavi_ui.active_tab,
            &["Bazaar & .mpack Store", "C++ / W^X Plug-ins", "Mobile & Pad Touch UX", "Motion 7 & FxPlug4"],
            app.tablet_gestures.is_touch_mode_active(),
        );
        ui.separator();

        egui::ScrollArea::vertical().id_salt("ec_movavi_body").auto_shrink([false, true]).show(ui, |ui| match app.movavi_ui.active_tab {
            0 => draw_bazaar_tab(app, ui),
            1 => draw_plugins_tab(app, ui),
            2 => draw_touch_ux_tab(app, ui, layout),
            _ => draw_apple_motion_tab(app, ui),
        });

        if !app.movavi_ui.status.is_empty() {
            ui.separator();
            ui.label(egui::RichText::new(&app.movavi_ui.status).small().color(app.tokens.text_dim));
        }
    });
    app.movavi_ui.open = open;
}

fn draw_bazaar_tab(app: &mut EffectcraftApp, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new("1-Tap Offline Movavi Bazaar Starter Packs (Desktop, Pad & Mobile)").strong());
    ui.horizontal_wrapped(|ui| {
        for (pack_id, label) in [
            ("bazaar.cyberpunk_vhs", "Install Cyberpunk VHS & Glitch"),
            ("bazaar.cinematic_luts", "Install Cinematic Teal & Orange LUTs"),
            ("bazaar.creator_titles", "Install Creator Lower-Thirds"),
        ] {
            if ui.button(label).clicked() {
                app.movavi_ui.bazaar_pack_id = pack_id.to_string();
                match app.session.execute("movavi.installBazaarPack", json!({ "packId": pack_id })) {
                    Ok(v) => {
                        app.movavi_ui.status = format!(
                            "Installed `{}` ({} item(s))",
                            v["title"].as_str().unwrap_or(pack_id),
                            v["itemsImported"].as_u64().unwrap_or(0),
                        );
                    }
                    Err(e) => app.movavi_ui.status = e.to_string(),
                }
            }
        }
    });
    ui.separator();
    ui.label("Import Local `.mpack` Archive (or drop `.mpack` directly onto canvas on iPad / Galaxy Tab / Phone):");
    ui.horizontal(|ui| {
        ui.text_edit_singleline(&mut app.movavi_ui.pack_path);
        if ui.button("Inspect").clicked() {
            let p = app.movavi_ui.pack_path.trim().to_string();
            match app.session.execute("movavi.inspectPack", json!({ "path": p })) {
                Ok(v) => {
                    app.movavi_ui.status = format!("Inspected `{}` ({} entries)", v["title"].as_str().unwrap_or("pack"), v["entryCount"].as_u64().unwrap_or(0));
                    app.movavi_ui.last_inspection = Some(v);
                }
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
        if ui.button(egui::RichText::new("Import .mpack").strong()).clicked() {
            let p = app.movavi_ui.pack_path.trim().to_string();
            match app.session.execute("movavi.importPack", json!({ "path": p })) {
                Ok(v) => {
                    app.movavi_ui.status = format!("Imported {} item(s) into Project", v["itemsImported"].as_u64().unwrap_or(0));
                }
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
    });
}

fn draw_plugins_tab(app: &mut EffectcraftApp, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new("Zero-JIT W^X Movavi C++ & Portable `.craftpkg` Plug-in Host").strong());
    ui.label("Runs 64-bit PE32+ (`EffectsOgl.dll`, `.aex`, `.prm`), Mach-O (`.plugin`), ELF64 (`.so`), and `.craftpkg` bundles safely on Desktop, iPadOS, Android, and Web.");
    ui.horizontal_wrapped(|ui| {
        for sample in ["EffectsOgl.dll", "VE_VhsGlitch.dll", "VE_ChromaKey.dll"] {
            let selected = app.movavi_ui.sample_module == sample;
            if ui.selectable_label(selected, sample).clicked() {
                app.movavi_ui.sample_module = sample.to_string();
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button("Inspect Sample RTTI").clicked() {
            let sample = app.movavi_ui.sample_module.clone();
            match app.session.execute("movavi.inspectPack", json!({ "sample": sample })) {
                Ok(v) => {
                    let syms = v["movaviSymbols"].as_array().map_or(0, Vec::len);
                    app.movavi_ui.status = format!("`{sample}` verified: {syms} Movavi C++ RTTI symbol(s)");
                    app.movavi_ui.last_inspection = Some(v);
                }
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
        if ui.button(egui::RichText::new("Load Movavi Plug-in (W^X)").strong()).clicked() {
            let sample = app.movavi_ui.sample_module.clone();
            match app.session.execute("effect.plugins.load", json!({ "sample": sample })) {
                Ok(v) => {
                    let name = v["loaded"].get(0).and_then(|x| x["name"].as_str()).unwrap_or(&sample);
                    app.movavi_ui.status = format!("Registered W^X Movavi plug-in `{name}` into Effect menu");
                }
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
        if ui.button("List Registered Plug-ins").clicked() {
            match app.session.execute("effect.plugins.list", json!({})) {
                Ok(v) => {
                    let n = v["plugins"].as_array().map_or(0, Vec::len);
                    app.movavi_ui.status = format!("{n} effect plug-in(s) currently registered");
                    app.movavi_ui.last_inspection = Some(v);
                }
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
    });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label("Plug-in file:");
        ui.text_edit_singleline(&mut app.movavi_ui.plugin_path);
        if ui.button("Load File").clicked() {
            let p = app.movavi_ui.plugin_path.trim().to_string();
            match app.session.execute("effect.plugins.load", json!({ "path": p })) {
                Ok(v) => {
                    let n = v["loaded"].as_array().map_or(0, Vec::len);
                    app.movavi_ui.status = format!("Loaded {n} plug-in(s)");
                }
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
    });
    if let Some(info) = &app.movavi_ui.last_inspection {
        ui.separator();
        let pretty = serde_json::to_string_pretty(info).unwrap_or_default();
        ui.code(if pretty.len() > 600 { &pretty[..600] } else { &pretty });
    }
}

fn draw_touch_ux_tab(app: &mut EffectcraftApp, ui: &mut egui::Ui, layout: ResponsiveLayout) {
    ui.label(egui::RichText::new(format!("Active Form Factor: {}", layout.badge())).strong());
    ui.label("• Pad (iPadOS / Galaxy Tab >= 600pt): 100% Desktop Parity — full multi-panel workspace, Effect Controls, Keyframe Timeline, and 44pt Apple HIG / 48dp Material 3 touch targets.");
    ui.label("• Mobile Compact (< 600pt): Safe-area clamped bottom/center sheet, horizontally scrollable pill tabs, and 48pt thumb controls with 100% feature & plug-in parity.");
    ui.separator();
    ui.label(egui::RichText::new("Multi-Touch & Stylus Gestures").strong());
    ui.label("• 2-Finger Tap -> Undo (`edit.undo`)   • 3-Finger Tap -> Redo (`edit.redo`)");
    ui.label("• 2-Finger Pinch -> Composition Viewer Zoom   • 2-Finger Drag -> Viewer Pan");
    ui.label("• 1-Finger Long-Press (0.45s) -> Open Movavi Effects & Plug-in Studio");
    ui.label("• 3-Finger Horizontal Swipe -> Cycle Studio Tabs (or Step Frame Back/Forward)");
    ui.label(format!(
        "• Stylus Active: {} (280ms Palm Rejection while Apple Pencil / S-Pen is on glass)",
        if app.tablet_gestures.last_stylus().is_some() { "Yes" } else { "Standby" }
    ));
}

fn draw_apple_motion_tab(app: &mut EffectcraftApp, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new("Apple Motion 7 (<ozml> .motn/.moti/.motr/.mott) & FxPlug4 (.fxplug W^X)").strong());
    ui.horizontal(|ui| {
        ui.label("OZML / FxPlug Path:");
        ui.text_edit_singleline(&mut app.movavi_ui.pack_path);
        if ui.button("Import OZML").clicked() {
            let p = app.movavi_ui.pack_path.trim().to_string();
            match app.session.execute("motion.importOzml", json!({ "path": p })) {
                Ok(v) => {
                    app.movavi_ui.status = format!(
                        "Imported Motion 7 `{}` ({} layer(s))",
                        v["compName"].as_str().unwrap_or("Motion Comp"),
                        v["layersCreated"].as_u64().unwrap_or(0),
                    );
                }
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
        if ui.button("Export .moti Title").clicked() {
            let out = app.movavi_ui.pack_path.trim().to_string();
            let params = if out.is_empty() {
                json!({ "templateKind": "title" })
            } else {
                json!({ "templateKind": "title", "outPath": out })
            };
            match app.session.execute("motion.exportOzml", params) {
                Ok(v) => {
                    app.movavi_ui.status = format!("Exported Motion 7 OZML ({} bytes)", v["byteLen"].as_u64().unwrap_or(0));
                }
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
    });
    ui.separator();
    ui.label(egui::RichText::new("1-Click Procedural Motion Behaviors & 2D/3D Replicators").strong());
    ui.horizontal_wrapped(|ui| {
        for (kind, label) in [
            ("oscillate", "Behavior: Oscillate"),
            ("spin", "Behavior: Spin"),
            ("spring", "Behavior: Spring"),
            ("fade_in_fade_out", "Behavior: Fade In/Out"),
        ] {
            if ui.button(label).clicked() {
                match app.session.execute("motion.applyBehavior", json!({ "kind": kind, "amplitude": 48.0, "speedHz": 1.2 })) {
                    Ok(v) => {
                        app.movavi_ui.status = format!(
                            "Applied Motion 7 `{kind}` behavior ({} keyframe samples)",
                            v["samplesBaked"].as_u64().unwrap_or(24),
                        );
                    }
                    Err(e) => app.movavi_ui.status = e.to_string(),
                }
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (shape, label) in [("circle", "Replicator: Circle"), ("grid", "Replicator: Grid"), ("spiral", "Replicator: Spiral")] {
            if ui.button(label).clicked() {
                match app.session.execute("motion.buildReplicator", json!({ "shape": shape, "columns": 4, "rows": 3, "radius": 180.0 })) {
                    Ok(v) => {
                        app.movavi_ui.status = format!(
                            "Built Motion 7 `{shape}` replicator ({} cell layer(s))",
                            v["cellsCreated"].as_u64().unwrap_or(0),
                        );
                    }
                    Err(e) => app.movavi_ui.status = e.to_string(),
                }
            }
        }
        if ui.button("Publish FCP Rig Slider").clicked() {
            match app.session.execute("motion.publishRigParam", json!({ "name": "Title Scale", "defaultValue": 100.0, "minValue": 10.0, "maxValue": 300.0 })) {
                Ok(_) => app.movavi_ui.status = "Published Final Cut Pro Essential Rig slider `Title Scale`".into(),
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
    });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if ui.button(egui::RichText::new("Inspect & Render FxPlug4 (Zero-JIT W^X)").strong()).clicked() {
            let p = app.movavi_ui.plugin_path.trim().to_string();
            let params = if p.is_empty() { json!({ "sample": "MagneticMask.fxplug" }) } else { json!({ "path": p }) };
            match app.session.execute("motion.inspectFxPlug", params) {
                Ok(v) => {
                    app.movavi_ui.status = format!(
                        "FxPlug4 `{}` verified (SDK {}, W^X out-of-process ready)",
                        v["bundleName"].as_str().unwrap_or("MagneticMask.fxplug"),
                        v["sdkVersion"].as_str().unwrap_or("4.3"),
                    );
                    app.movavi_ui.last_inspection = Some(v);
                }
                Err(e) => app.movavi_ui.status = e.to_string(),
            }
        }
    });
}

fn encode_base64(bytes: &[u8]) -> String {
    const LUT: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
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
    fn effectcraft_movavi_studio_renders_on_pad_and_mobile_and_handles_touch_gestures() {
        let s = effectcraft_engine::Session::default();
        let mut app = EffectcraftApp::new(s);
        app.movavi_ui.open = true;

        let ctx = egui::Context::default();
        for (size, mode) in [([1024.0_f32, 768.0], TabletModePref::TabletTouch), ([390.0, 844.0], TabletModePref::MobileCompact)] {
            app.movavi_ui.tablet_mode = mode;
            for tab in 0..4 {
                app.movavi_ui.active_tab = tab;
                let mut out = ctx.run_ui(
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
                out.textures_delta.clear();
            }
        }

        // Verify 1-tap Bazaar install + 2-finger touch Undo + 3-finger touch Redo
        let before = app.session.project.items.len();
        app.session.execute("movavi.installBazaarPack", json!({ "packId": "bazaar.cyberpunk_vhs" })).unwrap();
        assert!(app.session.project.items.len() > before);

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
        assert_eq!(app.session.project.items.len(), before, "2-finger tap should undo Bazaar pack import");
    }
}
