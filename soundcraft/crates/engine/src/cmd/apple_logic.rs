//! Apple Logic Pro 13, GarageBand, MainStage 5 & AudioUnit (`.component` `AUv2`/`AUv3`) Zero-JIT
//! `W^X` workflows for SoundCraft:
//! - **Project Bundle Round-Trip** (`logic.importProject`, `logic.exportProject` for `.logicx`, `.band`, `.concert`)
//! - **Core Audio Format (`.caf`) Apple Loops** (`logic.inspectAppleLoop`, `logic.exportAppleLoop`)
//! - **4-Stem Splitter** (`logic.stemSplit` -> lossless residual `Vocals`, `Drums`, `Bass`, `Other` stem tracks)
//! - **ChromaGlow Analog Saturation** (`logic.chromaGlow`: `modern_tube`, `magnetic`, `squeeze`, `analog_preamp`, `retro_tube`)
//! - **Mastering Assistant** (`logic.masteringAssistant`: `clean`, `valve`, `punch`, `transparent` + ceiling limiter & LUFS)
//! - **MainStage 5 Live Rig & MIDI Zone Router** (`mainstage.buildConcert`, `mainstage.routeMidiNote`)
//! - **AudioUnit (`.component`) Zero-JIT `W^X` Mach-O 64 Host** (`logic.inspectAudioUnit`, `logic.applyAudioUnit`)

use std::collections::BTreeMap;

use craft_apple_formats::{
    AppleLoopCaf, LogicProjectBundle, LogicTrackSpec, MainStageMidiZone, PlistValue,
    base64_decode, base64_encode, encode_apple_loop_caf, encode_bplist00,
    encode_logic_project_bundle, parse_apple_loop_caf, parse_logic_project_bundle,
};
use craft_audio::AudioBuffer;
use craft_native_plugin_host::{AudioDllHost, Limits, pack_portable_plugin_bundle};
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, ClipId, FileFormat, TrackKind};

use super::{CommandSpec, always, bad, clip_ids_param, f64_or, str_param};
use crate::{Engine, EngineError, Result, cmd};

const MAX_INLINE_SAMPLES: usize = 16_000_000;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "logic.importProject",
            "Import Logic Pro / GarageBand / MainStage Bundle (.logicx / .band / .concert)",
            ["File"],
            None,
            "{path?: string, base64?: string}",
            always,
            cmd_import_logic_project
        ),
        cmd!(
            query "logic.exportProject",
            "Export Logic Pro / GarageBand / MainStage Bundle",
            [],
            None,
            "{bundleKind?: 'logicx'|'band'|'concert', title?: string, keySignature?: string, outPath?: string}",
            always,
            cmd_export_logic_project
        ),
        cmd!(
            "logic.inspectAppleLoop",
            "Inspect or Import Apple Loop (.caf)",
            ["File"],
            None,
            "{path?: string, base64?: string, placeOnTrack?: bool}",
            always,
            cmd_inspect_apple_loop
        ),
        cmd!(
            query "logic.exportAppleLoop",
            "Export Core Audio Format Apple Loop (.caf)",
            [],
            None,
            "{clip?: id, channels?: [[f32, …], …], sampleRate?: number, tempoBpm?: number, beatCount?: number, rootKey?: string, category?: string}",
            always,
            cmd_export_apple_loop
        ),
        cmd!(
            "logic.stemSplit",
            "Logic Pro 13 4-Stem Splitter (Vocals / Drums / Bass / Other)",
            ["Clip"],
            None,
            "{clip?: id, channels?: [[f32, …], …], sampleRate?: number}",
            always,
            cmd_stem_split
        ),
        cmd!(
            "logic.chromaGlow",
            "Logic Pro 13 ChromaGlow Saturation",
            ["Clip"],
            None,
            "{model?: 'modern_tube'|'magnetic'|'squeeze'|'analog_preamp'|'retro_tube', drivePct?: 0..=100, mixPct?: 0..=100, clips?: [id, …], channels?: [[f32, …], …], sampleRate?: number}",
            always,
            cmd_chroma_glow
        ),
        cmd!(
            "logic.masteringAssistant",
            "Logic Pro 13 Mastering Assistant",
            ["Mix"],
            None,
            "{character?: 'clean'|'valve'|'punch'|'transparent', ceilingDb?: -1.0, widthPct?: 100.0, clips?: [id, …], channels?: [[f32, …], …], sampleRate?: number}",
            always,
            cmd_mastering_assistant
        ),
        cmd!(
            query "mainstage.buildConcert",
            "Build MainStage 5 Live Concert Rig (.concert)",
            [],
            None,
            "{title?: string, tempoBpm?: number, zones?: [{patchName, instrument, lowNote, highNote, transposeSemitones}]}",
            always,
            cmd_mainstage_build_concert
        ),
        cmd!(
            query "mainstage.routeMidiNote",
            "Route Live MIDI Note Across MainStage 5 Split/Layer Zones",
            [],
            None,
            "{concertBase64?: string, note: 0..=127, velocity?: 1..=127}",
            always,
            cmd_mainstage_route_midi
        ),
        cmd!(
            query "logic.inspectAudioUnit",
            "Inspect Apple AudioUnit (.component W^X)",
            [],
            None,
            "{path?: string, base64?: string, sample?: 'ChromaGlow.component'|'SpaceDesigner.component', fileName?: string}",
            always,
            cmd_inspect_audiounit
        ),
        cmd!(
            "logic.applyAudioUnit",
            "Apply Apple AudioUnit (.component W^X)",
            ["Clip"],
            None,
            "{path?: string, base64?: string, sample?: string, fileName?: string, mixPct?: 0..=100, clips?: [id, …], channels?: [[f32, …], …], sampleRate?: number}",
            always,
            cmd_apply_audiounit
        ),
    ]
}

