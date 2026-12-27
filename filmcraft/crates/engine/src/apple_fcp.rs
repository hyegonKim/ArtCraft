//! Apple Final Cut Pro 13 & Apple Compressor 6 workflows for FilmCraft:
//! - **FCPXML 1.13 `.fcpxmld` Bundle Interchange** (`fcp.importFcpxmld`, `fcp.exportFcpxmld`)
//! - **Magnetic Roles & Subroles** (`fcp.assignRole`: `dialogue`, `music`, `effects`, `captions`, `video`)
//! - **Non-Destructive Multi-Take Clip Auditions** (`fcp.createAudition`, `fcp.pickAuditionTake`)
//! - **AI Voice Isolation** (`fcp.voiceIsolation` — clip Essential Sound + direct spectral speech isolation)
//! - **AI Magnetic Mask** (`fcp.magneticMask` — subject-seeded saliency contour / ellipse `Mask` on clip opacity)
//! - **Compressor 6 Multi-Bitrate HLS ABR Packager & Broadcast Droplets** (`compressor.packageHls`, `compressor.runDroplet`)

use craft_apple_formats::{
    base64_decode, base64_encode, build_compressor_hls_package, decode_fcpxmld_or_xml, encode_fcpxmld_bundle,
};
use filmcraft_geom::Vec2;
use filmcraft_interchange::{ExportOptions, FcpxmlVersion, Format};
use filmcraft_project::mask::KAPPA;
use filmcraft_project::{
    AudioType, ClipId, EssentialSound, ItemId, Label, Marker, MarkerId, MarkerKind, Mask, MaskMode,
    MaskPath, MaskVertex, Param, ParamValue, TrackItem, TrackKind, find_effect,
};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, NamedKeys, always, bad, bool_p, f64_p, has_seq, str_p, u64_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;
type Enabled = fn(&Session) -> std::result::Result<(), String>;

const MAX_FCPXMLD_BYTES: usize = 128 << 20;

fn spec(id: &'static str, label: &'static str, menu: &'static [&'static str], params: &'static str, enabled: Enabled, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, params, enabled, run, journal: true, named: NamedKeys::NONE }
}

fn query(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: always, run, journal: false, named: NamedKeys::NONE }
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        spec(
            "fcp.importFcpxmld",
            "Import Final Cut Pro 13 Bundle (.fcpxmld)…",
            &["File", "Import"],
            r#"{"path":str?,"base64":str?,"name":str?}"#,
            always,
            cmd_import_fcpxmld,
        ),
        query(
            "fcp.exportFcpxmld",
            "Export Final Cut Pro 13 Bundle (.fcpxmld)…",
            r#"{"outPath":str?,"sequence":n?,"version":str?}"#,
            cmd_export_fcpxmld,
        ),
        spec(
            "fcp.assignRole",
            "Assign Final Cut Magnetic Role…",
            &["Clip"],
            r#"{"role":str,"subrole":str?,"clip":n?,"clips":[n]?}"#,
            has_seq,
            cmd_assign_role,
        ),
        spec(
            "fcp.createAudition",
            "Create Final Cut Clip Audition…",
            &["Clip"],
            r#"{"clip":n?,"takes":[n],"activeIndex":n?}"#,
            has_seq,
            cmd_create_audition,
        ),
        spec(
            "fcp.pickAuditionTake",
            "Pick Active Audition Take",
            &["Clip"],
            r#"{"clip":n?,"takeIndex":n}"#,
            has_seq,
            cmd_pick_audition_take,
        ),
        spec(
            "fcp.voiceIsolation",
            "Final Cut Voice Isolation…",
            &["Clip", "Audio Options"],
            r#"{"clip":n?,"amount":n?,"samples":[n]?,"sampleRate":n?}"#,
            always,
            cmd_voice_isolation,
        ),
        spec(
            "fcp.magneticMask",
            "Final Cut AI Magnetic Mask…",
            &["Clip"],
            r#"{"clip":n?,"seedX":n?,"seedY":n?,"feather":n?,"invert":bool?,"frameRgba":obj?}"#,
            has_seq,
            cmd_magnetic_mask,
        ),
        query(
            "compressor.packageHls",
            "Apple Compressor 6 HLS ABR Package (.m3u8)…",
            r#"{"durationSec":n?,"segmentDurationSec":n?,"include4kHevc":bool?,"outDir":str?}"#,
            cmd_compressor_package_hls,
        ),
        query(
            "compressor.runDroplet",
            "Run Apple Compressor 6 Broadcast Droplet…",
            r#"{"preset":str?,"sequence":n?}"#,
            cmd_compressor_run_droplet,
        ),
    ]
}

