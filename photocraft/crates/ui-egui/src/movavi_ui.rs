//! Movavi Photo Editor 1-Click Workflows, Before/After `SplitWipePreview`, and Favorites (`★`) UX.
//!
//! All document mutations strictly dispatch through `app.run(...)` (`panel-commands` compliant);
//! comparison split-wipe and favorite-star preferences live on `UiState`.

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, pos2, vec2};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::props_layout::section;
use crate::theme::{ROW_GAP, Tokens};
use crate::{PhotocraftApp, widgets};

/// Movavi-style Before/After vertical split-wipe comparison helper and UI state.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SplitWipePreview {
    /// Whether split-wipe Before/After mode is active in previews.
    pub enabled: bool,
    /// Horizontal normalized divider position (`0.0..=1.0`, default `0.5`).
    pub split_x: f32,
    /// Whether to draw compact `Before` / `After` corner badges when wide enough.
    pub show_labels: bool,
}

impl Default for SplitWipePreview {
    fn default() -> Self {
        Self { enabled: false, split_x: 0.5, show_labels: true }
    }
}

impl SplitWipePreview {
    pub fn new(split_x: f32) -> Self {
        Self { enabled: true, split_x: if split_x.is_finite() { split_x.clamp(0.0, 1.0) } else { 0.5 }, show_labels: true }
    }

    pub fn clamped_split(&self) -> f32 {
        if self.split_x.is_finite() { self.split_x.clamp(0.0, 1.0) } else { 0.5 }
    }

    pub fn set_split(&mut self, split_x: f32) {
        if split_x.is_finite() {
            self.split_x = split_x.clamp(0.0, 1.0);
        }
    }

    /// Screen-space X coordinate of the vertical split divider inside `rect`.
    pub fn divider_x(&self, rect: Rect) -> f32 {
        rect.left() + rect.width().max(0.0) * self.clamped_split()
    }

    /// Splits `dest` screen rectangle into `(before_left_rect, after_right_rect)`.
    pub fn split_rects(&self, dest: Rect) -> (Rect, Rect) {
        let sx = self.divider_x(dest).clamp(dest.left(), dest.right());
        let left = Rect::from_min_max(dest.min, pos2(sx, dest.bottom()));
        let right = Rect::from_min_max(pos2(sx, dest.top()), dest.max);
        (left, right)
    }

    /// Splits `uv` texture coordinates proportionally at `split_x` into `(before_uv, after_uv)`.
    pub fn split_uvs(&self, uv: Rect) -> (Rect, Rect) {
        let t = self.clamped_split();
        let mid_u = uv.left() + (uv.right() - uv.left()) * t;
        let left_uv = Rect::from_min_max(uv.min, pos2(mid_u, uv.bottom()));
        let right_uv = Rect::from_min_max(pos2(mid_u, uv.top()), uv.max);
        (left_uv, right_uv)
    }

    /// Composites two equal-sized `egui::ColorImage` buffers into a Before/After split-wipe preview
    /// with a crisp vertical white divider line.
    pub fn composite_color_images(&self, before: &egui::ColorImage, after: &egui::ColorImage) -> Option<egui::ColorImage> {
        if before.size != after.size {
            return None;
        }
        let [w, h] = before.size;
        if w == 0 || h == 0 || before.pixels.len() != w * h || after.pixels.len() != w * h {
            return None;
        }
        let split_col = ((self.clamped_split() * w as f32).round() as usize).min(w);
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let mut px = if x < split_col { before.pixels[row + x] } else { after.pixels[row + x] };
                if split_col > 0 && split_col < w && x == split_col {
                    px = Color32::WHITE;
                }
                pixels.push(px);
            }
        }
        Some(egui::ColorImage { size: [w, h], source_size: egui::Vec2::new(w as f32, h as f32), pixels })
    }

    /// Paints `before_tex` on the left of `split_x`, `after_tex` on the right of `split_x`, and a
    /// crisp vertical divider line + circular handle inside `clip_rect`.
    pub fn paint_split_textures(&self, painter: &egui::Painter, dest: Rect, uv: Rect, before_tex: egui::TextureId, after_tex: egui::TextureId) {
        let (left_dest, right_dest) = self.split_rects(dest);
        let (left_uv, right_uv) = self.split_uvs(uv);
        if left_dest.width() > 0.0 {
            painter.image(before_tex, left_dest, left_uv, Color32::WHITE);
        }
        if right_dest.width() > 0.0 {
            painter.image(after_tex, right_dest, right_uv, Color32::WHITE);
        }
        let sx = self.divider_x(dest).clamp(dest.left(), dest.right());
        painter.line_segment([pos2(sx, dest.top()), pos2(sx, dest.bottom())], Stroke::new(2.0, Color32::from_black_alpha(120)));
        painter.line_segment([pos2(sx, dest.top()), pos2(sx, dest.bottom())], Stroke::new(1.2, Color32::WHITE));
        let mid: Pos2 = pos2(sx, dest.center().y);
        painter.circle_filled(mid, 7.5, Color32::from_black_alpha(165));
        painter.circle_stroke(mid, 7.5, Stroke::new(1.5, Color32::WHITE));
    }
}

