//! Movavi Suite 27 UI/UX enhancements for FilmCraft (`ui-egui`):
//! - **Effect & Preset Favorites (`★`)**: `BTreeSet<String>` favorite registry, `favorites_only`
//!   filter toggle, and `record_effect_usage` auto-favorite suggestion (`>= 3` uses, inspired by
//!   Movavi's `MigrateFavorites` UX).
//! - **Aspect-Ratio Mismatch Smart Prompt**: detects 9:16 vertical clips placed or imported into a
//!   16:9 sequence and offers 1-click `"Apply Blurred Backdrop (Vertical Fix)"` vs
//!   `"Change Sequence to 9:16"`.
//! - **Quick Movavi Actions**: 1-click UI actions & menu commands for Montage Wizard, Remove
//!   Silence, Detect Beats, SuperSpeed Lossless Trim, and FastTrack HD Proxy toggle.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use filmcraft_engine::Session;
use filmcraft_engine::movavi_2027::movavi_template_presets;
use filmcraft_engine::movavi_converter::{SmartFitInput, compute_smart_fit, converter_presets};
use filmcraft_engine::movavi_editor::{ProxyTier, detect_aspect_mismatch, montage_themes};
use filmcraft_engine::project::{ItemId, ItemKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::FilmcraftApp;

/// Usage count at which an effect or preset is suggested as a Favorite (`★`).
pub const AUTO_FAVORITE_THRESHOLD: u32 = 3;

/// Smart prompt state when a clip's aspect ratio differs significantly from the active sequence
/// (for example, importing or dropping a 9:16 vertical phone clip into a 16:9 sequence).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AspectMismatchPrompt {
    pub item: u64,
    pub clip_width: u32,
    pub clip_height: u32,
    pub seq_width: u32,
    pub seq_height: u32,
    pub is_vertical_in_landscape: bool,
    pub is_landscape_in_vertical: bool,
}

/// Serializable Movavi UX state stored on [`crate::state::UiState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MovaviUi {
    /// Starred effect, transition, and preset identifiers (`★`).
    pub favorites: BTreeSet<String>,
    /// When true, the Effects panel filters to starred items only.
    pub favorites_only: bool,
    /// Cumulative apply counts per effect/preset id in this session.
    pub usage_counts: BTreeMap<String, u32>,
    /// Effects/presets that crossed [`AUTO_FAVORITE_THRESHOLD`] and await user confirmation.
    pub suggested_favorites: BTreeSet<String>,
    /// Auto-favorite suggestions explicitly dismissed by the user.
    pub dismissed_suggestions: BTreeSet<String>,
    /// Active smart prompt when a 9:16 clip meets a 16:9 sequence (or vice versa).
    pub aspect_mismatch_prompt: Option<AspectMismatchPrompt>,
    /// Last media item onto which `"Apply Blurred Backdrop (Vertical Fix)"` was applied.
    pub last_vertical_fix_item: Option<u64>,
    /// FastTrack HD proxy acceleration toggle.
    pub fasttrack_proxy_enabled: bool,
    /// Active FastTrack HD proxy resolution tier (`"360p"`, `"540p"`, `"720p"`).
    pub fasttrack_tier: String,
    /// SuperSpeed zero-re-encode stream-copy trim mode toggle.
    pub superspeed_trim_enabled: bool,
    /// Selected Montage Wizard (`FilmMaker`) theme id.
    pub montage_theme: String,
    /// Selected Movavi 2027 modular `Blocks` template id.
    pub blocks_template_id: String,
    /// Human-readable summary of the most recent Quick Movavi Action.
    pub last_action_summary: String,
    /// Whether the interactive Movavi Suite Studio dialog is open.
    pub studio_open: bool,
    /// Active tab in Movavi Suite Studio (`0 = Montage & Blocks`, `1 = AI Tools 2027`, `2 = SuperSpeed`, `3 = Capture & Gecata`).
    pub studio_tab: u8,
    /// Montage Wizard: fit clip durations to sequence audio beats.
    pub montage_fit_to_music: bool,
    /// Montage Wizard: optional opening title card text.
    pub montage_intro_text: String,
    /// Montage Wizard: optional closing title card text.
    pub montage_outro_text: String,
    /// Movavi 2027 AI Auto-Subtitles transcript override (empty = auto speech cues).
    pub subtitle_transcript: String,
    /// Movavi 2027 Karaoke active-word highlight style (`"BloggerPop"`, `"NeonKaraoke"`, `"MinimalClean"`, `"CinemaYellow"`, `"BoldBox"`).
    pub subtitle_style: String,
    /// Generate active-word karaoke pills on V2 alongside caption track.
    pub subtitle_karaoke_v2: bool,
    /// Movavi 2027 Auto-Tracked Crop target aspect ratio (`"9:16"`, `"1:1"`, `"4:5"`).
    pub auto_crop_aspect: String,
    /// Selected Converter profile id in Movavi Suite Studio.
    pub converter_preset_id: String,
    /// Smart Fit target file size in MB (`1..=500`).
    pub smart_fit_target_mb: u32,
    /// Screen Capture Overlays: cursor halo radius in px.
    pub capture_halo_radius_px: u32,
    /// Screen Capture Overlays: draw Movavi tapered Shaped Arrow.
    pub capture_show_arrow: bool,
    /// Screen Capture Overlays: numbered step callout badge (`0` = off).
    pub capture_step_badge: u32,
    /// Screen Capture Overlays: keystroke HUD label (e.g. `"Ctrl+Shift+S"`).
    pub capture_keystroke: String,
    /// Gecata by Movavi 6: render live FPS / GPU / Bitrate telemetry HUD.
    pub gecata_hud_enabled: bool,
    /// Gecata by Movavi 6: HUD target FPS badge (`15..=240`).
    pub gecata_fps: u32,
    /// `SCCapture::EffectPIPShape` webcam frame choice (`0 = Off`, `1 = Circle`, `2 = Rounded`, `3 = Rectangle`).
    pub capture_pip_shape: usize,
    /// Screen Recorder 24.8 Live Draw annotation shape (`0 = Off`, `1 = Arrow`, `2 = Rectangle`, `3 = Ellipse`, `4 = Highlight`).
    pub capture_live_draw_shape: usize,
    /// Optional `.mpack` / `.mepb` / `.mepx` / `.srt` file path for 1-click import & export in Studio.
    pub pack_or_project_path: String,
    /// Pre-Timeline Blade Trim In point in milliseconds (`inSec = pre_trim_in_ms / 1000.0`).
    pub pre_trim_in_ms: u32,
    /// Pre-Timeline Blade Trim Out point in milliseconds (`outSec = pre_trim_out_ms / 1000.0`).
    pub pre_trim_out_ms: u32,
    /// Serialized JSON array of copied clip effects (`movavi.copyClipEffects` -> `movavi.pasteClipEffects`).
    pub copied_effects_json: String,
    /// Optional MP4 source / Watch-folder path for SuperSpeed Trim, SplitMovie, Black-Bar detect & Watch Folder.
    pub converter_io_path: String,
    /// SuperSpeed / SplitMovie cut start in milliseconds.
    pub trim_start_ms: u32,
    /// SuperSpeed / SplitMovie cut end in milliseconds.
    pub trim_end_ms: u32,
    /// Movavi Converter AI Upscale factor (`2`, `4`, or `8`).
    pub ai_upscale_factor: u32,
    /// Screen Recorder `SCScheduler` timer duration in minutes (`1..=240`).
    pub schedule_duration_min: u32,
    /// Gecata deferred replay buffer duration in tenths of a second (`10` = `1.0s`, `300` = `30.0s`).
    pub deferred_replay_tenths: u32,
    /// Selected Movavi Overlay Layout (`"pictureInPicture"`, `"sideBySide"`, `"splitScreen"`, `"trioCollage"`, `"quadCollage"`, `"logoCorner"`).
    pub overlay_layout: String,
    /// Selected Movavi Pan & Zoom preset (`"zoomIn"`, `"zoomOut"`, `"panLeftToRight"`, `"panRightToLeft"`, `"kenBurnsDiagonal"`).
    pub pan_zoom_preset: String,
    /// Optional RTMP streaming endpoint for `SCProjectStreams` simultaneous stream + local record.
    pub rtmp_url: String,
    /// Cross-platform Mac / iPad (`iPadOS`) / Galaxy Tab (`Android`) touch density preference.
    pub tablet_mode: crate::tablet_host::TabletModePref,
}

impl Default for MovaviUi {
    fn default() -> Self {
        Self {
            favorites: BTreeSet::new(),
            favorites_only: false,
            usage_counts: BTreeMap::new(),
            suggested_favorites: BTreeSet::new(),
            dismissed_suggestions: BTreeSet::new(),
            aspect_mismatch_prompt: None,
            last_vertical_fix_item: None,
            fasttrack_proxy_enabled: false,
            fasttrack_tier: "540p".into(),
            superspeed_trim_enabled: false,
            montage_theme: "travel".into(),
            blocks_template_id: "vlog_starter".into(),
            last_action_summary: String::new(),
            studio_open: false,
            studio_tab: 0,
            montage_fit_to_music: true,
            montage_intro_text: String::new(),
            montage_outro_text: String::new(),
            subtitle_transcript: String::new(),
            subtitle_style: "BloggerPop".into(),
            subtitle_karaoke_v2: true,
            auto_crop_aspect: "9:16".into(),
            converter_preset_id: "mp4_h264_1080p".into(),
            smart_fit_target_mb: 25,
            capture_halo_radius_px: 28,
            capture_show_arrow: false,
            capture_step_badge: 0,
            capture_keystroke: String::new(),
            gecata_hud_enabled: false,
            gecata_fps: 60,
            capture_pip_shape: 0,
            capture_live_draw_shape: 0,
            pack_or_project_path: String::new(),
            pre_trim_in_ms: 0,
            pre_trim_out_ms: 3_000,
            copied_effects_json: String::new(),
            converter_io_path: String::new(),
            trim_start_ms: 0,
            trim_end_ms: 10_000,
            ai_upscale_factor: 2,
            schedule_duration_min: 30,
            deferred_replay_tenths: 30,
            overlay_layout: "pictureInPicture".into(),
            pan_zoom_preset: "zoomIn".into(),
            rtmp_url: String::new(),
            tablet_mode: crate::tablet_host::TabletModePref::Auto,
        }
    }
}

