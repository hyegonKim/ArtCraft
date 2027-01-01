//! Event-menu operation windows: Beat Analysis, Tempo Operations, Time Operations, MIDI
//! Operations and MIDI Real-Time Properties. Each is a small form over engine commands.

use crate::SoundApp;
use crate::theme::Tokens;
use egui::vec2;
use serde_json::{Value, json};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OpsState {
    pub beat_sensitivity: f32,
    pub beat_separate: bool,
    pub beat_set_tempo: bool,
    pub beat_result: String,
    pub tempo_curve: String,
    pub tempo_start: f64,
    pub tempo_end: f64,
    pub time_op: String,
    pub time_seconds: f64,
    pub meter_num: u32,
    pub meter_den: u32,
    pub midi_op: String,
    pub quant_grid: String,
    pub quant_strength: f64,
    pub quant_swing: f64,
    pub transpose: i64,
    pub velocity_add: i64,
    pub rtp_velocity: i64,
    pub rtp_transpose: i64,
    pub rtp_duration: f64,
    pub rtp_delay: i64,
    /// The MIDI tracks the Real-Time Properties form was last filled from, and the values it read:
    /// the form re-reads the tracks when either changes (#444).
    pub rtp_targets: Vec<soundcraft_model::TrackId>,
    pub rtp_loaded: Option<RtpValues>,
    pub identify_bars: u32,
    pub movavi_denoise_profile: String,
    pub movavi_denoise_intensity: f32,
    pub movavi_voice_preset: String,
    pub movavi_voice_mix: f32,
    pub movavi_silence_db: f64,
    pub movavi_min_silence_ms: u32,
    pub movavi_mpack_path: String,
    pub movavi_eq_preset: String,
    pub movavi_duck_db: f32,
    pub movavi_status: String,
}

impl Default for OpsState {
    fn default() -> Self {
        OpsState {
            beat_sensitivity: 0.5,
            beat_separate: true,
            beat_set_tempo: false,
            beat_result: String::new(),
            tempo_curve: "linear".into(),
            tempo_start: 100.0,
            tempo_end: 120.0,
            time_op: "insert".into(),
            time_seconds: 4.0,
            meter_num: 4,
            meter_den: 4,
            midi_op: "quantize".into(),
            quant_grid: "1/16".into(),
            quant_strength: 100.0,
            quant_swing: 0.0,
            transpose: 12,
            velocity_add: 10,
            rtp_velocity: 0,
            rtp_transpose: 0,
            rtp_duration: 100.0,
            rtp_delay: 0,
            rtp_targets: Vec::new(),
            rtp_loaded: None,
            identify_bars: 1,
            movavi_denoise_profile: "speech_clarity".into(),
            movavi_denoise_intensity: 0.75,
            movavi_voice_preset: "radio".into(),
            movavi_voice_mix: 1.0,
            movavi_silence_db: -48.0,
            movavi_min_silence_ms: 100,
            movavi_mpack_path: String::new(),
            movavi_eq_preset: "voice_presence".into(),
            movavi_duck_db: -12.0,
            movavi_status: String::new(),
        }
    }
}

fn result_line(ui: &mut egui::Ui, r: &Result<Value, String>) {
    match r {
        Ok(v) => {
            let s = v.to_string();
            ui.label(egui::RichText::new(if s.len() > 160 { format!("{}…", &s[..160]) } else { s }).small().color(Tokens::current().counter_text));
        }
        Err(e) => {
            ui.label(egui::RichText::new(e).small().color(Tokens::current().rec));
        }
    }
}

pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    beat_detective(app, ctx);
    movavi_studio(app, ctx);
    tempo_ops(app, ctx);
    time_ops(app, ctx);
    midi_ops(app, ctx);
    rtp(app, ctx);
}

const DENOISE_PROFILES: &[(&str, &str)] = &[
    ("speech_clarity", "Speech Clarity"),
    ("wind", "Wind Removal"),
    ("hiss", "Tape / Mic Hiss"),
    ("hum_50hz", "50 Hz Mains Hum"),
    ("hum_60hz", "60 Hz Mains Hum"),
    ("room_echo", "Room Echo / Dereverb"),
];

const VOICE_PRESETS: &[(&str, &str)] = &[
    ("robot", "Robot"),
    ("chipmunk", "Chipmunk"),
    ("deep_voice", "Deep Voice"),
    ("radio", "Vintage Radio"),
    ("telephone", "Telephone"),
    ("echo_cave", "Echo Cave"),
    ("alien", "Alien"),
];

const EQ_REVERB_PRESETS: &[(&str, &str)] = &[
    ("voice_presence", "Voice Presence EQ"),
    ("podcast_warmth", "Podcast Warmth EQ"),
    ("bass_boost", "Bass Boost EQ"),
    ("de_muffle", "De-Muffle Clarity EQ"),
    ("treble_air", "Treble Air EQ"),
    ("studio_room_reverb", "Studio Room Reverb"),
    ("concert_hall_reverb", "Concert Hall Reverb"),
];