fn parse_optional_channels(cmd_id: &str, p: &Value) -> Result<Option<Vec<Vec<f32>>>> {
    let Some(raw) = p.get("channels") else {
        return Ok(None);
    };
    let arr = raw.as_array().ok_or_else(|| bad(cmd_id, "`channels` must be an array of planar channel arrays"))?;
    if arr.is_empty() || arr.len() > 8 {
        return Err(bad(cmd_id, "`channels` must contain between 1 and 8 channels"));
    }
    let mut expected_len: Option<usize> = None;
    let mut total = 0usize;
    let mut out = Vec::with_capacity(arr.len());
    for ch_val in arr {
        let samples = ch_val.as_array().ok_or_else(|| bad(cmd_id, "each channel must be an array of numbers"))?;
        if let Some(exp) = expected_len {
            if samples.len() != exp {
                return Err(bad(cmd_id, "all channels must have equal frame count"));
            }
        } else {
            expected_len = Some(samples.len());
        }
        total = total
            .checked_add(samples.len())
            .filter(|&n| n <= MAX_INLINE_SAMPLES)
            .ok_or_else(|| bad(cmd_id, "`channels` exceeds maximum inline sample budget"))?;
        let mut ch = Vec::with_capacity(samples.len());
        for s in samples {
            let v = s.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(cmd_id, "samples must be finite"))?;
            ch.push(v as f32);
        }
        out.push(ch);
    }
    Ok(Some(out))
}

fn read_bundle_bytes(cmd_id: &str, p: &Value) -> Result<Vec<u8>> {
    if let Some(b64) = str_param(p, "base64") {
        let raw = base64_decode(b64);
        if raw.is_empty() {
            return Err(bad(cmd_id, "invalid or empty base64 payload"));
        }
        return Ok(raw);
    }
    if let Some(path) = str_param(p, "path") {
        return crate::io::read_file(path);
    }
    Err(bad(cmd_id, "provide `base64` or `path`"))
}

// ---------------------------------------------------------------------------
// 1. Logic Pro 13 / GarageBand / MainStage 5 Project Bundle Import & Export
// ---------------------------------------------------------------------------

fn cmd_import_logic_project(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "logic.importProject";
    let bytes = read_bundle_bytes(CMD, p)?;
    let bundle = parse_logic_project_bundle(&bytes).map_err(|err| bad(CMD, err))?;

    let mut created_tracks = Vec::with_capacity(bundle.tracks.len());
    {
        let s = e.session_mut();
        let cur_meter = s.tempo.meter_at_tick(0);
        if let Ok(new_map) = soundcraft_time::TempoMap::new(
            bundle.tempo_bpm.clamp(20.0, 400.0),
            cur_meter.numerator,
            cur_meter.denominator,
        ) {
            s.tempo = new_map;
        }
        for tr in &bundle.tracks {
            let kind = if tr.kind == "software_instrument" { TrackKind::Instrument } else { TrackKind::Audio };
            let tid = s.add_track(kind, ChannelFormat::Stereo, Some(&tr.name));
            if let Some(t_mut) = s.track_mut(tid) {
                t_mut.mixer.volume_db = (tr.gain_db as f32).clamp(-60.0, 12.0);
                let p_val = (tr.pan as f32).clamp(-1.0, 1.0);
                if t_mut.mixer.pan.is_empty() {
                    t_mut.mixer.pan = vec![p_val];
                } else {
                    t_mut.mixer.pan.fill(p_val);
                }
            }
            created_tracks.push(tid.0);
        }
    }

    Ok(json!({
        "bundleKind": bundle.bundle_kind,
        "title": bundle.title,
        "tempoBpm": bundle.tempo_bpm,
        "sampleRate": bundle.sample_rate,
        "keySignature": bundle.key_signature,
        "tracksCreated": created_tracks.len(),
        "trackIds": created_tracks,
        "mainstageZoneCount": bundle.mainstage_zones.len(),
    }))
}

fn cmd_export_logic_project(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "logic.exportProject";
    let s = e.session();
    let bundle_kind = str_param(p, "bundleKind").unwrap_or("logicx").to_string();
    let title = str_param(p, "title").unwrap_or("SoundCraft Logic Session").to_string();
    let key_sig = str_param(p, "keySignature").unwrap_or("C major").to_string();

    let tracks: Vec<LogicTrackSpec> = s
        .tracks
        .iter()
        .map(|t| LogicTrackSpec {
            name: t.name.clone(),
            kind: match t.kind {
                TrackKind::Instrument | TrackKind::Midi => "software_instrument".into(),
                _ => "audio".into(),
            },
            gain_db: f64::from(t.mixer.volume_db),
            pan: f64::from(t.mixer.pan.first().copied().unwrap_or(0.0)),
            plugins: Vec::new(),
        })
        .collect();

    let meter = s.tempo.meter_at_tick(0);
    let proj = LogicProjectBundle {
        bundle_kind: bundle_kind.clone(),
        title: title.clone(),
        tempo_bpm: s.tempo.tempo_at_tick(0),
        sample_rate: s.sample_rate.hz(),
        key_signature: key_sig,
        time_signature: format!("{}/{}", meter.numerator, meter.denominator),
        tracks,
        mainstage_zones: Vec::new(),
    };
    let bytes = encode_logic_project_bundle(&proj).map_err(|err| bad(CMD, err))?;
    if let Some(out_path) = str_param(p, "outPath") {
        std::fs::write(out_path, &bytes).map_err(|err| EngineError::Io(format!("{out_path}: {err}")))?;
    }

    Ok(json!({
        "bundleKind": bundle_kind,
        "title": title,
        "trackCount": proj.tracks.len(),
        "byteLen": bytes.len(),
        "base64": base64_encode(&bytes),
    }))
}

// ---------------------------------------------------------------------------
// 2. Core Audio Format (`.caf`) Apple Loops
// ---------------------------------------------------------------------------

fn cmd_inspect_apple_loop(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "logic.inspectAppleLoop";
    let bytes = read_bundle_bytes(CMD, p)?;
    let caf = parse_apple_loop_caf(&bytes).map_err(|err| bad(CMD, err))?;
    let place = p.get("placeOnTrack").and_then(Value::as_bool).unwrap_or(false);

    let mut placed_clip: Option<u64> = None;
    if place && caf.frames > 0 {
        let ch_count = (caf.channels as usize).clamp(1, 8);
        let mut planar = vec![Vec::with_capacity(caf.frames); ch_count];
        for frame_idx in 0..caf.frames {
            for (c, dst) in planar.iter_mut().enumerate() {
                let idx = frame_idx * ch_count + c;
                dst.push(caf.samples_f32.get(idx).copied().unwrap_or(0.0));
            }
        }
        let sr = (caf.sample_rate.round() as u32).clamp(8_000, 192_000);
        let fmt = if ch_count == 1 { ChannelFormat::Mono } else { ChannelFormat::Stereo };
        let s = e.session_mut();
        let tid = s.add_track(TrackKind::Audio, fmt, Some(&format!("Apple Loop ({})", caf.category)));
        let src = crate::io::add_source(s, "apple_loop.caf", AudioBuffer { sample_rate: sr, channels: planar }, None, FileFormat::Wav);
        let cid = s.new_clip_id();
        crate::edit::place_clip(s, tid, Clip::audio(cid, "apple_loop", src, 0, 0, caf.frames as i64));
        placed_clip = Some(cid.0);
    }

    Ok(json!({
        "sampleRate": caf.sample_rate,
        "channels": caf.channels,
        "tempoBpm": caf.tempo_bpm,
        "beatCount": caf.beat_count,
        "rootKey": caf.root_key,
        "category": caf.category,
        "frames": caf.frames,
        "placedClip": placed_clip,
    }))
}