/// Persisted UI state for Movavi 1-Click Quick Workflows, Favorites (`★`), and Split-Wipe comparison.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MovaviUiState {
    pub split_wipe: SplitWipePreview,
    /// Command IDs starred (`★`) by the user in the Quick Enhance & Effects list.
    pub favorites: Vec<String>,
    /// Show only starred (`★`) favorites when `true`.
    pub favorites_only: bool,
    /// Toggle for optional B&W colorization in 1-Click `Restore Old Photo`.
    pub restore_colorize: bool,
    /// Interactive intensity (`0.0..=1.0`) for Magic Enhance & Atmospheric overlays.
    pub effect_intensity: f32,
    /// Active atmospheric preset (`"lightLeaks"`, `"sunRays"`, `"fog"`, `"bokehLights"`, `"filmDust"`).
    pub atmospheric_preset: String,
    /// Movavi Photo Batch: optional max long-edge resize in pixels (`0` = keep original size).
    pub batch_max_edge: u32,
    /// Movavi Photo Batch: optional watermark caption text.
    pub batch_watermark: String,
    /// Movavi Effects Store `.mpack` file path for 1-click LUT / overlay pack import.
    pub mpack_path: String,
    /// Active AI Sky Replacement preset (`"sunset"`, `"goldenHour"`, `"sunnyClouds"`, `"dramaticStorm"`, `"starryNight"`, `"aurora"`).
    pub sky_preset: String,
    /// Active Movavi Frame border preset (`"polaroid"`, `"filmstrip35mm"`, `"vintagePostcard"`, `"cleanMatte"`, `"softVignette"`).
    pub frame_preset: String,
    /// Cross-platform Pad (`iPadOS` / `Galaxy Tab`) & Mobile Phone touch density preference.
    pub tablet_mode: craft_tablet_host::TabletModePref,
    /// Whether the floating Movavi Photo & Plug-in Touch Studio sheet/window is open.
    pub studio_open: bool,
}

impl Default for MovaviUiState {
    fn default() -> Self {
        Self {
            split_wipe: SplitWipePreview::default(),
            favorites: Vec::new(),
            favorites_only: false,
            restore_colorize: false,
            effect_intensity: 0.85,
            atmospheric_preset: "lightLeaks".into(),
            batch_max_edge: 0,
            batch_watermark: String::new(),
            mpack_path: String::new(),
            sky_preset: "sunset".into(),
            frame_preset: "polaroid".into(),
            tablet_mode: craft_tablet_host::TabletModePref::Auto,
            studio_open: false,
        }
    }
}

impl MovaviUiState {
    pub fn is_favorite(&self, cmd_id: &str) -> bool {
        self.favorites.iter().any(|f| f == cmd_id)
    }

    pub fn toggle_favorite(&mut self, cmd_id: &str) -> bool {
        if let Some(pos) = self.favorites.iter().position(|f| f == cmd_id) {
            self.favorites.remove(pos);
            false
        } else {
            self.favorites.push(cmd_id.to_string());
            true
        }
    }
}