fn movavi_studio(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_movavi_studio;
    if !open {
        return;
    }
    let layout = app.tablet_gestures.responsive_layout(ctx.content_rect().size());
    let win = craft_tablet_host::configure_studio_window(egui::Window::new("Movavi Audio Studio"), ctx, &app.tablet_gestures, 540.0);
    win.open(&mut open).show(ctx, |ui| {
        let bar = craft_tablet_host::touch_quick_bar(ui, &mut app.tablet_gestures, &mut app.ui.tablet_mode);
        if bar.undo {
            let _ = app.run("edit.undo", json!({}));
        } else if bar.redo {
            let _ = app.run("edit.redo", json!({}));
        }
        ui.separator();

        let mut tab = app.ui.movavi_studio_tab.min(5);
        craft_tablet_host::touch_tab_strip(
            ui,
            &mut tab,
            &[
                "1-Click Denoise",
                "Voice Changer",
                "Beat & .mpack",
                "Duck, Sync & EQ",
                "Plug-ins & Touch",
                "Logic Pro 13 & AU",
            ],
            app.tablet_gestures.is_touch_mode_active(),
        );
        app.ui.movavi_studio_tab = tab;
        ui.separator();

        egui::ScrollArea::vertical().id_salt("sc_movavi_body").auto_shrink([false, true]).show(ui, |ui| match app.ui.movavi_studio_tab {
            0 => show_movavi_denoise_tab(app, ui),
            1 => show_movavi_voice_tab(app, ui),
            2 => show_movavi_beats_tab(app, ui),
            3 => show_movavi_duck_sync_eq_tab(app, ui),
            4 => show_movavi_plugins_touch_tab(app, ui, layout),
            _ => show_apple_logic_tab(app, ui),
        });

        if !app.ops.movavi_status.is_empty() {
            ui.separator();
            ui.label(egui::RichText::new(&app.ops.movavi_status).small().color(Tokens::current().counter_text));
        }
    });
    app.ui.show_movavi_studio = open;
}

fn show_movavi_denoise_tab(app: &mut SoundApp, ui: &mut egui::Ui) {
    let current_label = DENOISE_PROFILES
        .iter()
        .find(|&&(id, _)| id == app.ops.movavi_denoise_profile)
        .map_or(app.ops.movavi_denoise_profile.as_str(), |&(_, label)| label);
    craft_ui::ComboBox::from_label("Noise Profile").selected_text(current_label).show_ui(ui, |ui| {
        for &(id, label) in DENOISE_PROFILES {
            ui.selectable_value(&mut app.ops.movavi_denoise_profile, id.to_string(), label);
        }
    });
    ui.add(egui::Slider::new(&mut app.ops.movavi_denoise_intensity, 0.0..=1.0).text("Intensity"));
    ui.horizontal(|ui| {
        if ui.button(egui::RichText::new("Apply 1-Click Denoise").strong()).clicked() {
            let res =
                app.run("audio.movaviDenoise", json!({"profile": app.ops.movavi_denoise_profile, "intensity": app.ops.movavi_denoise_intensity}));
            app.ops.movavi_status = match res {
                Ok(v) => {
                    let count = v["processedClips"].as_u64().or_else(|| v["processed"].as_u64()).unwrap_or(0);
                    format!("Denoise ({}) applied to {count} clip(s)", app.ops.movavi_denoise_profile)
                }
                Err(e) => e,
            };
        }
        if ui.button("Undo").clicked() {
            let _ = app.run("edit.undo", json!({}));
        }
    });
}

fn show_movavi_voice_tab(app: &mut SoundApp, ui: &mut egui::Ui) {
    let current_label =
        VOICE_PRESETS.iter().find(|&&(id, _)| id == app.ops.movavi_voice_preset).map_or(app.ops.movavi_voice_preset.as_str(), |&(_, label)| label);
    craft_ui::ComboBox::from_label("Voice Preset").selected_text(current_label).show_ui(ui, |ui| {
        for &(id, label) in VOICE_PRESETS {
            ui.selectable_value(&mut app.ops.movavi_voice_preset, id.to_string(), label);
        }
    });
    ui.add(egui::Slider::new(&mut app.ops.movavi_voice_mix, 0.0..=1.0).text("Wet / Dry Mix"));
    ui.horizontal(|ui| {
        if ui.button(egui::RichText::new("Apply Voice Changer").strong()).clicked() {
            let res = app.run("audio.voiceChanger", json!({"preset": app.ops.movavi_voice_preset, "mix": app.ops.movavi_voice_mix}));
            app.ops.movavi_status = match res {
                Ok(v) => {
                    let count = v["processedClips"].as_u64().or_else(|| v["processed"].as_u64()).unwrap_or(0);
                    format!("Voice Changer ({}) applied to {count} clip(s)", app.ops.movavi_voice_preset)
                }
                Err(e) => e,
            };
        }
        if ui.button("Undo").clicked() {
            let _ = app.run("edit.undo", json!({}));
        }
    });
}