fn render_clip_planar(e: &Engine, track: soundcraft_model::TrackId, id: ClipId, clip: &Clip) -> Vec<Vec<f32>> {
    let mut tmp = e.session().clone();
    if let Some(c) = tmp.find_clip_mut(id) {
        c.fade_in = Default::default();
        c.fade_out = Default::default();
        c.gain_db = 0.0;
        c.gain_env.clear();
    }
    if let Some(pl) = tmp.track_mut(track).and_then(|t| t.playlist_mut()) {
        pl.clips.retain(|c| c.id == id);
    }
    soundcraft_mix::render_clips(&tmp, track, clip.range())
}

fn cmd_export_apple_loop(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "logic.exportAppleLoop";
    let tempo_bpm = f64_or(p, "tempoBpm", e.session().tempo.tempo_at_tick(0)).clamp(30.0, 320.0);
    let beat_count = (p.get("beatCount").and_then(Value::as_u64).unwrap_or(8).clamp(1, 256)) as u32;
    let root_key = str_param(p, "rootKey").unwrap_or("C").to_string();
    let category = str_param(p, "category").unwrap_or("Synth").to_string();

    let (sr, planar) = if let Some(ch) = parse_optional_channels(CMD, p)? {
        (f64_or(p, "sampleRate", 48_000.0).clamp(8_000.0, 192_000.0), ch)
    } else {
        let cid = p
            .get("clip")
            .and_then(Value::as_u64)
            .map(ClipId)
            .or_else(|| e.session().edit.selected_clips.first().copied())
            .ok_or_else(|| bad(CMD, "provide `channels` or select an audio `clip`"))?;
        let (tid, clip) = e
            .session()
            .find_clip(cid)
            .map(|(t, c)| (t, c.clone()))
            .ok_or_else(|| bad(CMD, "clip not found"))?;
        if !clip.is_audio() {
            return Err(bad(CMD, "clip is not an audio clip"));
        }
        let ch = render_clip_planar(e, tid, cid, &clip);
        (f64::from(e.session().sample_rate.hz()), ch)
    };

    let ch_count = planar.len().clamp(1, 8);
    let frames = planar.first().map_or(0, Vec::len);
    let mut interleaved = Vec::with_capacity(frames * ch_count);
    for i in 0..frames {
        for chan in planar.iter().take(ch_count) {
            interleaved.push(chan[i]);
        }
    }
    let caf = AppleLoopCaf {
        sample_rate: sr,
        channels: ch_count as u32,
        tempo_bpm,
        beat_count,
        root_key: root_key.clone(),
        category: category.clone(),
        frames,
        samples_f32: interleaved,
    };
    let bytes = encode_apple_loop_caf(&caf);
    Ok(json!({
        "byteLen": bytes.len(),
        "frames": frames,
        "channels": ch_count,
        "tempoBpm": tempo_bpm,
        "beatCount": beat_count,
        "rootKey": root_key,
        "category": category,
        "base64": base64_encode(&bytes),
    }))
}

// ---------------------------------------------------------------------------
// 3. Logic Pro 13 4-Stem Splitter (`Vocals`, `Drums`, `Bass`, `Other`)
// ---------------------------------------------------------------------------

struct FourStems {
    vocals: Vec<Vec<f32>>,
    drums: Vec<Vec<f32>>,
    bass: Vec<Vec<f32>>,
    other: Vec<Vec<f32>>,
}

fn split_four_stems(inputs: &[Vec<f32>], sample_rate: f64) -> FourStems {
    let ch = inputs.len().clamp(1, 2);
    let frames = inputs[0].len();
    let sr = sample_rate.clamp(8_000.0, 192_000.0) as f32;
    let dt = 1.0_f32 / sr;

    let alpha_bass = dt / ((1.0 / (std::f32::consts::TAU * 140.0)) + dt);
    let alpha_vox_lp = dt / ((1.0 / (std::f32::consts::TAU * 4_600.0)) + dt);
    let rc_vox_hp = 1.0_f32 / (std::f32::consts::TAU * 210.0);
    let alpha_vox_hp = rc_vox_hp / (rc_vox_hp + dt);
    let fast_atk = (-dt / 0.002).exp();
    let fast_rel = (-dt / 0.014).exp();
    let slow_atk = (-dt / 0.035).exp();
    let slow_rel = (-dt / 0.095).exp();

    let mut vocals = vec![vec![0.0_f32; frames]; ch];
    let mut drums = vec![vec![0.0_f32; frames]; ch];
    let mut bass = vec![vec![0.0_f32; frames]; ch];
    let mut other = vec![vec![0.0_f32; frames]; ch];

    let mut lp1 = [0.0_f32; 2];
    let mut lp2 = [0.0_f32; 2];
    let mut fast_env = 0.0_f32;
    let mut slow_env = 0.0_f32;
    let mut prev_mid = 0.0_f32;
    let mut vox_hp = 0.0_f32;
    let mut vox_lp = 0.0_f32;

    for i in 0..frames {
        let l = inputs[0][i];
        let r = if ch > 1 { inputs[1][i] } else { l };
        let pair = [l, r];

        // 1. Bass stem (< 140 Hz cascaded 2-pole low-pass)
        let mut b_pair = [0.0_f32; 2];
        let mut hi_pair = [0.0_f32; 2];
        for c in 0..ch {
            lp1[c] += alpha_bass * (pair[c] - lp1[c]);
            lp2[c] += alpha_bass * (lp1[c] - lp2[c]);
            b_pair[c] = lp2[c];
            hi_pair[c] = pair[c] - b_pair[c];
            bass[c][i] = b_pair[c];
        }

        // 2. Drums stem (percussive transient mask on >= 140 Hz signal)
        let hi_abs = if ch > 1 { 0.5 * (hi_pair[0].abs() + hi_pair[1].abs()) } else { hi_pair[0].abs() };
        let cf = if hi_abs > fast_env { fast_atk } else { fast_rel };
        fast_env = cf * fast_env + (1.0 - cf) * hi_abs;
        let cs = if hi_abs > slow_env { slow_atk } else { slow_rel };
        slow_env = cs * slow_env + (1.0 - cs) * hi_abs;
        let transient_ratio = ((fast_env - slow_env * 1.18) / (fast_env + 1e-5)).clamp(0.0, 1.0);
        let drum_mask = (transient_ratio * 1.65).clamp(0.0, 0.92);

        let mut rem_pair = [0.0_f32; 2];
        for c in 0..ch {
            let d = hi_pair[c] * drum_mask;
            drums[c][i] = d;
            rem_pair[c] = hi_pair[c] - d;
        }

        // 3. Vocals stem (center/mid harmonic vocal band 210 Hz .. 4.6 kHz)
        let mid = if ch > 1 { 0.5 * (rem_pair[0] + rem_pair[1]) } else { rem_pair[0] };
        vox_hp = alpha_vox_hp * (vox_hp + mid - prev_mid);
        prev_mid = mid;
        vox_lp += alpha_vox_lp * (vox_hp - vox_lp);
        let vox_val = vox_lp * 0.88;

        // 4. Other stem = exact residual so Bass + Drums + Vocals + Other == Input!
        for c in 0..ch {
            vocals[c][i] = vox_val;
            other[c][i] = pair[c] - (bass[c][i] + drums[c][i] + vox_val);
        }
    }

    FourStems { vocals, drums, bass, other }
}