pub const MOVAVI_WORKFLOWS: &[(&str, &str)] = &[
    ("photo.magicEnhance", "Magic Enhance"),
    ("photo.restoreOldPhoto", "Restore Old Photo"),
    ("photo.portraitRetouch", "Portrait Retouch & Bokeh"),
    ("photo.beautyRetouch", "Beauty & Makeup Retouch"),
    ("photo.aiSkyReplace", "AI Sky Replacement"),
    ("photo.aiDenoiseSharp", "AI Denoise & Deblur"),
    ("photo.aiBackgroundSwap", "AI Background Swap"),
    ("photo.aiObjectRemove", "AI Object Removal"),
    ("photo.atmosphericEffect", "Atmospheric Effects"),
    ("photo.applyMovaviFrame", "Movavi Photo Frame"),
    ("photo.batchProcess", "Movavi Photo Batch"),
    ("capture.stitchScrolling", "Stitch Scrolling Capture"),
    ("pixelmator.mlSuperResolution", "Pixelmator ML Super-Res (2x)"),
    ("pixelmator.deband", "Pixelmator 16-Bit Deband"),
    ("pixelmator.colorMatch", "Pixelmator OKLab Color Match"),
];

const ATMOSPHERIC_PRESETS: &[(&str, &str)] = &[
    ("lightLeaks", "Light Leaks"),
    ("sunRays", "Sun Rays"),
    ("fog", "Misty Fog"),
    ("bokehLights", "Bokeh Lights"),
    ("filmDust", "Vintage Film Dust"),
];

const SKY_PRESETS: &[(&str, &str)] = &[
    ("sunset", "Sunset"),
    ("goldenHour", "Golden Hour"),
    ("sunnyClouds", "Sunny Clouds"),
    ("dramaticStorm", "Dramatic Storm"),
    ("starryNight", "Starry Night"),
    ("aurora", "Northern Aurora"),
];

const FRAME_PRESETS: &[(&str, &str)] = &[
    ("polaroid", "Polaroid"),
    ("filmstrip35mm", "35mm Filmstrip"),
    ("vintagePostcard", "Vintage Postcard"),
    ("cleanMatte", "Gallery Matte"),
    ("softVignette", "Soft Vignette"),
];

/// Activates a Creator Hub `--workflow <slug>` startup preset (`magic-enhance`, `photo-editor`,
/// `pixelmator-pro`, `restore-old-photo`, `photo-batch`, `scrolling-screenshot`, or `inspect-extensions`) on `PhotocraftApp`.
pub fn apply_launch_workflow(app: &mut PhotocraftApp, slug: &str) {
    match slug.trim() {
        "magic-enhance" | "photo-editor" => {
            app.ui.movavi.split_wipe.enabled = true;
            if !app.ui.movavi.is_favorite("photo.magicEnhance") {
                app.ui.movavi.favorites.push("photo.magicEnhance".into());
            }
            if slug.trim() == "photo-editor" {
                app.ui.movavi.studio_open = true;
            }
            app.ui.status = "Movavi Quick Workflow: Magic Photo Enhance ready".into();
            app.ui.status_error = false;
            if app.session.is_enabled("photo.magicEnhance") {
                let _ = app.run("photo.magicEnhance", json!({ "intensity": app.ui.movavi.effect_intensity }));
            }
        }
        "pixelmator-pro" | "pixelmator" => {
            app.ui.movavi.split_wipe.enabled = true;
            app.ui.movavi.studio_open = true;
            for cmd in ["pixelmator.mlSuperResolution", "pixelmator.deband", "pixelmator.colorMatch"] {
                if !app.ui.movavi.is_favorite(cmd) {
                    app.ui.movavi.favorites.push(cmd.into());
                }
            }
            app.ui.status = "Apple Pixelmator Pro 5: ML Super Resolution, 16-Bit Deband & .pxd Studio ready".into();
            app.ui.status_error = false;
        }
        "restore-old-photo" => {
            app.ui.movavi.split_wipe.enabled = true;
            app.ui.movavi.restore_colorize = true;
            if !app.ui.movavi.is_favorite("photo.restoreOldPhoto") {
                app.ui.movavi.favorites.push("photo.restoreOldPhoto".into());
            }
            app.ui.status = "Movavi Quick Workflow: Restore Old Photo ready".into();
            app.ui.status_error = false;
            if app.session.is_enabled("photo.restoreOldPhoto") {
                let _ = app.run("photo.restoreOldPhoto", json!({ "colorize": true }));
            }
        }
        "photo-batch" => {
            if !app.ui.movavi.is_favorite("photo.batchProcess") {
                app.ui.movavi.favorites.push("photo.batchProcess".into());
            }
            app.ui.status = "Movavi Quick Workflow: Photo Batch Processor ready".into();
            app.ui.status_error = false;
            if !app.session.documents().is_empty() {
                let _ = app.run("photo.batchProcess", json!({ "magicEnhance": true }));
            }
        }
        "scrolling-screenshot" => {
            if !app.ui.movavi.is_favorite("capture.stitchScrolling") {
                app.ui.movavi.favorites.push("capture.stitchScrolling".into());
            }
            app.ui.status = "Movavi Quick Workflow: Scrolling Screenshot Stitcher ready".into();
            app.ui.status_error = false;
            if app.session.is_enabled("capture.stitchScrolling") && app.session.documents().len() >= 2 {
                let _ = app.run("capture.stitchScrolling", json!({ "useOpenDocuments": true }));
            }
        }
        "inspect-extensions" | "movavi-mpack" => {
            app.ui.status = "Movavi Photo Pack (.mpack) & .8bf/.8bi Plug-in Studio ready".into();
            app.ui.status_error = false;
        }
        other => {
            log::warn!("unknown PhotoCraft workflow `{other}`");
        }
    }
}