fn show_movavi_beats_tab(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.add(egui::Slider::new(&mut app.ops.movavi_silence_db, -80.0..=-12.0).text("Silence Threshold (dB)"));
    ui.horizontal(|ui| {
        ui.label("Minimum Silence:");
        ui.add(egui::DragValue::new(&mut app.ops.movavi_min_silence_ms).range(20..=5_000).suffix(" ms"))
            .accessible_name("Minimum silence duration (ms)");
    });
    ui.horizontal(|ui| {
        if ui.button(egui::RichText::new("Detect Beats & Silence").strong()).clicked() {
            let res = app.run(
                "audio.detectBeats",
                json!({"silence_threshold_db": app.ops.movavi_silence_db, "min_silence_ms": app.ops.movavi_min_silence_ms}),
            );
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "BPM: {:.1} · Beats: {} · Silence regions: {}",
                    v["bpm"].as_f64().unwrap_or(0.0),
                    v["beatCount"].as_u64().unwrap_or(0),
                    v["silenceRegions"].as_array().map_or(0, Vec::len),
                ),
                Err(e) => e,
            };
        }
        if ui.button("Stamp Beat Markers").clicked() {
            let res = app.run(
                "audio.applyBeatMarkers",
                json!({"silence_threshold_db": app.ops.movavi_silence_db, "min_silence_ms": app.ops.movavi_min_silence_ms}),
            );
            app.ops.movavi_status = match res {
                Ok(v) => format!("Stamped {} beat marker(s) ({:.1} BPM)", v["markersAdded"].as_u64().unwrap_or(0), v["bpm"].as_f64().unwrap_or(0.0)),
                Err(e) => e,
            };
        }
    });
    ui.horizontal(|ui| {
        if ui.button("Strip Silence").clicked() {
            let res = app.run(
                "audio.stripSilence",
                json!({"silence_threshold_db": app.ops.movavi_silence_db, "min_silence_ms": app.ops.movavi_min_silence_ms, "ripple": true}),
            );
            app.ops.movavi_status = match res {
                Ok(v) => format!("Stripped silence: kept {} segment(s)", v["segmentsKept"].as_u64().unwrap_or(0)),
                Err(e) => e,
            };
        }
        if ui.button("Undo").clicked() {
            let _ = app.run("edit.undo", json!({}));
        }
    });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(".mpack:");
        ui.text_edit_singleline(&mut app.ops.movavi_mpack_path);
        if ui.button("Import Audio Pack").clicked() {
            let path = app.ops.movavi_mpack_path.trim().to_string();
            let res = app.run("audio.importMovaviPack", json!({ "path": path }));
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "Imported {} audio clip(s) from .mpack",
                    v["importedSounds"].as_u64().or_else(|| v["importedClips"].as_u64()).unwrap_or(0)
                ),
                Err(e) => e,
            };
        }
    });
}

fn show_movavi_duck_sync_eq_tab(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.add(egui::Slider::new(&mut app.ops.movavi_duck_db, -36.0..=-2.0).text("Music Ducking (dB)"));
    ui.horizontal(|ui| {
        if ui.button(egui::RichText::new("Auto-Duck Music").strong()).clicked() {
            let res = app.run("audio.movaviAutoDuck", json!({ "duckDb": app.ops.movavi_duck_db }));
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "Auto-Ducked {} music clip(s) across {} speech segment(s)",
                    v["duckedClips"].as_u64().unwrap_or(0),
                    v["speechRegions"].as_u64().unwrap_or(0),
                ),
                Err(e) => e,
            };
        }
        if ui.button("Sync Tracks by Waveform").clicked() {
            let res = app.run("audio.movaviSyncTracks", json!({ "maxLagSec": 10.0 }));
            app.ops.movavi_status = match res {
                Ok(v) => format!("Synced clip #{}: shift {:.1} ms", v["targetClip"], v["shiftMs"].as_f64().unwrap_or(0.0)),
                Err(e) => e,
            };
        }
    });
    ui.separator();
    let cur_eq = EQ_REVERB_PRESETS
        .iter()
        .find(|&&(id, _)| id == app.ops.movavi_eq_preset)
        .map_or(app.ops.movavi_eq_preset.as_str(), |&(_, lbl)| lbl);
    craft_ui::ComboBox::from_label("EQ / Reverb Preset").selected_text(cur_eq).show_ui(ui, |ui| {
        for &(id, lbl) in EQ_REVERB_PRESETS {
            ui.selectable_value(&mut app.ops.movavi_eq_preset, id.to_string(), lbl);
        }
    });
    ui.horizontal(|ui| {
        if ui.button(egui::RichText::new("Apply EQ / Reverb").strong()).clicked() {
            let res = app.run("audio.movaviEqReverb", json!({ "preset": app.ops.movavi_eq_preset, "mix": app.ops.movavi_voice_mix }));
            app.ops.movavi_status = match res {
                Ok(v) => format!("Applied `{}` to {} clip(s)", app.ops.movavi_eq_preset, v["processedClips"].as_u64().unwrap_or(0)),
                Err(e) => e,
            };
        }
        if ui.button("Undo").clicked() {
            let _ = app.run("edit.undo", json!({}));
        }
    });
}

