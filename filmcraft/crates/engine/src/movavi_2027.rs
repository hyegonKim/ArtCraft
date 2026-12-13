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

#[cfg(test)]
mod tests {
    use super::*;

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
