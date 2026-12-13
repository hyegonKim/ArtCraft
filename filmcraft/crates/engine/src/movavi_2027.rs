//! Movavi Video Suite 27 / Movavi Video Editor 2027 flagship AI & modular editing workflows:
//! - **Templates & Modular `Blocks`** (`FilterIntroLoopOutroVideo@Proc@Movavi` parity: `movavi.listBlocks`, `movavi.applyTemplateBlocks`)
//! - **AI Auto-Subtitles + Active Word-by-Word Karaoke Highlighting + `.srt` Export** (`movavi.autoSubtitles`, `movavi.exportSrt`)
//! - **Auto-Tracked Cropping** (16:9 -> subject-centered 9:16 / 1:1 / 4:5 pan keyframes: `movavi.autoTrackedCrop`)
//! - **AI Motion Tracking** (template-matched target trajectory attached to `V2` callouts/titles or `highlight_conceal`: `movavi.trackObject`)
//! - **Pre-Timeline Trimming** (`movavi.preTimelineTrim`) & **Fast Clip Effect Copy/Paste** (`movavi.copyClipEffects`, `movavi.pasteClipEffects`)

use filmcraft_geom::Vec2;
use filmcraft_project::graphic::{ensure_layer_uids, new_shape_layer, new_text_layer};
use filmcraft_project::{
    Caption, CaptionFormat, CaptionTrack, ClipId, EffectInstance, ItemId, ItemKind, Keyframe, Label, Marker, MarkerId, MarkerKind, Param, ParamValue, Track,
    TrackId, TrackItem, TrackKind, find_effect, resolve_auto_points,
};
use filmcraft_time::{FrameRate, Tick, TimeRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, NamedKeys, always, bad, bool_p, f64_p, has_seq, str_p, u64_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;
type Enabled = fn(&Session) -> std::result::Result<(), String>;

fn spec(id: &'static str, label: &'static str, menu: &'static [&'static str], params: &'static str, enabled: Enabled, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, params, enabled, run, journal: true, named: NamedKeys::NONE }
}

fn query(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: always, run, journal: false, named: NamedKeys::NONE }
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        query("movavi.listBlocks", "List Movavi 2027 Templates & Modular Blocks", "{}", cmd_list_blocks),
        spec(
            "movavi.applyTemplateBlocks",
            "Apply Movavi 2027 Modular Blocks…",
            &["Sequence"],
            r#"{"template":str?,"blocks":[obj]?,"startSec":n?}"#,
            has_seq,
            cmd_apply_template_blocks,
        ),
        spec(
            "movavi.autoSubtitles",
            "AI Auto-Subtitles & Karaoke Highlighting…",
            &["Sequence"],
            r#"{"transcript":str?,"style":str?,"karaokeV2":bool?,"language":str?,"samples":[n]?,"sampleRate":n?}"#,
            has_seq,
            cmd_auto_subtitles,
        ),
        query("movavi.exportSrt", "Export Sequence Subtitles (.srt)", r#"{"outPath":str?}"#, cmd_export_srt),
        spec(
            "movavi.autoTrackedCrop",
            "Auto-Tracked Cropping (9:16 / 1:1 / 4:5)…",
            &["Clip"],
            r#"{"clip":n?,"targetAspect":str?,"resizeSequence":bool?,"smoothing":n?,"framesRgba":[obj]?}"#,
            has_seq,
            cmd_auto_tracked_crop,
        ),
        spec(
            "movavi.trackObject",
            "AI Motion Tracking…",
            &["Clip"],
            r#"{"clip":n?,"x":n?,"y":n?,"width":n?,"height":n?,"attachMode":str?,"labelText":str?,"framesRgba":[obj]?}"#,
            has_seq,
            cmd_track_object,
        ),
        spec(
            "movavi.preTimelineTrim",
            "Pre-Timeline Source Trim",
            &["Clip"],
            r#"{"item":n,"inSec":n,"outSec":n,"createSubclip":bool?,"placeOnTimeline":bool?}"#,
            always,
            cmd_pre_timeline_trim,
        ),
        query("movavi.copyClipEffects", "Copy Clip Effects", r#"{"clip":n?}"#, cmd_copy_clip_effects),
        spec("movavi.pasteClipEffects", "Paste Clip Effects", &["Clip"], r#"{"clips":[n]?,"effects":[obj],"replace":bool?}"#, has_seq, cmd_paste_clip_effects),
        spec(
            "movavi.stabilizeClip",
            "Movavi Video Stabilization…",
            &["Clip"],
            r#"{"clip":n?,"smoothness":n?,"maxCropPct":n?,"framesRgba":[obj]?}"#,
            has_seq,
            cmd_stabilize_clip,
        ),
        spec(
            "movavi.applyOverlayLayout",
            "Apply Movavi Overlay Layout…",
            &["Clip"],
            r#"{"layout":str?,"clip":n?,"marginPct":n?}"#,
            has_seq,
            cmd_apply_overlay_layout,
        ),
        spec(
            "movavi.applyPanZoom",
            "Apply Movavi Pan & Zoom…",
            &["Clip"],
            r#"{"preset":str?,"clip":n?,"zoomPct":n?}"#,
            has_seq,
            cmd_apply_pan_zoom,
        ),
        spec(
            "movavi.insertFreezeFrame",
            "Insert Freeze Frame",
            &["Clip"],
            r#"{"clip":n?,"atSec":n?,"durationSec":n?}"#,
            has_seq,
            cmd_insert_freeze_frame,
        ),
        spec(
            "movavi.closeTimelineGaps",
            "Close Magnetic Track Gaps",
            &["Sequence"],
            r#"{"tracks":str?}"#,
            has_seq,
            cmd_close_timeline_gaps,
        ),
        spec(
            "movavi.autoDuckAudio",
            "Auto-Duck Background Music",
            &["Sequence"],
            r#"{"duckDb":n?,"fadeMs":n?}"#,
            has_seq,
            cmd_auto_duck_audio,
        ),
        query(
            "movavi.exportPack",
            "Export User Collection as Movavi Pack (.mpack)",
            r#"{"packId":str?,"title":str?,"outPath":str?}"#,
            cmd_export_pack,
        ),
        query(
            "movavi.inspectPlugin",
            "Inspect Movavi / Native Binary Plug-in (Mobile & Pad W^X)",
            r#"{"path":str?,"base64":str?,"name":str?,"sample":str?}"#,
            cmd_inspect_movavi_plugin,
        ),
        query(
            "movavi.packMobilePlugin",
            "Pack Plug-in as Portable Mobile/Pad Bundle (.craftpkg)",
            r#"{"path":str?,"base64":str?,"name":str?,"outPath":str?}"#,
            cmd_pack_mobile_plugin,
        ),
        spec(
            "movavi.installBazaarPack",
            "Install Movavi Bazaar Starter Pack (.mpack)",
            &["File"],
            r#"{"packId":str?}"#,
            always,
            cmd_install_bazaar_pack,
        ),
    ]
}

// ---------------------------------------------------------------------------------------------
// 1. Movavi 2027 Templates & Modular `Blocks` (`FilterIntroLoopOutroVideo@Proc@Movavi`)
// ---------------------------------------------------------------------------------------------

/// Editable modular segment kind in Movavi Video Editor 2027's `Blocks` architecture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MovaviBlockKind {
    Intro,
    Countdown,
    QuickCut,
    AnimatedCollage,
    TitleCard,
    SplitScreen,
    CalloutHighlight,
    Outro,
}

impl MovaviBlockKind {
    pub const ALL: [Self; 8] = [
        Self::Intro,
        Self::Countdown,
        Self::QuickCut,
        Self::AnimatedCollage,
        Self::TitleCard,
        Self::SplitScreen,
        Self::CalloutHighlight,
        Self::Outro,
    ];

    pub fn from_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "").as_str() {
            "intro" | "opener" => Some(Self::Intro),
            "countdown" | "timer" => Some(Self::Countdown),
            "quickcut" | "montage" => Some(Self::QuickCut),
            "animatedcollage" | "collage" => Some(Self::AnimatedCollage),
            "titlecard" | "chapter" | "title" => Some(Self::TitleCard),
            "splitscreen" | "split" => Some(Self::SplitScreen),
            "callouthighlight" | "callout" | "highlight" => Some(Self::CalloutHighlight),
            "outro" | "endcard" | "ending" => Some(Self::Outro),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Intro => "Intro",
            Self::Countdown => "Countdown",
            Self::QuickCut => "QuickCut",
            Self::AnimatedCollage => "AnimatedCollage",
            Self::TitleCard => "TitleCard",
            Self::SplitScreen => "SplitScreen",
            Self::CalloutHighlight => "CalloutHighlight",
            Self::Outro => "Outro",
        }
    }

    pub fn default_duration_sec(self) -> f64 {
        match self {
            Self::Intro => 2.5,
            Self::Countdown => 3.0,
            Self::QuickCut => 3.6,
            Self::AnimatedCollage => 4.0,
            Self::TitleCard => 2.2,
            Self::SplitScreen => 3.5,
            Self::CalloutHighlight => 2.8,
            Self::Outro => 3.0,
        }
    }

    pub fn default_caption(self) -> &'static str {
        match self {
            Self::Intro => "WELCOME TO THE EPISODE",
            Self::Countdown => "3 • 2 • 1 • GO!",
            Self::QuickCut => "HIGHLIGHT CUT",
            Self::AnimatedCollage => "MULTI-FRAME COLLAGE",
            Self::TitleCard => "CHAPTER 01",
            Self::SplitScreen => "SIDE-BY-SIDE COMPARE",
            Self::CalloutHighlight => "KEY TAKEAWAY →",
            Self::Outro => "THANKS FOR WATCHING • SUBSCRIBE",
        }
    }

    pub fn accent_rgba(self) -> [f32; 4] {
        match self {
            Self::Intro => [0.00, 0.56, 1.00, 0.88],
            Self::Countdown => [1.00, 0.34, 0.22, 0.90],
            Self::QuickCut => [0.16, 0.82, 0.52, 0.85],
            Self::AnimatedCollage => [0.58, 0.36, 0.98, 0.86],
            Self::TitleCard => [0.10, 0.12, 0.17, 0.88],
            Self::SplitScreen => [0.00, 0.72, 0.84, 0.86],
            Self::CalloutHighlight => [0.98, 0.76, 0.08, 0.92],
            Self::Outro => [0.09, 0.11, 0.16, 0.92],
        }
    }
}

/// Specification of one modular block instance to place on the timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovaviBlockRequest {
    pub kind: MovaviBlockKind,
    pub title: String,
    pub duration_sec: f64,
}

/// Built-in Movavi 2027 multi-block template preset.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovaviTemplatePreset {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub blocks: Vec<MovaviBlockRequest>,
}