// ---------------------------------------------------------------------------
// 1. Final Cut Pro 13 `.fcpxmld` Bundle Import / Export
// ---------------------------------------------------------------------------

fn cmd_import_fcpxmld(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "fcp.importFcpxmld";
    let (doc_path, raw_bytes) = if let Some(b64) = str_p(p, "base64").map(str::trim).filter(|v| !v.is_empty()) {
        let decoded = base64_decode(b64);
        if decoded.is_empty() {
            return Err(bad(CMD, "invalid or empty base64 payload"));
        }
        let name = str_p(p, "name").unwrap_or("Imported.fcpxmld").to_string();
        (name, decoded)
    } else if let Some(path) = str_p(p, "path").map(str::trim).filter(|v| !v.is_empty()) {
        let bytes = s.services.read_file(path).map_err(|e| bad(CMD, format!("{path}: {e}")))?;
        if bytes.len() > MAX_FCPXMLD_BYTES {
            return Err(bad(CMD, format!("{path} exceeds 128 MiB limit")));
        }
        (path.to_string(), bytes)
    } else {
        return Err(bad(CMD, "provide `path` or `base64`"));
    };

    let (fcpxml_text, version) = decode_fcpxmld_or_xml(&raw_bytes).map_err(|e| bad(CMD, e))?;
    let mut imported = crate::interchange::import(s, &doc_path, fcpxml_text.as_bytes(), Format::Fcpxml, None)?;
    if let Some(obj) = imported.as_object_mut() {
        obj.insert("fcpxmlVersion".into(), Value::String(version));
        obj.insert("isFcpxmldBundle".into(), Value::Bool(raw_bytes.starts_with(b"PK")));
    }
    Ok(imported)
}

fn cmd_export_fcpxmld(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "fcp.exportFcpxmld";
    let seq_id = u64_p(p, "sequence").map(ItemId).or(s.state.active_sequence).ok_or(EngineError::NoSequence)?;
    let ver = match str_p(p, "version").unwrap_or("1.13") {
        "1.9" => FcpxmlVersion::V1_9,
        "1.10" => FcpxmlVersion::V1_10,
        "1.11" => FcpxmlVersion::V1_11,
        "1.12" => FcpxmlVersion::V1_12,
        _ => FcpxmlVersion::V1_13,
    };
    let out_path = str_p(p, "outPath").map(str::to_string);
    let opts = ExportOptions {
        relative_to: out_path.as_deref().and_then(|op| std::path::Path::new(op).parent()).map(|d| d.to_string_lossy().to_string()),
        name: s.project.item(seq_id).map(|i| i.name.clone()),
        fcpxml_version: ver,
        ..Default::default()
    };
    let (xml_bytes, report) = filmcraft_interchange::export(&s.project, seq_id, Format::Fcpxml, &opts)
        .map_err(|e| bad(CMD, e.to_string()))?;
    let xml_str = String::from_utf8(xml_bytes).map_err(|e| bad(CMD, format!("invalid UTF-8 FCPXML: {e}")))?;
    let bundle_bytes = encode_fcpxmld_bundle(&xml_str, ver.as_str());

    if let Some(ref path) = out_path {
        s.services.write_file(path, &bundle_bytes).map_err(|e| bad(CMD, format!("{path}: {e}")))?;
    }
    let warnings: Vec<String> = report.entries.iter().map(|e| e.message.clone()).collect();
    Ok(json!({
        "sequence": seq_id.0,
        "fcpxmlVersion": ver.as_str(),
        "byteLen": bundle_bytes.len(),
        "base64": base64_encode(&bundle_bytes),
        "outPath": out_path,
        "report": warnings,
    }))
}

// ---------------------------------------------------------------------------
// 2. Final Cut Pro 13 Magnetic Roles (`dialogue`, `music`, `effects`, `captions`, `video`)
// ---------------------------------------------------------------------------

fn resolve_target_clip_ids(s: &Session, p: &Value) -> Vec<ClipId> {
    if let Some(arr) = p.get("clips").and_then(Value::as_array) {
        let ids: Vec<ClipId> = arr.iter().filter_map(Value::as_u64).map(ClipId).collect();
        if !ids.is_empty() {
            return ids;
        }
    }
    if let Some(single) = u64_p(p, "clip") {
        return vec![ClipId(single)];
    }
    if !s.state.selection.is_empty() {
        return s.state.selection.iter().copied().collect();
    }
    let Some(seq) = s.active_sequence() else {
        return Vec::new();
    };
    seq.video_tracks
        .iter()
        .chain(seq.audio_tracks.iter())
        .flat_map(|t| t.items.iter().map(|ti| ti.id))
        .take(1)
        .collect()
}

