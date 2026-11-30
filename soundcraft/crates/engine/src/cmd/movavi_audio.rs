//! Movavi Audio 1-Click DSP commands (`audio.movaviDenoise`, `audio.voiceChanger`, and
//! `audio.detectBeats`) operating on either session audio clips (with full undo) or direct planar
//! `f32` channel buffers.

use craft_audio::AudioBuffer;
use serde_json::{Value, json};
use soundcraft_dsp::diagnostics::SilenceScanOptions;
use soundcraft_dsp::movavi::{MovaviDenoiseProfile, VoiceChangerPreset, apply_movavi_denoise, apply_voice_changer, detect_beats_and_silence};
use soundcraft_model::{Clip, ClipContent, ClipId, FileFormat, TrackId};

use super::{CommandSpec, always, bad, clip_ids_param, f64_or, str_param};
use crate::{Engine, Result, cmd};

/// Upper bound on direct planar samples accepted in a single command payload.
const MAX_INLINE_SAMPLES: usize = 16_000_000;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "audio.movaviDenoise",
            "1-Click Denoise",
            ["Clip"],
            None,
            "{profile?: 'wind'|'hiss'|'hum_50hz'|'hum_60hz'|'room_echo'|'speech_clarity', intensity?: 0.0..=1.0, clips?: [id, …], channels?: [[f32, …], …], sampleRate?: number}",
            always,
            cmd_movavi_denoise
        ),
        cmd!(
            "audio.voiceChanger",
            "Voice Changer",
            ["Clip"],
            None,
            "{preset?: 'robot'|'chipmunk'|'deep_voice'|'radio'|'telephone'|'echo_cave'|'alien', mix?: 0.0..=1.0, clips?: [id, …], channels?: [[f32, …], …], sampleRate?: number}",
            always,
            cmd_voice_changer
        ),
        cmd!(
            query "audio.detectBeats",
            "Detect Beats and Silence",
            [],
            None,
            "{clips?: [id, …], channels?: [[f32, …], …], sampleRate?: number, silence_threshold_db?: -48, min_silence_ms?: 100} → {bpm, beatPeriodSamples, beatCount, beats, silenceRegions, clips}",
            always,
            cmd_detect_beats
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
    let mut total = 0_usize;
    let mut out = Vec::with_capacity(arr.len());
    for ch_val in arr {
        let samples = ch_val.as_array().ok_or_else(|| bad(cmd_id, "each channel in `channels` must be an array of numbers"))?;
        if let Some(exp) = expected_len {
            if samples.len() != exp {
                return Err(bad(cmd_id, "all channels in `channels` must have equal length"));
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
            let v = s.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(cmd_id, "samples must be finite numbers"))?;
            ch.push(v as f32);
        }
        out.push(ch);
    }
    Ok(Some(out))
}

fn sample_rate_or_session(cmd_id: &str, e: &Engine, p: &Value) -> Result<f32> {
    let Some(raw) = p.get("sampleRate").or_else(|| p.get("sample_rate")) else {
        return Ok(e.session().sample_rate.as_f64() as f32);
    };
    let sr = raw
        .as_f64()
        .filter(|v| v.is_finite() && (1_000.0..=768_000.0).contains(v))
        .ok_or_else(|| bad(cmd_id, "`sampleRate` must be between 1000 and 768000 Hz"))?;
    Ok(sr as f32)
}

fn selected_audio_clips(e: &Engine, p: &Value, cmd_id: &str) -> Result<Vec<(TrackId, Clip)>> {
    let mut out = Vec::new();
    for id in clip_ids_param(e, p) {
        if let Some((track, clip)) = e.session().find_clip(id)
            && clip.is_audio()
        {
            out.push((track, clip.clone()));
        }
    }
    if out.is_empty() {
        return Err(bad(cmd_id, "select audio clips first or pass planar `channels`"));
    }
    Ok(out)
}