fn show_movavi_plugins_touch_tab(app: &mut SoundApp, ui: &mut egui::Ui, layout: craft_tablet_host::ResponsiveLayout) {
    ui.label(
        egui::RichText::new(format!(
            "Layout: {} · Zero-JIT W^X AudioDllHost (`FiltersSpeex.dll` / `.craftpkg` / `.clap`)",
            layout.badge()
        ))
        .strong(),
    );
    ui.label(
        egui::RichText::new(
            "Touch Gestures: 2-finger tap Undo · 3-finger tap Redo · Pinch Zoom · 2-finger Pan · Long-Press Studio · 3-finger Swipe Tabs/Scrub",
        )
        .small()
        .color(Tokens::current().counter_text),
    );
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if ui.button(egui::RichText::new("Inspect FiltersSpeex (W^X)").strong()).clicked() {
            let res = app.run("audio.movaviInspectPlugin", json!({ "sample": "FiltersSpeex.dll" }));
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "W^X Plug-in `{}` ({}) ready · {} bytes",
                    v["name"].as_str().unwrap_or("FiltersSpeex"),
                    v["id"].as_str().unwrap_or("clap"),
                    v["byteLen"].as_u64().unwrap_or(0),
                ),
                Err(e) => e,
            };
        }
        if ui.button("Apply Movavi Audio Plug-in (W^X)").clicked() {
            let res = app.run("audio.movaviApplyPlugin", json!({ "sample": "FiltersSpeex.dll", "mix": app.ops.movavi_voice_mix * 100.0 }));
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "Applied W^X `{}` to {} clip(s)",
                    v["plugin"].as_str().unwrap_or("FiltersSpeex.dll"),
                    v["processedClips"].as_u64().unwrap_or(0),
                ),
                Err(e) => e,
            };
        }
    });
    ui.separator();
    ui.label(egui::RichText::new("Movavi Bazaar Offline Starter Packs (Mobile & Pad Ready)").strong());
    ui.horizontal_wrapped(|ui| {
        if ui.button("Install Podcast Stingers & SFX (.mpack)").clicked() {
            let res = app.run("audio.movaviInstallBazaarPack", json!({ "packId": "bazaar.podcast_sfx" }));
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "Installed `{}` ({} sound(s))",
                    v["packTitle"].as_str().unwrap_or("Podcast SFX"),
                    v["importedSounds"].as_u64().unwrap_or(0),
                ),
                Err(e) => e,
            };
        }
        if ui.button("Install Cinematic Whooshes (.mpack)").clicked() {
            let res = app.run("audio.movaviInstallBazaarPack", json!({ "packId": "bazaar.cinematic_whooshes" }));
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "Installed `{}` ({} sound(s))",
                    v["packTitle"].as_str().unwrap_or("Cinematic Whooshes"),
                    v["importedSounds"].as_u64().unwrap_or(0),
                ),
                Err(e) => e,
            };
        }
    });
}

fn show_apple_logic_tab(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new("Apple Logic Pro 13 · MainStage 5 · AudioUnit (.component W^X)").strong());
    ui.horizontal(|ui| {
        ui.label("Bundle / CAF:");
        ui.text_edit_singleline(&mut app.ops.movavi_mpack_path);
        if ui.button("Import .logicx/.band/.concert").clicked() {
            let path = app.ops.movavi_mpack_path.trim().to_string();
            let res = app.run("logic.importProject", json!({ "path": path }));
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "Imported `{}` ({} track(s), {:.1} BPM)",
                    v["title"].as_str().unwrap_or("Logic Project"),
                    v["tracksImported"].as_u64().unwrap_or(0),
                    v["tempoBpm"].as_f64().unwrap_or(120.0),
                ),
                Err(e) => e,
            };
        }
        if ui.button("Import .caf Loop").clicked() {
            let path = app.ops.movavi_mpack_path.trim().to_string();
            let res = app.run("logic.inspectAppleLoop", json!({ "path": path, "placeOnTrack": true }));
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "Apple Loop CAF: {:.1} BPM · key {}",
                    v["tempoBpm"].as_f64().unwrap_or(120.0),
                    v["rootKey"].as_str().unwrap_or("C"),
                ),
                Err(e) => e,
            };
        }
    });
    ui.separator();
    ui.label(egui::RichText::new("Logic Pro 13 Stem Splitter, ChromaGlow & Mastering Assistant").strong());
    ui.horizontal_wrapped(|ui| {
        if ui.button(egui::RichText::new("4-Stem Splitter (Vocals/Drums/Bass/Other)").strong()).clicked() {
            let res = app.run("logic.stemSplit", json!({}));
            app.ops.movavi_status = match res {
                Ok(v) => format!("Created {} lossless stem track(s)", v["stemsCreated"].as_u64().unwrap_or(4)),
                Err(e) => e,
            };
        }
        for (model, label) in [
            ("modern_tube", "ChromaGlow: Modern Tube"),
            ("magnetic", "ChromaGlow: Magnetic"),
            ("retro_tube", "ChromaGlow: Retro Tube"),
        ] {
            if ui.button(label).clicked() {
                let res = app.run("logic.chromaGlow", json!({ "model": model, "drivePct": 55.0, "mixPct": 85.0 }));
                app.ops.movavi_status = match res {
                    Ok(v) => format!("ChromaGlow (`{model}`) applied to {} clip(s)", v["processedClips"].as_u64().unwrap_or(0)),
                    Err(e) => e,
                };
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (character, label) in [
            ("clean", "Mastering: Clean"),
            ("valve", "Mastering: Valve"),
            ("punch", "Mastering: Punch"),
            ("transparent", "Mastering: Transparent"),
        ] {
            if ui.button(label).clicked() {
                let res = app.run("logic.masteringAssistant", json!({ "character": character, "ceilingDb": -1.0, "widthPct": 108.0 }));
                app.ops.movavi_status = match res {
                    Ok(v) => format!(
                        "Mastering Assistant (`{character}`): {:.1} LUFS",
                        v["integratedLufs"].as_f64().unwrap_or(-14.0),
                    ),
                    Err(e) => e,
                };
            }
        }
    });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if ui.button(egui::RichText::new("Inspect ChromaGlow.component (AU W^X)").strong()).clicked() {
            let res = app.run("logic.inspectAudioUnit", json!({ "sample": "ChromaGlow.component" }));
            app.ops.movavi_status = match res {
                Ok(v) => format!(
                    "AudioUnit `{}` ({}) Zero-JIT W^X ready",
                    v["name"].as_str().unwrap_or("ChromaGlow"),
                    v["componentType"].as_str().unwrap_or("aufx"),
                ),
                Err(e) => e,
            };
        }
        if ui.button("Apply AudioUnit (W^X)").clicked() {
            let res = app.run("logic.applyAudioUnit", json!({ "sample": "ChromaGlow.component", "mixPct": 80.0 }));
            app.ops.movavi_status = match res {
                Ok(v) => format!("Applied AudioUnit to {} clip(s)", v["processedClips"].as_u64().unwrap_or(0)),
                Err(e) => e,
            };
        }
        if ui.button("Build MainStage 5 Rig (.concert)").clicked() {
            let res = app.run("mainstage.buildConcert", json!({ "title": "ArtCraft Live Rig", "tempoBpm": 124.0 }));
            app.ops.movavi_status = match res {
                Ok(v) => format!("Built MainStage 5 `.concert` ({} MIDI zone(s))", v["zoneCount"].as_u64().unwrap_or(2)),
                Err(e) => e,
            };
        }
    });
}