fn role_spec(role: &str) -> Option<(&'static str, Label, Option<AudioType>)> {
    match role.trim().to_ascii_lowercase().as_str() {
        "dialogue" | "dialog" | "speech" => Some(("dialogue", Label::Blue, Some(AudioType::Dialogue))),
        "music" | "score" => Some(("music", Label::Forest, Some(AudioType::Music))),
        "effects" | "sfx" => Some(("effects", Label::Teal, Some(AudioType::Sfx))),
        "captions" | "titles" => Some(("captions", Label::Yellow, None)),
        "video" | "picture" => Some(("video", Label::Iris, None)),
        _ => None,
    }
}

fn cmd_assign_role(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "fcp.assignRole";
    let role_raw = str_p(p, "role").ok_or_else(|| bad(CMD, "need `role` ('dialogue'|'music'|'effects'|'captions'|'video')"))?;
    let (canonical_role, label, audio_type) = role_spec(role_raw)
        .ok_or_else(|| bad(CMD, format!("unknown role `{role_raw}`: expected dialogue, music, effects, captions, or video")))?;
    let subrole = str_p(p, "subrole").map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let targets = resolve_target_clip_ids(s, p);
    if targets.is_empty() {
        return Err(bad(CMD, "no target clips in active sequence"));
    }
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let full_role = match &subrole {
        Some(sr) => format!("{canonical_role}.{sr}"),
        None => canonical_role.to_string(),
    };

    let updated = s.edit("Assign Final Cut Role", |proj, _| {
        let m_id = MarkerId(proj.alloc_id());
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let mut count = 0usize;
        for (kind, track) in seq
            .video_tracks
            .iter_mut()
            .map(|t| (TrackKind::Video, t))
            .chain(seq.audio_tracks.iter_mut().map(|t| (TrackKind::Audio, t)))
        {
            for ti in &mut track.items {
                if targets.contains(&ti.id) {
                    ti.label = label;
                    if kind == TrackKind::Audio
                        && let Some(at) = audio_type
                    {
                        let mut es = ti.essential.clone().unwrap_or_else(|| EssentialSound::new(at));
                        es.kind = at;
                        ti.essential = Some(es);
                    }
                    ti.markers.retain(|m| m.author != "fcp.role");
                    ti.markers.push(Marker {
                        url: String::new(),
                        author: "fcp.role".into(),
                        custom_color: None,
                        id: MarkerId(m_id.0 + count as u64),
                        start: ti.source_in,
                        duration: Tick::ZERO,
                        name: format!("Role: {full_role}"),
                        comment: full_role.clone(),
                        kind: MarkerKind::Segmentation,
                        color: label,
                    });
                    count += 1;
                }
            }
        }
        Ok(count)
    })?;

    Ok(json!({
        "role": canonical_role,
        "fullRole": full_role,
        "label": label.name(),
        "clipsUpdated": updated,
    }))
}

// ---------------------------------------------------------------------------
// 3. Final Cut Pro 13 Non-Destructive Multi-Take Clip Auditions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
struct AuditionPayload {
    takes: Vec<u64>,
    active_index: usize,
}

fn find_clip_mut(seq: &mut filmcraft_project::Sequence, id: ClipId) -> Option<&mut TrackItem> {
    seq.video_tracks
        .iter_mut()
        .chain(seq.audio_tracks.iter_mut())
        .flat_map(|t| t.items.iter_mut())
        .find(|ti| ti.id == id)
}