/// Properties panel section for Movavi 1-Click Enhance, Favorites (`★`), Before/After Split-Wipe,
/// Photo Batch options, and `.mpack` LUT/Overlay Pack Import.
pub fn properties_section(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    if !section(ui, "movavi-quick-enhance", tl!("Movavi Quick Enhance")) {
        return;
    }
    let t = Tokens::get(ui.ctx());

    // Before / After Split-Wipe toggle + split slider
    ui.horizontal(|ui| {
        let _ = widgets::checkbox(ui, &mut app.ui.movavi.split_wipe.enabled, tl!("Before / After Split"));
        let fav_filter_label = if app.ui.movavi.favorites_only { "★ Favorites" } else { "☆ Favorites" };
        if ui.selectable_label(app.ui.movavi.favorites_only, fav_filter_label).clicked() {
            app.ui.movavi.favorites_only = !app.ui.movavi.favorites_only;
        }
    });

    if app.ui.movavi.split_wipe.enabled {
        let mut pct = app.ui.movavi.split_wipe.clamped_split() * 100.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tl!("Split Wipe")).color(t.text_dim));
            if widgets::value_field(ui, &mut pct, 0.0..=100.0, "%", 72.0).changed() {
                app.ui.movavi.split_wipe.set_split(pct / 100.0);
            }
        });
    }

    let mut intensity_pct = app.ui.movavi.effect_intensity.clamp(0.0, 1.0) * 100.0;
    ui.horizontal(|ui| {
        ui.label(RichText::new(tl!("Intensity")).color(t.text_dim));
        if widgets::value_field(ui, &mut intensity_pct, 0.0..=100.0, "%", 72.0).changed() {
            app.ui.movavi.effect_intensity = (intensity_pct / 100.0).clamp(0.0, 1.0);
        }
    });

    let cur_atm = ATMOSPHERIC_PRESETS
        .iter()
        .find(|&&(id, _)| id == app.ui.movavi.atmospheric_preset)
        .map_or("Light Leaks", |&(_, lbl)| lbl);
    ui.horizontal(|ui| {
        ui.label(RichText::new(tl!("Atmosphere")).color(t.text_dim));
        craft_ui::ComboBox::from_id_salt("movavi-photo-atmosphere").selected_text(cur_atm).width(140.0).show_ui(ui, |ui| {
            for &(id, lbl) in ATMOSPHERIC_PRESETS {
                if ui.selectable_label(app.ui.movavi.atmospheric_preset == id, lbl).clicked() {
                    app.ui.movavi.atmospheric_preset = id.to_string();
                }
            }
        });
    });

    let cur_sky = SKY_PRESETS.iter().find(|&&(id, _)| id == app.ui.movavi.sky_preset).map_or("Sunset", |&(_, lbl)| lbl);
    ui.horizontal(|ui| {
        ui.label(RichText::new(tl!("AI Sky")).color(t.text_dim));
        craft_ui::ComboBox::from_id_salt("movavi-photo-sky").selected_text(cur_sky).width(140.0).show_ui(ui, |ui| {
            for &(id, lbl) in SKY_PRESETS {
                if ui.selectable_label(app.ui.movavi.sky_preset == id, lbl).clicked() {
                    app.ui.movavi.sky_preset = id.to_string();
                }
            }
        });
    });

    let cur_frame = FRAME_PRESETS.iter().find(|&&(id, _)| id == app.ui.movavi.frame_preset).map_or("Polaroid", |&(_, lbl)| lbl);
    ui.horizontal(|ui| {
        ui.label(RichText::new(tl!("Photo Frame")).color(t.text_dim));
        craft_ui::ComboBox::from_id_salt("movavi-photo-frame").selected_text(cur_frame).width(140.0).show_ui(ui, |ui| {
            for &(id, lbl) in FRAME_PRESETS {
                if ui.selectable_label(app.ui.movavi.frame_preset == id, lbl).clicked() {
                    app.ui.movavi.frame_preset = id.to_string();
                }
            }
        });
    });

    let _ = widgets::checkbox(ui, &mut app.ui.movavi.restore_colorize, tl!("Colorize B&W in Old Photo Restore"));
    ui.add_space(4.0);

    let mut pending_cmd: Option<(&'static str, serde_json::Value)> = None;
    for &(cmd, label) in MOVAVI_WORKFLOWS {
        let starred = app.ui.movavi.is_favorite(cmd);
        if app.ui.movavi.favorites_only && !starred {
            continue;
        }
        let enabled = app.session.is_enabled(cmd);
        ui.horizontal(|ui| {
            let star_glyph = if starred { "★" } else { "☆" };
            let star_resp = ui.add(egui::Button::new(RichText::new(star_glyph).color(if starred { t.accent } else { t.text_dim })).min_size(vec2(22.0, 22.0)));
            if star_resp.clicked() {
                app.ui.movavi.toggle_favorite(cmd);
            }
            let avail = ui.available_width().max(80.0);
            if ui.add_enabled_ui(enabled, |ui| widgets::secondary_button(ui, tl!(label), avail).clicked()).inner {
                let params = build_workflow_params(&app.ui.movavi, cmd);
                pending_cmd = Some((cmd, params));
            }
        });
    }

    show_batch_and_mpack_controls(app, ui, &t, &mut pending_cmd);
    let _ = Sense::hover();
    ui.add_space(ROW_GAP);

    if let Some((cmd, params)) = pending_cmd
        && let Err(e) = app.run(cmd, params)
    {
        app.ui.status = e;
        app.ui.status_error = true;
    }
}