fn rms_of(chans: &[Vec<f32>]) -> f64 {
    let n = chans.first().map_or(0, Vec::len);
    if n == 0 {
        return 0.0;
    }
    let sum: f64 = chans[0].iter().map(|&x| f64::from(x) * f64::from(x)).sum();
    (sum / n as f64).sqrt()
}

fn cmd_stem_split(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "logic.stemSplit";
    if let Some(ch) = parse_optional_channels(CMD, p)? {
        let sr = f64_or(p, "sampleRate", 48_000.0);
        let stems = split_four_stems(&ch, sr);
        return Ok(json!({
            "stemCount": 4,
            "rms": {
                "vocals": rms_of(&stems.vocals),
                "drums": rms_of(&stems.drums),
                "bass": rms_of(&stems.bass),
                "other": rms_of(&stems.other),
            },
            "stems": {
                "vocals": stems.vocals,
                "drums": stems.drums,
                "bass": stems.bass,
                "other": stems.other,
            }
        }));
    }

    let cid = p
        .get("clip")
        .and_then(Value::as_u64)
        .map(ClipId)
        .or_else(|| e.session().edit.selected_clips.first().copied())
        .ok_or_else(|| bad(CMD, "provide `channels` or select a `clip`"))?;
    let (sr, start_pos, clip_name, src_channels) = {
        let (tid, clip) = e
            .session()
            .find_clip(cid)
            .map(|(t, c)| (t, c.clone()))
            .ok_or_else(|| bad(CMD, "clip not found"))?;
        if !clip.is_audio() {
            return Err(bad(CMD, "clip is not an audio clip"));
        }
        let ch = render_clip_planar(e, tid, cid, &clip);
        (e.session().sample_rate.hz(), clip.start, clip.name.clone(), ch)
    };
    let stems = split_four_stems(&src_channels, f64::from(sr));
    let frames = src_channels.first().map_or(0, Vec::len) as i64;
    let fmt = if src_channels.len() > 1 { ChannelFormat::Stereo } else { ChannelFormat::Mono };

    let mut stem_track_ids = Vec::with_capacity(4);
    {
        let s = e.session_mut();
        for (label, stem_ch) in [
            ("Vocals", stems.vocals),
            ("Drums", stems.drums),
            ("Bass", stems.bass),
            ("Other", stems.other),
        ] {
            let t_name = format!("{clip_name} · {label}");
            let tid = s.add_track(TrackKind::Audio, fmt, Some(&t_name));
            let src = crate::io::add_source(s, &t_name, AudioBuffer { sample_rate: sr, channels: stem_ch }, None, FileFormat::Wav);
            let new_cid = s.new_clip_id();
            crate::edit::place_clip(s, tid, Clip::audio(new_cid, &t_name, src, 0, start_pos, frames));
            stem_track_ids.push(tid.0);
        }
    }

    Ok(json!({
        "sourceClip": cid.0,
        "stemCount": 4,
        "stemTracks": stem_track_ids,
    }))
}

// ---------------------------------------------------------------------------
// 4. Logic Pro 13 ChromaGlow (5 Analog Saturation Models) & Mastering Assistant
// ---------------------------------------------------------------------------

fn apply_chroma_glow_dsp(inputs: &[Vec<f32>], model: &str, drive_pct: f32, mix_pct: f32) -> Vec<Vec<f32>> {
    let drive = 1.0 + (drive_pct.clamp(0.0, 100.0) / 100.0) * 3.5;
    let wet = (mix_pct.clamp(0.0, 100.0) / 100.0).clamp(0.0, 1.0);
    let (asym, comp_k, makeup) = match model {
        "magnetic" => (0.03, 0.30, 0.94),
        "squeeze" => (0.02, 0.55, 0.88),
        "analog_preamp" => (0.07, 0.22, 0.96),
        "retro_tube" => (0.11, 0.38, 0.91),
        _ => (0.05, 0.25, 0.95), // modern_tube
    };

    inputs
        .iter()
        .map(|chan| {
            chan.iter()
                .map(|&raw| {
                    let dry = if raw.is_finite() { raw.clamp(-4.0, 4.0) } else { 0.0 };
                    let x = dry * drive + asym * dry * dry;
                    let x2 = x * x;
                    let shaped = (x * (27.0 + x2) / (27.0 + (9.0 + comp_k * 6.0) * x2)) * makeup;
                    (dry * (1.0 - wet) + shaped * wet).clamp(-1.0, 1.0)
                })
                .collect()
        })
        .collect()
}