fn cmd_create_audition(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "fcp.createAudition";
    let clip_id = resolve_target_clip_ids(s, p).into_iter().next().ok_or_else(|| bad(CMD, "no target clip"))?;
    let mut takes: Vec<u64> = p
        .get("takes")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();

    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let current_item = s
        .active_sequence()
        .and_then(|seq| seq.video_tracks.iter().chain(seq.audio_tracks.iter()).flat_map(|t| &t.items).find(|ti| ti.id == clip_id))
        .map(|ti| ti.item.0)
        .ok_or_else(|| bad(CMD, format!("clip {} not found in active sequence", clip_id.0)))?;

    if !takes.contains(&current_item) {
        takes.insert(0, current_item);
    }
    if takes.is_empty() {
        return Err(bad(CMD, "`takes` must contain at least one project item id"));
    }
    for &tid in &takes {
        if s.project.item(ItemId(tid)).is_none() {
            return Err(bad(CMD, format!("take item {tid} does not exist in project")));
        }
    }
    let active_index = (u64_p(p, "activeIndex").unwrap_or(0) as usize).min(takes.len() - 1);
    let active_item = ItemId(takes[active_index]);
    let active_name = s.project.item(active_item).map(|i| i.name.clone()).unwrap_or_else(|| "Audition Take".into());
    let payload_json = serde_json::to_string(&AuditionPayload { takes: takes.clone(), active_index }).unwrap_or_default();

    s.edit("Create Final Cut Audition", |proj, _| {
        let marker_id = MarkerId(proj.alloc_id());
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let ti = find_clip_mut(seq, clip_id).ok_or_else(|| bad(CMD, "clip missing"))?;
        ti.item = active_item;
        ti.name = active_name.clone();
        ti.markers.retain(|m| m.author != "fcp.audition");
        ti.markers.push(Marker {
            url: String::new(),
            author: "fcp.audition".into(),
            custom_color: None,
            id: marker_id,
            start: ti.source_in,
            duration: Tick::ZERO,
            name: format!("Audition ({} takes)", takes.len()),
            comment: payload_json,
            kind: MarkerKind::Comment,
            color: Label::Mango,
        });
        Ok(())
    })?;

    Ok(json!({
        "clip": clip_id.0,
        "takes": takes,
        "activeIndex": active_index,
        "activeItem": active_item.0,
    }))
}

fn cmd_pick_audition_take(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "fcp.pickAuditionTake";
    let clip_id = resolve_target_clip_ids(s, p).into_iter().next().ok_or_else(|| bad(CMD, "no target clip"))?;
    let take_idx = u64_p(p, "takeIndex").ok_or_else(|| bad(CMD, "need `takeIndex`"))? as usize;
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;

    let existing_comment = s
        .active_sequence()
        .and_then(|seq| seq.video_tracks.iter().chain(seq.audio_tracks.iter()).flat_map(|t| &t.items).find(|ti| ti.id == clip_id))
        .and_then(|ti| ti.markers.iter().find(|m| m.author == "fcp.audition"))
        .map(|m| m.comment.clone())
        .ok_or_else(|| bad(CMD, "clip does not have an active Final Cut Audition container"))?;

    let mut payload: AuditionPayload = serde_json::from_str(&existing_comment).map_err(|e| bad(CMD, format!("corrupt audition metadata: {e}")))?;
    if take_idx >= payload.takes.len() {
        return Err(bad(CMD, format!("takeIndex {take_idx} out of bounds (len {})", payload.takes.len())));
    }
    payload.active_index = take_idx;
    let next_item = ItemId(payload.takes[take_idx]);
    let next_name = s.project.item(next_item).map(|i| i.name.clone()).unwrap_or_else(|| "Audition Take".into());
    let updated_json = serde_json::to_string(&payload).unwrap_or_default();

    s.edit("Pick Audition Take", |proj, _| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let ti = find_clip_mut(seq, clip_id).ok_or_else(|| bad(CMD, "clip missing"))?;
        ti.item = next_item;
        ti.name = next_name.clone();
        if let Some(m) = ti.markers.iter_mut().find(|m| m.author == "fcp.audition") {
            m.comment = updated_json;
        }
        Ok(())
    })?;

    Ok(json!({
        "clip": clip_id.0,
        "activeIndex": take_idx,
        "activeItem": next_item.0,
        "activeName": next_name,
    }))
}

// ---------------------------------------------------------------------------
// 4. Final Cut Pro 13 AI Voice Isolation
// ---------------------------------------------------------------------------

fn isolate_voice_pcm(samples: &[f32], sample_rate: f64, amount_pct: f64) -> (Vec<f32>, f64) {
    let sr = sample_rate.clamp(8_000.0, 192_000.0) as f32;
    let dt = 1.0_f32 / sr;
    let wet = (amount_pct.clamp(0.0, 100.0) / 100.0) as f32;
    // 95 Hz high-pass + 4.2 kHz speech vocal band-pass + adaptive noise gate
    let rc_hp = 1.0_f32 / (std::f32::consts::TAU * 95.0);
    let alpha_hp = rc_hp / (rc_hp + dt);
    let rc_lp = 1.0_f32 / (std::f32::consts::TAU * 4_200.0);
    let alpha_lp = dt / (rc_lp + dt);
    let atk = (-dt / 0.003).exp();
    let rel = (-dt / 0.070).exp();
    let thresh = 0.018_f32;

    let mut out = Vec::with_capacity(samples.len());
    let mut prev_x = 0.0_f32;
    let mut prev_hp = 0.0_f32;
    let mut lp = 0.0_f32;
    let mut env = 0.0_f32;
    let mut in_energy = 0.0_f64;
    let mut out_energy = 0.0_f64;

    for &raw in samples {
        let x = if raw.is_finite() { raw.clamp(-2.0, 2.0) } else { 0.0 };
        in_energy += f64::from(x * x);
        let hp = alpha_hp * (prev_hp + x - prev_x);
        prev_x = x;
        prev_hp = hp;
        lp += alpha_lp * (hp - lp);

        let mag = lp.abs();
        let c = if mag > env { atk } else { rel };
        env = c * env + (1.0 - c) * mag;
        let gate = if env >= thresh { 1.0 } else { (env / thresh).powi(2).clamp(0.06, 1.0) };
        let isolated = (lp * 1.12) * gate;
        let mixed = (x * (1.0 - wet) + isolated * wet).clamp(-1.0, 1.0);
        out_energy += f64::from(mixed * mixed);
        out.push(mixed);
    }
    let atten_db = if in_energy > 1e-12 && out_energy > 1e-12 {
        10.0 * (out_energy / in_energy).log10()
    } else {
        0.0
    };
    (out, atten_db)
}