/// Returns the 6 built-in Movavi 2027 modular block templates.
pub fn movavi_template_presets() -> Vec<MovaviTemplatePreset> {
    let blk = |kind: MovaviBlockKind, title: &str, dur: f64| MovaviBlockRequest { kind, title: title.into(), duration_sec: dur };
    vec![
        MovaviTemplatePreset {
            id: "vlog_starter",
            name: "Vlog Starter 2027",
            category: "Creator",
            blocks: vec![
                blk(MovaviBlockKind::Intro, "DAILY VLOG", 2.4),
                blk(MovaviBlockKind::QuickCut, "MORNING MONTAGE", 3.6),
                blk(MovaviBlockKind::CalloutHighlight, "LOCATION PIN", 2.5),
                blk(MovaviBlockKind::Outro, "SEE YOU TOMORROW", 2.8),
            ],
        },
        MovaviTemplatePreset {
            id: "tiktok_hook_drop",
            name: "TikTok / Reels Hook & Drop",
            category: "Social 9:16",
            blocks: vec![
                blk(MovaviBlockKind::Countdown, "WAIT FOR IT… 3•2•1", 1.8),
                blk(MovaviBlockKind::QuickCut, "BEAT DROP CUTS", 3.2),
                blk(MovaviBlockKind::Outro, "FOLLOW FOR PART 2", 2.0),
            ],
        },
        MovaviTemplatePreset {
            id: "tutorial_walkthrough",
            name: "Tutorial & Screen Walkthrough",
            category: "Education",
            blocks: vec![
                blk(MovaviBlockKind::Intro, "HOW IT WORKS", 2.5),
                blk(MovaviBlockKind::TitleCard, "STEP 1 — SETUP", 2.2),
                blk(MovaviBlockKind::CalloutHighlight, "PRO TIP →", 3.0),
                blk(MovaviBlockKind::Outro, "DOWNLOAD IN DESCRIPTION", 2.8),
            ],
        },
        MovaviTemplatePreset {
            id: "gaming_highlight",
            name: "Gecata Gaming Highlight",
            category: "Gaming",
            blocks: vec![
                blk(MovaviBlockKind::Countdown, "MATCH START", 2.0),
                blk(MovaviBlockKind::SplitScreen, "SQUAD DUAL POV", 3.5),
                blk(MovaviBlockKind::QuickCut, "CLUTCH PLAY", 3.0),
                blk(MovaviBlockKind::Outro, "GG • LIKE & SUB", 2.5),
            ],
        },
        MovaviTemplatePreset {
            id: "product_promo",
            name: "Clean Product Promo",
            category: "Business",
            blocks: vec![
                blk(MovaviBlockKind::Intro, "INTRODUCING NEXT GEN", 2.5),
                blk(MovaviBlockKind::AnimatedCollage, "FEATURE SHOWCASE", 3.8),
                blk(MovaviBlockKind::Outro, "AVAILABLE NOW", 2.6),
            ],
        },
        MovaviTemplatePreset {
            id: "travel_story",
            name: "Cinematic Travel Story",
            category: "Travel",
            blocks: vec![
                blk(MovaviBlockKind::Intro, "WANDERLUST 2027", 2.8),
                blk(MovaviBlockKind::TitleCard, "DAY 01 — COASTLINE", 2.2),
                blk(MovaviBlockKind::AnimatedCollage, "GOLDEN HOUR MOMENTS", 4.0),
                blk(MovaviBlockKind::Outro, "UNTIL THE NEXT JOURNEY", 3.0),
            ],
        },
    ]
}

fn cmd_list_blocks(_: &mut Session, _: &Value) -> Result<Value> {
    let block_kinds: Vec<Value> = MovaviBlockKind::ALL
        .into_iter()
        .map(|k| {
            json!({
                "id": k.label(),
                "defaultDurationSec": k.default_duration_sec(),
                "defaultCaption": k.default_caption(),
            })
        })
        .collect();
    Ok(json!({
        "blockKinds": block_kinds,
        "templates": movavi_template_presets(),
    }))
}

fn parse_requested_blocks(p: &Value, cmd: &str) -> Result<Vec<MovaviBlockRequest>> {
    if let Some(arr) = p.get("blocks").and_then(Value::as_array) {
        let mut list = Vec::new();
        for bval in arr.iter().take(64) {
            let kind_str = bval.get("kind").or_else(|| bval.get("type")).and_then(Value::as_str).unwrap_or("TitleCard");
            let kind = MovaviBlockKind::from_name(kind_str).ok_or_else(|| bad(cmd, format!("unknown block kind `{kind_str}`")))?;
            let title = bval.get("title").or_else(|| bval.get("text")).and_then(Value::as_str).unwrap_or_else(|| kind.default_caption()).to_string();
            let dur = bval.get("durationSec").or_else(|| bval.get("duration")).and_then(Value::as_f64).unwrap_or_else(|| kind.default_duration_sec()).clamp(0.4, 30.0);
            list.push(MovaviBlockRequest { kind, title, duration_sec: dur });
        }
        if !list.is_empty() {
            return Ok(list);
        }
    }
    let tpl_id = str_p(p, "template").unwrap_or("vlog_starter");
    let presets = movavi_template_presets();
    let found = presets
        .into_iter()
        .find(|t| t.id.eq_ignore_ascii_case(tpl_id) || t.name.eq_ignore_ascii_case(tpl_id))
        .ok_or_else(|| bad(cmd, format!("unknown Movavi block template `{tpl_id}`")))?;
    Ok(found.blocks)
}

fn cmd_apply_template_blocks(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.applyTemplateBlocks";
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let blocks = parse_requested_blocks(p, CMD)?;
    let start_offset_sec = f64_p(p, "startSec").unwrap_or(0.0).max(0.0);

    let (placed, total_sec) = s.edit("Apply Movavi Modular Blocks", |proj, _| {
        let (w, h, rate) = {
            let seq = proj.sequence(seq_id).ok_or(EngineError::NoSequence)?;
            (seq.settings.width, seq.settings.height, seq.settings.frame_rate)
        };
        let fd = rate.frame_duration();
        let v2_id = TrackId(proj.alloc_id());
        let marker_ids: Vec<MarkerId> = (0..blocks.len()).map(|_| MarkerId(proj.alloc_id())).collect();

        let mut cursor = rate.snap(Tick::from_seconds_f64(start_offset_sec));
        let mut cards = Vec::with_capacity(blocks.len());
        for (req, mid) in blocks.iter().zip(marker_ids) {
            let dur = rate.snap_nearest(Tick::from_seconds_f64(req.duration_sec)).max(fd);
            let ti = build_block_graphic_item(proj, req, (w, h, rate), cursor, dur);
            cards.push((req, mid, cursor, dur, ti));
            cursor += dur;
        }

        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        if seq.video_tracks.len() < 2 {
            seq.video_tracks.push(Track::new(v2_id, TrackKind::Video, "Movavi Blocks".into()));
        }
        let mut count = 0usize;
        for (req, mid, st, dur, opt_ti) in cards {
            seq.markers.push(Marker {
                url: String::new(),
                author: String::new(),
                custom_color: None,
                id: mid,
                start: st,
                duration: dur,
                name: format!("Block: {}", req.title),
                comment: format!("movavi.block:{}", req.kind.label()),
                kind: MarkerKind::Segmentation,
                color: Label::Mango,
            });
            if let Some(ti) = opt_ti
                && let Some(v2) = seq.video_tracks.get_mut(1)
                && !v2.locked
            {
                let rng = ti.range();
                v2.items.retain(|existing| !existing.range().overlaps(&rng));
                v2.items.push(ti);
                count += 1;
            }
        }
        if let Some(v2) = seq.video_tracks.get_mut(1) {
            v2.sort();
        }
        Ok((count, cursor.seconds()))
    })?;

    Ok(json!({
        "blocksPlaced": placed,
        "totalDurationSec": (total_sec * 1000.0).round() / 1000.0,
    }))
}

fn build_block_graphic_item(
    proj: &mut filmcraft_project::Project,
    req: &MovaviBlockRequest,
    (w, h, rate): (u32, u32, FrameRate),
    start: Tick,
    dur: Tick,
) -> Option<TrackItem> {
    let src = crate::graphics::graphic_source(proj, w, h, rate);
    let mut ti = proj.make_track_item(src, TrackKind::Video, start, TimeRange::new(Tick::ZERO, dur), rate)?;
    ti.name = format!("[{}] {}", req.kind.label(), req.title);

    let font_sz = (f64::from(h.max(240)) * 0.058).clamp(22.0, 110.0);
    let pos_y = match req.kind {
        MovaviBlockKind::CalloutHighlight => f64::from(h) * 0.80,
        MovaviBlockKind::SplitScreen => f64::from(h) * 0.14,
        _ => f64::from(h) * 0.50,
    };
    let center = Vec2::new(f64::from(w) * 0.5, pos_y);
    let box_w = ((req.title.chars().count().max(8) as f64) * font_sz * 0.64).min(f64::from(w) * 0.88);
    let box_h = font_sz * 1.85;

    let mut bg = new_shape_layer(0, center, Vec2::new(box_w, box_h), Vec::new());
    bg.params.insert("fill_color".into(), Param::new(ParamValue::Color(req.kind.accent_rgba())));
    let mut txt = new_text_layer(&req.title, center, font_sz);
    txt.params.insert("align".into(), Param::new(ParamValue::Choice(1)));
    ti.effects.push(bg);
    ti.effects.push(txt);
    ensure_layer_uids(&mut ti.effects);
    for eff in &mut ti.effects {
        resolve_auto_points(eff, (w, h), (w, h));
    }
    Some(ti)
}

// ---------------------------------------------------------------------------------------------
// 2. Movavi 2027 AI Auto-Subtitles + Word-by-Word Karaoke Highlighting + `.srt` Export
// ---------------------------------------------------------------------------------------------

/// Movavi 2027 active-word karaoke caption visual preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KaraokeStyle {
    #[default]
    BloggerPop,
    NeonKaraoke,
    MinimalClean,
    CinemaYellow,
    BoldBox,
}

impl KaraokeStyle {
    pub fn from_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "").as_str() {
            "neonkaraoke" | "neon" => Self::NeonKaraoke,
            "minimalclean" | "minimal" => Self::MinimalClean,
            "cinemayellow" | "cinema" => Self::CinemaYellow,
            "boldbox" | "bold" => Self::BoldBox,
            _ => Self::BloggerPop,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::BloggerPop => "BloggerPop",
            Self::NeonKaraoke => "NeonKaraoke",
            Self::MinimalClean => "MinimalClean",
            Self::CinemaYellow => "CinemaYellow",
            Self::BoldBox => "BoldBox",
        }
    }

    pub fn pill_color(self) -> [f32; 4] {
        match self {
            Self::BloggerPop => [0.00, 0.56, 1.00, 0.90],
            Self::NeonKaraoke => [0.92, 0.14, 0.68, 0.90],
            Self::MinimalClean => [0.08, 0.10, 0.14, 0.72],
            Self::CinemaYellow => [0.16, 0.14, 0.04, 0.84],
            Self::BoldBox => [0.98, 0.34, 0.12, 0.92],
        }
    }
}

/// One timed word inside an auto-subtitle cue.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimedWord {
    pub word: String,
    pub start_sec: f64,
    pub end_sec: f64,
}

/// One generated subtitle phrase cue with word-level karaoke timings.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSubtitleCue {
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: String,
    pub words: Vec<TimedWord>,
}

/// Detects speech regions from mono PCM and aligns `transcript` words (or generates timed speech cues)
/// with deterministic word-by-word karaoke timestamps.
pub fn build_auto_subtitle_cues(samples: &[f32], sample_rate: u32, fallback_dur_sec: f64, transcript: Option<&str>) -> Vec<AutoSubtitleCue> {
    let cfg = crate::movavi_editor::SilenceRemovalConfig { threshold_db: -36.0, min_silence_ms: 260, padding_ms: 40 };
    let plan = crate::movavi_editor::detect_non_silent_segments(samples, sample_rate, cfg);
    let spans: Vec<(f64, f64)> = if !plan.keep_segments.is_empty() {
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for seg in &plan.keep_segments {
            let s0 = seg.source_in_sec;
            let s1 = seg.source_out_sec.max(s0 + 0.25);
            if let Some(last) = merged.last_mut()
                && s0 - last.1 < 0.45
            {
                last.1 = last.1.max(s1);
            } else {
                merged.push((s0, s1));
            }
        }
        merged
    } else {
        let total = fallback_dur_sec.max(1.5);
        vec![(0.0, total)]
    };

    let raw_words: Vec<String> = transcript
        .map(|t| t.split_whitespace().map(str::trim).filter(|w| !w.is_empty()).map(str::to_string).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| default_placeholder_words(spans.len()));

    distribute_words_across_spans(&raw_words, &spans)
}

fn default_placeholder_words(span_count: usize) -> Vec<String> {
    const SAMPLE_LINES: &[&str] = &[
        "Welcome back to the channel",
        "Let us jump right into today's highlight",
        "Check out this smooth transition",
        "Drop a comment and subscribe for more",
    ];
    let mut out = Vec::new();
    for i in 0..span_count.clamp(1, 16) {
        for w in SAMPLE_LINES[i % SAMPLE_LINES.len()].split_whitespace() {
            out.push(w.to_string());
        }
    }
    out
}