fn render_raw_clip_audio(e: &Engine, track: TrackId, id: ClipId, clip: &Clip) -> Vec<Vec<f32>> {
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

fn replace_clip_audio(e: &mut Engine, track: TrackId, old_id: ClipId, old_clip: &Clip, suffix: &str, channels: Vec<Vec<f32>>) -> bool {
    let frames = channels.first().map_or(0, Vec::len);
    if frames == 0 {
        return false;
    }
    let sr = e.session().sample_rate.hz();
    let new_name = format!("{}-{suffix}", old_clip.name);
    let s = e.session_mut();
    let src = crate::io::add_source(s, &new_name, AudioBuffer { sample_rate: sr, channels }, None, FileFormat::Wav);
    let mut nc = old_clip.clone();
    nc.name = new_name;
    nc.content = ClipContent::Audio { source: src, offset: 0 };
    nc.length = i64::try_from(frames).unwrap_or(old_clip.length);
    nc.stretch = 1.0;
    nc.gain_db = 0.0;
    nc.gain_env.clear();
    nc.clamp_fades();
    if let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) {
        pl.clips.retain(|c| c.id != old_id);
    }
    crate::edit::place_clip(s, track, nc);
    true
}

fn cmd_movavi_denoise(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.movaviDenoise";
    let profile = match str_param(p, "profile") {
        Some(raw) => MovaviDenoiseProfile::from_id(raw).ok_or_else(|| bad(CMD_ID, format!("unknown denoise profile `{raw}`")))?,
        None => MovaviDenoiseProfile::SpeechClarity,
    };
    let intensity = (f64_or(p, "intensity", 0.65) as f32).clamp(0.0, 1.0);

    if let Some(mut channels) = parse_optional_channels(CMD_ID, p)? {
        let sr = sample_rate_or_session(CMD_ID, e, p)?;
        apply_movavi_denoise(&mut channels, sr, profile, intensity);
        return Ok(json!({
            "profile": profile.id(),
            "intensity": intensity,
            "sampleRate": sr,
            "channels": channels,
        }));
    }

    let targets = selected_audio_clips(e, p, CMD_ID)?;
    let sr = e.session().sample_rate.as_f64() as f32;
    let mut processed = 0_usize;
    for (track, clip) in targets {
        let nch = e.session().track(track).map_or(1, |t| t.channels()).clamp(1, 8);
        crate::io::refuse_longer(e.session(), CMD_ID, &clip.name, "denoise", clip.length, crate::io::render_limit(nch))?;
        let mut audio = render_raw_clip_audio(e, track, clip.id, &clip);
        apply_movavi_denoise(&mut audio, sr, profile, intensity);
        if replace_clip_audio(e, track, clip.id, &clip, profile.id(), audio) {
            processed += 1;
        }
    }
    Ok(json!({
        "processed": processed,
        "profile": profile.id(),
        "intensity": intensity,
    }))
}

fn cmd_voice_changer(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.voiceChanger";
    let preset = match str_param(p, "preset") {
        Some(raw) => VoiceChangerPreset::from_id(raw).ok_or_else(|| bad(CMD_ID, format!("unknown voice changer preset `{raw}`")))?,
        None => VoiceChangerPreset::Robot,
    };
    let mix = (f64_or(p, "mix", 1.0) as f32).clamp(0.0, 1.0);

    if let Some(mut channels) = parse_optional_channels(CMD_ID, p)? {
        let sr = sample_rate_or_session(CMD_ID, e, p)?;
        apply_voice_changer(&mut channels, sr, preset, mix);
        return Ok(json!({
            "preset": preset.id(),
            "mix": mix,
            "sampleRate": sr,
            "channels": channels,
        }));
    }

    let targets = selected_audio_clips(e, p, CMD_ID)?;
    let sr = e.session().sample_rate.as_f64() as f32;
    let mut processed = 0_usize;
    for (track, clip) in targets {
        let nch = e.session().track(track).map_or(1, |t| t.channels()).clamp(1, 8);
        crate::io::refuse_longer(e.session(), CMD_ID, &clip.name, "voice_changer", clip.length, crate::io::render_limit(nch))?;
        let mut audio = render_raw_clip_audio(e, track, clip.id, &clip);
        apply_voice_changer(&mut audio, sr, preset, mix);
        if replace_clip_audio(e, track, clip.id, &clip, preset.id(), audio) {
            processed += 1;
        }
    }
    Ok(json!({
        "processed": processed,
        "preset": preset.id(),
        "mix": mix,
    }))
}

