//! Movavi Photo Manager, Binary Plug-in (`EffectsOgl.dll` / `.craftpkg`), Bazaar `.mpack`, and
//! Cross-Platform **Mobile & Pad Touch Studio** UI for LightCraft (`lightcraft-ui-egui`).
//!
//! Renders 100% full desktop parity on Pad (`iPadOS` / `Samsung Galaxy Tab`) and adapts cleanly
//! as a safe-area-clamped touch sheet on Mobile Phone (`< 600pt`).

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::LightcraftApp;
use crate::state::{ THUMB_SIZE_MAX, THUMB_SIZE_MIN, ViewMode};
use crate::tablet_host::{
    MobileDroppedPayloadKind, TabletGestureAction, TabletModePref, apply_touch_style, classify_mobile_payload, configure_studio_window, cycle_tab,
    encode_hex, touch_quick_bar, touch_tab_strip,
};

/// UI state for LightCraft's Movavi Photo Manager & Plug-in Touch Studio.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MovaviManagerUiState {
    pub studio_open: bool,
    pub studio_tab: u8,
    pub tablet_mode: TabletModePref,
    pub max_hamming_dist: u32,
    pub auto_stack_duplicates: bool,
    pub event_gap_hours: u32,
    pub pack_or_plugin_path: String,
    pub last_summary: String,
}

impl Default for MovaviManagerUiState {
    fn default() -> Self {
        Self {
            studio_open: false,
            studio_tab: 0,
            tablet_mode: TabletModePref::Auto,
            max_hamming_dist: 10,
            auto_stack_duplicates: true,
            event_gap_hours: 6,
            pack_or_plugin_path: String::new(),
            last_summary: String::new(),
        }
    }
}

/// Applies a startup `--workflow <slug>` preset (`photo-manager`, `duplicates`, `places`, `plugins`, `photomator-hdr`).
pub fn apply_launch_workflow(app: &mut LightcraftApp, slug: &str) {
    match slug.trim() {
        "photo-manager" | "duplicates" => {
            app.movavi.studio_open = true;
            app.movavi.studio_tab = 0;
            app.movavi.last_summary = "Movavi Photo Manager: Visual Duplicate Finder & Best-Shot Picker ready".to_string();
        }
        "places" | "events" => {
            app.movavi.studio_open = true;
            app.movavi.studio_tab = 1;
            app.movavi.last_summary = "Movavi Photo Manager: Offline GPS Places & Smart Event Albums ready".to_string();
        }
        "plugins" | "movavi-studio" | "inspect-extensions" => {
            app.movavi.studio_open = true;
            app.movavi.studio_tab = 2;
            app.movavi.last_summary = "Movavi Binary Plug-in (W^X) & Bazaar Pack Studio ready".to_string();
        }
        "photomator-hdr" | "photomator" | "photographic-styles" | "apple-photos" => {
            app.movavi.studio_open = true;
            app.movavi.studio_tab = 3;
            app.movavi.last_summary = "Apple Photomator & Photos: EDR HDR Gain Map, 9 Photographic Styles & .aae ready".to_string();
        }
        _ => {}
    }
}