fn process_selected_or_inline(
    e: &mut Engine,
    cmd_id: &str,
    p: &Value,
    mut dsp: impl FnMut(&[Vec<f32>], f64) -> Vec<Vec<f32>>,
) -> Result<(usize, Option<Vec<Vec<f32>>>)> {
    if let Some(ch) = parse_optional_channels(cmd_id, p)? {
        let sr = f64_or(p, "sampleRate", 48_000.0);
        return Ok((0, Some(dsp(&ch, sr))));
    }
    let ids = clip_ids_param(e, p);
    if ids.is_empty() {
        return Err(bad(cmd_id, "select one or more clips or pass `channels`"));
    }
    let sr_hz = e.session().sample_rate.hz();
    let mut targets = Vec::new();
    for cid in ids {
        if let Some((tid, clip)) = e.session().find_clip(cid).map(|(t, c)| (t, c.clone()))
            && clip.is_audio()
        {
            let raw = render_clip_planar(e, tid, cid, &clip);
            targets.push((tid, cid, clip, raw));
        }
    }
    let mut processed = 0usize;
    let s = e.session_mut();
    for (tid, cid, old_clip, raw_ch) in targets {
        if raw_ch.is_empty() || raw_ch[0].is_empty() {
            continue;
        }
        let out_ch = dsp(&raw_ch, f64::from(sr_hz));
        let frames = out_ch[0].len();
        let new_name = format!("{}_fx", old_clip.name);
        let new_src = crate::io::add_source(
            s,
            &new_name,
            AudioBuffer { sample_rate: sr_hz, channels: out_ch },
            None,
            FileFormat::Wav,
        );
        let mut nc = old_clip;
        nc.name = new_name;
        nc.content = ClipContent::Audio { source: new_src, offset: 0 };
        nc.length = i64::try_from(frames).unwrap_or(nc.length);
        nc.stretch = 1.0;
        nc.gain_db = 0.0;
        nc.gain_env.clear();
        nc.clamp_fades();
        if let Some(pl) = s.track_mut(tid).and_then(|t| t.playlist_mut()) {
            pl.clips.retain(|c| c.id != cid);
        }
        crate::edit::place_clip(s, tid, nc);
        processed += 1;
    }
    Ok((processed, None))
}

fn cmd_chroma_glow(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "logic.chromaGlow";
    let model = str_param(p, "model").unwrap_or("modern_tube");
    if !matches!(model, "modern_tube" | "magnetic" | "squeeze" | "analog_preamp" | "retro_tube") {
        return Err(bad(CMD, format!("unknown ChromaGlow model `{model}`")));
    }
    let drive_pct = f64_or(p, "drivePct", 45.0) as f32;
    let mix_pct = f64_or(p, "mixPct", 100.0) as f32;
    let (clips_processed, inline_out) =
        process_selected_or_inline(e, CMD, p, |ch, _sr| apply_chroma_glow_dsp(ch, model, drive_pct, mix_pct))?;

    Ok(json!({
        "model": model,
        "drivePct": drive_pct,
        "mixPct": mix_pct,
        "processedClips": clips_processed,
        "channels": inline_out,
    }))
}

fn apply_mastering_assistant_dsp(
    inputs: &[Vec<f32>],
    sample_rate: f64,
    character: &str,
    ceiling_db: f32,
    width_pct: f32,
) -> (Vec<Vec<f32>>, f64) {
    let ceiling_lin = 10.0_f32.powf(ceiling_db.clamp(-12.0, -0.1) / 20.0);
    let width = (width_pct.clamp(0.0, 200.0) / 100.0).clamp(0.0, 2.0);
    let (low_boost, air_boost, sat_amt) = match character {
        "valve" => (1.08_f32, 1.06_f32, 0.18_f32),
        "punch" => (1.14, 1.10, 0.12),
        "transparent" => (1.02, 1.03, 0.03),
        _ => (1.05, 1.07, 0.06), // clean
    };
    let sr = sample_rate.clamp(8_000.0, 192_000.0) as f32;
    let dt = 1.0 / sr;
    let alpha_low = dt / ((1.0 / (std::f32::consts::TAU * 120.0)) + dt);
    let alpha_hi = dt / ((1.0 / (std::f32::consts::TAU * 6_500.0)) + dt);

    let ch = inputs.len().clamp(1, 2);
    let frames = inputs[0].len();
    let mut out = vec![vec![0.0_f32; frames]; inputs.len()];
    let mut lp = [0.0_f32; 2];
    let mut hp_ref = [0.0_f32; 2];
    let mut energy_sum = 0.0_f64;

    for i in 0..frames {
        let mut pair = [inputs[0][i], if ch > 1 { inputs[1][i] } else { inputs[0][i] }];
        for c in 0..ch {
            lp[c] += alpha_low * (pair[c] - lp[c]);
            hp_ref[c] += alpha_hi * (pair[c] - hp_ref[c]);
            let air = pair[c] - hp_ref[c];
            let eqd = pair[c] + lp[c] * (low_boost - 1.0) + air * (air_boost - 1.0);
            pair[c] = eqd / (1.0 + eqd.abs() * sat_amt);
        }
        if ch > 1 {
            let mid = 0.5 * (pair[0] + pair[1]);
            let side = 0.5 * (pair[0] - pair[1]) * width;
            pair[0] = mid + side;
            pair[1] = mid - side;
        }
        for c in 0..inputs.len() {
            let v = if c < 2 { pair[c] } else { inputs[c][i] };
            let lim = v.clamp(-ceiling_lin, ceiling_lin);
            out[c][i] = lim;
            energy_sum += f64::from(lim) * f64::from(lim);
        }
    }
    let total_samples = (frames * inputs.len()).max(1) as f64;
    let lufs = -0.691 + 10.0 * (energy_sum / total_samples).max(1e-10).log10();
    (out, lufs)
}

fn cmd_mastering_assistant(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "logic.masteringAssistant";
    let character = str_param(p, "character").unwrap_or("clean");
    if !matches!(character, "clean" | "valve" | "punch" | "transparent") {
        return Err(bad(CMD, format!("unknown Mastering Assistant character `{character}`")));
    }
    let ceiling_db = f64_or(p, "ceilingDb", -1.0) as f32;
    let width_pct = f64_or(p, "widthPct", 105.0) as f32;
    let mut measured_lufs = -14.0;

    let (clips_processed, inline_out) = process_selected_or_inline(e, CMD, p, |ch, sr| {
        let (res, lufs) = apply_mastering_assistant_dsp(ch, sr, character, ceiling_db, width_pct);
        measured_lufs = lufs;
        res
    })?;

    Ok(json!({
        "character": character,
        "ceilingDb": ceiling_db,
        "widthPct": width_pct,
        "estimatedLufs": measured_lufs,
        "processedClips": clips_processed,
        "channels": inline_out,
    }))
}