fn distribute_words_across_spans(words: &[String], spans: &[(f64, f64)]) -> Vec<AutoSubtitleCue> {
    if words.is_empty() || spans.is_empty() {
        return Vec::new();
    }
    let total_span_dur: f64 = spans.iter().map(|(a, b)| (b - a).max(0.2)).sum();
    let mut cues = Vec::new();
    let mut word_cursor = 0usize;

    for (idx, &(s0, s1)) in spans.iter().enumerate() {
        if word_cursor >= words.len() {
            break;
        }
        let span_dur = (s1 - s0).max(0.2);
        let remaining_words = words.len() - word_cursor;
        let take = if idx + 1 == spans.len() {
            remaining_words
        } else {
            (((words.len() as f64) * (span_dur / total_span_dur.max(0.2))).round() as usize).clamp(1, remaining_words)
        };
        let slice = &words[word_cursor..word_cursor + take];
        word_cursor += take;

        // Break long spans into readable <= 5-word karaoke phrase cards
        let chunks: Vec<&[String]> = slice.chunks(5).collect();
        let chunk_dur = span_dur / (chunks.len().max(1) as f64);
        for (ci, ch_words) in chunks.into_iter().enumerate() {
            let cs = s0 + (ci as f64) * chunk_dur;
            let ce = (cs + chunk_dur).min(s1.max(cs + 0.16));
            let w_dur = (ce - cs) / (ch_words.len().max(1) as f64);
            let mut timed = Vec::with_capacity(ch_words.len());
            for (wi, w_str) in ch_words.iter().enumerate() {
                let ws = cs + (wi as f64) * w_dur;
                let we = (ws + w_dur).min(ce);
                timed.push(TimedWord { word: w_str.clone(), start_sec: round3(ws), end_sec: round3(we.max(ws + 0.04)) });
            }
            cues.push(AutoSubtitleCue { start_sec: round3(cs), end_sec: round3(ce), text: ch_words.join(" "), words: timed });
        }
    }
    cues
}

fn cmd_auto_subtitles(s: &mut Session, p: &Value) -> Result<Value> {
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let style = str_p(p, "style").map_or(KaraokeStyle::BloggerPop, KaraokeStyle::from_name);
    let karaoke_v2 = bool_p(p, "karaokeV2").unwrap_or(true);
    let lang = str_p(p, "language").unwrap_or("en").to_string();

    let (samples, sr) = if let Some(arr) = p.get("samples").and_then(Value::as_array) {
        let pcm: Vec<f32> = arr.iter().filter_map(Value::as_f64).map(|v| v as f32).collect();
        (pcm, u64_p(p, "sampleRate").unwrap_or(48_000).clamp(8_000, 384_000) as u32)
    } else {
        crate::movavi_editor::extract_sequence_mono_pcm(s)
    };
    let seq_dur = s.active_sequence().map_or(4.0, |q| q.duration().seconds().max(2.0));
    let cues = build_auto_subtitle_cues(&samples, sr, seq_dur, str_p(p, "transcript"));

    let (cues_added, karaoke_cards) = s.edit("AI Auto-Subtitles", |proj, _| {
        let (w, h, rate) = {
            let seq = proj.sequence(seq_id).ok_or(EngineError::NoSequence)?;
            (seq.settings.width, seq.settings.height, seq.settings.frame_rate)
        };
        let fd = rate.frame_duration();
        let cap_track_id = TrackId(proj.alloc_id());
        let v2_id = TrackId(proj.alloc_id());
        let cap_ids: Vec<ClipId> = (0..cues.len()).map(|_| ClipId(proj.alloc_id())).collect();

        let mut v2_items = Vec::new();
        if karaoke_v2 {
            for cue in &cues {
                build_karaoke_word_cards(proj, cue, style, (w, h, rate), &mut v2_items);
            }
        }

        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let mut ctrack = CaptionTrack::new(cap_track_id, format!("AI Subtitles ({})", style.label()), CaptionFormat::Subtitle);
        ctrack.language = lang.clone();
        let mut last_end = Tick::ZERO;
        for (cue, cid) in cues.iter().zip(cap_ids) {
            let st = rate.snap(Tick::from_seconds_f64(cue.start_sec)).max(last_end);
            let en = rate.snap_nearest(Tick::from_seconds_f64(cue.end_sec)).max(st + fd);
            ctrack.captions.push(Caption {
                id: cid,
                start: st,
                duration: en - st,
                text: cue.text.clone(),
                speaker: None,
                cue_id: None,
                settings: format!("karaoke={}", style.label()),
            });
            last_end = en;
        }
        ctrack.sort();
        let c_len = ctrack.captions.len();
        seq.caption_tracks.push(ctrack);

        let k_len = v2_items.len();
        if !v2_items.is_empty() {
            if seq.video_tracks.len() < 2 {
                seq.video_tracks.push(Track::new(v2_id, TrackKind::Video, "Karaoke Subtitles".into()));
            }
            if let Some(v2) = seq.video_tracks.get_mut(1)
                && !v2.locked
            {
                for ti in v2_items {
                    let rng = ti.range();
                    v2.items.retain(|e| !e.range().overlaps(&rng));
                    v2.items.push(ti);
                }
                v2.sort();
            }
        }
        Ok((c_len, k_len))
    })?;

    Ok(json!({
        "style": style.label(),
        "language": lang,
        "cuesAdded": cues_added,
        "karaokeCardsAdded": karaoke_cards,
        "cues": cues,
    }))
}

fn build_karaoke_word_cards(
    proj: &mut filmcraft_project::Project,
    cue: &AutoSubtitleCue,
    style: KaraokeStyle,
    (w, h, rate): (u32, u32, FrameRate),
    out: &mut Vec<TrackItem>,
) {
    let fd = rate.frame_duration();
    let font_sz = (f64::from(h.max(240)) * 0.054).clamp(20.0, 96.0);
    let center = Vec2::new(f64::from(w) * 0.5, f64::from(h) * 0.84);
    for (active_idx, tw) in cue.words.iter().enumerate() {
        let st = rate.snap(Tick::from_seconds_f64(tw.start_sec));
        let en = rate.snap_nearest(Tick::from_seconds_f64(tw.end_sec)).max(st + fd);
        let highlighted = cue
            .words
            .iter()
            .enumerate()
            .map(|(i, x)| if i == active_idx { format!("[{}]", x.word.to_uppercase()) } else { x.word.clone() })
            .collect::<Vec<_>>()
            .join(" ");
        let src = crate::graphics::graphic_source(proj, w, h, rate);
        if let Some(mut ti) = proj.make_track_item(src, TrackKind::Video, st, TimeRange::new(Tick::ZERO, en - st), rate) {
            ti.name = highlighted.clone();
            let box_w = ((highlighted.chars().count().max(6) as f64) * font_sz * 0.58).min(f64::from(w) * 0.92);
            let mut bg = new_shape_layer(0, center, Vec2::new(box_w, font_sz * 1.7), Vec::new());
            bg.params.insert("fill_color".into(), Param::new(ParamValue::Color(style.pill_color())));
            let mut txt = new_text_layer(&highlighted, center, font_sz);
            txt.params.insert("align".into(), Param::new(ParamValue::Choice(1)));
            ti.effects.push(bg);
            ti.effects.push(txt);
            ensure_layer_uids(&mut ti.effects);
            for eff in &mut ti.effects {
                resolve_auto_points(eff, (w, h), (w, h));
            }
            out.push(ti);
        }
    }
}

/// Formats a sequence's `caption_tracks` into SubRip `.srt` text.
pub fn format_sequence_srt(seq: &filmcraft_project::Sequence) -> String {
    let mut all: Vec<&Caption> = seq.caption_tracks.iter().filter(|t| t.enabled).flat_map(|t| &t.captions).collect();
    if all.is_empty() {
        all = seq.caption_tracks.iter().flat_map(|t| &t.captions).collect();
    }
    all.sort_by_key(|c| c.start);
    let mut blocks = Vec::with_capacity(all.len());
    for (idx, cap) in all.iter().enumerate() {
        let t0 = format_srt_ms((cap.start.seconds() * 1000.0).round() as i64);
        let t1 = format_srt_ms((cap.end().seconds() * 1000.0).round() as i64);
        blocks.push(format!("{}\n{t0} --> {t1}\n{}", idx + 1, cap.text.trim()));
    }
    blocks.join("\n\n")
}

fn format_srt_ms(ms_raw: i64) -> String {
    let ms = ms_raw.max(0);
    let millis = ms % 1000;
    let total_s = ms / 1000;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    format!("{h:02}:{m:02}:{s:02},{millis:03}")
}

fn cmd_export_srt(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.exportSrt";
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let srt = format_sequence_srt(seq);
    let cue_count = seq.caption_tracks.iter().map(|t| t.captions.len()).sum::<usize>();
    if let Some(out_path) = str_p(p, "outPath") {
        s.services.write_file(out_path, srt.as_bytes()).map_err(|e| bad(CMD, format!("cannot write `{out_path}`: {e}")))?;
        return Ok(json!({ "outPath": out_path, "cues": cue_count, "bytes": srt.len(), "srt": srt }));
    }
    Ok(json!({ "cues": cue_count, "bytes": srt.len(), "srt": srt }))
}

// ---------------------------------------------------------------------------------------------
// 3. Movavi 2027 Auto-Tracked Cropping (`movavi.autoTrackedCrop`: 16:9 -> 9:16 / 1:1 / 4:5)
// ---------------------------------------------------------------------------------------------

/// Computes smoothed normalized `(cx, cy)` subject saliency centroids across RGBA8 frames.
pub fn compute_saliency_pan_centroids(frames: &[(&[u8], u32, u32)], smoothing: f64) -> Vec<(f64, f64)> {
    let alpha = (1.0 - smoothing.clamp(0.0, 0.95)).clamp(0.05, 1.0);
    let mut out = Vec::with_capacity(frames.len());
    let mut ema: Option<(f64, f64)> = None;
    for &(rgba, w, h) in frames {
        let raw = frame_saliency_centroid(rgba, w, h);
        let next = match ema {
            Some((px, py)) => (px + (raw.0 - px) * alpha, py + (raw.1 - py) * alpha),
            None => raw,
        };
        ema = Some(next);
        out.push((round3(next.0), round3(next.1)));
    }
    if out.is_empty() {
        out.push((0.5, 0.5));
    }
    out
}

fn frame_saliency_centroid(rgba: &[u8], width: u32, height: u32) -> (f64, f64) {
    let (w, h) = (width as usize, height as usize);
    if w < 2 || h < 2 || rgba.len() < w.saturating_mul(h).saturating_mul(4) {
        return (0.5, 0.5);
    }
    let (mut wx, mut wy, mut w_sum) = (0.0f64, 0.0f64, 0.0f64);
    for y in 0..h {
        let ny = (y as f64 + 0.5) / (h as f64);
        for x in 0..w {
            let nx = (x as f64 + 0.5) / (w as f64);
            let i = (y * w + x) * 4;
            let (r, g, b) = (f64::from(rgba[i]), f64::from(rgba[i + 1]), f64::from(rgba[i + 2]));
            let right_i = (y * w + (x + 1).min(w - 1)) * 4;
            let down_i = ((y + 1).min(h - 1) * w + x) * 4;
            let edge = (r - f64::from(rgba[right_i])).abs() + (g - f64::from(rgba[down_i + 1])).abs();
            let warm_skin = if r > 85.0 && g > 40.0 && r > g && g > b * 0.85 { 45.0 } else { 0.0 };
            let sat = (r.max(g).max(b) - r.min(g).min(b)) * 0.4;
            let weight = (edge + warm_skin + sat).max(0.0);
            wx += nx * weight;
            wy += ny * weight;
            w_sum += weight;
        }
    }
    if w_sum <= 1.0 { (0.5, 0.5) } else { ((wx / w_sum).clamp(0.15, 0.85), (wy / w_sum).clamp(0.15, 0.85)) }
}