fn cmd_detect_beats(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.detectBeats";
    let silence_opts = SilenceScanOptions {
        threshold_db: (f64_or(p, "silence_threshold_db", -48.0) as f32).clamp(-144.0, 0.0),
        min_silence_ms: (f64_or(p, "min_silence_ms", 100.0) as f32).clamp(1.0, 60_000.0),
        pad_before_ms: (f64_or(p, "pad_before_ms", 5.0) as f32).clamp(0.0, 5_000.0),
        pad_after_ms: (f64_or(p, "pad_after_ms", 20.0) as f32).clamp(0.0, 5_000.0),
    };

    if let Some(channels) = parse_optional_channels(CMD_ID, p)? {
        let sr = sample_rate_or_session(CMD_ID, e, p)?;
        let res = detect_beats_and_silence(&channels, sr, &silence_opts);
        let beat_samples: Vec<usize> = res.beats.iter().map(|b| b.sample).collect();
        let beat_seconds: Vec<f64> = res.beats.iter().map(|b| b.time_sec).collect();
        return Ok(json!({
            "bpm": res.bpm,
            "beatPeriodSamples": res.beat_period_samples,
            "beatCount": res.beats.len(),
            "beatSamples": beat_samples,
            "beatSeconds": beat_seconds,
            "beats": res.beats,
            "silenceRegions": res.silence_regions,
            "frames": res.frames,
            "durationSec": res.duration_sec,
        }));
    }

    let sr = e.session().sample_rate.as_f64() as f32;
    let clips = collect_query_audio_clips(e, p);
    let mut reports = Vec::with_capacity(clips.len());
    let mut primary_bpm = 120.0_f32;
    let mut primary_period = ((sr * 0.5).round() as usize).max(1);
    let mut all_beats = Vec::new();
    let mut all_silences = Vec::new();

    for (idx, (track, clip)) in clips.into_iter().enumerate() {
        let audio = render_raw_clip_audio(e, track, clip.id, &clip);
        let res = detect_beats_and_silence(&audio, sr, &silence_opts);
        if idx == 0 {
            primary_bpm = res.bpm;
            primary_period = res.beat_period_samples;
            all_beats.clone_from(&res.beats);
            all_silences.clone_from(&res.silence_regions);
        }
        reports.push(json!({
            "clip": clip.id.0,
            "name": clip.name,
            "startSample": clip.start,
            "bpm": res.bpm,
            "beatCount": res.beats.len(),
            "beats": res.beats,
            "silenceRegions": res.silence_regions,
        }));
    }

    let beat_samples: Vec<usize> = all_beats.iter().map(|b| b.sample).collect();
    let beat_seconds: Vec<f64> = all_beats.iter().map(|b| b.time_sec).collect();
    Ok(json!({
        "bpm": primary_bpm,
        "beatPeriodSamples": primary_period,
        "beatCount": all_beats.len(),
        "beatSamples": beat_samples,
        "beatSeconds": beat_seconds,
        "beats": all_beats,
        "silenceRegions": all_silences,
        "clips": reports,
    }))
}

