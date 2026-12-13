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
        cmd!(
            "audio.applyBeatMarkers",
            "Stamp Movavi Beat Markers",
            ["Event"],
            None,
            "{clips?: [id, …], set_tempo?: false, silence_threshold_db?: -48, min_silence_ms?: 100}",
            always,
            cmd_apply_beat_markers
        ),
        cmd!(
            "audio.stripSilence",
            "Movavi Strip Silence",
            ["Clip"],
            None,
            "{clips?: [id, …], silence_threshold_db?: -48, min_silence_ms?: 100, ripple?: false}",
            always,
            cmd_strip_silence
        ),
        cmd!(
            "audio.importMovaviPack",
            "Import Movavi Audio/SFX Pack (.mpack)",
            ["File"],
            None,
            "{path?: string, hex?: string, placeOnTrack?: true}",
            always,
            cmd_import_movavi_pack
        ),
        cmd!(
            "audio.movaviAutoDuck",
            "Movavi Auto-Duck Music",
            ["Clip"],
            None,
            "{duckDb?: -12.0, thresholdDb?: -40.0, fadeMs?: 160.0, voiceClip?: id, musicClips?: [id, …]}",
            always,
            cmd_movavi_auto_duck
        ),
        cmd!(
            "audio.movaviSyncTracks",
            "Movavi Sync Audio by Waveform",
            ["Clip"],
            None,
            "{referenceClip?: id, targetClip?: id, maxLagSec?: 10.0}",
            always,
            cmd_movavi_sync_tracks
        ),
        cmd!(
            "audio.movaviEqReverb",
            "Movavi EQ & Reverb Preset",
            ["Clip"],
            None,
            "{preset?: 'voice_presence'|'podcast_warmth'|'bass_boost'|'de_muffle'|'treble_air'|'studio_room_reverb'|'concert_hall_reverb', mix?: 0.0..=1.0, clips?: [id, …], channels?: [[f32, …], …], sampleRate?: number}",
            always,
            cmd_movavi_eq_reverb
        ),
        cmd!(
            query "audio.movaviInspectPlugin",
            "Inspect Movavi Audio Plug-in (W^X)",
            [],
            None,
            "{path?: string, hex?: string, sample?: 'FiltersSpeex.dll'|'VE_EditorEffects.dll', fileName?: string} → {id, pluginId, name, vendor, version, isPortableCraftPkg}",
            always,
            cmd_movavi_inspect_plugin
        ),
        cmd!(
            "audio.movaviApplyPlugin",
            "Apply Movavi Audio Plug-in (W^X)",
            ["Clip"],
            None,
            "{path?: string, hex?: string, sample?: string, fileName?: string, mix?: 0.0..=100.0, clips?: [id, …], channels?: [[f32, …], …], sampleRate?: number}",
            always,
            cmd_movavi_apply_plugin
        ),
        cmd!(
            "audio.movaviInstallBazaarPack",
            "Install Movavi Bazaar Audio Pack",
            ["File"],
            None,
            "{packId?: 'bazaar.podcast_sfx'|'bazaar.cinematic_whooshes', placeOnTrack?: true}",
            always,
            cmd_movavi_install_bazaar_pack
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
        "processedClips": processed,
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
        "processedClips": processed,
        "preset": preset.id(),
        "mix": mix,
    }))
}

fn parse_silence_opts(p: &Value) -> SilenceScanOptions {
    SilenceScanOptions {
        threshold_db: (f64_or(p, "silence_threshold_db", -48.0) as f32).clamp(-144.0, 0.0),
        min_silence_ms: (f64_or(p, "min_silence_ms", 100.0) as f32).clamp(1.0, 60_000.0),
        pad_before_ms: (f64_or(p, "pad_before_ms", 5.0) as f32).clamp(0.0, 5_000.0),
        pad_after_ms: (f64_or(p, "pad_after_ms", 20.0) as f32).clamp(0.0, 5_000.0),
    }
}