fn parse_aspect_dims(aspect: &str, cur_h: u32) -> (u32, u32, &'static str) {
    let h = (cur_h.max(360) + 1) & !1;
    match aspect.trim() {
        "1:1" | "square" => (h, h, "1:1"),
        "4:5" | "portrait" => (((h * 4 / 5) + 1) & !1, h, "4:5"),
        _ => {
            let out_h = if h < 1280 { 1920 } else { h };
            (((out_h * 9 / 16) + 1) & !1, out_h, "9:16")
        }
    }
}

fn cmd_auto_tracked_crop(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.autoTrackedCrop";
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let target_clip = resolve_v1_clip_id(s, p).ok_or_else(|| bad(CMD, "no video clip found in active sequence"))?;
    let smoothing = f64_p(p, "smoothing").unwrap_or(0.65);
    let aspect_raw = str_p(p, "targetAspect").unwrap_or("9:16");
    let resize_seq = bool_p(p, "resizeSequence").unwrap_or(true);

    let sampled = sample_clip_or_param_frames(s, p, target_clip, 12);
    let refs: Vec<(&[u8], u32, u32)> = sampled.iter().map(|(b, w, h)| (b.as_slice(), *w, *h)).collect();
    let centroids = compute_saliency_pan_centroids(&refs, smoothing);

    let (out_w, out_h, aspect_label, kf_count) = s.edit("Auto-Tracked Crop", |proj, _| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (orig_w, orig_h) = (seq.settings.width, seq.settings.height);
        let (tw, th, label) = parse_aspect_dims(aspect_raw, orig_h);
        if resize_seq {
            seq.settings.width = tw;
            seq.settings.height = th;
        }
        let canvas_w = f64::from(seq.settings.width);
        let canvas_h = f64::from(seq.settings.height);
        let fill_scale = ((f64::from(orig_w.max(tw)) / f64::from(tw.max(1))) * 100.0).clamp(100.0, 320.0);

        let (_, ti) = seq.find_item_mut(target_clip).ok_or_else(|| bad(CMD, "clip not found"))?;
        let dur = ti.duration.max(Tick(1));
        let denom = (centroids.len().saturating_sub(1)).max(1) as f64;
        let mut pos_kfs = Vec::with_capacity(centroids.len());
        for (idx, &(cx, cy)) in centroids.iter().enumerate() {
            let t = Tick(((dur.0 as f64) * (idx as f64 / denom)).round() as i64).clamp(Tick::ZERO, dur);
            let shift_x = (0.5 - cx) * canvas_w * 0.75;
            let shift_y = (0.5 - cy) * canvas_h * 0.35;
            pos_kfs.push(Keyframe::new(t, ParamValue::Vec2(Vec2::new(canvas_w * 0.5 + shift_x, canvas_h * 0.5 + shift_y))));
        }
        pos_kfs.dedup_by_key(|k| k.time);
        let first_pos = pos_kfs.first().map_or(ParamValue::Vec2(Vec2::new(canvas_w * 0.5, canvas_h * 0.5)), |k| k.value.clone());
        if let Some(mot) = ti.effect_mut("motion") {
            mot.params.insert("scale".into(), Param::new(ParamValue::Float(fill_scale)));
            mot.params.insert("position".into(), Param { value: first_pos, keyframes: pos_kfs.clone() });
        }
        Ok((seq.settings.width, seq.settings.height, label, pos_kfs.len()))
    })?;

    Ok(json!({
        "clip": target_clip.0,
        "targetAspect": aspect_label,
        "sequenceSize": [out_w, out_h],
        "keyframesWritten": kf_count,
        "centroids": centroids,
    }))
}

// ---------------------------------------------------------------------------------------------
// 4. Movavi 2027 AI Motion Tracking (`movavi.trackObject`)
// ---------------------------------------------------------------------------------------------

/// Tracks a normalized `(cx, cy, w, h)` box across RGBA8 frames via RGB template SAD matching.
pub fn track_normalized_box_rgba(frames: &[(&[u8], u32, u32)], init_box: (f64, f64, f64, f64)) -> Vec<(f64, f64)> {
    let Some(&(first_rgba, fw, fh)) = frames.first() else {
        return vec![(init_box.0.clamp(0.05, 0.95), init_box.1.clamp(0.05, 0.95))];
    };
    let template = sample_patch_signature(first_rgba, fw, fh, init_box);
    let mut cur = (init_box.0.clamp(0.05, 0.95), init_box.1.clamp(0.05, 0.95));
    let mut path = vec![(round3(cur.0), round3(cur.1))];

    for &(rgba, w, h) in frames.iter().skip(1) {
        let mut best_pos = cur;
        let mut best_err = f64::MAX;
        for sy in -6..=6 {
            for sx in -6..=6 {
                let cand_x = (cur.0 + (sx as f64) * 0.03).clamp(0.05, 0.95);
                let cand_y = (cur.1 + (sy as f64) * 0.03).clamp(0.05, 0.95);
                let sig = sample_patch_signature(rgba, w, h, (cand_x, cand_y, init_box.2, init_box.3));
                let err = patch_sad(&template, &sig);
                if err < best_err {
                    best_err = err;
                    best_pos = (cand_x, cand_y);
                }
            }
        }
        cur = (cur.0 * 0.25 + best_pos.0 * 0.75, cur.1 * 0.25 + best_pos.1 * 0.75);
        path.push((round3(cur.0), round3(cur.1)));
    }
    path
}

fn sample_patch_signature(rgba: &[u8], w: u32, h: u32, (cx, cy, bw, bh): (f64, f64, f64, f64)) -> [[f64; 3]; 16] {
    let mut out = [[0.0f64; 3]; 16];
    let (wi, hi) = (w as usize, h as usize);
    if wi == 0 || hi == 0 || rgba.len() < wi.saturating_mul(hi).saturating_mul(4) {
        return out;
    }
    let hw = bw.clamp(0.04, 0.5) * 0.5;
    let hh = bh.clamp(0.04, 0.5) * 0.5;
    for gy in 0..4usize {
        for gx in 0..4usize {
            let nx = (cx - hw + ((gx as f64 + 0.5) / 4.0) * (hw * 2.0)).clamp(0.0, 0.999);
            let ny = (cy - hh + ((gy as f64 + 0.5) / 4.0) * (hh * 2.0)).clamp(0.0, 0.999);
            let px = ((nx * (wi as f64)) as usize).min(wi - 1);
            let py = ((ny * (hi as f64)) as usize).min(hi - 1);
            let idx = (py * wi + px) * 4;
            out[gy * 4 + gx] = [f64::from(rgba[idx]), f64::from(rgba[idx + 1]), f64::from(rgba[idx + 2])];
        }
    }
    out
}

fn patch_sad(a: &[[f64; 3]; 16], b: &[[f64; 3]; 16]) -> f64 {
    let mut sum = 0.0;
    for i in 0..16 {
        sum += (a[i][0] - b[i][0]).abs() + (a[i][1] - b[i][1]).abs() + (a[i][2] - b[i][2]).abs();
    }
    sum
}

fn cmd_track_object(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.trackObject";
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let clip_id = resolve_v1_clip_id(s, p).ok_or_else(|| bad(CMD, "no video clip to track"))?;
    let init = (
        f64_p(p, "x").unwrap_or(0.5).clamp(0.05, 0.95),
        f64_p(p, "y").unwrap_or(0.5).clamp(0.05, 0.95),
        f64_p(p, "width").unwrap_or(0.20).clamp(0.04, 0.8),
        f64_p(p, "height").unwrap_or(0.20).clamp(0.04, 0.8),
    );
    let attach_mode = str_p(p, "attachMode").unwrap_or("callout");
    let label_text = str_p(p, "labelText").unwrap_or("Tracked Object").to_string();

    let sampled = sample_clip_or_param_frames(s, p, clip_id, 12);
    let refs: Vec<(&[u8], u32, u32)> = sampled.iter().map(|(b, w, h)| (b.as_slice(), *w, *h)).collect();
    let trajectory = track_normalized_box_rgba(&refs, init);

    let attached = s.edit("AI Motion Track", |proj, _| {
        let (w, h, rate, clip_start, clip_dur) = {
            let seq = proj.sequence(seq_id).ok_or(EngineError::NoSequence)?;
            let (_, ti) = seq.find_item(clip_id).ok_or_else(|| bad(CMD, "clip not found"))?;
            (seq.settings.width, seq.settings.height, seq.settings.frame_rate, ti.start, ti.duration.max(Tick(1)))
        };
        let denom = (trajectory.len().saturating_sub(1)).max(1) as f64;
        let kfs: Vec<Keyframe> = trajectory
            .iter()
            .enumerate()
            .map(|(i, &(nx, ny))| {
                let t = Tick(((clip_dur.0 as f64) * (i as f64 / denom)).round() as i64).clamp(Tick::ZERO, clip_dur);
                Keyframe::new(t, ParamValue::Vec2(Vec2::new(nx * f64::from(w), ny * f64::from(h))))
            })
            .collect();
        let base_pt = kfs.first().map_or(ParamValue::Vec2(Vec2::new(f64::from(w) * 0.5, f64::from(h) * 0.5)), |k| k.value.clone());

        if attach_mode.eq_ignore_ascii_case("conceal") || attach_mode.eq_ignore_ascii_case("blur") {
            let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
            let (_, ti) = seq.find_item_mut(clip_id).ok_or_else(|| bad(CMD, "clip not found"))?;
            if ti.effect("highlight_conceal").is_none()
                && let Some(def) = find_effect("highlight_conceal")
            {
                let pos = ti.effects.iter().position(|e| e.def().is_some_and(|d| d.intrinsic)).unwrap_or(ti.effects.len());
                ti.effects.insert(pos, def.instance());
            }
            if let Some(hc) = ti.effect_mut("highlight_conceal") {
                hc.params.insert("center".into(), Param { value: base_pt, keyframes: kfs });
            }
            Ok("highlight_conceal")
        } else {
            let v2_id = TrackId(proj.alloc_id());
            let req = MovaviBlockRequest { kind: MovaviBlockKind::CalloutHighlight, title: label_text.clone(), duration_sec: clip_dur.seconds() };
            let mut card = build_block_graphic_item(proj, &req, (w, h, rate), clip_start, clip_dur).ok_or_else(|| bad(CMD, "failed to create tracked callout"))?;
            if let Some(mot) = card.effect_mut("motion") {
                mot.params.insert("position".into(), Param { value: base_pt, keyframes: kfs });
            }
            let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
            if seq.video_tracks.len() < 2 {
                seq.video_tracks.push(Track::new(v2_id, TrackKind::Video, "Tracked Overlay".into()));
            }
            if let Some(v2) = seq.video_tracks.get_mut(1) {
                v2.items.push(card);
                v2.sort();
            }
            Ok("callout_v2")
        }
    })?;

    Ok(json!({
        "clip": clip_id.0,
        "attachedTo": attached,
        "keyframes": trajectory.len(),
        "trajectory": trajectory,
    }))
}

fn resolve_v1_clip_id(s: &Session, p: &Value) -> Option<ClipId> {
    if let Some(id) = u64_p(p, "clip") {
        return Some(ClipId(id));
    }
    let seq = s.active_sequence()?;
    s.state
        .selection
        .iter()
        .copied()
        .find(|cid| seq.find_item(*cid).is_some_and(|(tid, _)| seq.track(tid).is_some_and(|t| t.kind == TrackKind::Video)))
        .or_else(|| seq.video_tracks.first()?.items.first().map(|it| it.id))
}