fn build_workflow_params(st: &MovaviUiState, cmd: &str) -> serde_json::Value {
    match cmd {
        "photo.magicEnhance" => json!({ "intensity": st.effect_intensity }),
        "photo.restoreOldPhoto" => json!({ "intensity": st.effect_intensity, "colorize": st.restore_colorize }),
        "photo.atmosphericEffect" => json!({ "preset": st.atmospheric_preset, "intensity": st.effect_intensity }),
        "photo.aiSkyReplace" => json!({ "preset": st.sky_preset, "relightForeground": st.effect_intensity }),
        "photo.beautyRetouch" => json!({ "redEyeFix": 0.90, "teethWhiten": st.effect_intensity, "blemishHeal": st.effect_intensity }),
        "photo.aiDenoiseSharp" => json!({ "chromaDenoise": st.effect_intensity, "deblurSharpness": 0.50 }),
        "photo.applyMovaviFrame" => json!({ "preset": st.frame_preset }),
        "photo.batchProcess" => {
            let mut p = json!({ "magicEnhance": true });
            if st.batch_max_edge >= 64 {
                p["maxDimension"] = json!(st.batch_max_edge);
            }
            if !st.batch_watermark.trim().is_empty() {
                p["watermarkText"] = json!(st.batch_watermark.trim());
            }
            p
        }
        "capture.stitchScrolling" => json!({ "useOpenDocuments": true }),
        "pixelmator.mlSuperResolution" => json!({ "scale": 2, "sharpness": st.effect_intensity }),
        "pixelmator.deband" => json!({ "radius": 8, "threshold": 0.025, "dither": 0.85 }),
        "pixelmator.colorMatch" => json!({ "strength": st.effect_intensity, "referenceMeanRgb": [0.62, 0.50, 0.38] }),
        _ => json!({}),
    }
}