fn cmd_detect_beats(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.detectBeats";
    let silence_opts = parse_silence_opts(p);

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

fn cmd_apply_beat_markers(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.applyBeatMarkers";
    let clips = collect_query_audio_clips(e, p);
    if clips.is_empty() {
        return Err(bad(CMD_ID, "add or select at least one audio clip first"));
    }
    let sr = e.session().sample_rate.as_f64() as f32;
    let silence_opts = parse_silence_opts(p);
    let set_tempo = p.get("set_tempo").or_else(|| p.get("setTempo")).and_then(Value::as_bool).unwrap_or(false);

    let mut positions = Vec::new();
    let mut primary_bpm = 120.0_f64;
    for (idx, (track, clip)) in clips.into_iter().enumerate() {
        let audio = render_raw_clip_audio(e, track, clip.id, &clip);
        let res = detect_beats_and_silence(&audio, sr, &silence_opts);
        if idx == 0 {
            primary_bpm = f64::from(res.bpm).clamp(20.0, 360.0);
        }
        for beat in res.beats.into_iter().take(512) {
            positions.push(clip.start.saturating_add(i64::try_from(beat.sample).unwrap_or(0)));
        }
    }
    positions.sort_unstable();
    positions.dedup();

    let s = e.session_mut();
    if set_tempo {
        let _ = s.tempo.set_tempo(0, primary_bpm);
    }
    let mut added = 0_usize;
    for (idx, pos) in positions.into_iter().enumerate() {
        let name = format!("Beat {}", idx + 1);
        s.add_marker(&name, soundcraft_model::MarkerKind::Marker, pos.max(0), pos.max(0));
        added += 1;
    }
    Ok(json!({
        "markersAdded": added,
        "bpm": primary_bpm,
    }))
}

fn cmd_strip_silence(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.stripSilence";
    let targets = {
        let q = collect_query_audio_clips(e, p);
        if q.is_empty() {
            return Err(bad(CMD_ID, "add or select at least one audio clip first"));
        }
        q
    };
    let sr_f = e.session().sample_rate.as_f64() as f32;
    let sr_hz = e.session().sample_rate.hz();
    let silence_opts = parse_silence_opts(p);
    let ripple = p.get("ripple").and_then(Value::as_bool).unwrap_or(false);

    let mut processed = 0_usize;
    let mut segments_kept = 0_usize;
    let mut removed_samples = 0_u64;

    for (track, clip) in targets {
        let audio = render_raw_clip_audio(e, track, clip.id, &clip);
        let total_frames = audio.first().map_or(0, Vec::len);
        if total_frames == 0 {
            continue;
        }
        let res = detect_beats_and_silence(&audio, sr_f, &silence_opts);
        let mut keep = Vec::new();
        let mut cursor = 0_usize;
        for sil in &res.silence_regions {
            let st = sil.start_sample.min(total_frames);
            let en = sil.end_sample.min(total_frames);
            if st > cursor {
                keep.push((cursor, st));
            }
            if en > st {
                removed_samples = removed_samples.saturating_add((en - st) as u64);
            }
            cursor = cursor.max(en);
        }
        if cursor < total_frames {
            keep.push((cursor, total_frames));
        }
        if keep.is_empty() || (keep.len() == 1 && keep[0] == (0, total_frames)) {
            continue;
        }

        let s = e.session_mut();
        if let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) {
            pl.clips.retain(|c| c.id != clip.id);
        }
        let mut ripple_cursor = clip.start;
        for (seg_idx, (st, en)) in keep.into_iter().enumerate() {
            let seg_len = en.saturating_sub(st);
            if seg_len == 0 {
                continue;
            }
            let seg_ch: Vec<Vec<f32>> = audio.iter().map(|ch| ch[st..en].to_vec()).collect();
            let seg_name = format!("{}-part{}", clip.name, seg_idx + 1);
            let src = crate::io::add_source(s, &seg_name, AudioBuffer { sample_rate: sr_hz, channels: seg_ch }, None, FileFormat::Wav);
            let cid = s.new_clip_id();
            let place_at = if ripple { ripple_cursor } else { clip.start.saturating_add(i64::try_from(st).unwrap_or(0)) };
            let len_i64 = i64::try_from(seg_len).unwrap_or(0);
            crate::edit::place_clip(s, track, Clip::audio(cid, &seg_name, src, place_at, 0, len_i64));
            ripple_cursor = ripple_cursor.saturating_add(len_i64);
            segments_kept += 1;
        }
        processed += 1;
    }

    Ok(json!({
        "processed": processed,
        "processedClips": processed,
        "segmentsKept": segments_kept,
        "removedSamples": removed_samples,
    }))
}

fn cmd_import_movavi_pack(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.importMovaviPack";
    let raw = if let Some(hex) = str_param(p, "hex") {
        decode_hex_bytes(CMD_ID, hex)?
    } else if let Some(path) = str_param(p, "path") {
        crate::io::read_file(path)?
    } else {
        return Err(bad(CMD_ID, "provide `path` or `hex` for `.mpack` archive"));
    };

    let entries = parse_stored_zip_entries(CMD_ID, &raw)?;
    let mut pack_title = "Movavi Audio Pack".to_string();
    let mut audio_blobs = Vec::new();
    for (name, data) in entries {
        let lower = name.to_ascii_lowercase();
        if (lower == "config.json" || lower.ends_with("/config.json") || lower == "manifest.json")
            && let Ok(cfg) = serde_json::from_slice::<Value>(&data)
            && let Some(t) = cfg.get("title").or_else(|| cfg.get("name")).and_then(Value::as_str)
        {
            pack_title = t.to_string();
        } else if lower.ends_with(".wav") || lower.ends_with(".flac") || lower.ends_with(".mp3") || lower.ends_with(".ogg") {
            audio_blobs.push((name, data));
        }
    }

    let place_on_track = p.get("placeOnTrack").and_then(Value::as_bool).unwrap_or(true);
    let mut imported_names = Vec::with_capacity(audio_blobs.len());
    let mut track_id: Option<TrackId> = None;
    let mut cursor_sample = 0_i64;

    for (entry_name, bytes) in audio_blobs {
        let ext = entry_name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());
        let Ok((info, buf)) = craft_audio::decode(&bytes, ext.as_deref()) else {
            continue;
        };
        if buf.frames() == 0 {
            continue;
        }
        let stem = entry_name.rsplit(['/', '\\']).next().unwrap_or(&entry_name).to_string();
        let s = e.session_mut();
        let ch_fmt = if buf.num_channels() >= 2 { soundcraft_model::ChannelFormat::Stereo } else { soundcraft_model::ChannelFormat::Mono };
        let src = crate::io::add_source(s, &stem, buf, None, soundcraft_model::FileFormat::of(&info));
        let frames = s.sources.iter().find(|so| so.id == src).map_or(0, |so| i64::try_from(so.frames).unwrap_or(0));
        if place_on_track && frames > 0 {
            let tid = *track_id.get_or_insert_with(|| s.add_track(soundcraft_model::TrackKind::Audio, ch_fmt, Some(&pack_title)));
            let cid = s.new_clip_id();
            crate::edit::place_clip(s, tid, Clip::audio(cid, &stem, src, 0, cursor_sample, frames));
            cursor_sample = cursor_sample.saturating_add(frames);
        }
        imported_names.push(stem);
    }

    Ok(json!({
        "packTitle": pack_title,
        "importedSounds": imported_names.len(),
        "entries": imported_names,
    }))
}