/// Beat Analysis window: sensitivity, separate and set-tempo options, Analyze and Apply results, and Identify Beat.
fn beat_detective(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_beat_detective;
    if !open {
        return;
    }
    egui::Window::new("Beat Analysis").open(&mut open).default_size(vec2(360.0, 220.0)).show(ctx, |ui| {
        ui.label("Analyses the edit selection on the selected tracks.");
        ui.add(egui::Slider::new(&mut app.ops.beat_sensitivity, 0.0..=1.0).text("Sensitivity"));
        crate::widgets::checkbox(ui, &mut app.ops.beat_separate, "Separate clips at detected beats");
        crate::widgets::checkbox(ui, &mut app.ops.beat_set_tempo, "Set the session tempo from the beats");
        ui.horizontal(|ui| {
            if ui.button("Analyze").clicked() {
                let r = app.run("event.beat_detective", json!({"sensitivity": app.ops.beat_sensitivity, "separate": false, "set_tempo": false}));
                app.ops.beat_result = r.map_or_else(|e| e, |v| v.to_string());
            }
            if ui.button(egui::RichText::new("Apply").strong()).clicked() {
                let r = app.run(
                    "event.beat_detective",
                    json!({"sensitivity": app.ops.beat_sensitivity, "separate": app.ops.beat_separate, "set_tempo": app.ops.beat_set_tempo}),
                );
                app.ops.beat_result = r.map_or_else(|e| e, |v| v.to_string());
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Identify Beat: selection is");
            ui.add(egui::DragValue::new(&mut app.ops.identify_bars).range(1..=64)).accessible_name("Identify beat bars");
            ui.label("bar(s)");
            if ui.button("Set Tempo").clicked() {
                let r = app.run("event.identify_beat", json!({"bars": app.ops.identify_bars}));
                app.ops.beat_result = r.map_or_else(|e| e, |v| v.to_string());
            }
        });
        if !app.ops.beat_result.is_empty() {
            let s = app.ops.beat_result.clone();
            ui.label(egui::RichText::new(if s.len() > 300 { format!("{}…", &s[..300]) } else { s }).small());
        }
    });
    app.ui.show_beat_detective = open;
}

/// Command the Tempo Operations Apply button sends. Stretch uses `factor = start / end`
/// so a lower end BPM lengthens the selection (`event.tempo_stretch` has no `end_bpm`).
pub(crate) fn tempo_ops_apply(curve: &str, start_bpm: f64, end_bpm: f64) -> (&'static str, Value) {
    let start = if start_bpm.is_finite() { start_bpm.max(1.0) } else { 1.0 };
    let end = if end_bpm.is_finite() { end_bpm.max(1.0) } else { 1.0 };
    match curve {
        "constant" => ("event.tempo_constant", json!({"bpm": start_bpm})),
        "parabolic" => ("event.tempo_parabolic", json!({"start_bpm": start_bpm, "end_bpm": end_bpm})),
        "s-curve" => ("event.tempo_s_curve", json!({"start_bpm": start_bpm, "end_bpm": end_bpm})),
        "scale" => ("event.tempo_scale", json!({"factor": end / start})),
        "stretch" => ("event.tempo_stretch", json!({"factor": start / end})),
        _ => ("event.tempo_linear", json!({"start_bpm": start_bpm, "end_bpm": end_bpm})),
    }
}

/// Tempo Operations window: choose a curve and start/end tempo, then dispatch its command using the edit selection.
/// Constant sends only the start BPM; without a nonempty range, its command defaults to sample zero.
fn tempo_ops(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_tempo_ops;
    if !open {
        return;
    }
    egui::Window::new("Tempo Operations").open(&mut open).default_size(vec2(360.0, 200.0)).show(ctx, |ui| {
        craft_ui::ComboBox::from_label("Curve").selected_text(app.ops.tempo_curve.clone()).show_ui(ui, |ui| {
            for c in ["constant", "linear", "parabolic", "s-curve", "scale", "stretch"] {
                ui.selectable_value(&mut app.ops.tempo_curve, c.to_string(), c);
            }
        });
        ui.add(egui::DragValue::new(&mut app.ops.tempo_start).range(5.0..=999.0).prefix("start bpm ")).accessible_name("Start tempo (BPM)");
        ui.add(egui::DragValue::new(&mut app.ops.tempo_end).range(5.0..=999.0).prefix("end bpm ")).accessible_name("End tempo (BPM)");
        ui.label(
            egui::RichText::new(
                "Applies across the edit selection (constant: at the insertion point; scale: factor = end / start; stretch: factor = start / end).",
            )
            .small(),
        );
        if ui.button(egui::RichText::new("Apply").strong()).clicked() {
            let (id, p) = tempo_ops_apply(&app.ops.tempo_curve, app.ops.tempo_start, app.ops.tempo_end);
            let r = app.run(id, p);
            result_line(ui, &r);
        }
    });
    app.ui.show_tempo_ops = open;
}

/// Time Operations window: insert a duration in seconds at the selection start, cut the edit selection, change the
/// meter, or move the song start to the selection start.
fn time_ops(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_time_ops;
    if !open {
        return;
    }
    egui::Window::new("Time Operations").open(&mut open).default_size(vec2(360.0, 200.0)).show(ctx, |ui| {
        craft_ui::ComboBox::from_label("Operation").selected_text(app.ops.time_op.clone()).show_ui(ui, |ui| {
            for c in ["insert", "cut", "change meter", "move song start"] {
                ui.selectable_value(&mut app.ops.time_op, c.to_string(), c);
            }
        });
        match app.ops.time_op.as_str() {
            "change meter" => {
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut app.ops.meter_num).range(1..=64)).accessible_name("Meter numerator");
                    ui.label("/");
                    let den = craft_ui::ComboBox::from_id_salt("den").selected_text(app.ops.meter_den.to_string()).show_ui(ui, |ui| {
                        for d in [2u32, 4, 8, 16] {
                            ui.selectable_value(&mut app.ops.meter_den, d, d.to_string());
                        }
                    });
                    den.response.accessible_name("Meter denominator");
                });
            }
            "insert" => {
                ui.add(egui::DragValue::new(&mut app.ops.time_seconds).range(0.0..=3600.0).suffix(" s")).accessible_name("Time (seconds)");
            }
            _ => {
                ui.label(egui::RichText::new("Uses the edit selection.").small());
            }
        }
        if ui.button(egui::RichText::new("Apply").strong()).clicked() {
            let at = app.engine.session().edit.selection.start;
            let r = match app.ops.time_op.as_str() {
                "insert" => app.run("event.insert_time", json!({"start": at, "length": {"seconds": app.ops.time_seconds}})),
                "cut" => app.run("event.cut_time", json!({})),
                "change meter" => app.run("event.meter", json!({"numerator": app.ops.meter_num, "denominator": app.ops.meter_den, "at": at})),
                _ => app.run("event.move_song_start", json!({"to": at})),
            };
            result_line(ui, &r);
        }
    });
    app.ui.show_time_ops = open;
}