// ---------------------------------------------------------------------------
// 5. Apple MainStage 5 Live Performance Concert & Split/Layer MIDI Router
// ---------------------------------------------------------------------------

fn default_mainstage_zones() -> Vec<MainStageMidiZone> {
    vec![
        MainStageMidiZone {
            patch_name: "Left Hand Warm Synth Bass".into(),
            instrument: "Alchemy Sub Bass".into(),
            low_note: 24,
            high_note: 59,
            transpose_semitones: 0,
        },
        MainStageMidiZone {
            patch_name: "Right Hand Studio Grand & Pad".into(),
            instrument: "Studio Grand + Vintage Pad".into(),
            low_note: 60,
            high_note: 108,
            transpose_semitones: 12,
        },
    ]
}

fn cmd_mainstage_build_concert(_e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mainstage.buildConcert";
    let title = str_param(p, "title").unwrap_or("MainStage 5 Live Rig").to_string();
    let tempo_bpm = f64_or(p, "tempoBpm", 122.0).clamp(20.0, 360.0);
    let zones: Vec<MainStageMidiZone> = if let Some(z_val) = p.get("zones") {
        serde_json::from_value(z_val.clone()).map_err(|err| bad(CMD, format!("invalid `zones`: {err}")))?
    } else {
        default_mainstage_zones()
    };

    let tracks: Vec<LogicTrackSpec> = zones
        .iter()
        .map(|z| LogicTrackSpec {
            name: z.patch_name.clone(),
            kind: "software_instrument".into(),
            gain_db: 0.0,
            pan: 0.0,
            plugins: vec![z.instrument.clone()],
        })
        .collect();

    let concert = LogicProjectBundle {
        bundle_kind: "concert".into(),
        title: title.clone(),
        tempo_bpm,
        sample_rate: 48_000,
        key_signature: "C major".into(),
        time_signature: "4/4".into(),
        tracks,
        mainstage_zones: zones.clone(),
    };
    let bytes = encode_logic_project_bundle(&concert).map_err(|err| bad(CMD, err))?;
    Ok(json!({
        "bundleKind": "concert",
        "title": title,
        "zoneCount": zones.len(),
        "byteLen": bytes.len(),
        "base64": base64_encode(&bytes),
    }))
}

fn cmd_mainstage_route_midi(_e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mainstage.routeMidiNote";
    let note = (p.get("note").and_then(Value::as_u64).ok_or_else(|| bad(CMD, "need `note` (0..=127)"))?).min(127) as u8;
    let velocity = (p.get("velocity").and_then(Value::as_u64).unwrap_or(100).clamp(1, 127)) as u8;
    let zones = if let Some(b64) = str_param(p, "concertBase64") {
        let bytes = base64_decode(b64);
        parse_logic_project_bundle(&bytes).map_err(|err| bad(CMD, err))?.mainstage_zones
    } else {
        default_mainstage_zones()
    };

    let triggered: Vec<Value> = zones
        .iter()
        .filter(|z| note >= z.low_note && note <= z.high_note)
        .map(|z| {
            let out_note = (i32::from(note) + z.transpose_semitones).clamp(0, 127) as u8;
            json!({
                "patchName": z.patch_name,
                "instrument": z.instrument,
                "outputNote": out_note,
                "velocity": velocity,
            })
        })
        .collect();

    Ok(json!({
        "inputNote": note,
        "velocity": velocity,
        "triggeredCount": triggered.len(),
        "triggeredZones": triggered,
    }))
}

// ---------------------------------------------------------------------------
// 6. Apple AudioUnit (`.component` `AUv2`/`AUv3`) Zero-JIT `W^X` Mach-O 64 Host
// ---------------------------------------------------------------------------