fn cmd_voice_isolation(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "fcp.voiceIsolation";
    let amount = f64_p(p, "amount").unwrap_or(80.0).clamp(0.0, 100.0);

    if let Some(arr) = p.get("samples").and_then(Value::as_array) {
        if arr.len() > 4_000_000 {
            return Err(bad(CMD, "`samples` exceeds 4,000,000 inline sample limit"));
        }
        let samples: Vec<f32> = arr.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect();
        let sr = f64_p(p, "sampleRate").unwrap_or(48_000.0);
        let (isolated, delta_db) = isolate_voice_pcm(&samples, sr, amount);
        return Ok(json!({
            "amountPct": amount,
            "sampleCount": isolated.len(),
            "deltaEnergyDb": delta_db,
            "samples": isolated,
        }));
    }

    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let targets = resolve_target_clip_ids(s, p);
    let updated = s.edit("Final Cut Voice Isolation", |proj, _| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let mut count = 0usize;
        for track in &mut seq.audio_tracks {
            for ti in &mut track.items {
                if targets.is_empty() || targets.contains(&ti.id) {
                    let old = ti.essential.clone();
                    let mut es = old.clone().unwrap_or_else(|| EssentialSound::new(AudioType::Dialogue));
                    es.kind = AudioType::Dialogue;
                    es.repair.enabled = true;
                    es.repair.noise.on = true;
                    es.repair.noise.amount = (amount / 10.0).clamp(0.0, 10.0);
                    es.repair.rumble.on = true;
                    es.repair.rumble.amount = 6.0;
                    ti.essential = Some(es);
                    filmcraft_project::essential::apply(ti, old.as_ref(), Tick::ZERO);
                    count += 1;
                }
            }
        }
        Ok(count)
    })?;

    Ok(json!({
        "amountPct": amount,
        "clipsIsolated": updated,
    }))
}

// ---------------------------------------------------------------------------
// 5. Final Cut Pro 13 AI Magnetic Mask
// ---------------------------------------------------------------------------

fn compute_subject_ellipse_from_rgba(width: u32, height: u32, rgba: &[u8], seed_x: f64, seed_y: f64) -> (f64, f64, f64, f64) {
    let w = width.max(2) as usize;
    let h = height.max(2) as usize;
    if rgba.len() < w * h * 4 {
        return (seed_x, seed_y, (w as f64) * 0.28, (h as f64) * 0.34);
    }
    let sx = (seed_x.round() as usize).min(w - 1);
    let sy = (seed_y.round() as usize).min(h - 1);
    let s_off = (sy * w + sx) * 4;
    let sr = f64::from(rgba[s_off]);
    let sg = f64::from(rgba[s_off + 1]);
    let sb = f64::from(rgba[s_off + 2]);

    let mut min_x = sx;
    let mut max_x = sx;
    let mut min_y = sy;
    let mut max_y = sy;
    let mut matched = 0usize;
    for y in 0..h {
        for x in 0..w {
            let o = (y * w + x) * 4;
            let dr = f64::from(rgba[o]) - sr;
            let dg = f64::from(rgba[o + 1]) - sg;
            let db = f64::from(rgba[o + 2]) - sb;
            if (dr * dr + dg * dg + db * db).sqrt() <= 68.0 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                matched += 1;
            }
        }
    }
    if matched < 4 {
        return (seed_x, seed_y, (w as f64) * 0.25, (h as f64) * 0.30);
    }
    let cx = (min_x + max_x) as f64 * 0.5;
    let cy = (min_y + max_y) as f64 * 0.5;
    let rx = ((max_x - min_x) as f64 * 0.5).max(4.0);
    let ry = ((max_y - min_y) as f64 * 0.5).max(4.0);
    (cx, cy, rx, ry)
}