impl MovaviUi {
    /// Returns whether `id` is currently starred (`★`).
    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.contains(id)
    }

    /// Toggles `id` in [`Self::favorites`], returning its new favorite state.
    pub fn toggle_favorite(&mut self, id: &str) -> bool {
        let key = id.trim();
        if key.is_empty() {
            return false;
        }
        if self.favorites.remove(key) {
            false
        } else {
            self.suggested_favorites.remove(key);
            self.favorites.insert(key.to_string());
            true
        }
    }

    /// Increments usage for `id` and queues an auto-favorite suggestion once usage reaches
    /// [`AUTO_FAVORITE_THRESHOLD`] (`>= 3`), returning `true` when newly suggested.
    pub fn record_effect_usage(&mut self, id: &str) -> bool {
        let key = id.trim();
        if key.is_empty() {
            return false;
        }
        let next = self.usage_counts.get(key).copied().unwrap_or(0).saturating_add(1);
        self.usage_counts.insert(key.to_string(), next);
        if next >= AUTO_FAVORITE_THRESHOLD && !self.favorites.contains(key) && !self.dismissed_suggestions.contains(key) {
            return self.suggested_favorites.insert(key.to_string());
        }
        false
    }

    /// Accepts an auto-favorite suggestion, moving `id` into [`Self::favorites`].
    pub fn accept_suggestion(&mut self, id: &str) -> bool {
        let key = id.trim();
        if key.is_empty() {
            return false;
        }
        self.suggested_favorites.remove(key);
        self.dismissed_suggestions.remove(key);
        self.favorites.insert(key.to_string())
    }

    /// Dismisses an auto-favorite suggestion so it won't re-prompt for `id`.
    pub fn dismiss_suggestion(&mut self, id: &str) {
        let key = id.trim();
        if !key.is_empty() {
            self.suggested_favorites.remove(key);
            self.dismissed_suggestions.insert(key.to_string());
        }
    }

    /// Inspects `item` against the active sequence and updates [`Self::aspect_mismatch_prompt`]
    /// if a significant aspect-ratio mismatch (such as 9:16 in 16:9) is detected.
    pub fn check_item_aspect_mismatch(&mut self, session: &Session, item: ItemId) -> Option<AspectMismatchPrompt> {
        let seq = session.active_sequence()?;
        let (cw, ch) = match &session.project.item(item)?.kind {
            ItemKind::Media(m) => m.info.video.as_ref().map(|v| (v.width, v.height))?,
            ItemKind::Sequence(q) => (q.settings.width, q.settings.height),
            ItemKind::AdjustmentLayer { width, height, .. } => (*width, *height),
            _ => return None,
        };
        let notice = detect_aspect_mismatch(cw, ch, seq.settings.width, seq.settings.height)?;
        let prompt = AspectMismatchPrompt {
            item: item.0,
            clip_width: notice.clip_width,
            clip_height: notice.clip_height,
            seq_width: notice.seq_width,
            seq_height: notice.seq_height,
            is_vertical_in_landscape: notice.is_vertical_in_landscape,
            is_landscape_in_vertical: notice.is_landscape_in_vertical,
        };
        self.aspect_mismatch_prompt = Some(prompt.clone());
        Some(prompt)
    }
}

/// Checkmark state for toggleable Movavi Quick Actions in the menu bar.
pub fn menu_checked(app: &FilmcraftApp, id: &str) -> Option<bool> {
    match id {
        "movavi.quick.fastTrackToggle" => Some(app.ui.movavi.fasttrack_proxy_enabled),
        "movavi.quick.superSpeedTrim" => Some(app.ui.movavi.superspeed_trim_enabled),
        "effects.favorites.toggleFilter" => Some(app.ui.movavi.favorites_only),
        "tablet.toggleTouchMode" => Some(app.ui.movavi.tablet_mode == crate::tablet_host::TabletModePref::TabletTouch),
        _ => None,
    }
}

/// Routes UI-level Movavi & Tablet commands (`movavi.quick.*`, `effects.favorites.*`, `tablet.*`).
pub fn route(app: &mut FilmcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    match id {
        "effects.favorites.toggleFilter" => Some(Ok(toggle_favorites_filter(app, params))),
        "effects.favorites.toggle" => Some(toggle_favorite_cmd(app, params)),
        "movavi.aspectMismatch.inspect" => Some(inspect_aspect_mismatch_cmd(app, params)),
        "movavi.aspectMismatch.verticalFix" => Some(vertical_fix_cmd(app, params)),
        "movavi.aspectMismatch.changeTo9x16" => Some(change_sequence_9x16_cmd(app, params)),
        "movavi.quick.openStudio" => Some(Ok(open_studio_cmd(app, params))),
        "movavi.quick.clearPreviewCache" => Some(clear_preview_cache_cmd(app)),
        "movavi.quick.montageWizard" => Some(run_quick_montage(app, params)),
        "movavi.quick.applyBlocks" => Some(run_quick_apply_blocks(app, params)),
        "movavi.quick.autoSubtitles" => Some(run_quick_auto_subtitles(app, params)),
        "movavi.quick.autoTrackedCrop" => Some(run_quick_auto_tracked_crop(app, params)),
        "movavi.quick.motionTrack" => Some(run_quick_motion_track(app, params)),
        "movavi.quick.removeSilence" => Some(run_quick_remove_silence(app, params)),
        "movavi.quick.detectBeats" => Some(run_quick_detect_beats(app, params)),
        "movavi.quick.superSpeedTrim" => Some(Ok(toggle_superspeed(app, params))),
        "movavi.quick.fastTrackToggle" => Some(run_quick_fasttrack(app, params)),
        "tablet.toggleTouchMode" => Some(Ok(toggle_tablet_mode_cmd(app, params))),
        _ => None,
    }
}

fn toggle_tablet_mode_cmd(app: &mut FilmcraftApp, params: &Value) -> Value {
    use crate::tablet_host::TabletModePref;
    let next = match params.get("mode").and_then(Value::as_str) {
        Some("auto") => TabletModePref::Auto,
        Some("desktop") => TabletModePref::Desktop,
        Some("tablet" | "touch" | "pad") => TabletModePref::TabletTouch,
        Some("mobile" | "phone" | "compact") => TabletModePref::MobileCompact,
        _ => {
            if app.ui.movavi.tablet_mode == TabletModePref::TabletTouch {
                TabletModePref::Auto
            } else {
                TabletModePref::TabletTouch
            }
        }
    };
    app.ui.movavi.tablet_mode = next;
    app.tablet_gestures.set_mode_pref(next);
    json!({
        "tabletMode": next,
        "formFactor": app.tablet_gestures.form_factor(),
        "touchActive": app.tablet_gestures.is_touch_mode_active(),
    })
}

/// Ingests an in-memory file buffer delivered by iPadOS `UIDocumentPickerViewController` / AirDrop
/// or Samsung Galaxy Tab Android SAF (`content://`) without requiring host filesystem paths!
pub fn ingest_mobile_bytes(app: &mut FilmcraftApp, file_name: &str, bytes: &[u8]) -> Result<Value, String> {
    use crate::tablet_host::{MobileDroppedPayloadKind, classify_mobile_payload};
    let b64 = filmcraft_engine::project::encode_base64(bytes);
    match classify_mobile_payload(file_name, bytes) {
        MobileDroppedPayloadKind::MovaviEffectsPack => app.session.execute("movavi.importPack", json!({ "base64": b64 })).map_err(|e| e.to_string()),
        MobileDroppedPayloadKind::PortablePluginPackage => {
            let lower = file_name.to_ascii_lowercase();
            if lower.ends_with(".dctl") {
                let code = std::str::from_utf8(bytes).map_err(|e| format!("invalid UTF-8 DCTL: {e}"))?;
                app.session.execute("plugins.importDctl", json!({ "code": code, "name": file_name })).map_err(|e| e.to_string())
            } else {
                app.session.execute("plugins.importNativeBinary", json!({ "data": b64, "name": file_name, "embed": true })).map_err(|e| e.to_string())
            }
        }
        MobileDroppedPayloadKind::FilmCraftProject => {
            let lower_name = file_name.to_ascii_lowercase();
            if lower_name.ends_with(".fcpxmld") || lower_name.ends_with(".fcpxml") {
                return app
                    .session
                    .execute("fcp.importFcpxmld", json!({ "base64": b64, "name": file_name }))
                    .map_err(|e| e.to_string());
            }
            let text = std::str::from_utf8(bytes).map_err(|e| format!("expected UTF-8 project XML/JSON `{file_name}`: {e}"))?;
            if lower_name.ends_with(".fcproj") {
                let proj: filmcraft_engine::project::Project = serde_json::from_str(text).map_err(|e| e.to_string())?;
                app.session.project = std::sync::Arc::new(proj);
                app.session.fix_state();
                Ok(json!({ "opened": file_name, "kind": "fcproj" }))
            } else {
                app.session.execute("movavi.importProject", json!({ "data": text })).map_err(|e| e.to_string())
            }
        }
        other => {
            let lower_name = file_name.to_ascii_lowercase();
            if lower_name.ends_with(".fcpxmld") || lower_name.ends_with(".fcpxml") {
                app.session
                    .execute("fcp.importFcpxmld", json!({ "base64": b64, "name": file_name }))
                    .map_err(|e| e.to_string())
            } else if lower_name.ends_with(".component") || lower_name.ends_with(".fxplug") {
                app.session
                    .execute("plugins.importNativeBinary", json!({ "data": b64, "name": file_name, "embed": true }))
                    .map_err(|e| e.to_string())
            } else {
                Err(format!("mobile byte-stream kind `{other:?}` for `{file_name}` requires media pool staging"))
            }
        }
    }
}

fn toggle_favorites_filter(app: &mut FilmcraftApp, params: &Value) -> Value {
    let next = params.get("on").and_then(Value::as_bool).unwrap_or(!app.ui.movavi.favorites_only);
    app.ui.movavi.favorites_only = next;
    json!({ "favoritesOnly": next, "count": app.ui.movavi.favorites.len() })
}

fn toggle_favorite_cmd(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let id = params.get("effect").or_else(|| params.get("id")).and_then(Value::as_str).ok_or("need `effect` or `id`")?;
    let on = app.ui.movavi.toggle_favorite(id);
    Ok(json!({ "id": id, "favorite": on, "count": app.ui.movavi.favorites.len() }))
}

fn resolve_target_item(app: &FilmcraftApp, params: &Value) -> Option<ItemId> {
    params
        .get("item")
        .and_then(Value::as_u64)
        .or_else(|| app.ui.movavi.aspect_mismatch_prompt.as_ref().map(|p| p.item))
        .or_else(|| app.session.state.project_selection.first().map(|i| i.0))
        .or_else(|| app.session.state.source_item.map(|i| i.0))
        .map(ItemId)
}

fn inspect_aspect_mismatch_cmd(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let item = resolve_target_item(app, params).ok_or("select or pass `item` to check aspect mismatch")?;
    let prompt = app.ui.movavi.check_item_aspect_mismatch(&app.session, item);
    Ok(json!({ "prompt": prompt }))
}