fn parse_stored_zip_entries(cmd_id: &str, bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    if bytes.len() < 4 || &bytes[0..4] != b"PK\x03\x04" {
        return Err(bad(cmd_id, "not a valid PKZIP `.mpack` archive"));
    }
    let mut out = Vec::new();
    let mut pos = 0_usize;
    while pos + 30 <= bytes.len() && &bytes[pos..pos + 4] == b"PK\x03\x04" {
        let method = u16::from_le_bytes([bytes[pos + 8], bytes[pos + 9]]);
        let comp_sz = u32::from_le_bytes([bytes[pos + 18], bytes[pos + 19], bytes[pos + 20], bytes[pos + 21]]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 26], bytes[pos + 27]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let data_start = pos.saturating_add(30).saturating_add(name_len).saturating_add(extra_len);
        let data_end = data_start.saturating_add(comp_sz);
        if data_end > bytes.len() {
            break;
        }
        if method == 0
            && let Ok(name) = std::str::from_utf8(&bytes[pos + 30..pos + 30 + name_len])
            && !name.ends_with('/')
        {
            out.push((name.to_string(), bytes[data_start..data_end].to_vec()));
        }
        pos = data_end;
    }
    Ok(out)
}

fn decode_hex_bytes(cmd_id: &str, hex: &str) -> Result<Vec<u8>> {
    let clean: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let body = clean.strip_prefix(b"0x").or_else(|| clean.strip_prefix(b"0X")).unwrap_or(&clean);
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return Err(bad(cmd_id, "`hex` must have an even number of hex digits"));
    }
    let nibble = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    let mut out = Vec::with_capacity(body.len() / 2);
    for &[hi, lo] in body.as_chunks::<2>().0 {
        let h = nibble(hi).ok_or_else(|| bad(cmd_id, "invalid hex digit"))?;
        let l = nibble(lo).ok_or_else(|| bad(cmd_id, "invalid hex digit"))?;
        out.push((h << 4) | l);
    }
    Ok(out)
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

fn selected_or_all_audio_clips(e: &Engine, p: &Value) -> Vec<(TrackId, Clip)> {
    let mut out = Vec::new();
    for id in clip_ids_param(e, p) {
        if let Some((track, clip)) = e.session().find_clip(id)
            && clip.is_audio()
        {
            out.push((track, clip.clone()));
        }
    }
    if !out.is_empty() {
        return out;
    }
    for tr in &e.session().tracks {
        if let Some(pl) = tr.playlist() {
            for clip in &pl.clips {
                if clip.is_audio() {
                    out.push((tr.id, clip.clone()));
                }
            }
        }
    }
    out
}

fn cmd_movavi_auto_duck(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.movaviAutoDuck";
    let duck_db = (f64_or(p, "duckDb", -12.0) as f32).clamp(-40.0, -1.0);
    let threshold_db = f64_or(p, "thresholdDb", -40.0).clamp(-80.0, -6.0) as f32;
    let fade_ms = f64_or(p, "fadeMs", 160.0).clamp(10.0, 2_000.0);
    let sr = e.session().sample_rate.as_f64();
    let fade_samples = ((fade_ms / 1_000.0) * sr).round().max(1.0) as i64;
    let thresh_lin = 10.0_f32.powf(threshold_db / 20.0);

    let all_clips = selected_or_all_audio_clips(e, p);
    if all_clips.len() < 2 {
        return Err(bad(CMD_ID, "need at least a voice clip and a background music clip"));
    }
    let voice_id = p.get("voiceClip").and_then(Value::as_u64).map(ClipId).unwrap_or(all_clips[0].1.id);
    let (v_tid, v_clip) = e.session().find_clip(voice_id).map(|(t, c)| (t, c.clone())).ok_or_else(|| bad(CMD_ID, "voice clip not found"))?;
    let v_audio = render_raw_clip_audio(e, v_tid, v_clip.id, &v_clip);
    let win = ((0.030 * sr).round() as usize).max(32);

    let mut active_ranges: Vec<(i64, i64)> = Vec::new();
    if let Some(ch0) = v_audio.first() {
        let mut idx = 0usize;
        while idx < ch0.len() {
            let end = (idx + win).min(ch0.len());
            let mut sum_sq = 0.0_f32;
            for &s_val in &ch0[idx..end] {
                sum_sq += s_val * s_val;
            }
            let rms = (sum_sq / (end - idx).max(1) as f32).sqrt();
            if rms >= thresh_lin {
                let abs_s = v_clip.start + idx as i64;
                let abs_e = v_clip.start + end as i64;
                if let Some(last) = active_ranges.last_mut()
                    && abs_s <= last.1 + fade_samples * 2
                {
                    last.1 = last.1.max(abs_e);
                } else {
                    active_ranges.push((abs_s, abs_e));
                }
            }
            idx = end;
        }
    }

    let explicit_music: Vec<ClipId> = p
        .get("musicClips")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_u64).map(ClipId).collect())
        .unwrap_or_default();

    let mut ducked = 0usize;
    for (_, mc) in all_clips {
        if mc.id == voice_id {
            continue;
        }
        if !explicit_music.is_empty() && !explicit_music.contains(&mc.id) {
            continue;
        }
        let mut env: Vec<(i64, f32)> = vec![(0, 0.0)];
        for &(vs, ve) in &active_ranges {
            if ve <= mc.start || vs >= mc.end() {
                continue;
            }
            let rel_s = (vs - mc.start).clamp(0, mc.length);
            let rel_e = (ve - mc.start).clamp(0, mc.length);
            env.push(((rel_s - fade_samples).max(0), 0.0));
            env.push((rel_s, duck_db));
            env.push((rel_e, duck_db));
            env.push(((rel_e + fade_samples).min(mc.length), 0.0));
        }
        env.push((mc.length, 0.0));
        env.sort_by_key(|&(t, _)| t);
        env.dedup_by_key(|(t, _)| *t);
        if let Some(c_mut) = e.session_mut().find_clip_mut(mc.id) {
            c_mut.gain_env = env;
            ducked += 1;
        }
    }

    Ok(json!({
        "voiceClip": voice_id.0,
        "duckedClips": ducked,
        "speechRegions": active_ranges.len(),
        "duckDb": duck_db,
    }))
}