fn show_batch_and_mpack_controls(
    app: &mut PhotocraftApp,
    ui: &mut egui::Ui,
    t: &Tokens,
    pending_cmd: &mut Option<(&'static str, serde_json::Value)>,
) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(tl!("Batch Watermark")).color(t.text_dim));
        ui.text_edit_singleline(&mut app.ui.movavi.batch_watermark);
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new(tl!("Batch Max px")).color(t.text_dim));
        ui.add(egui::DragValue::new(&mut app.ui.movavi.batch_max_edge).range(0..=16_384).suffix(" px"));
    });
    ui.horizontal(|ui| {
        ui.text_edit_singleline(&mut app.ui.movavi.mpack_path);
        if ui.button(tl!("Import .mpack")).clicked() {
            let path = app.ui.movavi.mpack_path.trim().to_string();
            if path.is_empty() {
                let hex = craft_tablet_host::encode_hex(&synthesize_photo_bazaar_mpack());
                *pending_cmd = Some(("photo.importMovaviPack", json!({ "hex": hex })));
            } else if path.to_ascii_lowercase().ends_with(".pxd") {
                *pending_cmd = Some(("pixelmator.importPxd", json!({ "path": path })));
            } else {
                *pending_cmd = Some(("photo.importMovaviPack", json!({ "path": path })));
            }
        }
        if ui.button("Export .pxd").clicked() {
            let path = app.ui.movavi.mpack_path.trim().to_string();
            *pending_cmd = Some(("pixelmator.exportPxd", json!({ "outPath": path, "colorProfile": "Display P3" })));
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button("Install Bazaar LUT Pack").clicked() {
            let hex = craft_tablet_host::encode_hex(&synthesize_photo_bazaar_mpack());
            *pending_cmd = Some(("photo.importMovaviPack", json!({ "hex": hex })));
        }
        if ui.button("Load Movavi Plug-in (W^X)").clicked() {
            let pe = synthesize_photo_movavi_pe64();
            let b64 = craft_tablet_host::encode_base64(&pe);
            *pending_cmd = Some(("plugin.install", json!({ "data": b64, "name": "EffectsOgl.dll" })));
        }
        if ui.button("Touch Studio…").clicked() {
            app.ui.movavi.studio_open = true;
        }
    });
    ui.add_space(2.0);
    let bar = craft_tablet_host::touch_quick_bar(ui, &mut app.tablet_gestures, &mut app.ui.movavi.tablet_mode);
    if bar.undo {
        *pending_cmd = Some(("edit.undo", json!({})));
    } else if bar.redo {
        *pending_cmd = Some(("edit.redo", json!({})));
    }
}

/// Synthesizes an offline Movavi Bazaar `.mpack` archive (`config_V4/config.json` + 3D `.cube` LUT)
/// so Mobile, Pad, and Web users can install Movavi LUT packs with 1 tap and zero external files.
pub fn synthesize_photo_bazaar_mpack() -> Vec<u8> {
    let cfg = r#"{"packageId":"com.movavi.bazaar.photo_cinema_2027","title":{"en":"Bazaar Cinema LUT & Overlay Pack","ko":"바자르 시네마 LUT & 오버레이 팩"},"version":"27.1.0","vendor":"ArtCraft Bazaar","hosts":["PhotoCraft","LightCraft"],"categories":{"luts":1}}"#
        .as_bytes();
    let lut = b"TITLE \"Bazaar Teal Gold\"\nLUT_3D_SIZE 2\n0.00 0.04 0.10\n0.95 0.10 0.42\n0.04 0.90 0.84\n0.96 0.88 0.92\n0.04 0.12 0.95\n0.96 0.24 0.98\n0.10 0.94 0.98\n1.00 0.98 1.00\n";
    let entries: &[(&str, &[u8])] = &[("config_V4/config.json", cfg), ("luts/bazaar_teal_gold.cube", lut)];
    let mut out = Vec::new();
    for &(name, data) in entries {
        let nb = name.as_bytes();
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0x0021_u16.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);
    }
    out
}