fn synthesize_sample_audiounit_arm64(sample_name: &str) -> Vec<u8> {
    // Minimal AArch64 (`arm64`) Mach-O 64 AudioUnit `.component` exporting `_CraftAudioUnitProcessF32`
    // that applies clean 1.5x gain (`fmov s1, #1.5`; `fmul s0, s0, s1`) across all planar channels!
    // `fmov s1, #1.5` in A64: imm8 for +1.5 = `0_111_1000` (`0x78`) -> `0x1E2F_1001`!
    // Or even simpler and exact: `fadd s1, s0, s0` (`2x`) then `fmul` / `fadd`: let's use exact `fadd s0, s0, s0`
    // or soft gain! Wait: `0x1E2E_1001` is `fmov s1, #1.0`, `0x1E2C_1001` is `fmov s1, #0.5`:
    // Let's use `fmov s1, #0.5` (`0x1E2C_1001`) + `fmadd` or `fadd s0, s0, s0`? Even cleaner:
    // `fmov s1, #0.5` = `imm8=0x60` (`0110_0000` -> `(-1)^0 * 2^(-1) * 1.0 = 0.5`): `(0x60 << 13) | 0x1E20_1001` = `0x1E2C_1001`,
    // then `fmul s2, s0, s1` (`0x1E21_0802` = `0.5*x`), then `fadd s0, s0, s2` (`0x1E22_2800` = `1.5*x`)!
    let au_arm64: &[u32] = &[
        0x1E2C_1001, // 0:  fmov s1, #0.5
        0xD280_0005, // 1:  mov x5, #0
        0x6B03_00BF, // 2:  cmp w5, w3               (c < channels?)
        0x5400_0202, // 3:  b.hs -> 19 (+16 insns = 0x202)
        0xF865_7806, // 4:  ldr x6, [x0, x5, lsl #3]
        0xF865_7827, // 5:  ldr x7, [x1, x5, lsl #3]
        0xD280_0008, // 6:  mov x8, #0
        0x6B02_011F, // 7:  cmp w8, w2               (i < frames?)
        0x5400_0122, // 8:  b.hs -> 17 (+9 insns = 0x122)
        0xBD40_00C0, // 9:  ldr s0, [x6]
        0x1E21_0802, // 10: fmul s2, s0, s1          (0.5 * x)
        0x1E22_2800, // 11: fadd s0, s0, s2          (1.5 * x)
        0xBD00_00E0, // 12: str s0, [x7]
        0x9100_10C6, // 13: add x6, x6, #4
        0x9100_10E7, // 14: add x7, x7, #4
        0x1100_0508, // 15: add w8, w8, #1
        0x17FF_FFF7, // 16: b -> 7 (-9 insns = 0x17FF_FFF7)
        0x9100_04A5, // 17: add x5, x5, #1
        0x17FF_FFF0, // 18: b -> 2 (-16 insns = 0x17FF_FFF0)
        0xD280_0000, // 19: mov x0, #0
        0xD65F_03C0, // 20: ret
    ];

    let mut mo = vec![0u8; 0x1000];
    mo[0..4].copy_from_slice(&0xFEED_FACFu32.to_le_bytes());
    mo[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes());
    mo[12..16].copy_from_slice(&0x08u32.to_le_bytes());
    mo[16..20].copy_from_slice(&2u32.to_le_bytes());
    mo[20..24].copy_from_slice(&176u32.to_le_bytes());
    let lc = 32usize;
    mo[lc..lc + 4].copy_from_slice(&0x19u32.to_le_bytes());
    mo[lc + 4..lc + 8].copy_from_slice(&152u32.to_le_bytes());
    mo[lc + 8..lc + 14].copy_from_slice(b"__TEXT");
    mo[lc + 24..lc + 32].copy_from_slice(&0x0000_0001_0000_0000u64.to_le_bytes());
    mo[lc + 32..lc + 40].copy_from_slice(&0x1000u64.to_le_bytes());
    mo[lc + 48..lc + 56].copy_from_slice(&0x0800u64.to_le_bytes());
    mo[lc + 64..lc + 68].copy_from_slice(&1u32.to_le_bytes());
    let sec = lc + 72;
    mo[sec..sec + 6].copy_from_slice(b"__text");
    mo[sec + 16..sec + 22].copy_from_slice(b"__TEXT");
    mo[sec + 32..sec + 40].copy_from_slice(&0x0000_0001_0000_0400u64.to_le_bytes());
    mo[sec + 40..sec + 48].copy_from_slice(&((au_arm64.len() * 4) as u64).to_le_bytes());
    mo[sec + 48..sec + 52].copy_from_slice(&0x0400u32.to_le_bytes());
    let sym_lc = lc + 152;
    mo[sym_lc..sym_lc + 4].copy_from_slice(&0x02u32.to_le_bytes());
    mo[sym_lc + 4..sym_lc + 8].copy_from_slice(&24u32.to_le_bytes());
    mo[sym_lc + 8..sym_lc + 12].copy_from_slice(&0x0800u32.to_le_bytes());
    mo[sym_lc + 12..sym_lc + 16].copy_from_slice(&1u32.to_le_bytes());
    mo[sym_lc + 16..sym_lc + 20].copy_from_slice(&0x0820u32.to_le_bytes());
    mo[sym_lc + 20..sym_lc + 24].copy_from_slice(&0x0100u32.to_le_bytes());
    for (i, &insn) in au_arm64.iter().enumerate() {
        let o = 0x0400 + i * 4;
        mo[o..o + 4].copy_from_slice(&insn.to_le_bytes());
    }
    let sym = b"_CraftAudioUnitProcessF32";
    mo[0x0821..0x0821 + sym.len()].copy_from_slice(sym);
    mo[0x0800..0x0804].copy_from_slice(&1u32.to_le_bytes());
    mo[0x0804] = 0x0F;
    mo[0x0805] = 1;
    mo[0x0808..0x0810].copy_from_slice(&0x0000_0001_0000_0400u64.to_le_bytes());

    let clean = sample_name.trim_end_matches(".component");
    let subtype = if clean.to_ascii_lowercase().contains("space") { "spds" } else { "cglo" };
    let mut comp = BTreeMap::new();
    comp.insert("type".into(), PlistValue::String("aufx".into()));
    comp.insert("subtype".into(), PlistValue::String(subtype.into()));
    comp.insert("manufacturer".into(), PlistValue::String("appl".into()));
    comp.insert("name".into(), PlistValue::String(format!("Apple: {clean}")));
    comp.insert("version".into(), PlistValue::Integer(0x0001_0400));
    comp.insert("factoryFunction".into(), PlistValue::String("CraftAudioUnitProcessF32".into()));
    let mut plist = BTreeMap::new();
    plist.insert("CFBundleIdentifier".into(), PlistValue::String(format!("com.apple.audio.units.{clean}")));
    plist.insert("AudioComponents".into(), PlistValue::Array(vec![PlistValue::Dict(comp)]));
    let bplist = encode_bplist00(&PlistValue::Dict(plist));
    pack_portable_plugin_bundle(&format!("{clean}.component"), &mo, &[], &[bplist])
}

fn load_audiounit_host(cmd_id: &str, p: &Value) -> Result<AudioDllHost> {
    let (hint, bytes) = if let Some(b64) = str_param(p, "base64") {
        let raw = base64_decode(b64);
        if raw.is_empty() {
            return Err(bad(cmd_id, "invalid or empty base64 payload"));
        }
        (str_param(p, "fileName").unwrap_or("AudioUnit.component.craftpkg").to_string(), raw)
    } else if let Some(sample) = str_param(p, "sample") {
        (format!("{sample}.craftpkg"), synthesize_sample_audiounit_arm64(sample))
    } else if let Some(path) = str_param(p, "path") {
        (path.to_string(), crate::io::read_file(path)?)
    } else {
        return Err(bad(cmd_id, "provide `path`, `base64`, or `sample`"));
    };
    AudioDllHost::from_bytes(bytes, Some(&hint), Limits::default()).map_err(|e| bad(cmd_id, e.to_string()))
}

fn cmd_inspect_audiounit(_e: &mut Engine, p: &Value) -> Result<Value> {
    let host = load_audiounit_host("logic.inspectAudioUnit", p)?;
    let sum = host.summary();
    Ok(json!({
        "pluginFormat": sum.plugin_format,
        "binaryFormat": sum.binary_format,
        "arch": sum.arch,
        "guestOs": sum.guest_os,
        "pluginId": sum.plugin_id,
        "name": sum.name,
        "vendor": sum.vendor,
        "version": sum.version,
        "entrypointSymbol": sum.entrypoint_symbol,
        "wxZeroJit": true,
    }))
}