fn rms_envelope_10ms(samples: &[f32], sr: f64) -> (Vec<f32>, usize) {
    let step = ((0.010 * sr).round() as usize).max(16);
    let mut env = Vec::with_capacity(samples.len() / step + 1);
    for chunk in samples.chunks(step) {
        let mut sq = 0.0_f32;
        for &v in chunk {
            sq += v * v;
        }
        env.push((sq / chunk.len().max(1) as f32).sqrt());
    }
    let mean = if env.is_empty() { 0.0 } else { env.iter().sum::<f32>() / env.len() as f32 };
    for v in &mut env {
        *v = (*v - mean).max(0.0);
    }
    (env, step)
}

fn cmd_movavi_sync_tracks(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.movaviSyncTracks";
    let all_clips = selected_or_all_audio_clips(e, p);
    if all_clips.len() < 2 {
        return Err(bad(CMD_ID, "select or pass at least two audio clips (`referenceClip` and `targetClip`)"));
    }
    let ref_id = p.get("referenceClip").and_then(Value::as_u64).map(ClipId).unwrap_or(all_clips[0].1.id);
    let tgt_id = p
        .get("targetClip")
        .and_then(Value::as_u64)
        .map(ClipId)
        .or_else(|| all_clips.iter().find(|(_, c)| c.id != ref_id).map(|(_, c)| c.id))
        .ok_or_else(|| bad(CMD_ID, "need distinct `referenceClip` and `targetClip`"))?;

    let (r_tid, r_clip) = e.session().find_clip(ref_id).map(|(t, c)| (t, c.clone())).ok_or_else(|| bad(CMD_ID, "referenceClip not found"))?;
    let (t_tid, t_clip) = e.session().find_clip(tgt_id).map(|(t, c)| (t, c.clone())).ok_or_else(|| bad(CMD_ID, "targetClip not found"))?;

    let sr = e.session().sample_rate.as_f64();
    let r_audio = render_raw_clip_audio(e, r_tid, r_clip.id, &r_clip);
    let t_audio = render_raw_clip_audio(e, t_tid, t_clip.id, &t_clip);
    let (r_env, step) = rms_envelope_10ms(r_audio.first().map_or(&[], Vec::as_slice), sr);
    let (t_env, _) = rms_envelope_10ms(t_audio.first().map_or(&[], Vec::as_slice), sr);

    let max_lag_sec = f64_or(p, "maxLagSec", 10.0).clamp(0.1, 120.0);
    let max_lag_bins = ((max_lag_sec * sr) / step as f64).round() as isize;
    let mut best_lag_bins = 0isize;
    let mut best_corr = -1.0_f32;

    for lag in -max_lag_bins..=max_lag_bins {
        let mut dot = 0.0_f32;
        for (ti, &tv) in t_env.iter().enumerate() {
            let ri = ti as isize + lag;
            if ri >= 0 && (ri as usize) < r_env.len() {
                dot += tv * r_env[ri as usize];
            }
        }
        if dot > best_corr {
            best_corr = dot;
            best_lag_bins = lag;
        }
    }

    let offset_samples = (best_lag_bins as i64) * (step as i64);
    let new_start = (r_clip.start + offset_samples).max(0);
    let delta_samples = new_start - t_clip.start;
    if let Some(c_mut) = e.session_mut().find_clip_mut(tgt_id) {
        c_mut.start = new_start;
    }

    Ok(json!({
        "referenceClip": ref_id.0,
        "targetClip": tgt_id.0,
        "newStartSamples": new_start,
        "shiftSamples": delta_samples,
        "shiftMs": (delta_samples as f64 / sr) * 1_000.0,
    }))
}