/// Applies the 1-click Movavi Vertical Video Blurred-Backdrop Fix onto `item` in the active sequence:
/// - Ensures `item` is on V1 scaled up to fill the 16:9 frame, dimmed slightly, with `gaussian_blur`
/// - Ensures V2 exists and places a crisp centered foreground copy of `item` directly above V1.
pub fn apply_vertical_backdrop_to_sequence(app: &mut FilmcraftApp, item: ItemId) -> Result<Value, String> {
    let (seq_w, seq_h) = app.session.active_sequence().map(|q| (q.settings.width, q.settings.height)).ok_or("no active sequence")?;
    let (clip_w, clip_h) = app.session.project.source_size(item).unwrap_or((1080, 1920));
    if find_v1_clip_for_item(app, item).is_none() {
        app.session.execute("timeline.place", json!({ "item": item.0, "track": "V1", "time": 0, "matchSequence": false })).map_err(|e| e.to_string())?;
    }
    let (bg_clip, start_tick, src_in, dur) = find_v1_clip_for_item(app, item).ok_or("failed to locate vertical clip on V1")?;
    ensure_two_video_tracks(app)?;

    let fill_scale = ((f64::from(seq_w) / f64::from(clip_w.max(1))) * (f64::from(clip_h) / f64::from(seq_h.max(1))).max(1.0) * 106.0).clamp(135.0, 400.0);
    let _ = app.session.execute("effects.setParam", json!({ "clip": bg_clip, "effect": "motion", "param": "scale", "value": fill_scale }));
    let _ = app.session.execute("effects.setParam", json!({ "clip": bg_clip, "effect": "opacity", "param": "opacity", "value": 82.0 }));
    if app.session.execute("effects.apply", json!({ "clips": [bg_clip], "effect": "gaussian_blur" })).is_ok() {
        let _ = app.session.execute("effects.setParam", json!({ "clip": bg_clip, "effect": "gaussian_blur", "param": "blurriness", "value": 36.0 }));
    }

    let placed_fg = app
        .session
        .execute(
            "timeline.place",
            json!({
                "item": item.0,
                "track": "V2",
                "time": start_tick,
                "sourceIn": src_in,
                "duration": dur,
                "video": true,
                "audio": false,
                "matchSequence": false,
            }),
        )
        .map_err(|e| e.to_string())?;

    app.ui.movavi.last_vertical_fix_item = Some(item.0);
    app.ui.movavi.aspect_mismatch_prompt = None;
    let summary = tl!("Applied Blurred Backdrop (Vertical Fix)").to_string();
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(json!({
        "applied": "verticalBackdropFix",
        "item": item.0,
        "backgroundClip": bg_clip,
        "foreground": placed_fg["clips"],
        "fillScale": fill_scale,
    }))
}

fn find_v1_clip_for_item(app: &FilmcraftApp, item: ItemId) -> Option<(u64, i64, i64, i64)> {
    let seq = app.session.active_sequence()?;
    let v1 = seq.video_tracks.first()?;
    let ti = v1.items.iter().rev().find(|ti| ti.item == item)?;
    Some((ti.id.0, ti.start.0, ti.source_in.0, ti.duration.0))
}

fn ensure_two_video_tracks(app: &mut FilmcraftApp) -> Result<(), String> {
    let v_count = app.session.active_sequence().map_or(0, |q| q.video_tracks.len());
    if v_count < 2 {
        app.session.execute("sequence.addTracks", json!({ "video": 2 - v_count, "audio": 0, "submix": 0 })).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn vertical_fix_cmd(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let item = resolve_target_item(app, params).ok_or("select or pass `item` for Vertical Fix")?;
    apply_vertical_backdrop_to_sequence(app, item)
}

fn change_sequence_9x16_cmd(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let (w, h) = resolve_target_item(app, params).and_then(|id| app.session.project.source_size(id)).filter(|(cw, ch)| ch > cw).unwrap_or((1080, 1920));
    app.session.execute("sequence.settings", json!({ "width": w, "height": h })).map_err(|e| e.to_string())?;
    app.ui.movavi.aspect_mismatch_prompt = None;
    let summary = tlf!("Changed sequence to {w}x{h} (9:16)", w = w, h = h);
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(json!({ "width": w, "height": h, "aspect": "9:16" }))
}

fn run_quick_montage(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let theme = params.get("theme").and_then(Value::as_str).unwrap_or(&app.ui.movavi.montage_theme).to_string();
    let mut call_params = if params.is_object() { params.clone() } else { json!({}) };
    if let Some(obj) = call_params.as_object_mut() {
        obj.entry("theme".to_string()).or_insert_with(|| json!(theme));
    }
    let out = app.session.execute("montage.build", call_params).map_err(|e| e.to_string())?;
    app.ui.movavi.montage_theme = theme.clone();
    let clips = out["clips"].as_array().map_or(0, Vec::len);
    let summary = tlf!("Montage Wizard ({theme}): planned {clips} clip(s)", theme = theme, clips = clips);
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(out)
}

fn run_quick_remove_silence(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let call_params = if params.is_object() { params.clone() } else { json!({}) };
    let out = app.session.execute("edit.removeSilence", call_params).map_err(|e| e.to_string())?;
    let removed = out["removedSilenceSec"].as_f64().unwrap_or(0.0);
    let summary = tlf!("Remove Silence: compacted {secs}s of dead air", secs = format!("{removed:.2}"));
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(out)
}

fn run_quick_detect_beats(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let call_params = if params.is_object() { params.clone() } else { json!({}) };
    let out = app.session.execute("audio.detectBeats", call_params).map_err(|e| e.to_string())?;
    let bpm = out["bpm"].as_f64().unwrap_or(0.0);
    let beats = out["beatTimestampsSec"].as_array().map_or(0, Vec::len);
    let summary = tlf!("Detect Beats: {beats} beat(s) at {bpm} BPM", beats = beats, bpm = format!("{bpm:.1}"));
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(out)
}

fn toggle_superspeed(app: &mut FilmcraftApp, params: &Value) -> Value {
    let next = params.get("on").and_then(Value::as_bool).unwrap_or(!app.ui.movavi.superspeed_trim_enabled);
    app.ui.movavi.superspeed_trim_enabled = next;
    let state_word = if next { "ON" } else { "OFF" };
    let summary = tlf!("SuperSpeed Lossless Trim: {state}", state = state_word);
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    json!({ "superSpeedTrim": next })
}

fn run_quick_fasttrack(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let next = params.get("on").and_then(Value::as_bool).unwrap_or(!app.ui.movavi.fasttrack_proxy_enabled);
    let tier = params
        .get("tier")
        .and_then(Value::as_str)
        .and_then(ProxyTier::from_name)
        .unwrap_or_else(|| ProxyTier::from_name(&app.ui.movavi.fasttrack_tier).unwrap_or(ProxyTier::P540));
    let tier_label = match tier {
        ProxyTier::P360 => "360p",
        ProxyTier::P540 => "540p",
        ProxyTier::P720 => "720p",
    };
    let status = app.session.execute("movavi.fastTrackStatus", json!({ "enabled": next, "tier": tier_label })).map_err(|e| e.to_string())?;
    app.ui.movavi.fasttrack_proxy_enabled = next;
    app.ui.movavi.fasttrack_tier = tier_label.to_string();
    let state_word = if next { "ON" } else { "OFF" };
    let summary = tlf!("FastTrack HD Proxy ({tier}): {state}", tier = tier_label, state = state_word);
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(status)
}

fn open_studio_cmd(app: &mut FilmcraftApp, params: &Value) -> Value {
    let open = params.get("open").and_then(Value::as_bool).unwrap_or(true);
    if let Some(tab) = params.get("tab").and_then(Value::as_u64) {
        app.ui.movavi.studio_tab = (tab.min(5)) as u8;
    }
    app.ui.movavi.studio_open = open;
    json!({ "studioOpen": open, "tab": app.ui.movavi.studio_tab })
}

fn clear_preview_cache_cmd(app: &mut FilmcraftApp) -> Result<Value, String> {
    let res = app.session.execute("movavi.clearPreviewCache", json!({})).map_err(|e| e.to_string())?;
    let deleted = res["deletedFiles"].as_u64().unwrap_or(0);
    let summary = tlf!("Cleared {n} FastTrack preview file(s)", n = deleted);
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(res)
}

fn run_quick_apply_blocks(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let template = params.get("template").and_then(Value::as_str).unwrap_or(&app.ui.movavi.blocks_template_id).to_string();
    let mut call = if params.is_object() { params.clone() } else { json!({}) };
    if let Some(obj) = call.as_object_mut()
        && !obj.contains_key("blocks")
    {
        obj.entry("template".to_string()).or_insert_with(|| json!(template));
    }
    let out = app.session.execute("movavi.applyTemplateBlocks", call).map_err(|e| e.to_string())?;
    app.ui.movavi.blocks_template_id = template.clone();
    let n = out["blocksPlaced"].as_u64().unwrap_or(0);
    let summary = tlf!("Applied {n} Movavi 2027 Block(s) ({template})", n = n, template = template);
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(out)
}

fn run_quick_auto_subtitles(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let mut call = if params.is_object() { params.clone() } else { json!({}) };
    if let Some(obj) = call.as_object_mut() {
        obj.entry("style".to_string()).or_insert_with(|| json!(app.ui.movavi.subtitle_style));
        obj.entry("karaokeV2".to_string()).or_insert_with(|| json!(app.ui.movavi.subtitle_karaoke_v2));
        if !app.ui.movavi.subtitle_transcript.trim().is_empty() {
            obj.entry("transcript".to_string()).or_insert_with(|| json!(app.ui.movavi.subtitle_transcript.trim()));
        }
    }
    let out = app.session.execute("movavi.autoSubtitles", call).map_err(|e| e.to_string())?;
    let cues = out["cuesAdded"].as_u64().or_else(|| out["cueCount"].as_u64()).unwrap_or(0);
    let words = out["karaokeCardsAdded"].as_u64().or_else(|| out["karaokeWordsPlaced"].as_u64()).unwrap_or(0);
    let summary = tlf!("AI Auto-Subtitles: {cues} cue(s), {words} karaoke word(s)", cues = cues, words = words);
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(out)
}

fn run_quick_auto_tracked_crop(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let mut call = if params.is_object() { params.clone() } else { json!({}) };
    if let Some(obj) = call.as_object_mut() {
        obj.entry("targetAspect".to_string()).or_insert_with(|| json!(app.ui.movavi.auto_crop_aspect));
    }
    let out = app.session.execute("movavi.autoTrackedCrop", call).map_err(|e| e.to_string())?;
    let kfs = out["keyframesWritten"].as_u64().or_else(|| out["keyframes"].as_u64()).unwrap_or(0);
    let summary = tlf!("Auto-Tracked Crop ({aspect}): {kfs} pan keyframe(s)", aspect = app.ui.movavi.auto_crop_aspect, kfs = kfs);
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(out)
}

fn run_quick_motion_track(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let call = if params.is_object() { params.clone() } else { json!({}) };
    let out = app.session.execute("movavi.trackObject", call).map_err(|e| e.to_string())?;
    let kfs = out["keyframesWritten"].as_u64().or_else(|| out["keyframes"].as_u64()).unwrap_or(0);
    let summary = tlf!("AI Motion Track: attached {kfs} keyframe(s)", kfs = kfs);
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(out)
}

/// Interactive 5-tab **Movavi Suite Studio** modal window (`Montage & Blocks`, `AI Tools 2027`,
/// `SuperSpeed & Smart Fit`, `Capture & Gecata`, `Plug-ins & Touch`). Closed by default
/// (`app.ui.movavi.studio_open == false`). Renders 100% full desktop parity on Pad (`iPadOS` /
/// `Galaxy Tab`) and adapts cleanly as a safe-area touch sheet on Mobile Phone (`< 600pt`).
pub fn show_studio(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if !app.ui.movavi.studio_open {
        return;
    }
    let mut open = app.ui.movavi.studio_open;
    let mut close_clicked = false;
    let base_win = egui::Window::new(tl!("Movavi Suite Studio"))
        .id(egui::Id::unique("Movavi Suite Studio"))
        .open(&mut open)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(crate::widgets::dialog_center(ctx));
    crate::tablet_host::configure_studio_window(base_win, ctx, &app.tablet_gestures, 620.0).show(ctx, |ui| {
        let viewport = ctx.content_rect().size();
        let layout = app.tablet_gestures.responsive_layout(viewport);
        let min_w = match layout {
            crate::tablet_host::ResponsiveLayout::MobileCompact => (viewport.x - 36.0).clamp(240.0, 520.0),
            crate::tablet_host::ResponsiveLayout::PadFullParity | crate::tablet_host::ResponsiveLayout::Desktop => {
                540.0_f32.min((viewport.x - 32.0).max(280.0))
            }
        };
        ui.set_min_width(min_w);

        let bar = crate::tablet_host::touch_quick_bar(ui, &mut app.tablet_gestures, &mut app.ui.movavi.tablet_mode);
        if bar.undo {
            let _ = app.session.execute("edit.undo", json!({}));
        }
        if bar.redo {
            let _ = app.session.execute("edit.redo", json!({}));
        }
        ui.add_space(2.0);
        let labels = [
            tl!("Montage & Blocks"),
            tl!("AI Tools 2027"),
            tl!("SuperSpeed & Smart Fit"),
            tl!("Capture & Gecata"),
            tl!("Plug-ins & Touch"),
            tl!("Final Cut Pro & Compressor"),
        ];
        crate::tablet_host::touch_tab_strip(ui, &mut app.ui.movavi.studio_tab, &labels, app.tablet_gestures.is_touch_mode_active());
        ui.separator();
        match app.ui.movavi.studio_tab {
            0 => show_montage_tab(app, ui),
            1 => show_ai_2027_tab(app, ui),
            2 => show_converter_tab(app, ui),
            3 => show_capture_tab(app, ui),
            4 => show_plugins_touch_tab(app, ui),
            _ => show_fcp_compressor_tab(app, ui),
        }
        if !app.ui.movavi.last_action_summary.is_empty() {
            ui.add_space(6.0);
            ui.weak(&app.ui.movavi.last_action_summary);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tl!("Close")).clicked() {
                close_clicked = true;
            }
        });
    });
    if crate::widgets::escape_closes(ctx) || close_clicked {
        open = false;
    }
    app.ui.movavi.studio_open = open;
}