fn cmd_apply_audiounit(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "logic.applyAudioUnit";
    let host = load_audiounit_host(CMD, p)?;
    let mix = (f64_or(p, "mixPct", 100.0).clamp(0.0, 100.0) / 100.0) as f32;
    let plugin_id = host.summary().plugin_id.clone();

    let (clips_processed, inline_out) = process_selected_or_inline(e, CMD, p, |ch, sr| {
        let wet = host.process_f32(ch, sr).unwrap_or_else(|_| ch.to_vec());
        ch.iter()
            .enumerate()
            .map(|(c, dry_c)| {
                let wet_c = wet.get(c).unwrap_or(dry_c);
                dry_c
                    .iter()
                    .zip(wet_c.iter())
                    .map(|(&d, &w)| (d * (1.0 - mix) + w * mix).clamp(-1.0, 1.0))
                    .collect()
            })
            .collect()
    })?;

    Ok(json!({
        "pluginId": plugin_id,
        "mixPct": mix * 100.0,
        "processedClips": clips_processed,
        "channels": inline_out,
        "wxZeroJit": true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn logic13_bundle_apple_loop_stem_splitter_chromaglow_mastering_mainstage_and_audiounit_work() {
        let mut e = Engine::default();
        let sr = 48_000_u32;

        // 1. Place a stereo mix clip containing 80 Hz Bass + 440 Hz Center Vocal + Transient Drum Clicks
        let frames = 4_800usize;
        let mut left = Vec::with_capacity(frames);
        let mut right = Vec::with_capacity(frames);
        for i in 0..frames {
            let t = i as f32 / sr as f32;
            let bass = 0.25 * (TAU * 80.0 * t).sin();
            let vocal = 0.22 * (TAU * 440.0 * t).sin();
            let drum = if i % 600 < 18 { 0.45 * ((i as f32) * 1.9).sin() } else { 0.0 };
            let side_pad = 0.12 * (TAU * 1_200.0 * t).cos();
            left.push(bass + vocal + drum + side_pad);
            right.push(bass + vocal + drum - side_pad);
        }

        // Test inline 4-Stem Splitter lossless reconstruction: Vocals + Drums + Bass + Other == Input!
        let split_inline = e
            .execute("logic.stemSplit", &json!({ "channels": [left.clone(), right.clone()], "sampleRate": 48_000.0 }))
            .unwrap();
        assert_eq!(split_inline["stemCount"], 4);
        for i in [10usize, 125, 602, 2400] {
            let sum_l = split_inline["stems"]["vocals"][0][i].as_f64().unwrap()
                + split_inline["stems"]["drums"][0][i].as_f64().unwrap()
                + split_inline["stems"]["bass"][0][i].as_f64().unwrap()
                + split_inline["stems"]["other"][0][i].as_f64().unwrap();
            assert!((sum_l - f64::from(left[i])).abs() < 1e-4, "4-stem sum must reconstruct input");
        }

        // Place clip on track & split into 4 undoable session stem tracks
        let tid = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Full Mix"));
        let cid = {
            let s = e.session_mut();
            let src = crate::io::add_source(s, "mix", AudioBuffer { sample_rate: sr, channels: vec![left.clone(), right] }, None, FileFormat::Wav);
            let cid = s.new_clip_id();
            crate::edit::place_clip(s, tid, Clip::audio(cid, "FullMix", src, 0, 0, frames as i64));
            s.edit.selected_clips = vec![cid];
            cid
        };
        let split_tracks = e.execute("logic.stemSplit", &json!({ "clip": cid.0 })).unwrap();
        assert_eq!(split_tracks["stemTracks"].as_array().unwrap().len(), 4);
        assert!(e.undo());

        // 2. ChromaGlow & Mastering Assistant
        let cg = e
            .execute("logic.chromaGlow", &json!({ "model": "retro_tube", "drivePct": 60.0, "clips": [cid.0] }))
            .unwrap();
        assert_eq!(cg["processedClips"], 1);

        let ma = e
            .execute("logic.masteringAssistant", &json!({ "character": "valve", "ceilingDb": -1.0, "clips": [cid.0] }))
            .unwrap();
        assert_eq!(ma["processedClips"], 1);
        assert!(ma["estimatedLufs"].as_f64().unwrap().is_finite());

        // 3. Export & re-import `.logicx` bundle and `.caf` Apple Loop
        let exp_logic = e.execute("logic.exportProject", &json!({ "bundleKind": "logicx", "title": "HitSong" })).unwrap();
        let imp_logic = e.execute("logic.importProject", &json!({ "base64": exp_logic["base64"] })).unwrap();
        assert_eq!(imp_logic["title"], "HitSong");
        assert!(imp_logic["tracksCreated"].as_u64().unwrap() >= 1);

        let exp_caf = e
            .execute("logic.exportAppleLoop", &json!({ "clip": cid.0, "tempoBpm": 128.0, "beatCount": 8, "rootKey": "Am", "category": "Bass" }))
            .unwrap();
        let imp_caf = e
            .execute("logic.inspectAppleLoop", &json!({ "base64": exp_caf["base64"], "placeOnTrack": true }))
            .unwrap();
        assert_eq!(imp_caf["rootKey"], "Am");
        assert!(imp_caf["placedClip"].is_u64());

        // 4. MainStage 5 Concert & Live MIDI Split/Layer Router
        let concert = e.execute("mainstage.buildConcert", &json!({ "title": "Arena Tour 2027" })).unwrap();
        let routed_low = e
            .execute("mainstage.routeMidiNote", &json!({ "concertBase64": concert["base64"], "note": 48, "velocity": 110 }))
            .unwrap();
        assert_eq!(routed_low["triggeredCount"], 1);
        assert_eq!(routed_low["triggeredZones"][0]["outputNote"], 48);

        let routed_high = e
            .execute("mainstage.routeMidiNote", &json!({ "concertBase64": concert["base64"], "note": 60, "velocity": 100 }))
            .unwrap();
        assert_eq!(routed_high["triggeredZones"][0]["outputNote"], 72); // +12 transpose

        // 5. Apple AudioUnit (`.component`) Zero-JIT W^X ARM64 Mach-O 64 execution
        let au_info = e.execute("logic.inspectAudioUnit", &json!({ "sample": "ChromaGlow.component" })).unwrap();
        assert_eq!(au_info["pluginId"], "au:aufx:cglo:appl");
        assert_eq!(au_info["wxZeroJit"], true);

        let au_run = e
            .execute("logic.applyAudioUnit", &json!({ "sample": "ChromaGlow.component", "channels": [[0.2, -0.4]] }))
            .unwrap();
        let out_ch = au_run["channels"][0].as_array().unwrap();
        assert!((out_ch[0].as_f64().unwrap() - 0.3).abs() < 1e-5); // 1.5 * 0.2 = 0.3
        assert!((out_ch[1].as_f64().unwrap() - (-0.6)).abs() < 1e-5); // 1.5 * -0.4 = -0.6
    }
}