/// Processes multi-touch & stylus gestures (`2-Finger Undo`, `3-Finger Redo`, `PinchZoom`,
/// `TwoFingerPan`, `LongPress`, `ThreeFingerSwipe`) and applies Pad/Mobile touch hit-target metrics.
pub fn tick_tablet_gestures(app: &mut LightcraftApp, ctx: &egui::Context) {
    app.tablet_gestures.set_mode_pref(app.movavi.tablet_mode);
    let now = ctx.input(|i| i.time);
    let actions = ctx.input(|i| app.tablet_gestures.ingest_egui_events(&i.events, now));
    let want_touch = app.tablet_gestures.is_touch_mode_active();
    if want_touch != app.tablet_touch_applied {
        if want_touch {
            apply_touch_style(ctx, app.tablet_gestures.form_factor(), true);
        } else {
            crate::theme::apply(ctx);
        }
        app.tablet_touch_applied = want_touch;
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
                if matches!(app.ui.view, ViewMode::PhotoGrid | ViewMode::SquareGrid | ViewMode::People) {
                    app.ui.thumb_size = (app.ui.thumb_size * factor).clamp(THUMB_SIZE_MIN, THUMB_SIZE_MAX);
                } else if factor > 1.09 {
                    let _ = app.run("view.zoomIn", json!({}));
                } else if factor < 0.91 {
                    let _ = app.run("view.zoomOut", json!({}));
                }
            }
            TabletGestureAction::TwoFingerPan { delta } => {
                if app.ui.view == ViewMode::Detail {
                    app.ui.pan.0 = (app.ui.pan.0 - delta.x * 0.0015).clamp(0.0, 1.0);
                    app.ui.pan.1 = (app.ui.pan.1 - delta.y * 0.0015).clamp(0.0, 1.0);
                }
            }
            TabletGestureAction::LongPress { .. } => {
                app.movavi.studio_open = true;
            }
            TabletGestureAction::ThreeFingerSwipe { dir, .. } => {
                if app.movavi.studio_open {
                    cycle_tab(&mut app.movavi.studio_tab, 4, dir);
                } else {
                    let _ = app.run("view.beforeAfterSplit", json!({}));
                }
            }
        }
    }
}