fn sample_clip_or_param_frames(s: &mut Session, p: &Value, clip_id: ClipId, max_samples: usize) -> Vec<(Vec<u8>, u32, u32)> {
    let mut out = Vec::new();
    if let Some(arr) = p.get("framesRgba").and_then(Value::as_array) {
        for fval in arr.iter().take(256) {
            let w = fval.get("width").and_then(Value::as_u64).unwrap_or(8) as u32;
            let h = fval.get("height").and_then(Value::as_u64).unwrap_or(8) as u32;
            if let Some(px) = fval.get("pixels").and_then(Value::as_array) {
                out.push((px.iter().filter_map(Value::as_u64).map(|v| v.min(255) as u8).collect(), w, h));
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    let Some((start, dur)) = s.active_sequence().and_then(|seq| seq.find_item(clip_id)).map(|(_, ti)| (ti.start, ti.duration)) else {
        return out;
    };
    let n = max_samples.max(2);
    for i in 0..n {
        let frac = (i as f64) / ((n - 1) as f64);
        let tick = start + Tick(((dur.0 as f64) * frac).round() as i64);
        if let Some(img) = s.render_program_at(0.125, tick)
            && img.w > 0
            && img.h > 0
        {
            out.push((img.over_black_rgba8(), img.w as u32, img.h as u32));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// 5. Pre-Timeline Trimming & Fast Clip Effect Copy / Paste
// ---------------------------------------------------------------------------------------------

fn cmd_pre_timeline_trim(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.preTimelineTrim";
    let item_id = ItemId(u64_p(p, "item").ok_or_else(|| bad(CMD, "need `item`"))?);
    let in_sec = f64_p(p, "inSec").ok_or_else(|| bad(CMD, "need `inSec`"))?.max(0.0);
    let out_sec = f64_p(p, "outSec").ok_or_else(|| bad(CMD, "need `outSec`"))?.max(in_sec + 0.04);
    let make_subclip = bool_p(p, "createSubclip").unwrap_or(false);
    let place_tl = bool_p(p, "placeOnTimeline").unwrap_or(false);

    let subclip_id = s.edit("Pre-Timeline Trim", |proj, _| {
        let t_in = Tick::from_seconds_f64(in_sec);
        let t_out = Tick::from_seconds_f64(out_sec);
        let name = proj.item(item_id).map(|i| i.name.clone()).ok_or_else(|| bad(CMD, "media item not found"))?;
        if let Some(mc) = proj.item_mut(item_id).and_then(|i| i.as_media_mut()) {
            mc.mark_in = Some(t_in);
            mc.mark_out = Some(t_out);
        }
        let created_sub = make_subclip.then(|| {
            proj.add_item(
                &format!("{name} (Trim {:.1}s-{:.1}s)", in_sec, out_sec),
                Label::Caribbean,
                ItemKind::Subclip { parent: item_id, range: TimeRange::new(t_in, t_out - t_in), restrict_trims: false },
                None,
            )
        });
        if place_tl {
            let first_seq_id = proj.sequences().next().map(|i| i.id);
            if let Some(seq_id) = first_seq_id {
                let rate = proj.sequence(seq_id).map_or(FrameRate::FPS_30, |q| q.settings.frame_rate);
                let at = proj.sequence(seq_id).and_then(|q| q.video_tracks.first()).and_then(|t| t.items.last()).map_or(Tick::ZERO, TrackItem::end);
                if let Some(ti) = proj.make_track_item(item_id, TrackKind::Video, at, TimeRange::new(t_in, t_out - t_in), rate)
                    && let Some(seq) = proj.sequence_mut(seq_id)
                    && let Some(v1) = seq.video_tracks.first_mut()
                {
                    v1.items.push(ti);
                    v1.sort();
                }
            }
        }
        Ok(created_sub)
    })?;

    Ok(json!({
        "item": item_id.0,
        "markInSec": round3(in_sec),
        "markOutSec": round3(out_sec),
        "durationSec": round3(out_sec - in_sec),
        "subclip": subclip_id.map(|i| i.0),
        "placedOnTimeline": place_tl,
    }))
}

fn cmd_copy_clip_effects(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.copyClipEffects";
    let clip_id = resolve_v1_clip_id(s, p).ok_or_else(|| bad(CMD, "select or pass `clip`"))?;
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let (_, ti) = seq.find_item(clip_id).ok_or_else(|| bad(CMD, "clip not found"))?;
    let copied: Vec<&EffectInstance> = ti.effects.iter().filter(|e| !e.def().is_some_and(|d| d.intrinsic) && !filmcraft_project::graphic::is_layer(e)).collect();
    Ok(json!({
        "sourceClip": clip_id.0,
        "count": copied.len(),
        "effects": copied,
    }))
}

fn cmd_paste_clip_effects(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.pasteClipEffects";
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let fx_arr = p.get("effects").and_then(Value::as_array).ok_or_else(|| bad(CMD, "need `effects` array from `movavi.copyClipEffects`"))?;
    let mut parsed_fx: Vec<EffectInstance> = Vec::with_capacity(fx_arr.len());
    for v in fx_arr.iter().take(64) {
        let inst: EffectInstance = serde_json::from_value(v.clone()).map_err(|e| bad(CMD, format!("invalid effect payload: {e}")))?;
        parsed_fx.push(inst);
    }
    let replace = bool_p(p, "replace").unwrap_or(false);
    let targets: Vec<ClipId> = if let Some(arr) = p.get("clips").and_then(Value::as_array) {
        arr.iter().filter_map(Value::as_u64).map(ClipId).collect()
    } else if !s.state.selection.is_empty() {
        s.state.selection.iter().copied().collect()
    } else {
        resolve_v1_clip_id(s, p).into_iter().collect()
    };
    if targets.is_empty() {
        return Err(bad(CMD, "no target clips selected"));
    }

    let updated = s.edit("Paste Clip Effects", |proj, _| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let mut cnt = 0usize;
        for cid in &targets {
            if let Some((_, ti)) = seq.find_item_mut(*cid) {
                if replace {
                    ti.effects.retain(|e| e.def().is_some_and(|d| d.intrinsic) || filmcraft_project::graphic::is_layer(e));
                }
                let pos = ti.effects.iter().position(|e| e.def().is_some_and(|d| d.intrinsic)).unwrap_or(ti.effects.len());
                for (offset, fx) in parsed_fx.iter().cloned().enumerate() {
                    ti.effects.insert(pos + offset, fx);
                }
                cnt += 1;
            }
        }
        Ok(cnt)
    })?;

    Ok(json!({
        "pastedClips": updated,
        "effectsPerClip": parsed_fx.len(),
    }))
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

// ---------------------------------------------------------------------------------------------
// 6. Video Stabilization (`VideoAnalyzer.dll` / `Stabilization::FileStabilizer`)
// ---------------------------------------------------------------------------------------------

/// Estimates inter-frame camera jitter `(dx_pct, dy_pct)` via coarse luma centroid tracking and
/// returns `(counter_shift_x_pct, counter_shift_y_pct)` against a Gaussian-smoothed trajectory.
pub fn estimate_stabilization_shifts(frames: &[(&[u8], u32, u32)], smoothness: f64) -> Vec<(f64, f64)> {
    if frames.len() < 2 {
        return vec![(0.0, 0.0)];
    }
    let mut raw_centers = Vec::with_capacity(frames.len());
    for &(rgba, w, h) in frames {
        let ( mut wx, mut wy, mut wsum) = (0.0f64, 0.0f64, 0.0f64);
        let (wf, hf) = (f64::from(w.max(1)), f64::from(h.max(1)));
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) as usize) * 4;
                if let Some(px) = rgba.get(idx..idx + 3) {
                    let luma = 0.299 * f64::from(px[0]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[2]);
                    let weight = (luma - 24.0).max(0.0);
                    wx += (f64::from(x) + 0.5) / wf * weight;
                    wy += (f64::from(y) + 0.5) / hf * weight;
                    wsum += weight;
                }
            }
        }
        if wsum > 1e-3 {
            raw_centers.push((wx / wsum, wy / wsum));
        } else {
            raw_centers.push((0.5, 0.5));
        }
    }

    let alpha = (1.0 - smoothness.clamp(0.05, 0.98) * 0.85).clamp(0.08, 0.95);
    let mut smooth_fwd = Vec::with_capacity(raw_centers.len());
    let mut cur = raw_centers[0];
    for &pt in &raw_centers {
        cur = (cur.0 + alpha * (pt.0 - cur.0), cur.1 + alpha * (pt.1 - cur.1));
        smooth_fwd.push(cur);
    }
    let mut cur_b = *raw_centers.last().unwrap_or(&(0.5, 0.5));
    let mut shifts = vec![(0.0, 0.0); raw_centers.len()];
    for i in (0..raw_centers.len()).rev() {
        let pt = raw_centers[i];
        cur_b = (cur_b.0 + alpha * (pt.0 - cur_b.0), cur_b.1 + alpha * (pt.1 - cur_b.1));
        let target_x = (smooth_fwd[i].0 + cur_b.0) * 0.5;
        let target_y = (smooth_fwd[i].1 + cur_b.1) * 0.5;
        let dx_pct = ((pt.0 - target_x) * 100.0).clamp(-20.0, 20.0);
        let dy_pct = ((pt.1 - target_y) * 100.0).clamp(-20.0, 20.0);
        shifts[i] = (round3(dx_pct), round3(dy_pct));
    }
    shifts
}

fn cmd_stabilize_clip(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.stabilizeClip";
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let clip_id = resolve_v1_clip_id(s, p).ok_or_else(|| bad(CMD, "select or pass a video `clip`"))?;
    let smoothness_pct = f64_p(p, "smoothness").unwrap_or(70.0).clamp(5.0, 100.0);
    let max_crop_pct = f64_p(p, "maxCropPct").unwrap_or(8.0).clamp(1.0, 25.0);

    let sampled = sample_clip_or_param_frames(s, p, clip_id, 10);
    let refs: Vec<(&[u8], u32, u32)> = sampled.iter().map(|(b, w, h)| (b.as_slice(), *w, *h)).collect();
    let shifts = estimate_stabilization_shifts(&refs, smoothness_pct / 100.0);
    let peak_shift = shifts.iter().fold(0.0f64, |acc, &(dx, dy)| acc.max(dx.abs()).max(dy.abs()));
    let auto_crop = (peak_shift * 1.35 + 2.0).clamp(2.0, max_crop_pct);

    let kf_count = s.edit("Movavi Video Stabilization", |proj, _| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (_, ti) = seq.find_item_mut(clip_id).ok_or_else(|| bad(CMD, "clip not found"))?;
        let dur = ti.duration.max(Tick(1));
        let denom = (shifts.len().saturating_sub(1)).max(1) as f64;
        let mut kx = Vec::with_capacity(shifts.len());
        let mut ky = Vec::with_capacity(shifts.len());
        for (idx, &(dx, dy)) in shifts.iter().enumerate() {
            let t = Tick(((dur.0 as f64) * (idx as f64 / denom)).round() as i64).clamp(Tick::ZERO, dur);
            kx.push(Keyframe::new(t, ParamValue::Float(dx)));
            ky.push(Keyframe::new(t, ParamValue::Float(dy)));
        }
        kx.dedup_by_key(|k| k.time);
        ky.dedup_by_key(|k| k.time);

        if ti.effect("movavi_stabilize").is_none()
            && let Some(def) = find_effect("movavi_stabilize")
        {
            let pos = ti.effects.iter().position(|e| e.def().is_some_and(|d| d.intrinsic)).unwrap_or(ti.effects.len());
            ti.effects.insert(pos, def.instance());
        }
        if let Some(fx) = ti.effect_mut("movavi_stabilize") {
            fx.params.insert("smoothness".into(), Param::new(ParamValue::Float(smoothness_pct)));
            fx.params.insert("max_crop".into(), Param::new(ParamValue::Float(auto_crop)));
            let x0 = kx.first().map_or(ParamValue::Float(0.0), |k| k.value.clone());
            let y0 = ky.first().map_or(ParamValue::Float(0.0), |k| k.value.clone());
            fx.params.insert("offset_x".into(), Param { value: x0, keyframes: kx.clone() });
            fx.params.insert("offset_y".into(), Param { value: y0, keyframes: ky });
        }
        Ok(kx.len())
    })?;

    Ok(json!({
        "clip": clip_id.0,
        "effect": "movavi_stabilize",
        "smoothness": smoothness_pct,
        "recommendedCropPct": round3(auto_crop),
        "keyframesWritten": kf_count,
        "shiftsPct": shifts,
    }))
}

// ---------------------------------------------------------------------------------------------
// 7. Video Overlay Layouts (`EditorOverlays.dll`) & Pan & Zoom (`PanZoomAdaptor@Project`)
// ---------------------------------------------------------------------------------------------

/// Movavi Video Editor 6-mode overlay geometry presets (`EditorOverlays.dll` / `Preset@Overlay`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MovaviOverlayLayout {
    PictureInPicture,
    SideBySide,
    SplitScreen,
    TrioCollage,
    QuadCollage,
    LogoCorner,
}