fn midi_ops(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_midi_ops;
    if !open {
        return;
    }
    egui::Window::new("MIDI Operations").open(&mut open).default_size(vec2(360.0, 220.0)).show(ctx, |ui| {
        craft_ui::ComboBox::from_label("Operation").selected_text(app.ops.midi_op.clone()).show_ui(ui, |ui| {
            for c in ["quantize", "transpose", "change velocity", "flatten performance", "restore performance"] {
                ui.selectable_value(&mut app.ops.midi_op, c.to_string(), c);
            }
        });
        match app.ops.midi_op.as_str() {
            "quantize" => {
                craft_ui::ComboBox::from_label("Grid").selected_text(app.ops.quant_grid.clone()).show_ui(ui, |ui| {
                    for g in ["1/4", "1/8", "1/8t", "1/16", "1/16t", "1/32"] {
                        ui.selectable_value(&mut app.ops.quant_grid, g.to_string(), g);
                    }
                });
                ui.add(egui::Slider::new(&mut app.ops.quant_strength, 0.0..=100.0).text("Strength %"));
                ui.add(egui::Slider::new(&mut app.ops.quant_swing, 0.0..=100.0).text("Swing %"));
            }
            "transpose" => {
                ui.add(egui::Slider::new(&mut app.ops.transpose, -48..=48).text("Semitones"));
            }
            "change velocity" => {
                ui.add(egui::Slider::new(&mut app.ops.velocity_add, -127..=127).text("Add"));
            }
            _ => {}
        }
        ui.label(egui::RichText::new("Applies to the selected MIDI clips (or those under the selection).").small());
        if ui.button(egui::RichText::new("Apply").strong()).clicked() {
            let r = match app.ops.midi_op.as_str() {
                "quantize" => {
                    app.run("event.quantize", json!({"grid": app.ops.quant_grid, "strength": app.ops.quant_strength, "swing": app.ops.quant_swing}))
                }
                "transpose" => app.run("event.transpose", json!({"semitones": app.ops.transpose})),
                "change velocity" => app.run("event.change_velocity", json!({"add": app.ops.velocity_add})),
                "flatten performance" => app.run("event.flatten_performance", json!({})),
                _ => app.run("event.restore_performance", json!({})),
            };
            result_line(ui, &r);
        }
    });
    app.ui.show_midi_ops = open;
}