fn collect_query_audio_clips(e: &Engine, p: &Value) -> Vec<(TrackId, Clip)> {
    let explicit = clip_ids_param(e, p);
    if !explicit.is_empty() {
        let mut out = Vec::new();
        for id in explicit {
            if let Some((track, clip)) = e.session().find_clip(id)
                && clip.is_audio()
            {
                out.push((track, clip.clone()));
            }
        }
        return out;
    }
    let mut all = Vec::new();
    for track in &e.session().tracks {
        for clip in track.clips() {
            if clip.is_audio() {
                all.push((track.id, clip.clone()));
            }
        }
    }
    all
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::f32::consts::TAU;

    use craft_audio::AudioBuffer;
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

    use crate::Engine;

    #[test]
    fn inline_denoise_voice_changer_and_beat_detection_commands_work() {
        let mut e = Engine::default();
        let sr = 48_000.0_f32;
        let frames = 24_000_usize;
        let hum60: Vec<f32> = (0..frames).map(|n| 0.4 * (TAU * 60.0 * n as f32 / sr).sin()).collect();

        let dn = e
            .execute(
                "audio.movaviDenoise",
                &json!({
                    "profile": "hum_60hz",
                    "intensity": 1.0,
                    "sampleRate": 48_000.0,
                    "channels": [hum60.clone(), hum60],
                }),
            )
            .unwrap();
        assert_eq!(dn["profile"], "hum_60hz");
        let out0: Vec<f32> = dn["channels"][0].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
        let tail_peak = out0[4_000..].iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        assert!(tail_peak < 0.05, "60 Hz hum should be notched out, got peak {tail_peak}");

        let voice: Vec<f32> = (0..8_000).map(|n| 0.35 * (TAU * 240.0 * n as f32 / sr).sin()).collect();
        let vc = e
            .execute(
                "audio.voiceChanger",
                &json!({
                    "preset": "Radio",
                    "mix": 1.0,
                    "sampleRate": 48_000.0,
                    "channels": [voice],
                }),
            )
            .unwrap();
        assert_eq!(vc["preset"], "radio");
        assert_eq!(vc["channels"][0].as_array().unwrap().len(), 8_000);

        let mut beat_buf = vec![0.0_f32; 48_000 * 4];
        for b in 0..7 {
            let start = b * 24_000;
            for k in 0..800 {
                beat_buf[start + k] = 0.8 * (-(k as f32) / 160.0).exp() * (TAU * 150.0 * k as f32 / sr).sin();
            }
        }
        let beats = e
            .execute(
                "audio.detectBeats",
                &json!({
                    "sampleRate": 48_000.0,
                    "channels": [beat_buf],
                }),
            )
            .unwrap();
        let bpm = beats["bpm"].as_f64().unwrap();
        assert!((bpm - 120.0).abs() < 6.0, "expected ~120 BPM, got {bpm}");
        assert!(beats["beatCount"].as_u64().unwrap() >= 5);
    }

    #[test]
    fn clip_denoise_and_voice_changer_are_undoable() {
        let mut e = Engine::default();
        let tid = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Vox"));
        let samples: Vec<f32> = (0..4_800).map(|n| 0.4 * (TAU * 300.0 * n as f32 / 48_000.0).sin()).collect();
        let cid = {
            let s = e.session_mut();
            let src = crate::io::add_source(s, "vox", AudioBuffer { sample_rate: 48_000, channels: vec![samples.clone()] }, None, FileFormat::Wav);
            let cid = s.new_clip_id();
            crate::edit::place_clip(s, tid, Clip::audio(cid, "vox", src, 0, 0, 4_800));
            s.edit.selected_clips = vec![cid];
            cid
        };

        let r1 = e.execute("audio.movaviDenoise", &json!({"profile": "wind", "intensity": 0.9, "clips": [cid.0]})).unwrap();
        assert_eq!(r1["processed"], 1);
        assert!(e.undo());

        let r2 = e.execute("audio.voiceChanger", &json!({"preset": "telephone", "clips": [cid.0]})).unwrap();
        assert_eq!(r2["processed"], 1);
        assert!(e.undo());

        let restored = soundcraft_mix::render_clips(e.session(), tid, soundcraft_time::Range::new(0, 4_800));
        for (got, want) in restored[0].iter().zip(&samples) {
            assert!((got - want).abs() < 1.0e-5);
        }
    }
}