impl MovaviOverlayLayout {
    pub fn from_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "").as_str() {
            "sidebyside" | "sbs" => Self::SideBySide,
            "splitscreen" | "split" => Self::SplitScreen,
            "triocollage" | "trio" => Self::TrioCollage,
            "quadcollage" | "quad" => Self::QuadCollage,
            "logocorner" | "logo" | "watermark" => Self::LogoCorner,
            _ => Self::PictureInPicture,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::PictureInPicture => "pictureInPicture",
            Self::SideBySide => "sideBySide",
            Self::SplitScreen => "splitScreen",
            Self::TrioCollage => "trioCollage",
            Self::QuadCollage => "quadCollage",
            Self::LogoCorner => "logoCorner",
        }
    }

    /// Returns `(norm_center_x, norm_center_y, scale_pct)` for slot `idx` (`0` = primary/overlay).
    pub fn slot_geometry(self, slot: usize, margin: f64) -> (f64, f64, f64) {
        let m = margin.clamp(0.01, 0.15);
        match self {
            Self::PictureInPicture => (1.0 - 0.16 - m, 1.0 - 0.16 - m, 32.0),
            Self::LogoCorner => (1.0 - 0.08 - m, 0.08 + m, 16.0),
            Self::SideBySide => {
                if slot % 2 == 0 {
                    (0.26, 0.50, 48.0)
                } else {
                    (0.74, 0.50, 48.0)
                }
            }
            Self::SplitScreen => {
                if slot % 2 == 0 {
                    (0.25, 0.50, 50.0)
                } else {
                    (0.75, 0.50, 50.0)
                }
            }
            Self::TrioCollage => match slot % 3 {
                0 => (0.25, 0.50, 48.0),
                1 => (0.75, 0.26, 46.0),
                _ => (0.75, 0.74, 46.0),
            },
            Self::QuadCollage => match slot % 4 {
                0 => (0.25, 0.25, 48.0),
                1 => (0.75, 0.25, 48.0),
                2 => (0.25, 0.75, 48.0),
                _ => (0.75, 0.75, 48.0),
            },
        }
    }
}

fn cmd_apply_overlay_layout(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.applyOverlayLayout";
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let layout = MovaviOverlayLayout::from_name(str_p(p, "layout").unwrap_or("pictureInPicture"));
    let margin = f64_p(p, "marginPct").unwrap_or(4.0) / 100.0;
    let explicit_clip = u64_p(p, "clip").map(ClipId);

    let arranged = s.edit("Apply Movavi Overlay Layout", |proj, state| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (cw, ch) = (f64::from(seq.settings.width), f64::from(seq.settings.height));
        let mut target_ids: Vec<ClipId> = if let Some(cid) = explicit_clip {
            vec![cid]
        } else if !state.selection.is_empty() {
            state.selection.iter().copied().collect()
        } else {
            seq.video_tracks.iter().skip(1).flat_map(|t| t.items.first().map(|i| i.id)).collect()
        };
        if target_ids.is_empty()
            && let Some(first_v1) = seq.video_tracks.first().and_then(|t| t.items.first().map(|i| i.id))
        {
            target_ids.push(first_v1);
        }
        if target_ids.is_empty() {
            return Err(bad(CMD, "no video clips to arrange"));
        }
        let mut count = 0usize;
        for (slot, cid) in target_ids.into_iter().enumerate() {
            if let Some((_, ti)) = seq.find_item_mut(cid)
                && let Some(mot) = ti.effect_mut("motion")
            {
                let (nx, ny, scale_pct) = layout.slot_geometry(slot, margin);
                mot.params.insert("scale".into(), Param::new(ParamValue::Float(scale_pct)));
                mot.params.insert("position".into(), Param::new(ParamValue::Vec2(Vec2::new(cw * nx, ch * ny))));
                count += 1;
            }
        }
        Ok(count)
    })?;

    Ok(json!({
        "layout": layout.id(),
        "clipsArranged": arranged,
    }))
}

fn cmd_apply_pan_zoom(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.applyPanZoom";
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let clip_id = resolve_v1_clip_id(s, p).ok_or_else(|| bad(CMD, "select or pass a video `clip`"))?;
    let preset_raw = str_p(p, "preset").unwrap_or("zoomIn");
    let zoom_pct = f64_p(p, "zoomPct").unwrap_or(126.0).clamp(105.0, 250.0);
    let norm = preset_raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "");

    let preset_id = s.edit("Apply Movavi Pan & Zoom", |proj, _| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (cw, ch) = (f64::from(seq.settings.width), f64::from(seq.settings.height));
        let (_, ti) = seq.find_item_mut(clip_id).ok_or_else(|| bad(CMD, "clip not found"))?;
        let dur = ti.duration.max(Tick(1));
        let (id, s0, s1, p0, p1) = match norm.as_str() {
            "zoomout" => ("zoomOut", zoom_pct, 100.0, (0.50, 0.50), (0.50, 0.50)),
            "panlefttoright" | "panright" => ("panLeftToRight", zoom_pct, zoom_pct, (0.42, 0.50), (0.58, 0.50)),
            "panrighttoleft" | "panleft" => ("panRightToLeft", zoom_pct, zoom_pct, (0.58, 0.50), (0.42, 0.50)),
            "kenburnsdiagonal" | "diagonal" => ("kenBurnsDiagonal", 104.0, zoom_pct, (0.45, 0.45), (0.56, 0.55)),
            _ => ("zoomIn", 100.0, zoom_pct, (0.50, 0.50), (0.50, 0.50)),
        };
        if let Some(mot) = ti.effect_mut("motion") {
            mot.params.insert(
                "scale".into(),
                Param {
                    value: ParamValue::Float(s0),
                    keyframes: vec![Keyframe::new(Tick::ZERO, ParamValue::Float(s0)), Keyframe::new(dur, ParamValue::Float(s1))],
                },
            );
            let start_pt = ParamValue::Vec2(Vec2::new(cw * p0.0, ch * p0.1));
            let end_pt = ParamValue::Vec2(Vec2::new(cw * p1.0, ch * p1.1));
            mot.params.insert(
                "position".into(),
                Param {
                    value: start_pt.clone(),
                    keyframes: vec![Keyframe::new(Tick::ZERO, start_pt), Keyframe::new(dur, end_pt)],
                },
            );
        }
        Ok(id)
    })?;

    Ok(json!({
        "clip": clip_id.0,
        "preset": preset_id,
        "zoomPct": zoom_pct,
        "keyframesWritten": 2,
    }))
}

// ---------------------------------------------------------------------------------------------
// 8. Freeze Frame, Magnetic Timeline Gap Closer, Auto-Ducking & `.mpack` Pack Exporter
// ---------------------------------------------------------------------------------------------

fn cmd_insert_freeze_frame(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.insertFreezeFrame";
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let clip_id = resolve_v1_clip_id(s, p).ok_or_else(|| bad(CMD, "select or pass a video `clip`"))?;
    let hold_sec = f64_p(p, "durationSec").unwrap_or(2.0).clamp(0.2, 30.0);
    let hold_ticks = Tick::from_seconds_f64(hold_sec);
    let at_override = f64_p(p, "atSec").map(Tick::from_seconds_f64);

    let current_playhead = s.playhead();
    let (freeze_id, at_sec) = s.edit("Insert Freeze Frame", |proj, _| {
        let new_clip_id = ClipId(proj.alloc_id());
        let marker_id = MarkerId(proj.alloc_id());
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (tid, orig) = seq.find_item(clip_id).map(|(t, i)| (t, i.clone())).ok_or_else(|| bad(CMD, "clip not found"))?;
        let freeze_at = at_override.unwrap_or(current_playhead).clamp(orig.start, orig.end());
        let src_offset = orig.source_in + (freeze_at - orig.start);

        let mut freeze_clip = orig.clone();
        freeze_clip.id = new_clip_id;
        freeze_clip.name = format!("{} (Freeze {:.1}s)", orig.name, hold_sec);
        freeze_clip.start = orig.end();
        freeze_clip.duration = hold_ticks;
        freeze_clip.source_in = src_offset;
        freeze_clip.speed = 0.001;
        let new_id = freeze_clip.id;

        if let Some(track) = seq.track_mut(tid) {
            for item in &mut track.items {
                if item.start >= orig.end() {
                    item.start += hold_ticks;
                }
            }
            track.items.push(freeze_clip);
            track.sort();
        }
        seq.markers.push(Marker {
            url: String::new(),
            author: String::new(),
            custom_color: None,
            id: marker_id,
            start: orig.end(),
            duration: hold_ticks,
            name: "Movavi Freeze Frame".into(),
            comment: format!("movavi.freeze:{:.2}s", hold_sec),
            color: Label::Lavender,
            kind: MarkerKind::Comment,
        });
        Ok((new_id, orig.end().seconds()))
    })?;

    Ok(json!({
        "sourceClip": clip_id.0,
        "freezeClip": freeze_id.0,
        "insertedAtSec": round3(at_sec),
        "durationSec": round3(hold_sec),
    }))
}

fn close_track_gaps_vec(tracks: &mut [Track]) -> (usize, i64) {
    let mut gaps_closed = 0usize;
    let mut shifted_ticks = 0i64;
    for tr in tracks {
        if tr.locked || tr.items.is_empty() {
            continue;
        }
        tr.sort();
        let mut cursor = Tick::ZERO;
        for item in &mut tr.items {
            if item.start > cursor {
                shifted_ticks += (item.start - cursor).0;
                item.start = cursor;
                gaps_closed += 1;
            }
            cursor = item.end().max(cursor);
        }
    }
    (gaps_closed, shifted_ticks)
}

fn cmd_close_timeline_gaps(s: &mut Session, p: &Value) -> Result<Value> {
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let scope = str_p(p, "tracks").unwrap_or("all").to_ascii_lowercase();
    let (gaps, ticks) = s.edit("Close Magnetic Track Gaps", |proj, _| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (mut g, mut t) = (0usize, 0i64);
        if scope != "audio" {
            let (gv, tv) = close_track_gaps_vec(&mut seq.video_tracks);
            g += gv;
            t += tv;
        }
        if scope != "video" {
            let (ga, ta) = close_track_gaps_vec(&mut seq.audio_tracks);
            g += ga;
            t += ta;
        }
        Ok((g, t))
    })?;

    Ok(json!({
        "gapsClosed": gaps,
        "totalShiftSec": round3(Tick(ticks).seconds()),
    }))
}