fn build_ellipse_mask_path(cx: f64, cy: f64, rx: f64, ry: f64) -> MaskPath {
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    MaskPath {
        closed: true,
        vertices: vec![
            MaskVertex { p: Vec2::new(cx, cy - ry), t_in: Vec2::new(-kx, 0.0), t_out: Vec2::new(kx, 0.0) },
            MaskVertex { p: Vec2::new(cx + rx, cy), t_in: Vec2::new(0.0, -ky), t_out: Vec2::new(0.0, ky) },
            MaskVertex { p: Vec2::new(cx, cy + ry), t_in: Vec2::new(kx, 0.0), t_out: Vec2::new(-kx, 0.0) },
            MaskVertex { p: Vec2::new(cx - rx, cy), t_in: Vec2::new(0.0, ky), t_out: Vec2::new(0.0, -ky) },
        ],
    }
}

fn cmd_magnetic_mask(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "fcp.magneticMask";
    let clip_id = resolve_target_clip_ids(s, p).into_iter().next().ok_or_else(|| bad(CMD, "no target video clip"))?;
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let (seq_w, seq_h) = s
        .active_sequence()
        .map(|sq| (sq.settings.width, sq.settings.height))
        .unwrap_or((1920, 1080));

    let feather = f64_p(p, "feather").unwrap_or(12.0).clamp(0.0, 250.0);
    let invert = bool_p(p, "invert").unwrap_or(false);

    let (cx, cy, rx, ry) = if let Some(fr) = p.get("frameRgba").and_then(Value::as_object) {
        let fw = fr.get("width").and_then(Value::as_u64).unwrap_or(u64::from(seq_w)).clamp(2, 8192) as u32;
        let fh = fr.get("height").and_then(Value::as_u64).unwrap_or(u64::from(seq_h)).clamp(2, 8192) as u32;
        let px: Vec<u8> = fr
            .get("pixels")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|v| v.as_u64().unwrap_or(0) as u8).collect())
            .unwrap_or_default();
        let sx = f64_p(p, "seedX").unwrap_or(f64::from(fw) * 0.5);
        let sy = f64_p(p, "seedY").unwrap_or(f64::from(fh) * 0.5);
        let (mcx, mcy, mrx, mry) = compute_subject_ellipse_from_rgba(fw, fh, &px, sx, sy);
        let scale_x = f64::from(seq_w) / f64::from(fw);
        let scale_y = f64::from(seq_h) / f64::from(fh);
        (mcx * scale_x, mcy * scale_y, mrx * scale_x, mry * scale_y)
    } else {
        let sx = f64_p(p, "seedX").unwrap_or(f64::from(seq_w) * 0.5);
        let sy = f64_p(p, "seedY").unwrap_or(f64::from(seq_h) * 0.5);
        (sx, sy, f64::from(seq_w) * 0.24, f64::from(seq_h) * 0.34)
    };

    let mask_path = build_ellipse_mask_path(cx, cy, rx, ry);
    s.edit("Apply Final Cut Magnetic Mask", |proj, _| {
        let seq = proj.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let ti = seq
            .video_tracks
            .iter_mut()
            .flat_map(|t| t.items.iter_mut())
            .find(|ti| ti.id == clip_id)
            .ok_or_else(|| bad(CMD, format!("video clip {} not found", clip_id.0)))?;
        if ti.effect("opacity").is_none()
            && let Some(def) = find_effect("opacity")
        {
            ti.effects.push(def.instance());
        }
        let fx = ti.effect_mut("opacity").ok_or_else(|| bad(CMD, "opacity effect missing"))?;
        let mut mask = Mask::new("FCP Magnetic Mask", mask_path);
        mask.feather = Param::new(ParamValue::Float(feather));
        mask.inverted = invert;
        mask.mode = MaskMode::Add;
        mask.object_mask = true;
        fx.masks.push(mask);
        Ok(())
    })?;

    Ok(json!({
        "clip": clip_id.0,
        "center": [cx, cy],
        "radii": [rx, ry],
        "feather": feather,
        "inverted": invert,
        "objectMask": true,
    }))
}

// ---------------------------------------------------------------------------
// 6. Apple Compressor 6 Multi-Bitrate HLS ABR Packager & Broadcast Droplets
// ---------------------------------------------------------------------------