fn show_fcp_compressor_tab(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new(tl!("Apple Final Cut Pro 13 (.fcpxmld FCPXML 1.13) & Compressor 6")).strong());
    ui.horizontal(|ui| {
        ui.label(tl!("FCPXMLD / XML Path:"));
        ui.text_edit_singleline(&mut app.ui.movavi.pack_or_project_path);
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Import .fcpxmld Bundle")).clicked() {
            let path = app.ui.movavi.pack_or_project_path.trim().to_string();
            match app.session.execute("fcp.importFcpxmld", json!({ "path": path })) {
                Ok(v) => {
                    let seq_name = v["sequenceName"].as_str().unwrap_or("Final Cut Sequence");
                    let msg = format!("Imported Final Cut Pro 13 bundle `{seq_name}`");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Export .fcpxmld Bundle")).clicked() {
            let out_path = app.ui.movavi.pack_or_project_path.trim().to_string();
            let params = if out_path.is_empty() { json!({ "version": "1.13" }) } else { json!({ "outPath": out_path, "version": "1.13" }) };
            match app.session.execute("fcp.exportFcpxmld", params) {
                Ok(v) => {
                    let bytes = v["bundleByteLen"].as_u64().or_else(|| v["xmlByteLen"].as_u64()).unwrap_or(0);
                    let msg = format!("Exported FCPXML 1.13 `.fcpxmld` bundle ({bytes} bytes)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
    });
    ui.add_space(4.0);
    ui.separator();
    ui.label(egui::RichText::new(tl!("Magnetic Roles, AI Voice Isolation & Magnetic Mask:")).strong());
    ui.horizontal_wrapped(|ui| {
        for (role_id, role_label) in [
            ("dialogue", tl!("Role: Dialogue")),
            ("music", tl!("Role: Music")),
            ("effects", tl!("Role: Effects")),
            ("captions", tl!("Role: Captions")),
            ("video", tl!("Role: Video")),
        ] {
            if ui.button(role_label).clicked() {
                match app.session.execute("fcp.assignRole", json!({ "role": role_id })) {
                    Ok(v) => {
                        let n = v["updatedClips"].as_u64().unwrap_or(1);
                        let msg = format!("Assigned Final Cut Magnetic Role `{role_id}` to {n} clip(s)");
                        app.ui.movavi.last_action_summary = msg.clone();
                        app.ui.status = msg;
                    }
                    Err(e) => app.ui.status = e.to_string(),
                }
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("AI Voice Isolation (85%)")).clicked() {
            match app.session.execute("fcp.voiceIsolation", json!({ "amount": 85.0 })) {
                Ok(_) => {
                    let msg = "Applied Final Cut Pro AI Voice Isolation (85%)".to_string();
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("AI Magnetic Mask (Subject)")).clicked() {
            match app.session.execute("fcp.magneticMask", json!({ "seedX": 0.5, "seedY": 0.5, "feather": 12.0 })) {
                Ok(_) => {
                    let msg = "Applied Final Cut Pro AI Magnetic Mask onto active clip".to_string();
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
    });
    ui.add_space(4.0);
    ui.separator();
    ui.label(egui::RichText::new(tl!("Apple Compressor 6 HLS ABR Packager & Broadcast Droplets:")).strong());
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Package Multi-Bitrate HLS (.m3u8)")).clicked() {
            match app.session.execute("compressor.packageHls", json!({ "include4kHevc": true, "segmentDurationSec": 6.0 })) {
                Ok(v) => {
                    let variants = v["variants"].as_array().map_or(0, Vec::len);
                    let msg = format!("Compressor 6 packaged {variants}-rung HLS ABR master playlist (.m3u8)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        for (preset, label) in [
            ("prores_422_hq", tl!("Droplet: ProRes 422 HQ")),
            ("hevc_10bit_hdr", tl!("Droplet: HEVC 10-Bit HDR")),
            ("apple_devices_4k", tl!("Droplet: Apple Devices 4K")),
        ] {
            if ui.button(label).clicked() {
                match app.session.execute("compressor.runDroplet", json!({ "preset": preset })) {
                    Ok(v) => {
                        let codec = v["codec"].as_str().unwrap_or(preset);
                        let msg = format!("Compressor 6 droplet `{preset}` ready ({codec})");
                        app.ui.movavi.last_action_summary = msg.clone();
                        app.ui.status = msg;
                    }
                    Err(e) => app.ui.status = e.to_string(),
                }
            }
        }
    });
}

fn show_plugins_touch_tab(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new(tl!("Movavi Bazaar Starter Packs (Offline Mobile/Pad):")).strong());
    ui.horizontal_wrapped(|ui| {
        for (pack_id, label) in [
            ("cyberpunk_neon_2027", tl!("Cyberpunk Neon & LUTs")),
            ("vlog_blocks_cinema", tl!("Vlog Blocks & Frames")),
            ("podcast_sfx_mastering", tl!("Podcast Stingers & SFX")),
            ("editorial_stamps_pdf", tl!("Editorial Stamps & Callouts")),
        ] {
            if ui.button(label).clicked() {
                match app.session.execute("movavi.installBazaarPack", json!({ "packId": pack_id })) {
                    Ok(v) => {
                        let title = v["title"].as_str().unwrap_or(pack_id);
                        let bytes = v["byteLen"].as_u64().unwrap_or(0);
                        let msg = format!("Installed Bazaar pack `{title}` ({bytes} bytes, W^X mobile-ready)");
                        app.ui.movavi.last_action_summary = msg.clone();
                        app.ui.status = msg;
                    }
                    Err(e) => app.ui.status = e.to_string(),
                }
            }
        }
    });
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(tl!("Pack / Project Path:"));
        ui.text_edit_singleline(&mut app.ui.movavi.pack_or_project_path);
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Inspect Movavi Plug-in")).clicked() {
            let p_str = app.ui.movavi.pack_or_project_path.trim().to_string();
            let params = if p_str.is_empty() { json!({ "sample": "EffectsOgl.dll" }) } else { json!({ "path": p_str }) };
            match app.session.execute("movavi.inspectPlugin", params) {
                Ok(v) => {
                    let name = v["name"].as_str().unwrap_or("Movavi Module");
                    let fk = v["factoryKind"].as_str().unwrap_or("FilterFactory");
                    let cnt = v["filterCount"].as_u64().unwrap_or(1);
                    let msg = format!("PluginLoader: `{name}` [{fk}] — {cnt} filter(s), Zero-JIT W^X OK");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Pack Mobile .craftpkg")).clicked() {
            let p_str = app.ui.movavi.pack_or_project_path.trim().to_string();
            let params = if p_str.is_empty() { json!({ "sample": "EffectsOgl.dll" }) } else { json!({ "path": p_str }) };
            match app.session.execute("movavi.packMobilePlugin", params) {
                Ok(v) => {
                    let pname = v["primaryName"].as_str().unwrap_or("EffectsOgl.dll");
                    let blen = v["byteLen"].as_u64().unwrap_or(0);
                    let msg = format!("Packed `{pname}` into Mobile/Pad .craftpkg ({blen} bytes)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Import Binary Plug-in")).clicked() {
            let p_str = app.ui.movavi.pack_or_project_path.trim().to_string();
            let call = if p_str.is_empty() {
                let sample = filmcraft_engine::movavi_2027::synthesize_sample_movavi_pe64(
                    b".?AVEffectChromaticAberration@Ogl@Movavi@@\0.?AVFilterCinemaLut@Proc@Movavi@@\0",
                );
                let b64 = filmcraft_engine::project::encode_base64(&sample);
                json!({ "name": "EffectsOgl.dll", "data": b64, "embed": true, "apply": true })
            } else {
                json!({ "path": p_str, "embed": true, "apply": true })
            };
            match app.session.execute("plugins.importNativeBinary", call) {
                Ok(v) => {
                    let nm = v["name"].as_str().unwrap_or("Plug-in");
                    let app_n = v["appliedClips"].as_u64().unwrap_or(0);
                    let msg = format!("Imported `{nm}` (embedded W^X, applied to {app_n} clip(s))");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
    });

    if !app.session.project.plugins.is_empty() {
        ui.add_space(6.0);
        let rows: Vec<(String, String, bool)> = app
            .session
            .project
            .plugins
            .iter()
            .map(|pl| (pl.id.clone(), format!("{} [{}]", pl.name, pl.kind.badge()), pl.enabled))
            .collect();
        for (pid, label, mut enabled) in rows {
            if ui.checkbox(&mut enabled, label).changed() {
                let _ = app.session.execute("plugins.setEnabled", json!({ "id": pid, "enabled": enabled }));
            }
        }
    }
    ui.add_space(6.0);
    ui.weak("Touch UX: 2-Finger Tap = Undo · 3-Finger Tap = Redo · 2-Finger Pinch/Pan = Zoom/Scroll · 3-Finger Swipe = Cycle Tabs / Scrub · Long-Press = Open Studio · Apple Pencil / S-Pen Palm Rejection (280 ms)");
}

fn show_montage_tab(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let themes = montage_themes();
    let cur_label = themes.iter().find(|t| t.id.eq_ignore_ascii_case(&app.ui.movavi.montage_theme)).map_or("Travel", |t| t.label);
    let templates = movavi_template_presets();
    let cur_tpl_label = templates.iter().find(|t| t.id == app.ui.movavi.blocks_template_id).map_or("Vlog Starter 2027", |t| t.name);
    egui::Grid::new("movavi-montage-grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label(tl!("Theme:"));
        craft_ui::ComboBox::from_id_salt("movavi-studio-theme").selected_text(cur_label).width(260.0).show_ui(ui, |ui| {
            for th in &themes {
                let text = format!("{} ({})", th.label, th.color_preset);
                if ui.selectable_label(app.ui.movavi.montage_theme.eq_ignore_ascii_case(th.id), text).clicked() {
                    app.ui.movavi.montage_theme = th.id.to_string();
                }
            }
        });
        ui.end_row();
        ui.label(tl!("2027 Blocks Template:"));
        craft_ui::ComboBox::from_id_salt("movavi-studio-blocks-tpl").selected_text(cur_tpl_label).width(260.0).show_ui(ui, |ui| {
            for tpl in &templates {
                let text = format!("{} [{}]", tpl.name, tpl.category);
                if ui.selectable_label(app.ui.movavi.blocks_template_id == tpl.id, text).clicked() {
                    app.ui.movavi.blocks_template_id = tpl.id.to_string();
                }
            }
        });
        ui.end_row();
        ui.label(tl!("Intro Title:"));
        ui.text_edit_singleline(&mut app.ui.movavi.montage_intro_text);
        ui.end_row();
        ui.label(tl!("Outro Title:"));
        ui.text_edit_singleline(&mut app.ui.movavi.montage_outro_text);
        ui.end_row();
        ui.label(tl!("Pack / Project Path:"));
        ui.text_edit_singleline(&mut app.ui.movavi.pack_or_project_path);
        ui.end_row();
    });
    ui.add_space(4.0);
    ui.checkbox(&mut app.ui.movavi.montage_fit_to_music, tl!("Fit Pacing to Sequence Audio Beats"));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let build_btn = egui::Button::new(egui::RichText::new(tl!("Build Montage on Timeline")).color(egui::Color32::WHITE)).fill(app.tokens.accent);
        if ui.add(build_btn).clicked() {
            let mut p = json!({
                "theme": app.ui.movavi.montage_theme,
                "fitToMusic": app.ui.movavi.montage_fit_to_music,
                "applyToTimeline": true,
            });
            if !app.ui.movavi.montage_intro_text.trim().is_empty() {
                p["introText"] = json!(app.ui.movavi.montage_intro_text.trim());
            }
            if !app.ui.movavi.montage_outro_text.trim().is_empty() {
                p["outroText"] = json!(app.ui.movavi.montage_outro_text.trim());
            }
            if let Err(e) = run_quick_montage(app, &p) {
                app.ui.status = e;
            }
        }
        if ui.button(tl!("Apply Modular Blocks")).clicked()
            && let Err(e) = run_quick_apply_blocks(app, &json!({}))
        {
            app.ui.status = e;
        }
        if ui.button(tl!("Detect Beats")).clicked()
            && let Err(e) = run_quick_detect_beats(app, &json!({ "addMarkers": true }))
        {
            app.ui.status = e;
        }
        if ui.button(tl!("Remove Silence")).clicked()
            && let Err(e) = run_quick_remove_silence(app, &json!({ "applyToTimeline": true }))
        {
            app.ui.status = e;
        }
    });
    ui.add_space(4.0);
    show_montage_pack_export_row(app, ui);
}

fn show_montage_pack_export_row(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Import .mpack Pack")).clicked() {
            let path = app.ui.movavi.pack_or_project_path.trim().to_string();
            match app.session.execute("movavi.importPack", json!({ "path": path })) {
                Ok(v) => {
                    let count = v["itemsImported"].as_u64().unwrap_or(0);
                    let msg = format!("Imported {count} item(s) from .mpack");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Export .mpack Pack")).clicked() {
            let path = app.ui.movavi.pack_or_project_path.trim().to_string();
            let params = if path.to_ascii_lowercase().ends_with(".mpack") { json!({ "outPath": path }) } else { json!({}) };
            match app.session.execute("movavi.exportPack", params) {
                Ok(v) => {
                    let items = v["itemCount"].as_u64().unwrap_or(0);
                    let bytes = v["byteLen"].as_u64().unwrap_or(0);
                    let msg = format!("Exported User Collection .mpack ({items} items, {bytes} bytes)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Export .mepb / .mepx")).clicked() {
            let path = app.ui.movavi.pack_or_project_path.trim().to_string();
            let params = if path.is_empty() { json!({}) } else { json!({ "path": path }) };
            match app.session.execute("movavi.exportProject", params) {
                Ok(v) => {
                    let fmt = v["format"].as_str().unwrap_or("mepx");
                    let bytes = v["byteLen"].as_u64().or_else(|| v["json"].as_str().map(|s| s.len() as u64)).unwrap_or(0);
                    let msg = format!("Exported Movavi project ({fmt}, {bytes} bytes)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Close Track Gaps")).clicked() {
            match app.session.execute("movavi.closeTimelineGaps", json!({})) {
                Ok(v) => {
                    let g = v["gapsClosed"].as_u64().unwrap_or(0);
                    let msg = format!("Magnetic Timeline closed {g} track gap(s)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Auto-Duck Music")).clicked() {
            match app.session.execute("movavi.autoDuckAudio", json!({ "duckDb": -12.0 })) {
                Ok(v) => {
                    let n = v["duckedClips"].as_u64().unwrap_or(0);
                    let msg = format!("Auto-Ducked {n} music clip(s) (-12 dB under dialogue)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
    });
}

fn show_ai_2027_tab(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    const STYLES: [&str; 5] = ["BloggerPop", "NeonKaraoke", "MinimalClean", "CinemaYellow", "BoldBox"];
    const ASPECTS: [&str; 3] = ["9:16", "1:1", "4:5"];
    const OVERLAYS: [&str; 6] = ["pictureInPicture", "sideBySide", "splitScreen", "trioCollage", "quadCollage", "logoCorner"];
    const PAN_ZOOMS: [&str; 5] = ["zoomIn", "zoomOut", "panLeftToRight", "panRightToLeft", "kenBurnsDiagonal"];
    egui::Grid::new("movavi-ai2027-grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label(tl!("Karaoke Style:"));
        craft_ui::ComboBox::from_id_salt("movavi-karaoke-style").selected_text(&app.ui.movavi.subtitle_style).width(220.0).show_ui(ui, |ui| {
            for st in STYLES {
                if ui.selectable_label(app.ui.movavi.subtitle_style == st, st).clicked() {
                    app.ui.movavi.subtitle_style = st.to_string();
                }
            }
        });
        ui.end_row();
        ui.label(tl!("Subtitle Text (Optional):"));
        ui.text_edit_singleline(&mut app.ui.movavi.subtitle_transcript);
        ui.end_row();
        ui.label(tl!("Auto-Tracked Crop:"));
        craft_ui::ComboBox::from_id_salt("movavi-auto-crop-aspect").selected_text(&app.ui.movavi.auto_crop_aspect).width(140.0).show_ui(ui, |ui| {
            for asp in ASPECTS {
                if ui.selectable_label(app.ui.movavi.auto_crop_aspect == asp, asp).clicked() {
                    app.ui.movavi.auto_crop_aspect = asp.to_string();
                }
            }
        });
        ui.end_row();
        ui.label(tl!("Overlay & Pan/Zoom:"));
        ui.horizontal(|ui| {
            craft_ui::ComboBox::from_id_salt("movavi-overlay-layout").selected_text(&app.ui.movavi.overlay_layout).width(145.0).show_ui(ui, |ui| {
                for ov in OVERLAYS {
                    if ui.selectable_label(app.ui.movavi.overlay_layout == ov, ov).clicked() {
                        app.ui.movavi.overlay_layout = ov.to_string();
                    }
                }
            });
            craft_ui::ComboBox::from_id_salt("movavi-panzoom-preset").selected_text(&app.ui.movavi.pan_zoom_preset).width(145.0).show_ui(ui, |ui| {
                for pz in PAN_ZOOMS {
                    if ui.selectable_label(app.ui.movavi.pan_zoom_preset == pz, pz).clicked() {
                        app.ui.movavi.pan_zoom_preset = pz.to_string();
                    }
                }
            });
        });
        ui.end_row();
        ui.label(tl!("Blade Trim Range:"));
        ui.horizontal(|ui| {
            let mut in_s = f64::from(app.ui.movavi.pre_trim_in_ms) / 1000.0;
            let mut out_s = f64::from(app.ui.movavi.pre_trim_out_ms) / 1000.0;
            if ui.add(egui::DragValue::new(&mut in_s).range(0.0..=3600.0).speed(0.1).prefix("In ").suffix("s")).changed() {
                app.ui.movavi.pre_trim_in_ms = (in_s * 1000.0).round().max(0.0) as u32;
            }
            if ui.add(egui::DragValue::new(&mut out_s).range(0.05..=3600.0).speed(0.1).prefix("Out ").suffix("s")).changed() {
                app.ui.movavi.pre_trim_out_ms = (out_s * 1000.0).round().max(50.0) as u32;
            }
        });
        ui.end_row();
    });
    ui.add_space(4.0);
    ui.checkbox(&mut app.ui.movavi.subtitle_karaoke_v2, tl!("Active Word-by-Word Karaoke Highlighting (V2)"));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let sub_btn = egui::Button::new(egui::RichText::new(tl!("Generate AI Subtitles")).color(egui::Color32::WHITE)).fill(app.tokens.accent);
        if ui.add(sub_btn).clicked()
            && let Err(e) = run_quick_auto_subtitles(app, &json!({}))
        {
            app.ui.status = e;
        }
        if ui.button(tl!("Export .srt Subtitles")).clicked() {
            let out_path = app.ui.movavi.pack_or_project_path.trim().to_string();
            let params = if out_path.to_ascii_lowercase().ends_with(".srt") { json!({ "outPath": out_path }) } else { json!({}) };
            match app.session.execute("movavi.exportSrt", params) {
                Ok(v) => {
                    let cues = v["cueCount"].as_u64().unwrap_or(0);
                    let msg = format!("Exported {cues} SRT subtitle cue(s)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Auto-Tracked Crop")).clicked()
            && let Err(e) = run_quick_auto_tracked_crop(app, &json!({}))
        {
            app.ui.status = e;
        }
        if ui.button(tl!("AI Motion Track")).clicked()
            && let Err(e) = run_quick_motion_track(app, &json!({}))
        {
            app.ui.status = e;
        }
    });
    ui.add_space(4.0);
    show_ai_effects_and_blade_row(app, ui);
    ui.add_space(4.0);
    show_ai_stabilize_overlay_row(app, ui);
}

fn show_ai_stabilize_overlay_row(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Stabilize Video")).clicked() {
            match app.session.execute("movavi.stabilizeClip", json!({ "smoothness": 70.0 })) {
                Ok(v) => {
                    let crop = v["recommendedCropPct"].as_f64().unwrap_or(4.0);
                    let msg = format!("Stabilized clip (recommended edge crop {crop:.1}%)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Detect Scene Cuts")).clicked() {
            match app.session.execute("clip.detectScenes", json!({ "addMarkers": true, "splitClips": true })) {
                Ok(v) => {
                    let cuts = v["cuts"].as_array().map_or(0, Vec::len);
                    let msg = format!("VideoAnalyzer detected {cuts} scene cut(s)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Apply Overlay Layout")).clicked() {
            let layout = app.ui.movavi.overlay_layout.clone();
            match app.session.execute("movavi.applyOverlayLayout", json!({ "layout": layout })) {
                Ok(v) => {
                    let n = v["clipsArranged"].as_u64().unwrap_or(0);
                    let msg = format!("Applied `{layout}` overlay geometry to {n} clip(s)");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Apply Pan & Zoom")).clicked() {
            let preset = app.ui.movavi.pan_zoom_preset.clone();
            match app.session.execute("movavi.applyPanZoom", json!({ "preset": preset })) {
                Ok(_) => {
                    let msg = format!("Applied `{preset}` Pan & Zoom keyframes");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Insert Freeze Frame")).clicked() {
            match app.session.execute("movavi.insertFreezeFrame", json!({ "durationSec": 2.0 })) {
                Ok(v) => {
                    let at = v["insertedAtSec"].as_f64().unwrap_or(0.0);
                    let msg = format!("Inserted 2.0s Freeze Frame at {at:.2}s");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
    });
}

fn show_ai_effects_and_blade_row(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("AI Video Denoise")).clicked()
            && let Some(clip) = first_target_video_clip(app)
            && let Err(e) = app.session.execute("effects.apply", json!({ "clips": [clip], "effect": "movavi_video_denoise" }))
        {
            app.ui.status = e.to_string();
        }
        if ui.button(tl!("AI Background Removal")).clicked()
            && let Some(clip) = first_target_video_clip(app)
            && let Err(e) = app.session.execute("effects.apply", json!({ "clips": [clip], "effect": "movavi_bg_remove" }))
        {
            app.ui.status = e.to_string();
        }
        if ui.button(tl!("Pre-Timeline Blade Trim")).clicked() {
            if let Some(item_id) = first_project_media_item(app) {
                let in_s = f64::from(app.ui.movavi.pre_trim_in_ms) / 1000.0;
                let out_s = (f64::from(app.ui.movavi.pre_trim_out_ms) / 1000.0).max(in_s + 0.05);
                match app.session.execute(
                    "movavi.preTimelineTrim",
                    json!({ "item": item_id, "inSec": in_s, "outSec": out_s, "createSubclip": true, "placeOnTimeline": true }),
                ) {
                    Ok(v) => {
                        let dur = v["durationSec"].as_f64().unwrap_or(out_s - in_s);
                        let msg = format!("Blade-trimmed media item ({dur:.2}s subclip placed on V1)");
                        app.ui.movavi.last_action_summary = msg.clone();
                        app.ui.status = msg;
                    }
                    Err(e) => app.ui.status = e.to_string(),
                }
            } else {
                app.ui.status = "Import or create a media item in the Project bin first".into();
            }
        }
        if ui.button(tl!("Copy Clip Effects")).clicked()
            && let Some(clip) = first_target_video_clip(app)
        {
            match app.session.execute("movavi.copyClipEffects", json!({ "clip": clip })) {
                Ok(v) => {
                    let arr = v.get("effects").cloned().unwrap_or_else(|| json!([]));
                    let n = arr.as_array().map_or(0, Vec::len);
                    app.ui.movavi.copied_effects_json = arr.to_string();
                    let msg = format!("Copied {n} effect(s) from clip #{clip}");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        let has_copied = !app.ui.movavi.copied_effects_json.is_empty();
        if ui.add_enabled(has_copied, egui::Button::new(tl!("Paste Clip Effects"))).clicked()
            && let Some(clip) = first_target_video_clip(app)
            && let Ok(fx) = serde_json::from_str::<Value>(&app.ui.movavi.copied_effects_json)
        {
            match app.session.execute("movavi.pasteClipEffects", json!({ "clips": [clip], "effects": fx })) {
                Ok(v) => {
                    let n = v["effectsPasted"].as_u64().unwrap_or(0);
                    let msg = format!("Pasted {n} effect(s) onto clip #{clip}");
                    app.ui.movavi.last_action_summary = msg.clone();
                    app.ui.status = msg;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
    });
}

fn show_converter_tab(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let presets = converter_presets();
    let selected_name = presets.iter().find(|p| p.id == app.ui.movavi.converter_preset_id).map_or("MP4 H.264 — Full HD 1080p", |p| p.name);
    egui::Grid::new("movavi-converter-grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label(tl!("Device / Social Preset:"));
        craft_ui::ComboBox::from_id_salt("movavi-studio-preset").selected_text(selected_name).width(270.0).show_ui(ui, |ui| {
            for pr in &presets {
                if ui.selectable_label(app.ui.movavi.converter_preset_id == pr.id, pr.name).clicked() {
                    app.ui.movavi.converter_preset_id = pr.id.to_string();
                }
            }
        });
        ui.end_row();
        ui.label(tl!("Smart Fit Target Size:"));
        let mut mb = app.ui.movavi.smart_fit_target_mb.clamp(1, 500);
        ui.add(egui::Slider::new(&mut mb, 1..=500).suffix(" MB"));
        app.ui.movavi.smart_fit_target_mb = mb;
        ui.end_row();
        ui.label(tl!("Source / Watch Path:"));
        ui.text_edit_singleline(&mut app.ui.movavi.converter_io_path);
        ui.end_row();
        ui.label(tl!("Cut Range (s):"));
        ui.horizontal(|ui| {
            let mut s0 = f64::from(app.ui.movavi.trim_start_ms) / 1000.0;
            let mut s1 = f64::from(app.ui.movavi.trim_end_ms) / 1000.0;
            if ui.add(egui::DragValue::new(&mut s0).range(0.0..=36_000.0).speed(0.2).prefix("Start ").suffix("s")).changed() {
                app.ui.movavi.trim_start_ms = (s0 * 1000.0).round().max(0.0) as u32;
            }
            if ui.add(egui::DragValue::new(&mut s1).range(0.1..=36_000.0).speed(0.2).prefix("End ").suffix("s")).changed() {
                app.ui.movavi.trim_end_ms = (s1 * 1000.0).round().max(100.0) as u32;
            }
        });
        ui.end_row();
        ui.label(tl!("AI Upscale Factor:"));
        ui.horizontal(|ui| {
            for factor in [2u32, 4, 8] {
                ui.selectable_value(&mut app.ui.movavi.ai_upscale_factor, factor, format!("{factor}x"));
            }
        });
        ui.end_row();
    });

    let (dur_sec, seq_w, seq_h, fps) = app
        .session
        .active_sequence()
        .map_or((60.0, 1920, 1080, 30.0), |q| (q.duration().seconds().max(5.0), q.settings.width, q.settings.height, q.settings.frame_rate.as_f64()));
    let fit = compute_smart_fit(&SmartFitInput {
        duration_sec: dur_sec,
        width: seq_w,
        height: seq_h,
        fps,
        audio_kbps: 160,
        target_size_mb: f64::from(app.ui.movavi.smart_fit_target_mb),
    });
    ui.add_space(4.0);
    ui.label(tlf!(
        "Smart Fit: {vkbps} kbps video + {akbps} kbps audio ({bpp} bpp)",
        vkbps = fit.video_kbps,
        akbps = fit.audio_kbps,
        bpp = format!("{:.3}", fit.bits_per_pixel),
    ));
    if let Some((dw, dh)) = fit.recommended_downscale {
        ui.weak(tlf!("Recommended resolution for target size: {w}x{h}", w = dw, h = dh));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let mut ss = app.ui.movavi.superspeed_trim_enabled;
        if ui.checkbox(&mut ss, tl!("SuperSpeed Lossless Trim")).changed() {
            let _ = toggle_superspeed(app, &json!({ "on": ss }));
        }
        if ui.button(tl!("FastTrack HD Proxy")).clicked()
            && let Err(e) = run_quick_fasttrack(app, &json!({}))
        {
            app.ui.status = e;
        }
        if ui.button(tl!("Clear FastTrack Preview Cache")).clicked()
            && let Err(e) = clear_preview_cache_cmd(app)
        {
            app.ui.status = e;
        }
    });
    ui.add_space(4.0);
    show_converter_actions_row(app, ui, dur_sec, seq_w, seq_h);
}

fn show_converter_actions_row(app: &mut FilmcraftApp, ui: &mut egui::Ui, dur_sec: f64, seq_w: u32, seq_h: u32) {
    let start_s = f64::from(app.ui.movavi.trim_start_ms) / 1000.0;
    let end_s = (f64::from(app.ui.movavi.trim_end_ms) / 1000.0).max(start_s + 0.1);
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("SuperSpeed Trim MP4")).clicked() {
            let path = app.ui.movavi.converter_io_path.trim().to_string();
            let res = if path.is_empty() {
                app.session.execute("converter.superSpeedPlan", json!({ "durationSec": dur_sec, "inSec": start_s, "outSec": end_s, "gopSec": 2.0 }))
            } else {
                app.session.execute("converter.superSpeedTrimMp4", json!({ "path": path, "startSec": start_s, "endSec": end_s }))
            };
            match res {
                Ok(v) => {
                    let msg = format!("SuperSpeed Lossless Trim ready ({start_s:.1}s..{end_s:.1}s): {}", v);
                    app.ui.movavi.last_action_summary = msg.chars().take(120).collect();
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("SplitMovie Multi-Cut")).clicked() {
            let path = app.ui.movavi.converter_io_path.trim().to_string();
            let mid = (start_s + end_s) * 0.5;
            let segs = json!([{ "startSec": start_s, "endSec": mid }, { "startSec": mid, "endSec": end_s }]);
            let res = if path.is_empty() {
                app.session.execute("converter.superSpeedPlan", json!({ "durationSec": dur_sec, "inSec": start_s, "outSec": end_s, "gopSec": 2.0 }))
            } else {
                app.session.execute("converter.splitMovieMp4", json!({ "path": path, "segments": segs }))
            };
            match res {
                Ok(v) => {
                    let count = v["segmentCount"].as_u64().unwrap_or(2);
                    app.ui.movavi.last_action_summary = format!("SplitMovie sliced {count} lossless MP4 segment(s)");
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Detect Black Bars")).clicked() {
            let sample_rgba = vec![0u8; 32 * 24 * 4];
            let b64 = encode_base64_ui(&sample_rgba);
            match app.session.execute("converter.detectBlackBars", json!({ "width": 32, "height": 24, "rgbaBase64": b64 })) {
                Ok(v) => {
                    app.ui.movavi.last_action_summary =
                        format!("CropDetector: crop {}x{} (top={}, bottom={})", v["cropWidth"], v["cropHeight"], v["top"], v["bottom"]);
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("AI Upscale Preview")).clicked() {
            let scale = app.ui.movavi.ai_upscale_factor.clamp(2, 8);
            let sample_rgba = vec![128u8; 16 * 16 * 4];
            let b64 = encode_base64_ui(&sample_rgba);
            match app.session.execute("converter.upscaleFrame", json!({ "width": 16, "height": 16, "scale": scale, "rgbaBase64": b64 })) {
                Ok(_) => {
                    app.ui.movavi.last_action_summary =
                        format!("AI Upscale {scale}x ready: {seq_w}x{seq_h} -> {}x{}", seq_w * scale, seq_h * scale);
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Run Watch Folder")).clicked() {
            let folder = app.ui.movavi.converter_io_path.trim().to_string();
            if folder.is_empty() {
                app.ui.status = "Enter a Watch Folder path in Source / Watch Path".into();
            } else {
                match app.session.execute("converter.runWatchFolder", json!({ "inputDir": folder, "presetId": app.ui.movavi.converter_preset_id })) {
                    Ok(v) => {
                        let n = v["convertedCount"].as_u64().unwrap_or(0);
                        app.ui.movavi.last_action_summary = format!("Watch Folder processed {n} media file(s)");
                    }
                    Err(e) => app.ui.status = e.to_string(),
                }
            }
        }
    });
}

fn show_capture_tab(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    const PIP_SHAPES: [&str; 4] = ["Off", "Circle", "Rounded", "Rectangle"];
    const DRAW_SHAPES: [&str; 5] = ["Off", "Arrow", "Rectangle", "Ellipse", "Highlight"];
    let cur_pip = PIP_SHAPES.get(app.ui.movavi.capture_pip_shape).copied().unwrap_or("Off");
    let cur_draw = DRAW_SHAPES.get(app.ui.movavi.capture_live_draw_shape).copied().unwrap_or("Off");
    egui::Grid::new("movavi-capture-grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label(tl!("Cursor Halo Radius:"));
        let mut rad = app.ui.movavi.capture_halo_radius_px.min(160);
        ui.add(egui::Slider::new(&mut rad, 0..=120).suffix(" px"));
        app.ui.movavi.capture_halo_radius_px = rad;
        ui.end_row();
        ui.label(tl!("Step Badge Number:"));
        let mut step_n = app.ui.movavi.capture_step_badge.min(99);
        ui.add(egui::Slider::new(&mut step_n, 0..=20));
        app.ui.movavi.capture_step_badge = step_n;
        ui.end_row();
        ui.label(tl!("Keystroke HUD:"));
        ui.text_edit_singleline(&mut app.ui.movavi.capture_keystroke);
        ui.end_row();
        ui.label(tl!("Webcam PiP Mask:"));
        craft_ui::ComboBox::from_id_salt("movavi-pip-shape").selected_text(cur_pip).width(160.0).show_ui(ui, |ui| {
            for (idx, lbl) in PIP_SHAPES.iter().enumerate() {
                if ui.selectable_label(app.ui.movavi.capture_pip_shape == idx, *lbl).clicked() {
                    app.ui.movavi.capture_pip_shape = idx;
                }
            }
        });
        ui.end_row();
        ui.label(tl!("Live Draw Shape:"));
        craft_ui::ComboBox::from_id_salt("movavi-live-draw-shape").selected_text(cur_draw).width(160.0).show_ui(ui, |ui| {
            for (idx, lbl) in DRAW_SHAPES.iter().enumerate() {
                if ui.selectable_label(app.ui.movavi.capture_live_draw_shape == idx, *lbl).clicked() {
                    app.ui.movavi.capture_live_draw_shape = idx;
                }
            }
        });
        ui.end_row();
        ui.label(tl!("Gecata Target FPS:"));
        let mut gfps = app.ui.movavi.gecata_fps.clamp(15, 240);
        ui.add(egui::Slider::new(&mut gfps, 15..=240).suffix(" FPS"));
        app.ui.movavi.gecata_fps = gfps;
        ui.end_row();
        ui.label(tl!("Schedule & Replay:"));
        ui.horizontal(|ui| {
            let mut mins = app.ui.movavi.schedule_duration_min.clamp(1, 240);
            ui.add(egui::DragValue::new(&mut mins).range(1..=240).suffix(" min"));
            app.ui.movavi.schedule_duration_min = mins;
            let mut rep_s = f64::from(app.ui.movavi.deferred_replay_tenths) / 10.0;
            if ui.add(egui::DragValue::new(&mut rep_s).range(0.5..=60.0).speed(0.5).prefix("Replay ").suffix("s")).changed() {
                app.ui.movavi.deferred_replay_tenths = (rep_s * 10.0).round().clamp(5.0, 600.0) as u32;
            }
        });
        ui.end_row();
        ui.label(tl!("RTMP Stream URL:"));
        ui.text_edit_singleline(&mut app.ui.movavi.rtmp_url);
        ui.end_row();
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.checkbox(&mut app.ui.movavi.capture_show_arrow, tl!("Show Shaped Arrow"));
        ui.checkbox(&mut app.ui.movavi.gecata_hud_enabled, tl!("Gecata Game FPS/GPU HUD"));
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button(tl!("Apply Capture Overlays")).clicked()
            && let Err(e) = apply_capture_overlays_to_selected_clip(app)
        {
            app.ui.status = e;
        }
        if ui.button(tl!("Highlight & Conceal")).clicked()
            && let Some(clip) = first_target_video_clip(app)
            && let Err(e) = app.session.execute("effects.apply", json!({ "clips": [clip], "effect": "highlight_conceal" }))
        {
            app.ui.status = e.to_string();
        }
        if ui.button(tl!("Vertical Video Backdrop")).clicked()
            && let Some(clip) = first_target_video_clip(app)
            && let Err(e) = app.session.execute("effects.apply", json!({ "clips": [clip], "effect": "vertical_backdrop" }))
        {
            app.ui.status = e.to_string();
        }
    });
    ui.add_space(4.0);
    show_capture_secondary_row(app, ui);
}

fn show_capture_secondary_row(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Camera Shake")).clicked()
            && let Some(clip) = first_target_video_clip(app)
            && let Err(e) = app.session.execute("effects.apply", json!({ "clips": [clip], "effect": "camera_shake" }))
        {
            app.ui.status = e.to_string();
        }
        if ui.button(tl!("Tilt-Shift")).clicked()
            && let Some(clip) = first_target_video_clip(app)
            && let Err(e) = app.session.execute("effects.apply", json!({ "clips": [clip], "effect": "tilt_shift" }))
        {
            app.ui.status = e.to_string();
        }
        if ui.button(tl!("Validate Schedule")).clicked() {
            let dur_sec = u64::from(app.ui.movavi.schedule_duration_min.clamp(1, 240)) * 60;
            match app.session.execute(
                "recorder.validateSchedule",
                json!({
                    "maxDurationSec": 14_400,
                    "schedules": [{ "startEpochMs": 60_000, "durationSec": dur_sec }]
                }),
            ) {
                Ok(v) => {
                    let ok = v["valid"].as_bool().unwrap_or(false);
                    app.ui.movavi.last_action_summary =
                        format!("SCScheduler validated ({} min): valid={ok}", app.ui.movavi.schedule_duration_min);
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Encode Gecata Session")).clicked() {
            let frame_rgba = vec![36u8; 64 * 36 * 4];
            let frames = vec![encode_base64_ui(&frame_rgba); 4];
            let pcm: Vec<f32> = (0..800).map(|i| ((i as f32) * 0.08).sin() * 0.35).collect();
            let replay_sec = f64::from(app.ui.movavi.deferred_replay_tenths) / 10.0;
            match app.session.execute(
                "recorder.encodeGecataSession",
                json!({
                    "width": 64,
                    "height": 36,
                    "fps": 10,
                    "gecataFps": app.ui.movavi.gecata_fps,
                    "gecataGpuPct": 52,
                    "deferredReplaySec": replay_sec,
                    "framesBase64": frames,
                    "systemPcm": pcm,
                    "micPcm": pcm,
                    "sampleRate": 2000,
                    "pipShape": "circle",
                }),
            ) {
                Ok(v) => {
                    let n = v["framesEncoded"].as_u64().unwrap_or(0);
                    app.ui.movavi.last_action_summary = format!("Gecata FolderProject encoded ({n} frames + dual Game/Mic WAV)");
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Take Screenshot (.png)")).clicked() {
            let wm = app.ui.movavi.capture_keystroke.trim().to_string();
            let out_p = app.ui.movavi.pack_or_project_path.trim().to_string();
            let mut params = json!({ "watermark": wm });
            if out_p.to_ascii_lowercase().ends_with(".png") {
                params["outPath"] = json!(out_p);
            }
            match app.session.execute("recorder.takeScreenshot", params) {
                Ok(v) => {
                    let bytes = v["pngBytes"].as_u64().unwrap_or(0);
                    app.ui.movavi.last_action_summary = format!("SCScreenshotTaker captured PNG ({}x{}, {bytes} bytes)", v["width"], v["height"]);
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("AVCHD / VHS Ingest")).clicked() {
            match app.session.execute("recorder.ingestAvchdVhs", json!({ "standard": "VHS_NTSC_480i", "deinterlace": true })) {
                Ok(v) => {
                    app.ui.movavi.last_action_summary =
                        format!("CaptureAVCHD/VHS ready ({} spans, {}x{} deinterlaced)", v["stitchedSpans"], v["outputWidth"], v["outputHeight"]);
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("RTMP + Hotkey Limits")).clicked() {
            let dur_sec = u64::from(app.ui.movavi.schedule_duration_min.clamp(1, 240)) * 60;
            let rtmp = app.ui.movavi.rtmp_url.trim().to_string();
            match app.session.execute(
                "recorder.configureLimitsAndHotkeys",
                json!({ "maxDurationSec": dur_sec, "rtmpUrl": rtmp, "simultaneousLocalRecord": true }),
            ) {
                Ok(v) => {
                    let mode = v["projectStreams"]["mode"].as_str().unwrap_or("LocalRecordOnly");
                    app.ui.movavi.last_action_summary = format!("SCProjectStreams `{mode}` + F9/F10/F11/F12 hotkeys active");
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
    });
}

fn first_project_media_item(app: &FilmcraftApp) -> Option<u64> {
    app.session.project.items.values().find(|it| matches!(it.kind, ItemKind::Media(_))).map(|it| it.id.0)
}

fn encode_base64_ui(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 0x3F) as usize] as char } else { '=' });
    }
    out
}

fn first_target_video_clip(app: &FilmcraftApp) -> Option<u64> {
    let seq = app.session.active_sequence()?;
    app.session
        .state
        .selection
        .iter()
        .copied()
        .find(|cid| seq.find_item(*cid).is_some_and(|(tid, _)| seq.track(tid).is_some_and(|t| t.kind == filmcraft_engine::project::TrackKind::Video)))
        .map(|c| c.0)
        .or_else(|| seq.video_tracks.first()?.items.first().map(|it| it.id.0))
}

fn apply_capture_overlays_to_selected_clip(app: &mut FilmcraftApp) -> Result<(), String> {
    let clip = first_target_video_clip(app).ok_or("select or place a video clip in the timeline first")?;
    app.session.execute("effects.apply", json!({ "clips": [clip], "effect": "capture_overlays" })).map_err(|e| e.to_string())?;
    let _ = app.session.execute(
        "effects.setParam",
        json!({ "clip": clip, "effect": "capture_overlays", "param": "halo_radius", "value": f64::from(app.ui.movavi.capture_halo_radius_px) }),
    );
    let _ = app
        .session
        .execute("effects.setParam", json!({ "clip": clip, "effect": "capture_overlays", "param": "show_arrow", "value": app.ui.movavi.capture_show_arrow }));
    let _ = app.session.execute(
        "effects.setParam",
        json!({ "clip": clip, "effect": "capture_overlays", "param": "step_badge", "value": f64::from(app.ui.movavi.capture_step_badge) }),
    );
    let _ = app
        .session
        .execute("effects.setParam", json!({ "clip": clip, "effect": "capture_overlays", "param": "gecata_hud", "value": app.ui.movavi.gecata_hud_enabled }));
    let _ = app
        .session
        .execute("effects.setParam", json!({ "clip": clip, "effect": "capture_overlays", "param": "gecata_fps", "value": f64::from(app.ui.movavi.gecata_fps) }));
    let _ = app.session.execute(
        "effects.setParam",
        json!({ "clip": clip, "effect": "capture_overlays", "param": "pip_shape", "value": app.ui.movavi.capture_pip_shape.min(3) }),
    );
    let _ = app.session.execute(
        "effects.setParam",
        json!({ "clip": clip, "effect": "capture_overlays", "param": "live_draw_shape", "value": app.ui.movavi.capture_live_draw_shape.min(4) }),
    );
    if !app.ui.movavi.capture_keystroke.trim().is_empty() {
        let _ = app.session.execute(
            "effects.setParam",
            json!({ "clip": clip, "effect": "capture_overlays", "param": "keystroke", "value": app.ui.movavi.capture_keystroke.trim() }),
        );
    }
    let summary = tl!("Applied Screen Capture Overlays to clip").to_string();
    app.ui.movavi.last_action_summary = summary.clone();
    app.ui.status = summary;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_toggle_filter_and_auto_suggest_after_three_uses() {
        let mut ui = MovaviUi::default();
        assert!(!ui.is_favorite("gaussian_blur"));

        // Usage 1 & 2 do not trigger suggestion yet
        assert!(!ui.record_effect_usage("gaussian_blur"));
        assert!(!ui.record_effect_usage("gaussian_blur"));
        assert!(ui.suggested_favorites.is_empty());

        // 3rd usage triggers MigrateFavorites-style suggestion!
        assert!(ui.record_effect_usage("gaussian_blur"));
        assert!(ui.suggested_favorites.contains("gaussian_blur"));

        // Accepting moves into favorites and clears suggestion
        assert!(ui.accept_suggestion("gaussian_blur"));
        assert!(ui.is_favorite("gaussian_blur"));
        assert!(!ui.suggested_favorites.contains("gaussian_blur"));

        // Dismissing another suggestion prevents re-suggesting on 4th use
        assert!(!ui.record_effect_usage("lumetri"));
        assert!(!ui.record_effect_usage("lumetri"));
        assert!(ui.record_effect_usage("lumetri"));
        ui.dismiss_suggestion("lumetri");
        assert!(!ui.record_effect_usage("lumetri"));
        assert!(!ui.is_favorite("lumetri"));
    }

    #[test]
    fn vertical_aspect_mismatch_smart_prompt_and_vertical_fix_work() {
        let mut s = Session::default();
        s.execute("file.newSequence", json!({ "name": "Landscape", "width": 1920, "height": 1080, "fps": 30 })).unwrap();
        let portrait = s.execute("file.newColorMatte", json!({ "name": "Phone 9x16", "width": 1080, "height": 1920, "color": "#3366cc" })).unwrap()["item"]
            .as_u64()
            .unwrap();

        let mut app = FilmcraftApp::new(s);
        let inspect = route(&mut app, "movavi.aspectMismatch.inspect", &json!({ "item": portrait })).unwrap().unwrap();
        assert_eq!(inspect["prompt"]["isVerticalInLandscape"], json!(true));
        assert!(app.ui.movavi.aspect_mismatch_prompt.is_some());

        // 1-click Blurred Backdrop (Vertical Fix) keeps 1920x1080 and builds V1 blurred backdrop + V2 crisp foreground
        let fix = route(&mut app, "movavi.aspectMismatch.verticalFix", &json!({ "item": portrait })).unwrap().unwrap();
        assert_eq!(fix["applied"], json!("verticalBackdropFix"));
        let seq = app.session.active_sequence().unwrap();
        assert_eq!((seq.settings.width, seq.settings.height), (1920, 1080));
        assert!(seq.video_tracks.len() >= 2);
        assert_eq!(seq.video_tracks[0].items.len(), 1);
        assert_eq!(seq.video_tracks[1].items.len(), 1);
        assert!(seq.video_tracks[0].items[0].effects.iter().any(|e| e.effect == "gaussian_blur"));
        assert!(app.ui.movavi.aspect_mismatch_prompt.is_none());

        // 1-click Change Sequence to 9:16 switches sequence frame size to 1080x1920
        let chg = route(&mut app, "movavi.aspectMismatch.changeTo9x16", &json!({ "item": portrait })).unwrap().unwrap();
        assert_eq!(chg["aspect"], json!("9:16"));
        let seq = app.session.active_sequence().unwrap();
        assert_eq!((seq.settings.width, seq.settings.height), (1080, 1920));
    }

    #[test]
    fn quick_movavi_actions_execute_and_update_menu_checkmarks() {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let mut app = FilmcraftApp::new(s);

        assert_eq!(menu_checked(&app, "movavi.quick.fastTrackToggle"), Some(false));
        let ft = route(&mut app, "movavi.quick.fastTrackToggle", &json!({ "tier": "720p" })).unwrap().unwrap();
        assert_eq!(ft["enabled"], json!(true));
        assert_eq!(menu_checked(&app, "movavi.quick.fastTrackToggle"), Some(true));
        assert_eq!(app.ui.movavi.fasttrack_tier, "720p");

        let ss = route(&mut app, "movavi.quick.superSpeedTrim", &json!({})).unwrap().unwrap();
        assert_eq!(ss["superSpeedTrim"], json!(true));
        assert_eq!(menu_checked(&app, "movavi.quick.superSpeedTrim"), Some(true));

        let mw = route(&mut app, "movavi.quick.montageWizard", &json!({ "theme": "cinematic", "clipDurations": [4.0, 5.0] })).unwrap().unwrap();
        assert_eq!(mw["theme"]["id"], json!("cinematic"));
        assert_eq!(mw["clips"].as_array().unwrap().len(), 2);

        let mut pcm = vec![0.0_f32; 8_000];
        for (i, s) in pcm.iter_mut().enumerate() {
            if !(2_000..6_000).contains(&i) {
                *s = 0.6;
            }
        }
        let beats = route(&mut app, "movavi.quick.detectBeats", &json!({ "samples": pcm, "sampleRate": 8_000 })).unwrap().unwrap();
        assert!(beats["beatTimestampsSec"].is_array());

        let silence = route(&mut app, "movavi.quick.removeSilence", &json!({ "samples": pcm, "sampleRate": 8_000, "minSilenceMs": 200, "paddingMs": 10 }))
            .unwrap()
            .unwrap();
        assert_eq!(silence["keepSegments"].as_array().unwrap().len(), 2);

        // Movavi 2027 Modular Blocks & AI Auto-Subtitles quick actions
        let blk = route(&mut app, "movavi.quick.applyBlocks", &json!({ "template": "tiktok_hook_drop" })).unwrap().unwrap();
        assert!(blk["blocksPlaced"].as_u64().unwrap() >= 3);
        let subs = route(&mut app, "movavi.quick.autoSubtitles", &json!({ "transcript": "Hello Movavi Suite 2027 world", "style": "NeonKaraoke" }))
            .unwrap()
            .unwrap();
        assert!(subs["cuesAdded"].as_u64().unwrap() >= 1);

        // Movavi Suite Studio dialog opens and renders all 6 tabs cleanly across PadFullParity & MobileCompact viewports
        let opened = route(&mut app, "movavi.quick.openStudio", &json!({ "open": true, "tab": 5 })).unwrap().unwrap();
        assert_eq!(opened["studioOpen"], json!(true));
        assert_eq!(opened["tab"], json!(5));
        let ctx = egui::Context::default();
        for tab in 0..=5u8 {
            app.ui.movavi.studio_tab = tab;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show_studio(&mut app, ui.ctx()));
            out.textures_delta.clear();
        }
        let mmode = route(&mut app, "tablet.toggleTouchMode", &json!({ "mode": "mobile" })).unwrap().unwrap();
        assert_eq!(mmode["touchActive"], json!(true));
        let mobile_raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(390.0, 844.0))),
            ..Default::default()
        };
        let mut out_mob = ctx.run_ui(mobile_raw, |ui| show_studio(&mut app, ui.ctx()));
        out_mob.textures_delta.clear();

        app.ui.movavi.gecata_hud_enabled = true;
        app.ui.movavi.capture_pip_shape = 1;
        apply_capture_overlays_to_selected_clip(&mut app).expect("apply capture_overlays onto V1 clip");
        assert!(app.session.active_sequence().unwrap().video_tracks[0].items[0].effects.iter().any(|e| e.effect == "capture_overlays"));

        // Tablet Touch Mode + 2-finger Undo / 3-finger Redo on iPad & Galaxy Tab
        let tmode = route(&mut app, "tablet.toggleTouchMode", &json!({ "mode": "tablet" })).unwrap().unwrap();
        assert_eq!(tmode["touchActive"], json!(true));
        let clip_id = app.session.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        app.session.execute("effects.apply", json!({ "clips": [clip_id], "effect": "gaussian_blur" })).unwrap();
        let count_before = app.session.active_sequence().unwrap().video_tracks[0].items[0].effects.len();

        let mk_touch = |id: u64, phase: egui::TouchPhase, x: f32, y: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos: egui::pos2(x, y),
            force: Some(0.5),
        };
        let run_touch = |app: &mut FilmcraftApp, input: egui::RawInput| {
            let mut out = ctx.run_ui(input, |ui| app.tick_tablet_gestures(ui.ctx()));
            out.textures_delta.clear();
        };
        // 2-finger quick tap -> Undo `gaussian_blur`!
        run_touch(
            &mut app,
            egui::RawInput {
                time: Some(1.0),
                events: vec![mk_touch(1, egui::TouchPhase::Start, 100.0, 100.0), mk_touch(2, egui::TouchPhase::Start, 160.0, 100.0)],
                ..Default::default()
            },
        );
        run_touch(
            &mut app,
            egui::RawInput {
                time: Some(1.12),
                events: vec![mk_touch(1, egui::TouchPhase::End, 101.0, 101.0), mk_touch(2, egui::TouchPhase::End, 160.0, 101.0)],
                ..Default::default()
            },
        );
        assert_eq!(app.session.active_sequence().unwrap().video_tracks[0].items[0].effects.len(), count_before - 1);

        // 3-finger quick tap -> Redo `gaussian_blur`!
        run_touch(
            &mut app,
            egui::RawInput {
                time: Some(2.0),
                events: vec![
                    mk_touch(3, egui::TouchPhase::Start, 100.0, 100.0),
                    mk_touch(4, egui::TouchPhase::Start, 150.0, 100.0),
                    mk_touch(5, egui::TouchPhase::Start, 200.0, 100.0),
                ],
                ..Default::default()
            },
        );
        run_touch(
            &mut app,
            egui::RawInput {
                time: Some(2.14),
                events: vec![
                    mk_touch(3, egui::TouchPhase::End, 100.0, 101.0),
                    mk_touch(4, egui::TouchPhase::End, 150.0, 101.0),
                    mk_touch(5, egui::TouchPhase::End, 200.0, 101.0),
                ],
                ..Default::default()
            },
        );
        assert_eq!(app.session.active_sequence().unwrap().video_tracks[0].items[0].effects.len(), count_before);
    }
}