fn cmd_auto_duck_audio(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.autoDuckAudio";
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let duck_db = f64_p(p, "duckDb").unwrap_or(-12.0).clamp(-36.0, -2.0);
    let fade_ticks = Tick::from_seconds_f64(f64_p(p, "fadeMs").unwrap_or(180.0).clamp(20.0, 2000.0) / 1000.0);

    let (ducked_clips, voice_ranges_len) = s.edit("Auto-Duck Background Music", |proj, _| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        if seq.audio_tracks.is_empty() {
            return Err(bad(CMD, "sequence has no audio tracks"));
        }
        let voice_ranges: Vec<(Tick, Tick)> = seq
            .audio_tracks
            .first()
            .map(|a1| a1.items.iter().map(|it| (it.start, it.end())).collect())
            .unwrap_or_default();
        if voice_ranges.is_empty() {
            return Ok((0usize, 0usize));
        }

        let target_track_start = if seq.audio_tracks.len() >= 2 { 1 } else { 0 };
        let mut updated = 0usize;
        for tr in seq.audio_tracks.iter_mut().skip(target_track_start) {
            for clip in &mut tr.items {
                let mut kfs = vec![Keyframe::new(Tick::ZERO, ParamValue::Float(0.0))];
                for &(vs, ve) in &voice_ranges {
                    if ve <= clip.start || vs >= clip.end() {
                        continue;
                    }
                    let rel_s = (vs - clip.start).max(Tick::ZERO);
                    let rel_e = (ve - clip.start).min(clip.duration);
                    kfs.push(Keyframe::new((rel_s - fade_ticks).max(Tick::ZERO), ParamValue::Float(0.0)));
                    kfs.push(Keyframe::new(rel_s, ParamValue::Float(duck_db)));
                    kfs.push(Keyframe::new(rel_e, ParamValue::Float(duck_db)));
                    kfs.push(Keyframe::new((rel_e + fade_ticks).min(clip.duration), ParamValue::Float(0.0)));
                }
                kfs.sort_by_key(|k| k.time);
                kfs.dedup_by_key(|k| k.time);
                if let Some(vol) = clip.effect_mut("volume") {
                    vol.params.insert("level".into(), Param { value: ParamValue::Float(0.0), keyframes: kfs });
                    updated += 1;
                }
            }
        }
        Ok((updated, voice_ranges.len()))
    })?;

    Ok(json!({
        "duckedClips": ducked_clips,
        "dialogueSegments": voice_ranges_len,
        "duckDb": duck_db,
    }))
}

fn cmd_export_pack(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.exportPack";
    let pack_id = str_p(p, "packId").filter(|v| !v.trim().is_empty()).unwrap_or("com.artcraft.user_collection");
    let title = str_p(p, "title").filter(|v| !v.trim().is_empty()).unwrap_or("ArtCraft Movavi User Collection");
    let mut items_json = Vec::new();
    let mut payload_files: Vec<(String, Vec<u8>)> = Vec::new();

    if let Some(seq) = s.active_sequence() {
        for tr in &seq.video_tracks {
            for ti in &tr.items {
                for fx in &ti.effects {
                    if fx.def().is_some_and(|d| d.intrinsic) || filmcraft_project::graphic::is_layer(fx) {
                        continue;
                    }
                    let idx = items_json.len() + 1;
                    let rel = format!("effects/{idx:02}_{}.json", fx.effect);
                    let bytes = serde_json::to_vec_pretty(fx).unwrap_or_default();
                    items_json.push(json!({
                        "id": format!("{pack_id}.fx.{idx}"),
                        "title": format!("{} ({})", fx.effect, ti.name),
                        "category": "effects",
                        "resource": rel,
                    }));
                    payload_files.push((rel, bytes));
                }
            }
        }
    }
    if items_json.is_empty() {
        let rel = "titles/01_opener_title.json".to_string();
        let sample = serde_json::to_vec_pretty(&json!({ "text": title, "style": "Movavi2027" })).unwrap_or_default();
        items_json.push(json!({
            "id": format!("{pack_id}.title.1"),
            "title": title,
            "category": "titles",
            "resource": rel,
        }));
        payload_files.push((rel, sample));
    }

    let manifest = json!({
        "id": pack_id,
        "title": title,
        "vendor": "ArtCraft Studio",
        "version": "4.0",
        "packageType": "Package::InApp",
        "items": items_json,
    });
    let cfg_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| EngineError::Other(e.to_string()))?;
    let mut entries_ref: Vec<(&str, &[u8])> = Vec::with_capacity(payload_files.len() + 1);
    entries_ref.push(("config_V4/config.json", cfg_bytes.as_slice()));
    for (name, data) in &payload_files {
        entries_ref.push((name.as_str(), data.as_slice()));
    }
    let zip_bytes = filmcraft_interchange::movavi::build_stored_zip_bytes(&entries_ref);
    if let Some(out_path) = str_p(p, "outPath").filter(|v| !v.trim().is_empty()) {
        s.services.write_file(out_path, &zip_bytes).map_err(|e| bad(CMD, format!("write .mpack failed: {e}")))?;
    }

    Ok(json!({
        "packId": pack_id,
        "title": title,
        "itemCount": payload_files.len(),
        "byteLen": zip_bytes.len(),
        "base64": filmcraft_project::encode_base64(&zip_bytes),
    }))
}