fn apply_eq_reverb_channels(channels: &mut [Vec<f32>], sr: f32, preset: &str, mix: f32) {
    let norm = preset.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    let alpha_lp = (2.0 * std::f32::consts::PI * 220.0 / sr.max(8_000.0)).clamp(0.005, 0.45);
    let alpha_hp = (2.0 * std::f32::consts::PI * 2_400.0 / sr.max(8_000.0)).clamp(0.02, 0.75);
    let (low_gain, mid_gain, high_gain, rev_delay_ms, rev_fb) = match norm.as_str() {
        "podcast_warmth" => (1.30_f32, 1.05, 0.95, 0.0, 0.0),
        "bass_boost" => (1.65, 1.00, 0.96, 0.0, 0.0),
        "de_muffle" => (0.72, 1.08, 1.42, 0.0, 0.0),
        "treble_air" => (0.95, 1.02, 1.50, 0.0, 0.0),
        "studio_room_reverb" => (0.96, 1.02, 1.05, 34.0_f32, 0.30_f32),
        "concert_hall_reverb" => (0.94, 1.00, 1.08, 78.0, 0.48),
        _ => (0.85, 1.22, 1.25, 0.0, 0.0), // voice_presence
    };
    let delay_len = ((rev_delay_ms / 1_000.0) * sr).round() as usize;

    for ch in channels.iter_mut() {
        let mut lp = 0.0_f32;
        let mut hp_prev = 0.0_f32;
        let mut delay_buf = if delay_len > 0 { vec![0.0_f32; delay_len] } else { Vec::new() };
        let mut d_idx = 0usize;

        for s_mut in ch.iter_mut() {
            let dry = *s_mut;
            lp += alpha_lp * (dry - lp);
            hp_prev += alpha_hp * (dry - hp_prev);
            let high = dry - hp_prev;
            let mid = dry - lp - high;
            let mut wet = lp * low_gain + mid * mid_gain + high * high_gain;
            if delay_len > 0 {
                let delayed = delay_buf[d_idx];
                delay_buf[d_idx] = (wet + delayed * rev_fb).clamp(-1.5, 1.5);
                d_idx = (d_idx + 1) % delay_len;
                wet = wet * 0.78 + delayed * 0.38;
            }
            *s_mut = (dry * (1.0 - mix) + wet * mix).clamp(-1.0, 1.0);
        }
    }
}

fn cmd_movavi_eq_reverb(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.movaviEqReverb";
    let preset = str_param(p, "preset").unwrap_or("voice_presence");
    let norm = preset.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    if !matches!(
        norm.as_str(),
        "voice_presence" | "podcast_warmth" | "bass_boost" | "de_muffle" | "treble_air" | "studio_room_reverb" | "concert_hall_reverb"
    ) {
        return Err(bad(CMD_ID, format!("unknown EQ/Reverb preset `{preset}`")));
    }
    let mix = (f64_or(p, "mix", 1.0) as f32).clamp(0.0, 1.0);

    if let Some(mut channels) = parse_optional_channels(CMD_ID, p)? {
        let sr = sample_rate_or_session(CMD_ID, e, p)?;
        apply_eq_reverb_channels(&mut channels, sr, &norm, mix);
        return Ok(json!({
            "preset": norm,
            "mix": mix,
            "sampleRate": sr,
            "channels": channels,
        }));
    }

    let targets = selected_audio_clips(e, p, CMD_ID)?;
    let sr = e.session().sample_rate.as_f64() as f32;
    let mut processed = 0usize;
    for (track, clip) in targets {
        let nch = e.session().track(track).map_or(1, |t| t.channels()).clamp(1, 8);
        crate::io::refuse_longer(e.session(), CMD_ID, &clip.name, "eq_reverb", clip.length, crate::io::render_limit(nch))?;
        let mut audio = render_raw_clip_audio(e, track, clip.id, &clip);
        apply_eq_reverb_channels(&mut audio, sr, &norm, mix);
        if replace_clip_audio(e, track, clip.id, &clip, &norm, audio) {
            processed += 1;
        }
    }

    Ok(json!({
        "processed": processed,
        "processedClips": processed,
        "preset": norm,
        "mix": mix,
    }))
}

fn synthesize_sample_movavi_audio_pe64(sample_name: &str) -> Vec<u8> {
    let mut img = vec![0u8; 0x2000];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    let pe = 0x80usize;
    img[pe..pe + 4].copy_from_slice(b"PE\0\0");
    img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    img[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes());
    img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
    img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());
    let opt = pe + 24;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x3000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    let sh = opt + 0xF0;
    img[sh..sh + 5].copy_from_slice(b".text");
    img[sh + 8..sh + 12].copy_from_slice(&0x1000u32.to_le_bytes());
    img[sh + 12..sh + 16].copy_from_slice(&0x1000u32.to_le_bytes());
    img[sh + 16..sh + 20].copy_from_slice(&0x0400u32.to_le_bytes());
    img[sh + 20..sh + 24].copy_from_slice(&0x0400u32.to_le_bytes());
    img[0x0400] = 0xC3;
    let rtti: &[u8] = if sample_name.to_ascii_lowercase().contains("effect") {
        b".?AVFilterAudioReverb@VE_EditorEffects@Movavi@@\0"
    } else {
        b".?AVFilterSpeexDenoise@Movavi@@\0"
    };
    img[0x0410..0x0410 + rtti.len()].copy_from_slice(rtti);
    img
}

fn resolve_movavi_plugin_bytes(cmd_id: &str, p: &Value) -> Result<(String, Vec<u8>)> {
    if let Some(hex) = str_param(p, "hex").filter(|s| !s.trim().is_empty()) {
        let data = decode_hex_bytes(cmd_id, hex)?;
        let name = str_param(p, "fileName").unwrap_or("FiltersSpeex.dll.craftpkg").to_string();
        return Ok((name, data));
    }
    if let Some(path) = str_param(p, "path").filter(|s| !s.trim().is_empty()) {
        let data = crate::io::read_file(path)?;
        let name = str_param(p, "fileName")
            .map(str::to_string)
            .or_else(|| std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| path.to_string());
        return Ok((name, data));
    }
    let sample = str_param(p, "sample").filter(|s| !s.trim().is_empty()).unwrap_or("FiltersSpeex.dll");
    Ok((sample.to_string(), synthesize_sample_movavi_audio_pe64(sample)))
}