fn synthesize_photo_movavi_pe64() -> Vec<u8> {
    let mut pe = vec![0_u8; 1024];
    pe[0..2].copy_from_slice(b"MZ");
    pe[0x3C..0x40].copy_from_slice(&0x80_u32.to_le_bytes());
    let pe_off = 0x80_usize;
    pe[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
    pe[pe_off + 4..pe_off + 6].copy_from_slice(&0x8664_u16.to_le_bytes());
    pe[pe_off + 6..pe_off + 8].copy_from_slice(&1_u16.to_le_bytes());
    pe[pe_off + 20..pe_off + 22].copy_from_slice(&240_u16.to_le_bytes());
    pe[pe_off + 22..pe_off + 24].copy_from_slice(&0x2022_u16.to_le_bytes());
    let opt = pe_off + 24;
    pe[opt..opt + 2].copy_from_slice(&0x020B_u16.to_le_bytes());
    pe[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000_u64.to_le_bytes());
    pe[opt + 56..opt + 60].copy_from_slice(&0x2000_u32.to_le_bytes());
    pe[opt + 60..opt + 64].copy_from_slice(&0x200_u32.to_le_bytes());
    pe[opt + 108..opt + 112].copy_from_slice(&16_u32.to_le_bytes());
    let sec = opt + 240;
    pe[sec..sec + 6].copy_from_slice(b".rdata");
    pe[sec + 8..sec + 12].copy_from_slice(&0x200_u32.to_le_bytes());
    pe[sec + 12..sec + 16].copy_from_slice(&0x1000_u32.to_le_bytes());
    pe[sec + 16..sec + 20].copy_from_slice(&0x200_u32.to_le_bytes());
    pe[sec + 20..sec + 24].copy_from_slice(&0x200_u32.to_le_bytes());
    let rtti = b".?AVFilterMagicEnhance@Proc@Movavi@@\0.?AVEffectLightLeak@Ogl@Movavi@@\0";
    pe[0x200..0x200 + rtti.len()].copy_from_slice(rtti);
    pe
}

/// Ingests an in-memory `.pxd`, `.mpack`, or `.craftpkg`/`.dll`/`.8bf`/`.wasm` binary dropped on Mobile/Pad/Web.
pub fn is_package_or_plugin_drop(file_name: &str, bytes: &[u8]) -> bool {
    file_name.to_ascii_lowercase().ends_with(".pxd")
        || matches!(
            craft_tablet_host::classify_mobile_payload(file_name, bytes),
            craft_tablet_host::MobileDroppedPayloadKind::MovaviEffectsPack
                | craft_tablet_host::MobileDroppedPayloadKind::PortablePluginPackage
        )
}

pub fn ingest_mobile_bytes(app: &mut PhotocraftApp, file_name: &str, bytes: &[u8]) -> Result<(), String> {
    if file_name.to_ascii_lowercase().ends_with(".pxd") {
        let b64 = craft_tablet_host::encode_base64(bytes);
        return app.run("pixelmator.importPxd", json!({ "base64": b64 })).map(|_| ());
    }
    match craft_tablet_host::classify_mobile_payload(file_name, bytes) {
        craft_tablet_host::MobileDroppedPayloadKind::MovaviEffectsPack => {
            let hex = craft_tablet_host::encode_hex(bytes);
            app.run("photo.importMovaviPack", json!({ "hex": hex })).map(|_| ())
        }
        craft_tablet_host::MobileDroppedPayloadKind::PortablePluginPackage => {
            let b64 = craft_tablet_host::encode_base64(bytes);
            app.run("plugin.install", json!({ "data": b64, "name": file_name })).map(|_| ())
        }
        other => Err(format!("not a package/plugin payload ({other:?})")),
    }
}

/// Responsive floating **Movavi & Pixelmator Pro Touch Studio** sheet/window (100% full desktop
/// parity on Pad `iPadOS` / `Galaxy Tab`, safe-area touch sheet on Mobile Phone `< 600pt`).
pub fn show_studio(app: &mut PhotocraftApp, ctx: &egui::Context) {
    if !app.ui.movavi.studio_open {
        return;
    }
    let mut open = app.ui.movavi.studio_open;
    let mut pending_cmd: Option<(&'static str, serde_json::Value)> = None;
    let base = egui::Window::new("Movavi & Pixelmator Pro Touch Studio")
        .id(egui::Id::unique("movavi_photo_touch_studio"))
        .open(&mut open);
    craft_tablet_host::configure_studio_window(base, ctx, &app.tablet_gestures, 460.0).show(ctx, |ui| {
        let bar = craft_tablet_host::touch_quick_bar(ui, &mut app.tablet_gestures, &mut app.ui.movavi.tablet_mode);
        if bar.undo {
            pending_cmd = Some(("edit.undo", json!({})));
        } else if bar.redo {
            pending_cmd = Some(("edit.redo", json!({})));
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for &(cmd, label) in MOVAVI_WORKFLOWS {
                if ui.add_enabled(app.session.is_enabled(cmd), egui::Button::new(label)).clicked() {
                    let p = build_workflow_params(&app.ui.movavi, cmd);
                    pending_cmd = Some((cmd, p));
                }
            }
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui.button("Install Bazaar LUT Pack (.mpack)").clicked() {
                let hex = craft_tablet_host::encode_hex(&synthesize_photo_bazaar_mpack());
                pending_cmd = Some(("photo.importMovaviPack", json!({ "hex": hex })));
            }
            if ui.button("Install Movavi EffectsOgl Plug-in").clicked() {
                let b64 = craft_tablet_host::encode_base64(&synthesize_photo_movavi_pe64());
                pending_cmd = Some(("plugin.install", json!({ "data": b64, "name": "EffectsOgl.dll" })));
            }
            if ui.add_enabled(app.session.is_enabled("pixelmator.exportPxd"), egui::Button::new("Export Pixelmator .pxd")).clicked() {
                let path = app.ui.movavi.mpack_path.trim().to_string();
                pending_cmd = Some(("pixelmator.exportPxd", json!({ "outPath": path, "colorProfile": "Display P3" })));
            }
        });
        ui.weak("Touch UX: 2-Finger Tap = Undo · 3-Finger Tap = Redo · Pinch = Zoom · 3-Finger Swipe = Before/After Split · Long-Press = Open Studio");
    });
    app.ui.movavi.studio_open = open;
    if let Some((cmd, params)) = pending_cmd
        && let Err(e) = app.run(cmd, params)
    {
        app.ui.status = e;
        app.ui.status_error = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_wipe_geometry_uvs_color_images_and_favorites_work() {
        let mut ui_state = MovaviUiState::default();
        assert!(!ui_state.split_wipe.enabled);
        assert!((ui_state.split_wipe.clamped_split() - 0.5).abs() < 1e-6);

        ui_state.split_wipe.enabled = true;
        ui_state.split_wipe.set_split(0.25);
        let rect = Rect::from_min_max(pos2(100.0, 50.0), pos2(300.0, 150.0));
        assert!((ui_state.split_wipe.divider_x(rect) - 150.0).abs() < 1e-4);
        let (l_rect, r_rect) = ui_state.split_wipe.split_rects(rect);
        assert!((l_rect.width() - 50.0).abs() < 1e-4);
        assert!((r_rect.width() - 150.0).abs() < 1e-4);

        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let (l_uv, r_uv) = ui_state.split_wipe.split_uvs(uv);
        assert!((l_uv.right() - 0.25).abs() < 1e-5);
        assert!((r_uv.left() - 0.25).abs() < 1e-5);

        let before = egui::ColorImage::filled([20, 10], Color32::from_rgb(20, 30, 40));
        let after = egui::ColorImage::filled([20, 10], Color32::from_rgb(220, 210, 200));
        let comp = ui_state.split_wipe.composite_color_images(&before, &after).expect("composite split image");
        assert_eq!(comp.pixels[2], Color32::from_rgb(20, 30, 40));
        assert_eq!(comp.pixels[5], Color32::WHITE, "divider column");
        assert_eq!(comp.pixels[15], Color32::from_rgb(220, 210, 200));

        // Favorites toggle round-trip
        assert!(ui_state.toggle_favorite("photo.magicEnhance"));
        assert!(ui_state.is_favorite("photo.magicEnhance"));
        assert!(!ui_state.toggle_favorite("photo.magicEnhance"));
        assert!(!ui_state.is_favorite("photo.magicEnhance"));
    }

    #[test]
    fn launch_workflow_presets_enable_split_wipe_and_star_actions() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::services::Services::default());
        apply_launch_workflow(&mut app, "magic-enhance");
        assert!(app.ui.movavi.split_wipe.enabled);
        assert!(app.ui.movavi.is_favorite("photo.magicEnhance"));

        apply_launch_workflow(&mut app, "pixelmator-pro");
        assert!(app.ui.movavi.studio_open);
        assert!(app.ui.movavi.is_favorite("pixelmator.mlSuperResolution"));
        assert!(app.ui.movavi.is_favorite("pixelmator.deband"));

        apply_launch_workflow(&mut app, "restore-old-photo");
        assert!(app.ui.movavi.restore_colorize);
        assert!(app.ui.movavi.is_favorite("photo.restoreOldPhoto"));

        apply_launch_workflow(&mut app, "photo-batch");
        assert!(app.ui.movavi.is_favorite("photo.batchProcess"));

        apply_launch_workflow(&mut app, "scrolling-screenshot");
        assert!(app.ui.movavi.is_favorite("capture.stitchScrolling"));
    }
}