fn rtp(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_rtp;
    if !open {
        return;
    }
    let targets = app.engine.target_tracks();
    sync_rtp_form(&mut app.ops, app.engine.session(), targets, ctx.dragged_id().is_some());
    egui::Window::new("MIDI Real-Time Properties").open(&mut open).default_size(vec2(340.0, 200.0)).show(ctx, |ui| {
        ui.label("Non-destructive, applied at playback to the selected MIDI tracks.");
        let mut changed = RtpChanged::default();
        changed.velocity = ui.add(egui::Slider::new(&mut app.ops.rtp_velocity, -127..=127).text("Velocity +")).changed();
        changed.transpose = ui.add(egui::Slider::new(&mut app.ops.rtp_transpose, -48..=48).text("Transpose")).changed();
        changed.duration = ui.add(egui::Slider::new(&mut app.ops.rtp_duration, 1.0..=400.0).text("Duration %")).changed();
        changed.delay = ui.add(egui::Slider::new(&mut app.ops.rtp_delay, -960..=960).text("Delay (ticks)")).changed();
        if let Some(p) = rtp_params(changed, &app.ops) {
            let _ = app.engine.execute_merged("event.midi_rtp", &p, "rtp");
        }
        ui.horizontal(|ui| {
            if ui.button("Write to Notes").clicked() {
                let _ = app.run("track.write_midi_rtp", json!({}));
            }
            if ui.button("Clear").clicked() {
                let _ = app.run("event.midi_rtp", json!({"clear": true}));
                app.ops.rtp_velocity = 0;
                app.ops.rtp_transpose = 0;
                app.ops.rtp_duration = 100.0;
                app.ops.rtp_delay = 0;
            }
        });
    });
    app.ui.show_rtp = open;
}

/// Which of the form's controls the user changed this frame.
#[derive(Default, Clone, Copy)]
struct RtpChanged {
    velocity: bool,
    transpose: bool,
    duration: bool,
    delay: bool,
}

/// A form change submits only the properties the user touched: the command stores each key it is
/// sent, so sending untouched ones would overwrite the target's values with the form's (#444).
fn rtp_params(changed: RtpChanged, ops: &OpsState) -> Option<Value> {
    let mut p = serde_json::Map::new();
    if changed.velocity {
        p.insert("velocity".into(), json!(ops.rtp_velocity));
    }
    if changed.transpose {
        p.insert("transpose".into(), json!(ops.rtp_transpose));
    }
    if changed.duration {
        p.insert("duration".into(), json!(ops.rtp_duration));
    }
    if changed.delay {
        p.insert("delay".into(), json!(ops.rtp_delay));
    }
    (!p.is_empty()).then_some(Value::Object(p))
}

/// Velocity, transpose, duration % and delay, as the form shows them.
pub type RtpValues = (i64, i64, f64, i64);

/// Fills the form from the tracks it edits whenever the targets or their stored values change
/// (selection, undo, a command), so it never shows (and a control change never writes back) stale
/// values (#444). A slider being dragged keeps its value until it is released.
fn sync_rtp_form(ops: &mut OpsState, s: &soundcraft_model::Session, targets: Vec<soundcraft_model::TrackId>, dragging: bool) {
    let values = rtp_form_values(s, &targets);
    if ops.rtp_targets != targets || (ops.rtp_loaded != Some(values) && !dragging) {
        let (velocity, transpose, duration, delay) = values;
        ops.rtp_targets = targets;
        ops.rtp_loaded = Some(values);
        ops.rtp_velocity = velocity;
        ops.rtp_transpose = transpose;
        ops.rtp_duration = duration;
        ops.rtp_delay = delay;
    }
}