fn run_vm_audio_plugin_on_channels(
    cmd_id: &str,
    bytes: Vec<u8>,
    file_name: &str,
    channels: &mut [Vec<f32>],
    sr: f32,
    mix_pct: f32,
) -> Result<soundcraft_clap_host::ClapDescriptor> {
    let is_pkg = bytes.starts_with(b"PK\x03\x04");
    let hint = if is_pkg && !file_name.to_ascii_lowercase().ends_with(".craftpkg") {
        format!("{file_name}.craftpkg")
    } else {
        file_name.to_string()
    };
    let (desc, mut plug) = soundcraft_clap_host::instantiate_from_bytes(bytes, Some(&hint)).map_err(|e| bad(cmd_id, e.to_string()))?;
    if channels.is_empty() {
        return Ok(desc);
    }
    let total_frames = channels.first().map_or(0, Vec::len);
    if total_frames == 0 {
        return Ok(desc);
    }
    let block_max = 1024_usize;
    plug.prepare(sr, block_max, channels.len());
    let _ = plug.set_param("mix", mix_pct.clamp(0.0, 100.0));
    let mut pos = 0_usize;
    while pos < total_frames {
        let n = (total_frames - pos).min(block_max);
        let mut block: Vec<Vec<f32>> = channels.iter().map(|ch| ch[pos..pos + n].to_vec()).collect();
        plug.process(&mut block, n);
        for (dst_ch, src_ch) in channels.iter_mut().zip(&block) {
            for (d, &s_val) in dst_ch[pos..pos + n].iter_mut().zip(src_ch) {
                *d = if s_val.is_finite() { s_val.clamp(-1.5, 1.5) } else { 0.0 };
            }
        }
        pos += n;
    }
    Ok(desc)
}

fn cmd_movavi_inspect_plugin(_e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.movaviInspectPlugin";
    let (file_name, bytes) = resolve_movavi_plugin_bytes(CMD_ID, p)?;
    let byte_len = bytes.len();
    let is_pkg = bytes.starts_with(b"PK\x03\x04");
    let (desc, _plug) = soundcraft_clap_host::instantiate_from_bytes(bytes, Some(&file_name)).map_err(|e| bad(CMD_ID, e.to_string()))?;
    Ok(json!({
        "id": desc.id,
        "pluginId": desc.plugin_id,
        "name": desc.name,
        "vendor": desc.vendor,
        "version": desc.version,
        "description": desc.description,
        "features": desc.features,
        "fileName": file_name,
        "byteLen": byte_len,
        "isPortableCraftPkg": is_pkg,
        "wxSafe": true,
    }))
}

fn cmd_movavi_apply_plugin(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "audio.movaviApplyPlugin";
    let (file_name, bytes) = resolve_movavi_plugin_bytes(CMD_ID, p)?;
    let mix_pct = (f64_or(p, "mix", 85.0) as f32).clamp(0.0, 100.0);

    if let Some(mut channels) = parse_optional_channels(CMD_ID, p)? {
        let sr = sample_rate_or_session(CMD_ID, e, p)?;
        let desc = run_vm_audio_plugin_on_channels(CMD_ID, bytes, &file_name, &mut channels, sr, mix_pct)?;
        return Ok(json!({
            "pluginId": desc.plugin_id,
            "name": desc.name,
            "mix": mix_pct,
            "sampleRate": sr,
            "channels": channels,
            "wxSafe": true,
        }));
    }

    let targets = selected_audio_clips(e, p, CMD_ID)?;
    let sr = e.session().sample_rate.as_f64() as f32;
    let mut processed = 0_usize;
    let mut plugin_name = file_name.clone();
    for (track, clip) in targets {
        let nch = e.session().track(track).map_or(1, |t| t.channels()).clamp(1, 8);
        crate::io::refuse_longer(e.session(), CMD_ID, &clip.name, "movavi_plugin", clip.length, crate::io::render_limit(nch))?;
        let mut audio = render_raw_clip_audio(e, track, clip.id, &clip);
        let desc = run_vm_audio_plugin_on_channels(CMD_ID, bytes.clone(), &file_name, &mut audio, sr, mix_pct)?;
        plugin_name = desc.name;
        if replace_clip_audio(e, track, clip.id, &clip, "movavi-fx", audio) {
            processed += 1;
        }
    }
    Ok(json!({
        "processed": processed,
        "processedClips": processed,
        "plugin": plugin_name,
        "mix": mix_pct,
        "wxSafe": true,
    }))
}

fn build_pcm16_chime_wav(freq_a: f32, freq_b: f32, duration_ms: u32) -> Vec<u8> {
    let sr = 48_000_u32;
    let frames = ((u64::from(sr) * u64::from(duration_ms)) / 1_000).max(240) as usize;
    let pcm_bytes = (frames * 2) as u32;
    let mut wav = Vec::with_capacity(44 + pcm_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&pcm_bytes.to_le_bytes());
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let env = (-4.2 * t).exp() * (i.min(240) as f32 / 240.0);
        let f = freq_a + (freq_b - freq_a) * (i as f32 / frames as f32);
        let s = (0.55 * env * (std::f32::consts::TAU * f * t).sin()).clamp(-0.98, 0.98);
        let q = (s * 32_767.0).round() as i16;
        wav.extend_from_slice(&q.to_le_bytes());
    }
    wav
}