/// Ingests an in-memory `.aae`, `.mpack`, or `.craftpkg`/`.dll`/`.8bf`/`.frei0r` binary dropped on Mobile, Pad, or Web.
pub fn ingest_mobile_bytes(app: &mut LightcraftApp, ctx: &egui::Context, file_name: &str, bytes: &[u8]) -> bool {
    if file_name.to_ascii_lowercase().ends_with(".aae") {
        let b64 = crate::tablet_host::encode_base64(bytes);
        match app.run("apple.importAae", json!({ "base64": b64 })) {
            Ok(v) => {
                let style = v["photographicStyle"].as_str().unwrap_or("Standard");
                let msg = format!("Applied Apple Photos `.aae` sidecar (`{style}`)");
                app.movavi.last_summary = msg.clone();
                app.movavi.studio_open = true;
                app.movavi.studio_tab = 3;
                app.toast(ctx, msg);
            }
            Err(e) => app.toast(ctx, e),
        }
        return true;
    }
    match classify_mobile_payload(file_name, bytes) {
        MobileDroppedPayloadKind::PortablePluginPackage => {
            let hex = encode_hex(bytes);
            match app.run("plugin.inspectMovavi", json!({ "hex": hex, "name": file_name })) {
                Ok(v) => {
                    let desc = v["description"].as_str().unwrap_or(file_name);
                    let msg = format!("Loaded W^X Plug-in `{desc}` ({} bytes)", bytes.len());
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
            true
        }
        MobileDroppedPayloadKind::MovaviEffectsPack => {
            let msg = format!("Validated Movavi Pack `{file_name}` ({} bytes, Mobile/Pad LUT & Preset ready)", bytes.len());
            app.movavi.last_summary = msg.clone();
            app.toast(ctx, msg);
            true
        }
        _ => false,
    }
}

/// Renders the responsive 4-tab **Movavi & Photomator HDR Studio** window.
pub fn show_studio(app: &mut LightcraftApp, ctx: &egui::Context) {
    if !app.movavi.studio_open {
        return;
    }
    let mut open = app.movavi.studio_open;
    let base = egui::Window::new("Movavi Photo Manager & Photomator HDR Studio")
        .id(egui::Id::unique("lightcraft_movavi_studio"))
        .open(&mut open);
    configure_studio_window(base, ctx, &app.tablet_gestures, 560.0).show(ctx, |ui| {
        let bar = touch_quick_bar(ui, &mut app.tablet_gestures, &mut app.movavi.tablet_mode);
        if bar.undo {
            let _ = app.run("edit.undo", json!({}));
        }
        if bar.redo {
            let _ = app.run("edit.redo", json!({}));
        }
        let labels = [
            "Duplicates & Best Shot",
            "Places & Smart Events",
            "Plug-ins & Touch",
            "Photomator HDR & .aae",
        ];
        touch_tab_strip(ui, &mut app.movavi.studio_tab, &labels, app.tablet_gestures.is_touch_mode_active());
        ui.separator();

        match app.movavi.studio_tab {
            0 => show_duplicates_tab(app, ctx, ui),
            1 => show_places_events_tab(app, ctx, ui),
            2 => show_plugins_tab(app, ctx, ui),
            _ => show_photomator_hdr_tab(app, ctx, ui),
        }

        if !app.movavi.last_summary.is_empty() {
            ui.add_space(6.0);
            ui.weak(&app.movavi.last_summary);
        }
    });
    app.movavi.studio_open = open;
}

fn show_duplicates_tab(app: &mut LightcraftApp, ctx: &egui::Context, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label("dHash Similarity Threshold:");
        ui.add(egui::Slider::new(&mut app.movavi.max_hamming_dist, 0..=24).suffix(" bits"));
    });
    ui.checkbox(&mut app.movavi.auto_stack_duplicates, "Auto-Stack Duplicate Groups & Flag Sub-Optimal Rejects");
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button("Find Visual Duplicates").clicked() {
            let p = json!({
                "maxHammingDistance": app.movavi.max_hamming_dist,
                "autoStack": app.movavi.auto_stack_duplicates,
                "flagRejects": app.movavi.auto_stack_duplicates,
            });
            match app.run("library.findVisualDuplicates", p) {
                Ok(v) => {
                    let groups = v["duplicateGroupCount"].as_u64().unwrap_or(0);
                    let msg = format!("Found {groups} visual duplicate group(s)");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
        if ui.button("Auto-Pick Sharpest Best Shots").clicked() {
            match app.run("library.autoSelectBestInStacks", json!({ "flagPicks": true })) {
                Ok(v) => {
                    let stacks = v["stacksEvaluated"].as_u64().unwrap_or(0);
                    let msg = format!("Evaluated {stacks} stack(s) via Laplacian sharpness & exposure");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
    });
}

fn show_places_events_tab(app: &mut LightcraftApp, ctx: &egui::Context, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label("Smart Event Time Gap:");
        ui.add(egui::Slider::new(&mut app.movavi.event_gap_hours, 1..=72).suffix(" hours"));
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button("Cluster Photos by GPS Place").clicked() {
            match app.run("library.groupByPlace", json!({ "createAlbums": true })) {
                Ok(v) => {
                    let places = v["placeCount"].as_u64().unwrap_or(0);
                    let msg = format!("Grouped geotagged photos into {places} Place album(s)");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
        if ui.button("Auto-Group Smart Event Albums").clicked() {
            let gap_s = u64::from(app.movavi.event_gap_hours) * 3600;
            match app.run("library.autoGroupEvents", json!({ "gapSeconds": gap_s, "createAlbums": true })) {
                Ok(v) => {
                    let ev = v["eventCount"].as_u64().unwrap_or(0);
                    let msg = format!("Created {ev} Smart Event album(s)");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
    });
}

fn show_plugins_tab(app: &mut LightcraftApp, ctx: &egui::Context, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label("Plug-in / .mpack Path:");
        ui.text_edit_singleline(&mut app.movavi.pack_or_plugin_path);
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button("Inspect Movavi Plug-in (W^X)").clicked() {
            let p_str = app.movavi.pack_or_plugin_path.trim().to_string();
            let params = if p_str.is_empty() { json!({ "sample": "EffectsOgl.dll" }) } else { json!({ "path": p_str }) };
            match app.run("plugin.inspectMovavi", params) {
                Ok(v) => {
                    let desc = v["description"].as_str().unwrap_or("EffectsOgl.dll");
                    let cnt = v["registeredFilters"].as_array().map_or(1, Vec::len);
                    let msg = format!("PluginLoader: `{desc}` — {cnt} filter(s), Zero-JIT W^X verified");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
        if ui.button("Pack Mobile .craftpkg").clicked() {
            let p_str = app.movavi.pack_or_plugin_path.trim().to_string();
            let params = if p_str.is_empty() { json!({ "sample": "EffectsOgl.dll" }) } else { json!({ "path": p_str }) };
            match app.run("plugin.packPortableBundle", params) {
                Ok(v) => {
                    let blen = v["byteLen"].as_u64().unwrap_or(0);
                    let msg = format!("Packed portable Mobile/Pad .craftpkg ({blen} bytes)");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
        if ui.button("Run Movavi Filter Probe").clicked() {
            let rgba = vec![96_u8, 128, 180, 255, 110, 140, 190, 255, 80, 110, 160, 255, 130, 150, 200, 255];
            match app.run("plugin.applyMovavi", json!({ "sample": "EffectsOgl.dll", "width": 2, "height": 2, "rgba8": rgba })) {
                Ok(v) => {
                    let w = v["width"].as_u64().unwrap_or(2);
                    let h = v["height"].as_u64().unwrap_or(2);
                    let msg = format!("Executed Movavi EffectsOgl filter on {w}x{h} RGBA frame (Zero-JIT)");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
    });
    ui.add_space(6.0);
    ui.weak("Touch UX: 2-Finger Tap = Undo · 3-Finger Tap = Redo · Pinch = Grid/Loupe Zoom · 2-Finger Pan = Loupe Pan · 3-Finger Swipe = Cycle Tabs / Prev-Next Photo · Long-Press = Open Studio");
}

fn show_photomator_hdr_tab(app: &mut LightcraftApp, ctx: &egui::Context, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new("Apple Photomator & Apple Photos (.aae Sidecar · Photographic Styles · EDR HDR)").strong());
    ui.horizontal(|ui| {
        ui.label(".aae Sidecar Path:");
        ui.text_edit_singleline(&mut app.movavi.pack_or_plugin_path);
        if ui.button("Import .aae").clicked() {
            let p_str = app.movavi.pack_or_plugin_path.trim().to_string();
            match app.run("apple.importAae", json!({ "path": p_str })) {
                Ok(v) => {
                    let style = v["photographicStyle"].as_str().unwrap_or("Standard");
                    let msg = format!("Imported Apple Photos `.aae` sidecar (`{style}`)");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
        if ui.button("Export .aae").clicked() {
            let p_str = app.movavi.pack_or_plugin_path.trim().to_string();
            let params = if p_str.is_empty() { json!({}) } else { json!({ "outPath": p_str }) };
            match app.run("apple.exportAae", params) {
                Ok(v) => {
                    let blen = v["byteLen"].as_u64().unwrap_or(0);
                    let msg = format!("Exported Apple Photos `.aae` sidecar ({blen} bytes)");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
    });
    ui.separator();
    ui.label(egui::RichText::new("Apple Photographic Styles (Non-Destructive Tone & Undertone)").strong());
    ui.horizontal_wrapped(|ui| {
        for (style_id, label) in [
            ("standard", "Standard"),
            ("rich_contrast", "Rich Contrast"),
            ("vibrant", "Vibrant"),
            ("warm", "Warm"),
            ("cool", "Cool"),
            ("amber", "Amber"),
            ("gold", "Gold"),
            ("rose_gold", "Rose Gold"),
            ("stark_bw", "Stark B&W"),
        ] {
            if ui.button(label).clicked() {
                match app.run("apple.applyPhotographicStyle", json!({ "style": style_id, "intensity": 1.0 })) {
                    Ok(v) => {
                        let applied = v["style"].as_str().unwrap_or(style_id);
                        let msg = format!("Applied Apple Photographic Style `{applied}`");
                        app.movavi.last_summary = msg.clone();
                        app.toast(ctx, msg);
                    }
                    Err(e) => app.toast(ctx, e),
                }
            }
        }
    });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if ui.button(egui::RichText::new("Activate Apple EDR & ISO 21496-1 HDR Gain Map (+3.0 EV)").strong()).clicked() {
            match app.run("apple.computeHdrGainMap", json!({ "headroomStops": 3.0, "enableHdrDevelop": true })) {
                Ok(v) => {
                    let nits = v["peakNits"].as_f64().unwrap_or(1600.0);
                    let msg = format!("Apple EDR HDR Gain Map active (3.0 stops · {nits:.0} nits peak)");
                    app.movavi.last_summary = msg.clone();
                    app.toast(ctx, msg);
                }
                Err(e) => app.toast(ctx, e),
            }
        }
    });
}