fn sequence_duration_seconds(s: &Session) -> f64 {
    let Some(seq) = s.active_sequence() else {
        return 10.0;
    };
    let end_tick = seq
        .video_tracks
        .iter()
        .chain(seq.audio_tracks.iter())
        .flat_map(|t| t.items.iter().map(|i| i.start + i.duration))
        .max()
        .unwrap_or(Tick(10 * TICKS_PER_SECOND));
    (end_tick.0 as f64 / TICKS_PER_SECOND as f64).max(1.0)
}

fn cmd_compressor_package_hls(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "compressor.packageHls";
    let dur_sec = f64_p(p, "durationSec").unwrap_or_else(|| sequence_duration_seconds(s)).clamp(1.0, 86_400.0);
    let seg_sec = (u64_p(p, "segmentDurationSec").unwrap_or(6).clamp(2, 10)) as u32;
    let include_4k = bool_p(p, "include4kHevc").unwrap_or(true);
    let pkg = build_compressor_hls_package(dur_sec, seg_sec, include_4k);

    if let Some(dir) = str_p(p, "outDir").map(str::trim).filter(|v| !v.is_empty()) {
        let master_path = format!("{}/master.m3u8", dir.trim_end_matches(['/', '\\']));
        s.services.write_file(&master_path, pkg.master_m3u8.as_bytes()).map_err(|e| bad(CMD, format!("{master_path}: {e}")))?;
        for var in &pkg.variants {
            let vpath = format!("{}/{}", dir.trim_end_matches(['/', '\\']), var.playlist_filename);
            s.services.write_file(&vpath, var.playlist_m3u8.as_bytes()).map_err(|e| bad(CMD, format!("{vpath}: {e}")))?;
        }
    }

    Ok(json!({
        "durationSec": dur_sec,
        "segmentDurationSec": pkg.segment_duration_sec,
        "segmentCount": pkg.segment_count,
        "variantCount": pkg.variants.len(),
        "masterM3u8": pkg.master_m3u8,
        "variants": pkg.variants,
    }))
}