fn cmd_movavi_install_bazaar_pack(e: &mut Engine, p: &Value) -> Result<Value> {
    let pack_id = str_param(p, "packId").unwrap_or("bazaar.podcast_sfx");
    let (title, entries): (&str, Vec<(&str, Vec<u8>)>) = if pack_id.contains("whoosh") {
        (
            "Movavi Bazaar: Cinematic Whooshes & Risers",
            vec![
                ("config.json", br#"{"id":"bazaar.cinematic_whooshes","title":"Movavi Bazaar: Cinematic Whooshes & Risers","version":4}"#.to_vec()),
                ("sfx/cinematic_riser.wav", build_pcm16_chime_wav(160.0, 740.0, 220)),
                ("sfx/transition_whoosh.wav", build_pcm16_chime_wav(620.0, 140.0, 180)),
            ],
        )
    } else {
        (
            "Movavi Bazaar: Podcast Stingers & SFX",
            vec![
                ("config.json", br#"{"id":"bazaar.podcast_sfx","title":"Movavi Bazaar: Podcast Stingers & SFX","version":4}"#.to_vec()),
                ("sfx/podcast_intro_chime.wav", build_pcm16_chime_wav(523.25, 659.25, 240)),
                ("sfx/chapter_bell.wav", build_pcm16_chime_wav(880.0, 880.0, 180)),
            ],
        )
    };

    let mut mpack = Vec::new();
    for (name, body) in &entries {
        mpack.extend_from_slice(b"PK\x03\x04\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
        mpack.extend_from_slice(&(body.len() as u32).to_le_bytes());
        mpack.extend_from_slice(&(body.len() as u32).to_le_bytes());
        mpack.extend_from_slice(&(name.len() as u16).to_le_bytes());
        mpack.extend_from_slice(&0u16.to_le_bytes());
        mpack.extend_from_slice(name.as_bytes());
        mpack.extend_from_slice(body);
    }
    let mut hex = String::with_capacity(mpack.len() * 2);
    for b in &mpack {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    let place_on_track = p.get("placeOnTrack").and_then(Value::as_bool).unwrap_or(true);
    let mut res = cmd_import_movavi_pack(e, &json!({ "hex": hex, "placeOnTrack": place_on_track }))?;
    if let Some(obj) = res.as_object_mut() {
        obj.insert("packId".into(), json!(pack_id));
        obj.insert("packTitle".into(), json!(title));
    }
    Ok(res)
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
        assert_eq!(r1["processedClips"], 1);
        assert!(e.undo());

        let r2 = e.execute("audio.voiceChanger", &json!({"preset": "telephone", "clips": [cid.0]})).unwrap();
        assert_eq!(r2["processed"], 1);
        assert_eq!(r2["processedClips"], 1);
        assert!(e.undo());

        let restored = soundcraft_mix::render_clips(e.session(), tid, soundcraft_time::Range::new(0, 4_800));
        for (got, want) in restored[0].iter().zip(&samples) {
            assert!((got - want).abs() < 1.0e-5);
        }
    }

    #[test]
    fn beat_markers_strip_silence_and_mpack_audio_import_work() {
        let mut e = Engine::default();
        let tid = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Podcast"));
        let sr = 48_000_u32;
        // 4 seconds: beats at 0.0, 0.5, 1.0s, silence in 1.5..3.0s, speech burst at 3.2..3.8s
        let mut samples = vec![0.0_f32; (sr * 4) as usize];
        for b in 0..3 {
            let start = b * 24_000;
            for k in 0..1200 {
                samples[start + k] = 0.75 * (TAU * 200.0 * k as f32 / sr as f32).sin();
            }
        }
        for k in 153_600..182_400 {
            samples[k] = 0.5 * (TAU * 260.0 * k as f32 / sr as f32).sin();
        }
        let cid = {
            let s = e.session_mut();
            let src = crate::io::add_source(s, "pod", AudioBuffer { sample_rate: sr, channels: vec![samples] }, None, FileFormat::Wav);
            let cid = s.new_clip_id();
            crate::edit::place_clip(s, tid, Clip::audio(cid, "pod", src, 0, 0, i64::from(sr * 4)));
            s.edit.selected_clips = vec![cid];
            cid
        };

        let bm = e.execute("audio.applyBeatMarkers", &json!({ "clips": [cid.0], "set_tempo": true })).unwrap();
        assert!(bm["markersAdded"].as_u64().unwrap() >= 1);
        assert!(!e.session().markers.is_empty());

        let st = e.execute("audio.stripSilence", &json!({ "clips": [cid.0], "min_silence_ms": 200.0, "ripple": true })).unwrap();
        assert_eq!(st["processedClips"], 1);
        assert!(st["segmentsKept"].as_u64().unwrap() >= 2);

        // Build a minimal stored `.mpack` PKZIP with config.json + a tiny 16-bit WAV
        let mut wav = Vec::new();
        let pcm_bytes = 320_u32;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + pcm_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&96_000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&pcm_bytes.to_le_bytes());
        wav.extend(std::iter::repeat_n(0x10u8, pcm_bytes as usize));

        let cfg = br#"{"title":"Movavi Cinematic Whooshes","version":4}"#;
        let mut mpack = Vec::new();
        for (name, body) in [("config.json", &cfg[..]), ("sfx/whoosh.wav", &wav[..])] {
            mpack.extend_from_slice(b"PK\x03\x04\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
            mpack.extend_from_slice(&(body.len() as u32).to_le_bytes());
            mpack.extend_from_slice(&(body.len() as u32).to_le_bytes());
            mpack.extend_from_slice(&(name.len() as u16).to_le_bytes());
            mpack.extend_from_slice(&0u16.to_le_bytes());
            mpack.extend_from_slice(name.as_bytes());
            mpack.extend_from_slice(body);
        }
        let mut hex = String::with_capacity(mpack.len() * 2);
        for b in &mpack {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        let imp = e.execute("audio.importMovaviPack", &json!({ "hex": hex })).unwrap();
        assert_eq!(imp["packTitle"], "Movavi Cinematic Whooshes");
        assert_eq!(imp["importedSounds"], 1);
    }

    #[test]
    fn auto_duck_waveform_sync_and_eq_reverb_presets_work() {
        let mut e = Engine::default();
        let sr = 48_000_u32;
        let t_vox = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let t_mus = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Music"));

        // Dialogue burst at 1.0..2.0s; Music continuous 0.0..3.0s, initially misaligned by +0.5s for sync test
        let mut vox_buf = vec![0.0_f32; (sr * 3) as usize];
        for k in 48_000..96_000 {
            vox_buf[k] = 0.65 * (TAU * 220.0 * k as f32 / sr as f32).sin();
        }
        let mus_buf: Vec<f32> = (0..(sr * 3) as usize).map(|k| 0.30 * (TAU * 110.0 * k as f32 / sr as f32).sin()).collect();

        let (vox_id, mus_id) = {
            let s = e.session_mut();
            let s_vox = crate::io::add_source(s, "vox", AudioBuffer { sample_rate: sr, channels: vec![vox_buf.clone()] }, None, FileFormat::Wav);
            let s_mus = crate::io::add_source(s, "mus", AudioBuffer { sample_rate: sr, channels: vec![mus_buf] }, None, FileFormat::Wav);
            let c_vox = s.new_clip_id();
            let c_mus = s.new_clip_id();
            crate::edit::place_clip(s, t_vox, Clip::audio(c_vox, "vox", s_vox, 0, 0, i64::from(sr * 3)));
            crate::edit::place_clip(s, t_mus, Clip::audio(c_mus, "mus", s_mus, 0, 0, i64::from(sr * 3)));
            (c_vox, c_mus)
        };

        // 1. Auto-Ducking writes ducked gain envelope on music clip
        let duck = e
            .execute("audio.movaviAutoDuck", &json!({ "voiceClip": vox_id.0, "musicClips": [mus_id.0], "duckDb": -14.0 }))
            .unwrap();
        assert_eq!(duck["duckedClips"], 1);
        assert!(e.session().find_clip(mus_id).unwrap().1.gain_env.iter().any(|&(_, db)| (db + 14.0).abs() < 0.01));

        // 2. Waveform Track Sync aligns shifted duplicate clip (placed at +0.5s = 24_000 samples) back to 0
        let t_ext = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("External Mic"));
        let ext_id = {
            let s = e.session_mut();
            let s_ext = crate::io::add_source(s, "ext_mic", AudioBuffer { sample_rate: sr, channels: vec![vox_buf.clone()] }, None, FileFormat::Wav);
            let cid = s.new_clip_id();
            crate::edit::place_clip(s, t_ext, Clip::audio(cid, "ext_mic", s_ext, 0, 24_000, i64::from(sr * 3)));
            cid
        };
        let sync = e
            .execute("audio.movaviSyncTracks", &json!({ "referenceClip": vox_id.0, "targetClip": ext_id.0, "maxLagSec": 2.0 }))
            .unwrap();
        assert!(sync["newStartSamples"].as_i64().unwrap().abs() <= 960, "expected sync within 20ms, got {sync}");
        assert!((sync["shiftSamples"].as_i64().unwrap() + 24_000).abs() <= 960, "expected -24000 shift, got {sync}");

        // 3. Movavi EQ & Reverb preset
        let eq = e
            .execute(
                "audio.movaviEqReverb",
                &json!({ "preset": "studio_room_reverb", "mix": 0.75, "sampleRate": 48_000.0, "channels": [vox_buf[48_000..52_000].to_vec()] }),
            )
            .unwrap();
        assert_eq!(eq["preset"], "studio_room_reverb");
    }

    #[test]
    fn movavi_audio_plugin_host_and_bazaar_starter_pack_work() {
        let mut e = Engine::default();
        let info = e.execute("audio.movaviInspectPlugin", &json!({ "sample": "FiltersSpeex.dll" })).unwrap();
        assert_eq!(info["wxSafe"], true);
        assert!(info["id"].as_str().unwrap().starts_with("clap:"));

        let tid = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Mic"));
        let samples: Vec<f32> = (0..2_048).map(|n| 0.35 * (TAU * 260.0 * n as f32 / 48_000.0).sin()).collect();
        let cid = {
            let s = e.session_mut();
            let src = crate::io::add_source(s, "mic", AudioBuffer { sample_rate: 48_000, channels: vec![samples] }, None, FileFormat::Wav);
            let cid = s.new_clip_id();
            crate::edit::place_clip(s, tid, Clip::audio(cid, "mic", src, 0, 0, 2_048));
            s.edit.selected_clips = vec![cid];
            cid
        };

        let applied = e
            .execute("audio.movaviApplyPlugin", &json!({ "sample": "FiltersSpeex.dll", "mix": 80.0, "clips": [cid.0] }))
            .unwrap();
        assert_eq!(applied["processedClips"], 1);
        assert_eq!(applied["wxSafe"], true);
        assert!(e.undo());

        let bazaar = e.execute("audio.movaviInstallBazaarPack", &json!({ "packId": "bazaar.podcast_sfx" })).unwrap();
        assert_eq!(bazaar["packId"], "bazaar.podcast_sfx");
        assert_eq!(bazaar["importedSounds"], 2);
        assert!(e.undo());
    }
}