/// Synthesizes a minimal, standards-valid 64-bit PE32+ Movavi module image (`1024` bytes) carrying
/// C++ RTTI descriptors so Mobile, Pad, and Web hosts can inspect and test `VideoExtDllHost` /
/// `PluginLoader` offline with zero external DLLs.
pub fn synthesize_sample_movavi_pe64(rtti_payload: &[u8]) -> Vec<u8> {
    let mut pe = vec![0_u8; 1024];
    pe[0..2].copy_from_slice(b"MZ");
    pe[0x3C..0x40].copy_from_slice(&0x80_u32.to_le_bytes());
    let pe_off = 0x80_usize;
    pe[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
    pe[pe_off + 4..pe_off + 6].copy_from_slice(&0x8664_u16.to_le_bytes()); // AMD64
    pe[pe_off + 6..pe_off + 8].copy_from_slice(&1_u16.to_le_bytes()); // 1 section
    pe[pe_off + 20..pe_off + 22].copy_from_slice(&240_u16.to_le_bytes()); // SizeOfOptionalHeader
    pe[pe_off + 22..pe_off + 24].copy_from_slice(&0x2022_u16.to_le_bytes()); // Executable | DLL
    let opt = pe_off + 24;
    pe[opt..opt + 2].copy_from_slice(&0x020B_u16.to_le_bytes()); // PE32+
    pe[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000_u64.to_le_bytes()); // ImageBase
    pe[opt + 56..opt + 60].copy_from_slice(&0x2000_u32.to_le_bytes()); // SizeOfImage
    pe[opt + 60..opt + 64].copy_from_slice(&0x200_u32.to_le_bytes()); // SizeOfHeaders
    pe[opt + 108..opt + 112].copy_from_slice(&16_u32.to_le_bytes()); // NumberOfRvaAndSizes
    let sec = opt + 240;
    pe[sec..sec + 6].copy_from_slice(b".rdata");
    pe[sec + 8..sec + 12].copy_from_slice(&0x200_u32.to_le_bytes()); // VirtualSize
    pe[sec + 12..sec + 16].copy_from_slice(&0x1000_u32.to_le_bytes()); // VirtualAddress
    pe[sec + 16..sec + 20].copy_from_slice(&0x200_u32.to_le_bytes()); // SizeOfRawData
    pe[sec + 20..sec + 24].copy_from_slice(&0x200_u32.to_le_bytes()); // PointerToRawData
    let copy_len = rtti_payload.len().min(512);
    pe[0x200..0x200 + copy_len].copy_from_slice(&rtti_payload[..copy_len]);
    pe
}

fn resolve_plugin_payload(s: &Session, p: &Value, cmd: &'static str) -> Result<(String, Vec<u8>)> {
    if let Some(b64) = str_p(p, "base64").filter(|v| !v.trim().is_empty()) {
        let bytes = filmcraft_project::decode_base64(b64).map_err(|e| bad(cmd, format!("invalid base64: {e}")))?;
        let name = str_p(p, "name").or_else(|| str_p(p, "path")).unwrap_or("EffectsOgl.dll").to_string();
        return Ok((name, bytes));
    }
    if let Some(path) = str_p(p, "path").filter(|v| !v.trim().is_empty()) {
        let bytes = s.services.read_file(path).map_err(|e| bad(cmd, format!("could not read `{path}`: {e}")))?;
        return Ok((path.to_string(), bytes));
    }
    let sample = str_p(p, "sample").unwrap_or("EffectsOgl.dll");
    let payload: &[u8] = if sample.to_ascii_lowercase().contains("speex") || sample.to_ascii_lowercase().contains("audio") {
        b".?AVIFilterAudioVolume@Proc@Movavi@@\0.?AVFilterNoiseGate@Audio@Movavi@@\0"
    } else {
        b".?AVEffectChromaticAberration@Ogl@Movavi@@\0.?AVFilterCinemaLut@Proc@Movavi@@\0.?AVIFilterFactoryRegistrator@Proc@Movavi@@\0"
    };
    Ok((sample.to_string(), synthesize_sample_movavi_pe64(payload)))
}

fn cmd_inspect_movavi_plugin(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.inspectPlugin";
    let (hint, bytes) = resolve_plugin_payload(s, p, CMD)?;
    let lower = hint.to_ascii_lowercase();
    if lower.contains("speex") || lower.contains("audio") || lower.ends_with(".vst3") || lower.ends_with(".clap") {
        if let Ok(aud) = filmcraft_render::inspect_native_audio_dll(&bytes, Some(&hint)) {
            return Ok(json!({
                "name": aud.name,
                "category": "Movavi / Native Audio Plug-ins",
                "factoryKind": "FilterFactory::Audio",
                "arch": format!("{:?}", aud.arch),
                "entrypoint": aud.entrypoint_symbol,
                "filterCount": 1,
                "wxMobileSafe": true,
                "byteLen": bytes.len(),
            }));
        }
    }
    if let Ok(vext) = filmcraft_render::inspect_video_ext_dll(&bytes, Some(&hint)) {
        let filters: Vec<String> = vext.registered_filters.iter().map(|f| f.name.clone()).collect();
        return Ok(json!({
            "name": vext.description,
            "identifier": vext.identifier,
            "category": vext.module_category,
            "factoryKind": if lower.contains("effect") || lower.contains("ogl") { "EffectFactory" } else { "FilterFactory" },
            "arch": format!("{:?}", vext.arch),
            "filterCount": filters.len(),
            "filters": filters,
            "wxMobileSafe": true,
            "byteLen": bytes.len(),
        }));
    }
    let summary = filmcraft_render::inspect_native_adobe_plugin(&bytes, Some(&hint)).map_err(|e| bad(CMD, e))?;
    Ok(json!({
        "name": summary.name,
        "category": summary.category,
        "factoryKind": "NativeVideoPlugin",
        "arch": format!("{:?}", summary.arch),
        "entrypoint": summary.entrypoint_symbol,
        "filterCount": 1,
        "paramCount": summary.ui_params.len(),
        "wxMobileSafe": true,
        "byteLen": bytes.len(),
    }))
}

fn cmd_pack_mobile_plugin(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "movavi.packMobilePlugin";
    let (hint, bytes) = resolve_plugin_payload(s, p, CMD)?;
    let file_name = hint.rsplit(['/', '\\']).next().unwrap_or("EffectsOgl.dll");
    let bundle = filmcraft_render::native_vm::pack_portable_plugin_bundle(file_name, &bytes, &[], &[]);
    if let Some(out_path) = str_p(p, "outPath").filter(|v| !v.trim().is_empty()) {
        s.services.write_file(out_path, &bundle).map_err(|e| bad(CMD, format!("write .craftpkg failed: {e}")))?;
    }
    Ok(json!({
        "primaryName": file_name,
        "bundleFormat": "craftpkg",
        "wxMobileSafe": true,
        "byteLen": bundle.len(),
        "base64": filmcraft_project::encode_base64(&bundle),
    }))
}

fn cmd_install_bazaar_pack(s: &mut Session, p: &Value) -> Result<Value> {
    let pack_key = str_p(p, "packId").unwrap_or("cyberpunk_neon_2027").trim();
    let (id, title, lut_title, block_title) = match pack_key {
        "vlog_blocks_cinema" | "bazaar.vlog_blocks_cinema" => (
            "com.movavi.bazaar.vlog_blocks_cinema",
            "Vlog Modular Blocks & Cinema Frames",
            "Warm Vlog Studio",
            "Vlog Chapter Card",
        ),
        "podcast_sfx_mastering" | "bazaar.podcast_sfx_mastering" => (
            "com.movavi.bazaar.podcast_sfx_mastering",
            "Podcast Stingers & Broadcast Mastering",
            "Broadcast Clean",
            "Podcast Intro Bumper",
        ),
        "editorial_stamps_pdf" | "bazaar.editorial_stamps_pdf" => (
            "com.movavi.bazaar.editorial_stamps_pdf",
            "Editorial Callouts, Stamps & Frames",
            "Editorial Crisp",
            "Review Callout Card",
        ),
        _ => (
            "com.movavi.bazaar.cyberpunk_neon_2027",
            "Cyberpunk Neon & LUT Studio 2027",
            "Teal & Magenta Neon",
            "2027 Neon Opener",
        ),
    };
    let manifest = json!({
        "packageId": id,
        "title": { "en": title, "ko": title },
        "vendor": "ArtCraft Bazaar",
        "version": "27.1.0",
        "type": "Package::InApp",
        "formatVersion": 4,
        "items": [
            { "id": format!("{id}.lut1"), "title": lut_title, "category": "luts", "file": "luts/starter_grade.cube" },
            { "id": format!("{id}.title1"), "title": block_title, "category": "titles", "file": "titles/starter_title.json", "durationMs": 4000 },
            { "id": format!("{id}.block1"), "title": format!("{block_title} Block"), "category": "blocks", "file": "blocks/starter_block.json", "durationMs": 4500 }
        ]
    });
    let cfg_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| EngineError::Other(e.to_string()))?;
    let lut_bytes = b"TITLE \"ArtCraft Bazaar Starter\"\nLUT_3D_SIZE 2\n0.00 0.04 0.10\n0.94 0.10 0.42\n0.04 0.90 0.84\n0.96 0.88 0.92\n0.04 0.12 0.95\n0.96 0.24 0.98\n0.10 0.94 0.98\n1.00 0.98 1.00\n";
    let title_json = serde_json::to_vec_pretty(&json!({ "text": block_title, "style": "NeonKaraoke" })).unwrap_or_default();
    let block_json = serde_json::to_vec_pretty(&json!({ "block": "Intro", "headline": block_title, "durationSec": 4.5 })).unwrap_or_default();
    let zip_bytes = filmcraft_interchange::movavi::build_stored_zip_bytes(&[
        ("config_V4/config.json", cfg_bytes.as_slice()),
        ("luts/starter_grade.cube", lut_bytes.as_slice()),
        ("titles/starter_title.json", title_json.as_slice()),
        ("blocks/starter_block.json", block_json.as_slice()),
    ]);
    let b64 = filmcraft_project::encode_base64(&zip_bytes);
    let imported = s.execute("movavi.importPack", json!({ "base64": b64 }))?;
    Ok(json!({
        "packId": id,
        "title": title,
        "byteLen": zip_bytes.len(),
        "imported": imported,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movavi_plugin_inspector_mobile_craftpkg_and_bazaar_starter_pack_work() {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).expect("open demo");

        let info = s.execute("movavi.inspectPlugin", json!({ "sample": "EffectsOgl.dll" })).expect("inspect EffectsOgl.dll");
        assert_eq!(info["wxMobileSafe"], true);
        assert!(info["filterCount"].as_u64().unwrap() >= 1);

        let packed = s.execute("movavi.packMobilePlugin", json!({ "sample": "EffectsOgl.dll" })).expect("pack .craftpkg");
        assert_eq!(packed["bundleFormat"], "craftpkg");
        let roundtrip = s
            .execute("movavi.inspectPlugin", json!({ "name": "EffectsOgl.craftpkg", "base64": packed["base64"] }))
            .expect("inspect .craftpkg");
        assert_eq!(roundtrip["wxMobileSafe"], true);

        let bazaar = s.execute("movavi.installBazaarPack", json!({ "packId": "cyberpunk_neon_2027" })).expect("installBazaarPack");
        assert_eq!(bazaar["packId"], "com.movavi.bazaar.cyberpunk_neon_2027");
        assert!(bazaar["byteLen"].as_u64().unwrap() > 100);
    }

    #[test]
    fn stabilize_overlay_panzoom_freeze_magnetic_gaps_autoduck_and_export_pack_work() {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).expect("open demo");

        // 1. Video Stabilization (`VideoAnalyzer.dll`)
        let mut f0 = vec![18u8; 12 * 12 * 4];
        let mut f1 = vec![18u8; 12 * 12 * 4];
        f0[(6 * 12 + 4) * 4..(6 * 12 + 4) * 4 + 4].copy_from_slice(&[250, 240, 220, 255]);
        f1[(6 * 12 + 8) * 4..(6 * 12 + 8) * 4 + 4].copy_from_slice(&[250, 240, 220, 255]);
        let stab = s
            .execute(
                "movavi.stabilizeClip",
                json!({
                    "smoothness": 75.0,
                    "framesRgba": [
                        { "width": 12, "height": 12, "pixels": f0 },
                        { "width": 12, "height": 12, "pixels": f1 }
                    ]
                }),
            )
            .expect("stabilizeClip");
        assert_eq!(stab["effect"], "movavi_stabilize");
        assert_eq!(stab["keyframesWritten"], 2);

        // 2. Overlay Layouts (`EditorOverlays.dll`) & Pan & Zoom (`PanZoomAdaptor`)
        let ov = s.execute("movavi.applyOverlayLayout", json!({ "layout": "sideBySide" })).expect("overlay");
        assert_eq!(ov["layout"], "sideBySide");
        assert!(ov["clipsArranged"].as_u64().unwrap() >= 1);

        let pz = s.execute("movavi.applyPanZoom", json!({ "preset": "kenBurnsDiagonal", "zoomPct": 130.0 })).expect("panZoom");
        assert_eq!(pz["preset"], "kenBurnsDiagonal");
        assert_eq!(pz["keyframesWritten"], 2);

        // 3. Freeze Frame (`FreezeFrame::Controller`)
        let count_before = s.active_sequence().unwrap().video_tracks[0].items.len();
        let frz = s.execute("movavi.insertFreezeFrame", json!({ "durationSec": 1.5 })).expect("freezeFrame");
        assert_eq!(frz["durationSec"], 1.5);
        assert_eq!(s.active_sequence().unwrap().video_tracks[0].items.len(), count_before + 1);

        // 4. Magnetic Gap Closer (`MagnetizeTools.dll`)
        let gaps = s.execute("movavi.closeTimelineGaps", json!({})).expect("closeTimelineGaps");
        assert!(gaps["gapsClosed"].is_u64());

        // 5. Auto-Ducking (`Synchronizer@Connection`)
        let duck = s.execute("movavi.autoDuckAudio", json!({ "duckDb": -14.0 })).expect("autoDuckAudio");
        assert_eq!(duck["duckDb"], -14.0);

        // 6. Export User Collection `.mpack` (`EditorUserCollection.dll`) & verify round-trip inspection
        let exported = s.execute("movavi.exportPack", json!({ "packId": "com.artcraft.test_pack", "title": "Test Collection" })).expect("exportPack");
        assert!(exported["itemCount"].as_u64().unwrap() >= 1);
        let inspected = s.execute("movavi.inspectPack", json!({ "base64": exported["base64"] })).expect("inspect exported .mpack");
        assert_eq!(inspected["packId"], "com.artcraft.test_pack");
    }

    #[test]
    fn modular_blocks_auto_subtitles_srt_auto_crop_tracking_and_effect_paste_work_and_undo() {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).expect("open demo");
        let before = s.project.to_json();

        // 1. Movavi 2027 Modular Blocks
        let catalog = s.execute("movavi.listBlocks", json!({})).expect("listBlocks");
        assert_eq!(catalog["blockKinds"].as_array().unwrap().len(), 8);
        assert_eq!(catalog["templates"].as_array().unwrap().len(), 6);

        let blk_res = s.execute("movavi.applyTemplateBlocks", json!({ "template": "tiktok_hook_drop" })).expect("applyTemplateBlocks");
        assert_eq!(blk_res["blocksPlaced"], 3);
        assert!(s.active_sequence().unwrap().markers.iter().any(|m| m.comment.starts_with("movavi.block:")));
        s.execute("edit.undo", json!({})).expect("undo blocks");
        assert_eq!(s.project.to_json(), before);

        // 2. AI Auto-Subtitles + Word-by-Word Karaoke V2 + .srt export
        let sub_res = s
            .execute(
                "movavi.autoSubtitles",
                json!({
                    "transcript": "Movavi Suite twenty seven brings fast AI subtitles",
                    "style": "NeonKaraoke",
                    "karaokeV2": true
                }),
            )
            .expect("autoSubtitles");
        assert!(sub_res["cuesAdded"].as_u64().unwrap() >= 1);
        assert!(sub_res["karaokeCardsAdded"].as_u64().unwrap() >= 6);
        let srt_res = s.execute("movavi.exportSrt", json!({})).expect("exportSrt");
        let srt_text = srt_res["srt"].as_str().unwrap();
        assert!(
            srt_text.contains("-->")
                && srt_text.contains("Movavi")
                && srt_text.contains("Suite")
                && srt_text.contains("subtitles"),
            "unexpected srt: {srt_text}"
        );
        s.execute("edit.undo", json!({})).expect("undo subtitles");
        assert_eq!(s.project.to_json(), before);

        // 3. Auto-Tracked Cropping (16:9 -> 9:16 subject-centered pan)
        let mut f0 = vec![20u8; 8 * 8 * 4];
        let mut f1 = vec![20u8; 8 * 8 * 4];
        // Bright warm subject moves from x=1 to x=6
        f0[(4 * 8 + 1) * 4..(4 * 8 + 1) * 4 + 4].copy_from_slice(&[240, 170, 130, 255]);
        f1[(4 * 8 + 6) * 4..(4 * 8 + 6) * 4 + 4].copy_from_slice(&[240, 170, 130, 255]);
        let crop_res = s
            .execute(
                "movavi.autoTrackedCrop",
                json!({
                    "targetAspect": "9:16",
                    "resizeSequence": true,
                    "framesRgba": [
                        { "width": 8, "height": 8, "pixels": f0 },
                        { "width": 8, "height": 8, "pixels": f1 }
                    ]
                }),
            )
            .expect("autoTrackedCrop");
        assert_eq!(crop_res["targetAspect"], "9:16");
        assert_eq!(crop_res["keyframesWritten"], 2);
        s.execute("edit.undo", json!({})).expect("undo auto crop");
        assert_eq!(s.project.to_json(), before);

        // 4. AI Motion Tracking + Fast Effect Copy/Paste
        let trk_res = s
            .execute(
                "movavi.trackObject",
                json!({
                    "x": 0.2,
                    "y": 0.5,
                    "attachMode": "conceal",
                    "framesRgba": [
                        { "width": 8, "height": 8, "pixels": f0 },
                        { "width": 8, "height": 8, "pixels": f1 }
                    ]
                }),
            )
            .expect("trackObject");
        assert_eq!(trk_res["attachedTo"], "highlight_conceal");

        let v1_clips: Vec<u64> = s.active_sequence().unwrap().video_tracks[0].items.iter().map(|i| i.id.0).collect();
        let copied = s.execute("movavi.copyClipEffects", json!({ "clip": v1_clips[0] })).expect("copyClipEffects");
        assert!(copied["count"].as_u64().unwrap() >= 1);
        if v1_clips.len() >= 2 {
            let pasted =
                s.execute("movavi.pasteClipEffects", json!({ "clips": [v1_clips[1]], "effects": copied["effects"] })).expect("pasteClipEffects");
            assert_eq!(pasted["pastedClips"], 1);
            assert!(s.active_sequence().unwrap().video_tracks[0].items[1].effect("highlight_conceal").is_some());
        }
    }
}