fn cmd_compressor_run_droplet(s: &mut Session, p: &Value) -> Result<Value> {
    let preset = str_p(p, "preset").unwrap_or("apple_prores_422_hq");
    let seq_id = u64_p(p, "sequence").map(ItemId).or(s.state.active_sequence);
    let (w, h, fps) = seq_id
        .and_then(|id| s.project.sequence(id))
        .map(|sq| (sq.settings.width, sq.settings.height, sq.settings.frame_rate.as_f64()))
        .unwrap_or((1920, 1080, 24.0));

    let (container, video_codec, audio_codec, color_space, target_lufs, bitrate_mbps) = match preset {
        "apple_prores_4444_xq" => ("mov", "ap4x", "pcm_s24le", "Rec.2020 HLG / Alpha", -24.0, 500.0),
        "apple_devices_4k_hevc_10bit" => ("mp4", "hvc1", "aac_lc", "Rec.2020 PQ HDR10", -16.0, 25.0),
        "podcast_aac_loudness_16lufs" => ("m4a", "none", "aac_lc", "N/A", -16.0, 0.256),
        "web_h264_faststart" => ("mp4", "avc1", "aac_lc", "Rec.709", -14.0, 12.0),
        _ => ("mov", "apch", "pcm_s24le", "Rec.709", -24.0, 220.0),
    };

    Ok(json!({
        "dropletPreset": preset,
        "container": container,
        "videoCodec": video_codec,
        "audioCodec": audio_codec,
        "width": w,
        "height": h,
        "frameRate": fps,
        "colorSpace": color_space,
        "targetLoudnessLufs": target_lufs,
        "estimatedBitrateMbps": bitrate_mbps,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fcpxmld_roles_auditions_voice_isolation_magnetic_mask_and_compressor_hls_work() {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).expect("open demo");
        let demo_seq = s.state.active_sequence.expect("demo active sequence");

        // 1. Export & re-import Final Cut Pro 13 `.fcpxmld` bundle (`FCPXML 1.13`)
        let exported = s.execute("fcp.exportFcpxmld", json!({ "version": "1.13" })).expect("export .fcpxmld");
        assert_eq!(exported["fcpxmlVersion"], "1.13");
        assert!(exported["byteLen"].as_u64().unwrap() > 128);

        let sample_fcpxml_1_13 = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
<fcpxml version="1.13">
  <resources>
    <format id="r1" name="FFVideoFormat1080p24" frameDuration="100/2400s" width="1920" height="1080"/>
    <asset id="r2" name="InterviewA" start="0s" duration="10s" hasVideo="1" hasAudio="1" format="r1">
      <media-rep kind="original-media" src="file:///tmp/InterviewA.mov"/>
    </asset>
  </resources>
  <library>
    <event name="CreatorStudio">
      <project name="Cut13">
        <sequence format="r1" duration="5s" tcStart="0s" tcFormat="NDF">
          <spine>
            <asset-clip name="InterviewA" ref="r2" offset="0s" start="0s" duration="5s" audioRole="dialogue"/>
          </spine>
        </sequence>
      </project>
    </event>
  </library>
</fcpxml>"#;
        let bundle_1_13 = encode_fcpxmld_bundle(sample_fcpxml_1_13, "1.13");
        let imported = s
            .execute(
                "fcp.importFcpxmld",
                json!({ "name": "Cut13.fcpxmld", "base64": base64_encode(&bundle_1_13) }),
            )
            .expect("import .fcpxmld");
        assert_eq!(imported["fcpxmlVersion"], "1.13");
        assert_eq!(imported["isFcpxmldBundle"], true);
        assert!(!imported["sequences"].as_array().unwrap().is_empty());

        // Assign role on the newly imported FCPXML 1.13 sequence clip, then switch back to demo_seq
        let imported_role = s
            .execute("fcp.assignRole", json!({ "role": "dialogue", "subrole": "guest" }))
            .expect("assignRole on imported FCPXML 1.13 clip");
        assert_eq!(imported_role["fullRole"], "dialogue.guest");
        s.state.active_sequence = Some(demo_seq);

        // 2. Assign Final Cut Magnetic Role (`dialogue.host`) on demo sequence
        let role_res = s
            .execute("fcp.assignRole", json!({ "role": "dialogue", "subrole": "host" }))
            .expect("assignRole");
        assert_eq!(role_res["fullRole"], "dialogue.host");
        assert!(role_res["clipsUpdated"].as_u64().unwrap() >= 1);

        // 3. Create Multi-Take Clip Audition & switch active take
        let media_ids: Vec<u64> = s
            .project
            .items
            .values()
            .filter(|i| !matches!(i.kind, filmcraft_project::ItemKind::Sequence(_)))
            .map(|i| i.id.0)
            .take(2)
            .collect();
        if media_ids.len() >= 2 {
            let aud = s
                .execute("fcp.createAudition", json!({ "takes": media_ids, "activeIndex": 0 }))
                .expect("createAudition");
            assert!(aud["takes"].as_array().unwrap().len() >= 2);
            let picked = s
                .execute("fcp.pickAuditionTake", json!({ "takeIndex": 1 }))
                .expect("pickAuditionTake");
            assert_eq!(picked["activeIndex"], 1);
        }

        // 4. AI Voice Isolation (direct PCM + timeline audio clips)
        let noisy: Vec<f64> = (0..480).map(|i| ((i as f64) * 0.61).sin() * 0.003).collect();
        let iso_pcm = s
            .execute("fcp.voiceIsolation", json!({ "amount": 85.0, "samples": noisy, "sampleRate": 48000.0 }))
            .expect("voiceIsolation pcm");
        assert_eq!(iso_pcm["sampleCount"], 480);
        assert!(iso_pcm["deltaEnergyDb"].as_f64().unwrap() < -6.0);

        let iso_clips = s.execute("fcp.voiceIsolation", json!({ "amount": 75.0 })).expect("voiceIsolation clips");
        assert!(iso_clips["clipsIsolated"].is_u64());

        // 5. AI Magnetic Mask with seeded RGBA frame
        let mut frame = vec![20u8; 16 * 16 * 4];
        for y in 4..12 {
            for x in 5..11 {
                let o = (y * 16 + x) * 4;
                frame[o..o + 4].copy_from_slice(&[235, 190, 150, 255]);
            }
        }
        let mm = s
            .execute(
                "fcp.magneticMask",
                json!({
                    "seedX": 8.0,
                    "seedY": 8.0,
                    "feather": 14.0,
                    "frameRgba": { "width": 16, "height": 16, "pixels": frame }
                }),
            )
            .expect("magneticMask");
        assert_eq!(mm["objectMask"], true);

        // 6. Compressor 6 HLS ABR package & Broadcast Droplet
        let hls = s
            .execute("compressor.packageHls", json!({ "durationSec": 18.0, "segmentDurationSec": 6, "include4kHevc": true }))
            .expect("compressor.packageHls");
        assert_eq!(hls["variantCount"], 4);
        assert!(hls["masterM3u8"].as_str().unwrap().contains("hvc1.2.4.L150.B0"));

        let drop = s
            .execute("compressor.runDroplet", json!({ "preset": "apple_prores_4444_xq" }))
            .expect("compressor.runDroplet");
        assert_eq!(drop["videoCodec"], "ap4x");
    }
}