/// The values the form shows for `targets`: the first target's own Real-Time Properties, or the
/// neutral defaults when nothing is selected.
fn rtp_form_values(s: &soundcraft_model::Session, targets: &[soundcraft_model::TrackId]) -> RtpValues {
    let Some(&t) = targets.first() else { return (0, 0, 100.0, 0) };
    let value = |key: &str, d: f64| s.edit.value(&format!("rtp.{}.{key}", t.0), d);
    (
        value("velocity", 0.0).clamp(-127.0, 127.0) as i64,
        value("transpose", 0.0).clamp(-127.0, 127.0) as i64,
        value("duration", 100.0).clamp(1.0, 1000.0),
        value("delay", 0.0).clamp(-1e7, 1e7) as i64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretch_uses_start_over_end_and_scale_uses_end_over_start() {
        let (id, p) = tempo_ops_apply("stretch", 120.0, 60.0);
        assert_eq!(id, "event.tempo_stretch");
        assert!((p["factor"].as_f64().unwrap() - 2.0).abs() < 1e-9, "{p}");
        let (_, p) = tempo_ops_apply("stretch", 120.0, 120.0);
        assert!((p["factor"].as_f64().unwrap() - 1.0).abs() < 1e-9, "{p}");
        let (id, p) = tempo_ops_apply("scale", 120.0, 60.0);
        assert_eq!(id, "event.tempo_scale");
        assert!((p["factor"].as_f64().unwrap() - 0.5).abs() < 1e-9, "{p}");
        let (_, p) = tempo_ops_apply("stretch", f64::NAN, f64::INFINITY);
        assert!((p["factor"].as_f64().unwrap() - 1.0).abs() < 1e-9, "{p}");
        let (id, p) = tempo_ops_apply("linear", 100.0, 140.0);
        assert_eq!(id, "event.tempo_linear");
        assert_eq!(p["end_bpm"], 140.0);
    }

    /// One control moved: only its property is submitted, so the command cannot overwrite the
    /// target's other Real-Time Properties with the form's values (#444).
    #[test]
    fn rtp_submits_only_the_property_that_changed() {
        let ops = OpsState { rtp_velocity: 12, rtp_transpose: 7, rtp_duration: 50.0, rtp_delay: 480, ..OpsState::default() };
        let only_velocity = RtpChanged { velocity: true, ..RtpChanged::default() };
        assert_eq!(rtp_params(only_velocity, &ops), Some(json!({"velocity": 12})));
        let only_duration = RtpChanged { duration: true, ..RtpChanged::default() };
        assert_eq!(rtp_params(only_duration, &ops), Some(json!({"duration": 50.0})));
        assert_eq!(rtp_params(RtpChanged::default(), &ops), None, "no control moved, no command");
    }

    /// The form reads the target's own values when the window opens or the selection changes.
    #[test]
    fn the_rtp_form_shows_the_target_tracks_values() {
        let mut e = soundcraft_engine::Engine::default();
        e.execute("track.new", &json!({"kind": "instrument", "name": "Synth"})).unwrap();
        let t = e.session().tracks.last().unwrap().id;
        e.execute("event.midi_rtp", &json!({"track": t.0, "velocity": -12, "transpose": 7, "duration": 50.0, "delay": 480})).unwrap();
        assert_eq!(rtp_form_values(e.session(), &[]), (0, 0, 100.0, 0), "no target: the neutral defaults");
        assert_eq!(rtp_form_values(e.session(), &[t]), (-12, 7, 50.0, 480));
    }

    /// Undo keeps the same targets but changes their stored values: the form follows.
    #[test]
    fn the_rtp_form_follows_an_undo_on_the_same_targets() {
        let mut e = soundcraft_engine::Engine::default();
        e.execute("track.new", &json!({"kind": "instrument", "name": "Synth"})).unwrap();
        let t = e.session().tracks.last().unwrap().id;
        let mut ops = OpsState::default();
        sync_rtp_form(&mut ops, e.session(), vec![t], false);
        e.execute("event.midi_rtp", &json!({"track": t.0, "velocity": -12})).unwrap();
        sync_rtp_form(&mut ops, e.session(), vec![t], false);
        assert_eq!(ops.rtp_velocity, -12);
        e.execute("edit.undo", &json!({})).unwrap();
        sync_rtp_form(&mut ops, e.session(), vec![t], false);
        assert_eq!(ops.rtp_velocity, 0, "the form kept the undone value");
    }

    #[test]
    fn movavi_audio_studio_window_renders_all_three_tabs_and_toggles_via_ui_command() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let res = app.run("window.movavi_studio", json!({"value": true, "tab": 1})).unwrap();
        assert_eq!(res["value"], true);
        assert!(app.ui.show_movavi_studio);
        assert_eq!(app.ui.movavi_studio_tab, 1);

        let ctx = egui::Context::default();
        for tab in 0..=5u8 {
            app.ui.movavi_studio_tab = tab;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let c = ui.ctx().clone();
                show(&mut app, &c);
            });
            out.textures_delta.clear();
        }
        assert!(app.ui.show_movavi_studio);

        // Verify iPad / Galaxy Tab 2-finger Undo & 3-finger Redo on SoundApp
        app.ui.tablet_mode = craft_tablet_host::TabletModePref::TabletTouch;
        app.engine.execute("track.new", &json!({"kind": "audio", "name": "Vocal"})).unwrap();
        assert_eq!(app.engine.session().tracks.len(), 1);
        let mk_touch = |id: u64, phase: egui::TouchPhase, x: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos: egui::pos2(x, 120.0),
            force: Some(0.6),
        };
        let _ = ctx.run_ui(
            egui::RawInput {
                time: Some(1.0),
                events: vec![mk_touch(1, egui::TouchPhase::Start, 100.0), mk_touch(2, egui::TouchPhase::Start, 160.0)],
                ..Default::default()
            },
            |ui| app.tick_tablet_gestures(ui.ctx()),
        );
        let _ = ctx.run_ui(
            egui::RawInput {
                time: Some(1.1),
                events: vec![mk_touch(1, egui::TouchPhase::End, 101.0), mk_touch(2, egui::TouchPhase::End, 159.0)],
                ..Default::default()
            },
            |ui| app.tick_tablet_gestures(ui.ctx()),
        );
        assert_eq!(app.engine.session().tracks.len(), 0, "2-finger tap should undo track creation");

        let _ = ctx.run_ui(
            egui::RawInput {
                time: Some(2.0),
                events: vec![
                    mk_touch(3, egui::TouchPhase::Start, 100.0),
                    mk_touch(4, egui::TouchPhase::Start, 150.0),
                    mk_touch(5, egui::TouchPhase::Start, 200.0),
                ],
                ..Default::default()
            },
            |ui| app.tick_tablet_gestures(ui.ctx()),
        );
        let _ = ctx.run_ui(
            egui::RawInput {
                time: Some(2.12),
                events: vec![
                    mk_touch(3, egui::TouchPhase::End, 100.0),
                    mk_touch(4, egui::TouchPhase::End, 150.0),
                    mk_touch(5, egui::TouchPhase::End, 200.0),
                ],
                ..Default::default()
            },
            |ui| app.tick_tablet_gestures(ui.ctx()),
        );
        assert_eq!(app.engine.session().tracks.len(), 1, "3-finger tap should redo track creation");
    }
}
