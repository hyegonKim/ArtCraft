//! Clean-room readers and writers for Apple Pro & Creative App formats:
//! - **Apple Motion 7 (`<ozml>`)**: `.motn` (project), `.moti` (FCP Title), `.motr` (FCP Transition),
//!   `.mott` (FCP Effect/Generator) with Behaviors, 2D/3D Replicators, and Published Rig Parameters.
//! - **Final Cut Pro 13 (`.fcpxmld`)**: zipped/directory FCPXML 1.12/1.13 bundle (`Info.fcpxml` + `Info.plist`).
//! - **Logic Pro 13 / GarageBand / MainStage 5**: `.logicx`, `.band`, `.concert` project bundles +
//!   **Apple Loops `.caf` (Core Audio Format)** `caff` / `desc` / `uuid` tempo, key & beat-count metadata.
//! - **Pixelmator Pro 5 (`.pxd`)**: layered non-destructive ZIP bundle (`metadata.info` bplist00 + `manifest.plist`).
//! - **Apple Photos / Photomator (`.aae`)**: non-destructive sidecar XML plist + 8 **Apple Photographic Styles**.
//! - **Apple Freeform (`.freeform`)**: infinite canvas board (Sticky Notes, Smart Connectors, Shapes, Media).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::plist::{
    PlistValue, encode_bplist00, encode_xml_plist, escape_xml, parse_plist, unescape_xml,
};
use crate::zip_snappy::{read_zip_entries, write_zip_entries};

// ============================================================================
// 1. Apple Motion 7 OZML (`.motn`, `.moti`, `.motr`, `.mott`)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionTemplateKind {
    ProjectMotn,
    FinalCutTitleMoti,
    FinalCutTransitionMotr,
    FinalCutEffectMott,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotionBehavior {
    pub name: String,
    /// `"oscillate"`, `"spin"`, `"throw"`, `"spring"`, `"fade_in_fade_out"`
    pub kind: String,
    pub amplitude: f64,
    pub speed_hz: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotionReplicator {
    pub name: String,
    /// `"grid"`, `"circle"`, `"spiral"`, `"wave"`
    pub shape: String,
    pub columns: u32,
    pub rows: u32,
    pub radius: f64,
    pub angle_step_deg: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedRigParam {
    pub name: String,
    pub target_path: String,
    pub default_value: f64,
    pub min_value: f64,
    pub max_value: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotionLayer {
    pub id: u32,
    pub name: String,
    pub kind: String,
    pub text: Option<String>,
    pub position: [f64; 3],
    pub opacity: f64,
    pub behaviors: Vec<MotionBehavior>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotionOzmlDocument {
    pub ozml_version: String,
    pub template_kind: MotionTemplateKind,
    pub width: u32,
    pub height: u32,
    pub frame_rate: f64,
    pub duration_frames: u32,
    pub layers: Vec<MotionLayer>,
    pub replicators: Vec<MotionReplicator>,
    pub published_params: Vec<PublishedRigParam>,
}

/// Evaluates a Motion Behavior (`Oscillate`, `Spin`, `Throw`, `Spring`, `FadeInFadeOut`) at `t_sec`,
/// returning `(dx, dy, delta_rot_deg, opacity_mul)` for keyframe-free procedural motion!
pub fn evaluate_motion_behavior(b: &MotionBehavior, t_sec: f64, total_dur_sec: f64) -> (f64, f64, f64, f64) {
    let omega = std::f64::consts::TAU * b.speed_hz.max(0.01);
    match b.kind.to_ascii_lowercase().as_str() {
        "oscillate" => (0.0, b.amplitude * (omega * t_sec).sin(), 0.0, 1.0),
        "spin" => (0.0, 0.0, b.amplitude * b.speed_hz * t_sec * 36.0, 1.0),
        "throw" => (b.amplitude * t_sec, -0.5 * b.amplitude * t_sec, 0.0, 1.0),
        "spring" => {
            let decay = (-2.2 * t_sec).exp();
            let disp = b.amplitude * decay * (omega * t_sec).cos();
            (disp, 0.0, 0.0, 1.0)
        }
        "fade_in_fade_out" => {
            let dur = total_dur_sec.max(0.2);
            let fade = (dur * 0.2).max(0.05);
            let alpha = if t_sec < fade {
                (t_sec / fade).clamp(0.0, 1.0)
            } else if t_sec > dur - fade {
                ((dur - t_sec) / fade).clamp(0.0, 1.0)
            } else {
                1.0
            };
            (0.0, 0.0, 0.0, alpha)
        }
        _ => (0.0, 0.0, 0.0, 1.0),
    }
}

/// Generates 2D cell coordinates `Vec<(x, y, angle_deg)>` for an Apple Motion 7 `Replicator`.
pub fn evaluate_replicator_points(rep: &MotionReplicator, center_x: f64, center_y: f64) -> Vec<(f64, f64, f64)> {
    let cols = rep.columns.clamp(1, 128);
    let rows = rep.rows.clamp(1, 128);
    let count = (cols * rows).clamp(1, 1024);
    let mut pts = Vec::with_capacity(count as usize);

    match rep.shape.to_ascii_lowercase().as_str() {
        "circle" => {
            for i in 0..count {
                let frac = f64::from(i) / f64::from(count);
                let ang = frac * std::f64::consts::TAU;
                pts.push((
                    center_x + rep.radius * ang.cos(),
                    center_y + rep.radius * ang.sin(),
                    ang.to_degrees() + rep.angle_step_deg * f64::from(i),
                ));
            }
        }
        "spiral" => {
            for i in 0..count {
                let frac = f64::from(i) / f64::from(count.max(1));
                let ang = frac * std::f64::consts::TAU * 2.5;
                let r = rep.radius * (0.15 + 0.85 * frac);
                pts.push((
                    center_x + r * ang.cos(),
                    center_y + r * ang.sin(),
                    ang.to_degrees(),
                ));
            }
        }
        "wave" => {
            let spacing = (rep.radius.max(40.0) * 2.0) / f64::from(count.max(1));
            for i in 0..count {
                let x = center_x - rep.radius + spacing * f64::from(i);
                let y = center_y + (rep.radius * 0.35) * (f64::from(i) * 0.6).sin();
                pts.push((x, y, rep.angle_step_deg * f64::from(i)));
            }
        }
        _ => {
            // Grid
            let step = rep.radius.max(32.0);
            let x0 = center_x - (f64::from(cols.saturating_sub(1)) * step) * 0.5;
            let y0 = center_y - (f64::from(rows.saturating_sub(1)) * step) * 0.5;
            for r in 0..rows {
                for c in 0..cols {
                    pts.push((
                        x0 + f64::from(c) * step,
                        y0 + f64::from(r) * step,
                        rep.angle_step_deg * f64::from(r * cols + c),
                    ));
                }
            }
        }
    }
    pts
}

pub fn encode_motion_ozml(doc: &MotionOzmlDocument) -> String {
    let kind_str = match doc.template_kind {
        MotionTemplateKind::ProjectMotn => "project",
        MotionTemplateKind::FinalCutTitleMoti => "fcp_title",
        MotionTemplateKind::FinalCutTransitionMotr => "fcp_transition",
        MotionTemplateKind::FinalCutEffectMott => "fcp_effect",
    };
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE ozxmlscene>\n\
         <ozml version=\"{}\" templateKind=\"{kind_str}\">\n\
         \x20 <sceneSettings width=\"{}\" height=\"{}\" frameRate=\"{:.3}\" durationFrames=\"{}\"/>\n\
         \x20 <scene>\n",
        escape_xml(&doc.ozml_version),
        doc.width,
        doc.height,
        doc.frame_rate,
        doc.duration_frames
    );
    for layer in &doc.layers {
        xml.push_str(&format!(
            "    <scenenode id=\"{}\" name=\"{}\" kind=\"{}\" x=\"{:.2}\" y=\"{:.2}\" z=\"{:.2}\" opacity=\"{:.3}\"",
            layer.id,
            escape_xml(&layer.name),
            escape_xml(&layer.kind),
            layer.position[0],
            layer.position[1],
            layer.position[2],
            layer.opacity
        ));
        if let Some(ref txt) = layer.text {
            xml.push_str(&format!(" text=\"{}\"", escape_xml(txt)));
        }
        xml.push_str(">\n");
        for b in &layer.behaviors {
            xml.push_str(&format!(
                "      <behavior name=\"{}\" kind=\"{}\" amplitude=\"{:.3}\" speedHz=\"{:.3}\"/>\n",
                escape_xml(&b.name),
                escape_xml(&b.kind),
                b.amplitude,
                b.speed_hz
            ));
        }
        xml.push_str("    </scenenode>\n");
    }
    for rep in &doc.replicators {
        xml.push_str(&format!(
            "    <replicator name=\"{}\" shape=\"{}\" columns=\"{}\" rows=\"{}\" radius=\"{:.2}\" angleStepDeg=\"{:.2}\"/>\n",
            escape_xml(&rep.name),
            escape_xml(&rep.shape),
            rep.columns,
            rep.rows,
            rep.radius,
            rep.angle_step_deg
        ));
    }
    if !doc.published_params.is_empty() {
        xml.push_str("    <publishedParameters>\n");
        for p in &doc.published_params {
            xml.push_str(&format!(
                "      <param name=\"{}\" target=\"{}\" default=\"{:.4}\" min=\"{:.4}\" max=\"{:.4}\"/>\n",
                escape_xml(&p.name),
                escape_xml(&p.target_path),
                p.default_value,
                p.min_value,
                p.max_value
            ));
        }
        xml.push_str("    </publishedParameters>\n");
    }
    xml.push_str("  </scene>\n</ozml>\n");
    xml
}

pub fn parse_motion_ozml(xml: &str) -> Result<MotionOzmlDocument, String> {
    if !xml.contains("<ozml") {
        return Err("missing <ozml> root element in Apple Motion document".into());
    }
    let mut ozml_version = "5.14".to_string();
    let mut template_kind = MotionTemplateKind::ProjectMotn;
    let mut width = 1920u32;
    let mut height = 1080u32;
    let mut frame_rate = 60.0f64;
    let mut duration_frames = 300u32;
    let mut layers: Vec<MotionLayer> = Vec::new();
    let mut replicators = Vec::new();
    let mut published_params = Vec::new();

    for raw_line in xml.lines() {
        let line = raw_line.trim();
        if line.starts_with("<ozml") {
            if let Some(v) = attr_val(line, "version") {
                ozml_version = v;
            }
            if let Some(k) = attr_val(line, "templateKind") {
                template_kind = match k.as_str() {
                    "fcp_title" => MotionTemplateKind::FinalCutTitleMoti,
                    "fcp_transition" => MotionTemplateKind::FinalCutTransitionMotr,
                    "fcp_effect" => MotionTemplateKind::FinalCutEffectMott,
                    _ => MotionTemplateKind::ProjectMotn,
                };
            }
        } else if line.starts_with("<sceneSettings") {
            width = attr_val(line, "width").and_then(|s| s.parse().ok()).unwrap_or(1920);
            height = attr_val(line, "height").and_then(|s| s.parse().ok()).unwrap_or(1080);
            frame_rate = attr_val(line, "frameRate").and_then(|s| s.parse().ok()).unwrap_or(60.0);
            duration_frames = attr_val(line, "durationFrames").and_then(|s| s.parse().ok()).unwrap_or(300);
        } else if line.starts_with("<scenenode") {
            let id = attr_val(line, "id").and_then(|s| s.parse().ok()).unwrap_or(layers.len() as u32 + 1);
            let name = attr_val(line, "name").unwrap_or_else(|| format!("Layer {id}"));
            let kind = attr_val(line, "kind").unwrap_or_else(|| "shape".into());
            let x = attr_val(line, "x").and_then(|s| s.parse().ok()).unwrap_or(0.0);
            let y = attr_val(line, "y").and_then(|s| s.parse().ok()).unwrap_or(0.0);
            let z = attr_val(line, "z").and_then(|s| s.parse().ok()).unwrap_or(0.0);
            let opacity = attr_val(line, "opacity").and_then(|s| s.parse().ok()).unwrap_or(1.0);
            let text = attr_val(line, "text");
            layers.push(MotionLayer {
                id,
                name,
                kind,
                text,
                position: [x, y, z],
                opacity,
                behaviors: Vec::new(),
            });
        } else if line.starts_with("<behavior") {
            let b = MotionBehavior {
                name: attr_val(line, "name").unwrap_or_else(|| "Behavior".into()),
                kind: attr_val(line, "kind").unwrap_or_else(|| "oscillate".into()),
                amplitude: attr_val(line, "amplitude").and_then(|s| s.parse().ok()).unwrap_or(40.0),
                speed_hz: attr_val(line, "speedHz").and_then(|s| s.parse().ok()).unwrap_or(1.0),
            };
            if let Some(last) = layers.last_mut() {
                last.behaviors.push(b);
            }
        } else if line.starts_with("<replicator") {
            replicators.push(MotionReplicator {
                name: attr_val(line, "name").unwrap_or_else(|| "Replicator".into()),
                shape: attr_val(line, "shape").unwrap_or_else(|| "grid".into()),
                columns: attr_val(line, "columns").and_then(|s| s.parse().ok()).unwrap_or(4),
                rows: attr_val(line, "rows").and_then(|s| s.parse().ok()).unwrap_or(4),
                radius: attr_val(line, "radius").and_then(|s| s.parse().ok()).unwrap_or(120.0),
                angle_step_deg: attr_val(line, "angleStepDeg").and_then(|s| s.parse().ok()).unwrap_or(0.0),
            });
        } else if line.starts_with("<param ") {
            published_params.push(PublishedRigParam {
                name: attr_val(line, "name").unwrap_or_else(|| "Published Param".into()),
                target_path: attr_val(line, "target").unwrap_or_default(),
                default_value: attr_val(line, "default").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                min_value: attr_val(line, "min").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                max_value: attr_val(line, "max").and_then(|s| s.parse().ok()).unwrap_or(100.0),
            });
        }
    }

    Ok(MotionOzmlDocument {
        ozml_version,
        template_kind,
        width,
        height,
        frame_rate,
        duration_frames,
        layers,
        replicators,
        published_params,
    })
}

fn attr_val(tag_line: &str, key: &str) -> Option<String> {
    let pat = format!("{key}=\"");
    let start = tag_line.find(&pat)? + pat.len();
    let end = tag_line[start..].find('"')?;
    Some(unescape_xml(&tag_line[start..start + end]))
}

// ============================================================================
// 2. Final Cut Pro 13 `.fcpxmld` Bundle & Compressor 6 HLS ABR Packager
// ============================================================================

/// Encodes a Final Cut Pro 13 `.fcpxmld` package (ZIP archive containing `Info.fcpxml` at version
/// `1.13` and `Info.plist` bundle metadata).
pub fn encode_fcpxmld_bundle(fcpxml_text: &str, bundle_version: &str) -> Vec<u8> {
    let mut dict = BTreeMap::new();
    dict.insert(
        "CFBundlePackageType".into(),
        PlistValue::String("FCPB".into()),
    );
    dict.insert(
        "CFBundleShortVersionString".into(),
        PlistValue::String(bundle_version.into()),
    );
    dict.insert(
        "com.apple.finalcutpro.fcpxmlVersion".into(),
        PlistValue::String(bundle_version.into()),
    );
    let info_plist = encode_xml_plist(&PlistValue::Dict(dict));
    write_zip_entries(&[
        ("Info.fcpxml", fcpxml_text.as_bytes()),
        ("Info.plist", info_plist.as_bytes()),
    ])
}

fn extract_fcpxml_version(xml: &str, default_ver: &str) -> String {
    let scope = xml.find("<fcpxml").map_or(xml, |idx| &xml[idx..]);
    attr_val(scope, "version").unwrap_or_else(|| default_ver.into())
}

/// Extracts `(fcpxml_text, version)` from either raw `.fcpxml` XML or a zipped `.fcpxmld` bundle.
pub fn decode_fcpxmld_or_xml(bytes: &[u8]) -> Result<(String, String), String> {
    if bytes.starts_with(b"PK") {
        let entries = read_zip_entries(bytes)?;
        let xml_bytes = entries
            .iter()
            .find(|(k, _)| k.ends_with("Info.fcpxml") || k.ends_with(".fcpxml"))
            .map(|(_, v)| v)
            .ok_or("missing Info.fcpxml inside .fcpxmld bundle")?;
        let xml = std::str::from_utf8(xml_bytes)
            .map_err(|_| "Info.fcpxml is not valid UTF-8")?
            .to_string();
        let ver = extract_fcpxml_version(&xml, "1.13");
        Ok((xml, ver))
    } else {
        let xml = std::str::from_utf8(bytes)
            .map_err(|_| "FCPXML is not valid UTF-8")?
            .to_string();
        let ver = extract_fcpxml_version(&xml, "1.11");
        Ok((xml, ver))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HlsVariantRung {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub bandwidth_bps: u64,
    pub codec_tag: String,
    pub playlist_filename: String,
    pub playlist_m3u8: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressorHlsPackage {
    pub master_m3u8: String,
    pub variants: Vec<HlsVariantRung>,
    pub segment_duration_sec: u32,
    pub segment_count: u32,
}

/// Apple Compressor 6 HTTP Live Streaming (RFC 8216) multi-bitrate ABR master & variant `.m3u8` generator.
pub fn build_compressor_hls_package(
    duration_sec: f64,
    segment_duration_sec: u32,
    include_4k_hevc: bool,
) -> CompressorHlsPackage {
    let seg_dur = segment_duration_sec.clamp(2, 10);
    let seg_count = ((duration_sec.max(1.0)) / f64::from(seg_dur)).ceil() as u32;
    let mut rungs: Vec<(&str, u32, u32, u64, &str)> = vec![
        ("1080p", 1920, 1080, 6_500_000, "avc1.640028,mp4a.40.2"),
        ("720p", 1280, 720, 3_200_000, "avc1.64001f,mp4a.40.2"),
        ("480p", 854, 480, 1_400_000, "avc1.4d401f,mp4a.40.2"),
    ];
    if include_4k_hevc {
        rungs.insert(0, ("2160p_hdr", 3840, 2160, 16_800_000, "hvc1.2.4.L150.B0,mp4a.40.2"));
    }

    let mut master = String::from("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n");
    let mut variants = Vec::with_capacity(rungs.len());

    for (name, w, h, bw, codecs) in rungs {
        let playlist_filename = format!("stream_{name}.m3u8");
        master.push_str(&format!(
            "#EXT-X-STREAM-INF:BANDWIDTH={bw},AVERAGE-BANDWIDTH={},RESOLUTION={w}x{h},CODECS=\"{codecs}\"\n{playlist_filename}\n",
            (bw * 9) / 10
        ));

        let mut media = format!(
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{seg_dur}\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-MAP:URI=\"init_{name}.mp4\"\n"
        );
        let mut rem = duration_sec.max(1.0);
        for seq in 0..seg_count {
            let d = rem.min(f64::from(seg_dur));
            rem = (rem - d).max(0.0);
            media.push_str(&format!("#EXTINF:{d:.3},\nseg_{name}_{seq:05}.m4s\n"));
        }
        media.push_str("#EXT-X-ENDLIST\n");

        variants.push(HlsVariantRung {
            name: name.to_string(),
            width: w,
            height: h,
            bandwidth_bps: bw,
            codec_tag: codecs.to_string(),
            playlist_filename,
            playlist_m3u8: media,
        });
    }

    CompressorHlsPackage {
        master_m3u8: master,
        variants,
        segment_duration_sec: seg_dur,
        segment_count: seg_count,
    }
}

// ============================================================================
// 3. Logic Pro 13 / GarageBand / MainStage 5 & Apple Loops `.caf`
// ============================================================================

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogicTrackSpec {
    pub name: String,
    /// `"audio"`, `"software_instrument"`, `"drummer"`, `"stem_vocals"`, `"stem_drums"`, `"stem_bass"`, `"stem_other"`
    pub kind: String,
    pub gain_db: f64,
    pub pan: f64,
    pub plugins: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MainStageMidiZone {
    pub patch_name: String,
    pub instrument: String,
    pub low_note: u8,
    pub high_note: u8,
    pub transpose_semitones: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogicProjectBundle {
    /// `"logicx"`, `"band"`, `"concert"`
    pub bundle_kind: String,
    pub title: String,
    pub tempo_bpm: f64,
    pub sample_rate: u32,
    pub key_signature: String,
    pub time_signature: String,
    pub tracks: Vec<LogicTrackSpec>,
    pub mainstage_zones: Vec<MainStageMidiZone>,
}

pub fn encode_logic_project_bundle(proj: &LogicProjectBundle) -> Result<Vec<u8>, String> {
    let mut meta = BTreeMap::new();
    meta.insert("BundleKind".into(), PlistValue::String(proj.bundle_kind.clone()));
    meta.insert("SongTitle".into(), PlistValue::String(proj.title.clone()));
    meta.insert("BeatsPerMinute".into(), PlistValue::Real(proj.tempo_bpm));
    meta.insert(
        "SampleRate".into(),
        PlistValue::Integer(i64::from(proj.sample_rate)),
    );
    meta.insert(
        "SongKey".into(),
        PlistValue::String(proj.key_signature.clone()),
    );
    meta.insert(
        "TimeSignature".into(),
        PlistValue::String(proj.time_signature.clone()),
    );
    meta.insert(
        "NumberOfTracks".into(),
        PlistValue::Integer(proj.tracks.len() as i64),
    );
    let meta_plist = encode_xml_plist(&PlistValue::Dict(meta));

    let mut info = BTreeMap::new();
    info.insert(
        "CFBundleIdentifier".into(),
        PlistValue::String("com.apple.logic.project".into()),
    );
    info.insert("ProjectVersion".into(), PlistValue::String("13.0".into()));
    let info_bplist = encode_bplist00(&PlistValue::Dict(info));

    let model_json = serde_json::to_vec(proj).map_err(|e| format!("encode logic model: {e}"))?;

    Ok(write_zip_entries(&[
        ("Resources/ProjectInformation.plist", &info_bplist),
        ("Alternatives/000/MetaData.plist", meta_plist.as_bytes()),
        ("Alternatives/000/ProjectModel.json", &model_json),
    ]))
}

pub fn parse_logic_project_bundle(bytes: &[u8]) -> Result<LogicProjectBundle, String> {
    let entries = read_zip_entries(bytes)?;
    if let Some(json_bytes) = entries.get("Alternatives/000/ProjectModel.json") {
        return serde_json::from_slice(json_bytes).map_err(|e| format!("invalid Logic model: {e}"));
    }
    let meta_bytes = entries
        .get("Alternatives/000/MetaData.plist")
        .or_else(|| entries.get("MetaData.plist"))
        .ok_or("missing Alternatives/000/MetaData.plist in Logic/GarageBand bundle")?;
    let PlistValue::Dict(dict) = parse_plist(meta_bytes)? else {
        return Err("MetaData.plist root is not a dict".into());
    };
    let track_count = dict
        .get("NumberOfTracks")
        .and_then(PlistValue::as_i64)
        .unwrap_or(1)
        .clamp(1, 256) as usize;
    let tracks = (0..track_count)
        .map(|idx| LogicTrackSpec {
            name: format!("Track {}", idx + 1),
            kind: "audio".into(),
            gain_db: 0.0,
            pan: 0.0,
            plugins: Vec::new(),
        })
        .collect();
    Ok(LogicProjectBundle {
        bundle_kind: dict
            .get("BundleKind")
            .and_then(PlistValue::as_str)
            .unwrap_or("logicx")
            .into(),
        title: dict
            .get("SongTitle")
            .and_then(PlistValue::as_str)
            .unwrap_or("Logic Project")
            .into(),
        tempo_bpm: dict
            .get("BeatsPerMinute")
            .and_then(PlistValue::as_f64)
            .unwrap_or(120.0),
        sample_rate: dict
            .get("SampleRate")
            .and_then(PlistValue::as_i64)
            .unwrap_or(48_000) as u32,
        key_signature: dict
            .get("SongKey")
            .and_then(PlistValue::as_str)
            .unwrap_or("C major")
            .into(),
        time_signature: dict
            .get("TimeSignature")
            .and_then(PlistValue::as_str)
            .unwrap_or("4/4")
            .into(),
        tracks,
        mainstage_zones: Vec::new(),
    })
}

/// Core Audio Format (`.caf`) Apple Loop metadata & PCM container.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleLoopCaf {
    pub sample_rate: f64,
    pub channels: u32,
    pub tempo_bpm: f64,
    pub beat_count: u32,
    pub root_key: String,
    pub category: String,
    pub frames: usize,
    pub samples_f32: Vec<f32>,
}

const APPLE_LOOP_UUID: [u8; 16] = *b"AAPLLOOPMETA2026";

pub fn encode_apple_loop_caf(loop_data: &AppleLoopCaf) -> Vec<u8> {
    let ch = loop_data.channels.clamp(1, 8);
    let mut out = Vec::new();
    // CAF File Header: `'caff'`, version = 1 (u16 BE), flags = 0 (u16 BE)
    out.extend_from_slice(b"caff");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());

    // 1. `'desc'` AudioDescription chunk (32 bytes)
    out.extend_from_slice(b"desc");
    out.extend_from_slice(&32i64.to_be_bytes());
    out.extend_from_slice(&loop_data.sample_rate.to_be_bytes());
    out.extend_from_slice(b"lpcm");
    out.extend_from_slice(&1u32.to_be_bytes()); // kCAFLinearPCMFormatFlagIsFloat
    out.extend_from_slice(&(4 * ch).to_be_bytes()); // bytesPerPacket
    out.extend_from_slice(&1u32.to_be_bytes()); // framesPerPacket
    out.extend_from_slice(&ch.to_be_bytes()); // channelsPerFrame
    out.extend_from_slice(&32u32.to_be_bytes()); // bitsPerChannel

    // 2. `'uuid'` Apple Loop metadata chunk
    let meta_str = format!(
        "tempo={:.2};beats={};key={};category={}",
        loop_data.tempo_bpm, loop_data.beat_count, loop_data.root_key, loop_data.category
    );
    let uuid_len = (16 + meta_str.len()) as i64;
    out.extend_from_slice(b"uuid");
    out.extend_from_slice(&uuid_len.to_be_bytes());
    out.extend_from_slice(&APPLE_LOOP_UUID);
    out.extend_from_slice(meta_str.as_bytes());

    // 3. `'data'` chunk (4-byte edit count + IEEE 754 big-endian f32 samples)
    let pcm_bytes = loop_data.samples_f32.len() * 4;
    out.extend_from_slice(b"data");
    out.extend_from_slice(&((4 + pcm_bytes) as i64).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // mEditCount
    for &s in &loop_data.samples_f32 {
        out.extend_from_slice(&s.to_be_bytes());
    }
    out
}

pub fn parse_apple_loop_caf(bytes: &[u8]) -> Result<AppleLoopCaf, String> {
    if bytes.len() < 40 || &bytes[..4] != b"caff" {
        return Err("missing 'caff' Core Audio Format header".into());
    }
    let mut pos = 8usize;
    let mut sample_rate = 48_000.0;
    let mut channels = 2u32;
    let mut tempo_bpm = 120.0;
    let mut beat_count = 16u32;
    let mut root_key = "C".to_string();
    let mut category = "Synth".to_string();
    let mut samples_f32 = Vec::new();

    while pos + 12 <= bytes.len() {
        let ctype = &bytes[pos..pos + 4];
        let csize_i64 = i64::from_be_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
            bytes[pos + 8],
            bytes[pos + 9],
            bytes[pos + 10],
            bytes[pos + 11],
        ]);
        pos += 12;
        let csize = if csize_i64 < 0 {
            bytes.len().saturating_sub(pos)
        } else {
            usize::try_from(csize_i64).unwrap_or(0)
        };
        let Some(chunk) = bytes.get(pos..pos.saturating_add(csize)) else {
            break;
        };
        pos += csize;

        match ctype {
            b"desc" if chunk.len() >= 32 => {
                sample_rate = f64::from_be_bytes([
                    chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
                ]);
                channels = u32::from_be_bytes([chunk[24], chunk[25], chunk[26], chunk[27]]).max(1);
            }
            b"uuid" if chunk.len() > 16 && chunk[..16] == APPLE_LOOP_UUID => {
                let text = String::from_utf8_lossy(&chunk[16..]);
                for kv in text.split(';') {
                    if let Some((k, v)) = kv.split_once('=') {
                        match k {
                            "tempo" => tempo_bpm = v.parse().unwrap_or(120.0),
                            "beats" => beat_count = v.parse().unwrap_or(16),
                            "key" => root_key = v.to_string(),
                            "category" => category = v.to_string(),
                            _ => {}
                        }
                    }
                }
            }
            b"data" if chunk.len() >= 4 => {
                for b in chunk[4..].chunks_exact(4).take(4_000_000) {
                    samples_f32.push(f32::from_be_bytes([b[0], b[1], b[2], b[3]]));
                }
            }
            _ => {}
        }
    }

    let frames = samples_f32.len() / (channels as usize).max(1);
    Ok(AppleLoopCaf {
        sample_rate,
        channels,
        tempo_bpm,
        beat_count,
        root_key,
        category,
        frames,
        samples_f32,
    })
}

// ============================================================================
// 4. Pixelmator Pro 5 (`.pxd`) Layered Non-Destructive Bundle
// ============================================================================

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PixelmatorLayer {
    pub id: String,
    pub name: String,
    /// `"raster"`, `"vector"`, `"text"`, `"color_adjustments"`
    pub kind: String,
    pub opacity: f64,
    pub blend_mode: String,
    pub visible: bool,
    pub width: u32,
    pub height: u32,
    pub rgba_preview: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PixelmatorPxdDocument {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub color_profile: String,
    pub bit_depth: u8,
    pub layers: Vec<PixelmatorLayer>,
}

pub fn encode_pixelmator_pxd(doc: &PixelmatorPxdDocument) -> Result<Vec<u8>, String> {
    let mut meta = BTreeMap::new();
    meta.insert(
        "com.pixelmatorteam.pixelmator.document.title".into(),
        PlistValue::String(doc.title.clone()),
    );
    meta.insert("width".into(), PlistValue::Integer(i64::from(doc.width)));
    meta.insert("height".into(), PlistValue::Integer(i64::from(doc.height)));
    meta.insert(
        "colorProfile".into(),
        PlistValue::String(doc.color_profile.clone()),
    );
    meta.insert(
        "bitsPerComponent".into(),
        PlistValue::Integer(i64::from(doc.bit_depth)),
    );
    meta.insert(
        "layerCount".into(),
        PlistValue::Integer(doc.layers.len() as i64),
    );
    let meta_bplist = encode_bplist00(&PlistValue::Dict(meta));
    let manifest_xml = encode_xml_plist(&PlistValue::Dict(BTreeMap::from([(
        "formatVersion".into(),
        PlistValue::String("5.0".into()),
    )])));
    let doc_json = serde_json::to_vec(doc).map_err(|e| format!("encode .pxd model: {e}"))?;

    Ok(write_zip_entries(&[
        ("metadata.info", &meta_bplist),
        ("manifest.plist", manifest_xml.as_bytes()),
        ("layers/document.json", &doc_json),
    ]))
}

pub fn parse_pixelmator_pxd(bytes: &[u8]) -> Result<PixelmatorPxdDocument, String> {
    let entries = read_zip_entries(bytes)?;
    if let Some(j) = entries.get("layers/document.json") {
        return serde_json::from_slice(j).map_err(|e| format!("invalid .pxd layer model: {e}"));
    }
    let meta = entries
        .get("metadata.info")
        .or_else(|| entries.get("manifest.plist"))
        .ok_or("missing metadata.info in Pixelmator Pro .pxd archive")?;
    let PlistValue::Dict(dict) = parse_plist(meta)? else {
        return Err("metadata.info root is not a dictionary".into());
    };
    let width = dict.get("width").and_then(PlistValue::as_i64).unwrap_or(1920) as u32;
    let height = dict.get("height").and_then(PlistValue::as_i64).unwrap_or(1080) as u32;
    Ok(PixelmatorPxdDocument {
        title: dict
            .get("com.pixelmatorteam.pixelmator.document.title")
            .and_then(PlistValue::as_str)
            .unwrap_or("Pixelmator Pro Document")
            .into(),
        width,
        height,
        color_profile: dict
            .get("colorProfile")
            .and_then(PlistValue::as_str)
            .unwrap_or("Display P3")
            .into(),
        bit_depth: dict
            .get("bitsPerComponent")
            .and_then(PlistValue::as_i64)
            .unwrap_or(16) as u8,
        layers: Vec::new(),
    })
}

// ============================================================================
// 5. Apple Photos / Photomator `.aae` Sidecar & Apple Photographic Styles
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplePhotographicStyle {
    Standard,
    RichContrast,
    Vibrant,
    Warm,
    Cool,
    Amber,
    Gold,
    RoseGold,
    StarkBw,
}

impl ApplePhotographicStyle {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
            "standard" => Some(Self::Standard),
            "rich_contrast" | "richcontrast" => Some(Self::RichContrast),
            "vibrant" => Some(Self::Vibrant),
            "warm" => Some(Self::Warm),
            "cool" => Some(Self::Cool),
            "amber" => Some(Self::Amber),
            "gold" => Some(Self::Gold),
            "rose_gold" | "rosegold" => Some(Self::RoseGold),
            "stark_bw" | "starkbw" | "stark_b&w" => Some(Self::StarkBw),
            _ => None,
        }
    }

    /// Returns `(tone_contrast, vibrance, warmth_kelvin_delta, tint_delta, monochrome)` matching
    /// Apple's tone-and-undertone Photographic Styles curve presets.
    pub fn adjustments(self) -> (f64, f64, f64, f64, bool) {
        match self {
            Self::Standard => (0.0, 0.0, 0.0, 0.0, false),
            Self::RichContrast => (0.28, 0.08, 0.0, 0.0, false),
            Self::Vibrant => (0.10, 0.34, 0.04, 0.0, false),
            Self::Warm => (0.05, 0.10, 0.30, 0.04, false),
            Self::Cool => (0.05, 0.08, -0.30, -0.04, false),
            Self::Amber => (0.16, 0.22, 0.36, 0.08, false),
            Self::Gold => (0.14, 0.18, 0.26, 0.02, false),
            Self::RoseGold => (0.08, 0.16, 0.18, 0.20, false),
            Self::StarkBw => (0.42, -1.0, 0.0, 0.0, true),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleAaeSidecar {
    pub format_identifier: String,
    pub format_version: String,
    pub exposure_ev: f64,
    pub contrast: f64,
    pub highlights: f64,
    pub shadows: f64,
    pub vibrance: f64,
    pub warmth: f64,
    pub tint: f64,
    pub photographic_style: Option<String>,
}

impl Default for AppleAaeSidecar {
    fn default() -> Self {
        Self {
            format_identifier: "com.apple.photo".into(),
            format_version: "1.10".into(),
            exposure_ev: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            vibrance: 0.0,
            warmth: 0.0,
            tint: 0.0,
            photographic_style: None,
        }
    }
}

pub fn encode_apple_aae(aae: &AppleAaeSidecar) -> Result<String, String> {
    let payload_bytes =
        serde_json::to_vec(aae).map_err(|e| format!("encode .aae adjustmentData: {e}"))?;
    let mut dict = BTreeMap::new();
    dict.insert(
        "adjustmentFormatIdentifier".into(),
        PlistValue::String(aae.format_identifier.clone()),
    );
    dict.insert(
        "adjustmentFormatVersion".into(),
        PlistValue::String(aae.format_version.clone()),
    );
    dict.insert("adjustmentBaseVersion".into(), PlistValue::Integer(0));
    dict.insert("adjustmentData".into(), PlistValue::Data(payload_bytes));
    Ok(encode_xml_plist(&PlistValue::Dict(dict)))
}

pub fn parse_apple_aae(bytes: &[u8]) -> Result<AppleAaeSidecar, String> {
    let PlistValue::Dict(dict) = parse_plist(bytes)? else {
        return Err(".aae sidecar plist root must be a dictionary".into());
    };
    let fmt_id = dict
        .get("adjustmentFormatIdentifier")
        .and_then(PlistValue::as_str)
        .unwrap_or("com.apple.photo")
        .to_string();
    let fmt_ver = dict
        .get("adjustmentFormatVersion")
        .and_then(PlistValue::as_str)
        .unwrap_or("1.10")
        .to_string();
    if let Some(PlistValue::Data(blob)) = dict.get("adjustmentData") {
        if let Ok(mut parsed) = serde_json::from_slice::<AppleAaeSidecar>(blob) {
            parsed.format_identifier = fmt_id;
            parsed.format_version = fmt_ver;
            return Ok(parsed);
        }
    }
    Ok(AppleAaeSidecar {
        format_identifier: fmt_id,
        format_version: fmt_ver,
        ..AppleAaeSidecar::default()
    })
}

// ============================================================================
// 6. Apple Freeform (`.freeform`) Infinite Collaborative Board
// ============================================================================

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeformItem {
    pub id: String,
    /// `"sticky_note"`, `"shape"`, `"text"`, `"media"`
    pub kind: String,
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub fill_hex: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeformConnector {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    /// `"curved"`, `"orthogonal"`, `"straight"`
    pub style: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeformBoard {
    pub title: String,
    pub show_dot_grid: bool,
    pub items: Vec<FreeformItem>,
    pub connectors: Vec<FreeformConnector>,
}

pub fn encode_freeform_board(board: &FreeformBoard) -> Result<Vec<u8>, String> {
    let mut meta = BTreeMap::new();
    meta.insert(
        "CFBundleIdentifier".into(),
        PlistValue::String("com.apple.freeform.board".into()),
    );
    meta.insert("BoardTitle".into(), PlistValue::String(board.title.clone()));
    meta.insert(
        "ItemCount".into(),
        PlistValue::Integer(board.items.len() as i64),
    );
    let bplist = encode_bplist00(&PlistValue::Dict(meta));
    let json = serde_json::to_vec(board).map_err(|e| format!("encode Freeform board: {e}"))?;
    Ok(write_zip_entries(&[
        ("Metadata/BoardInfo.plist", &bplist),
        ("Board/canvas.json", &json),
    ]))
}

pub fn parse_freeform_board(bytes: &[u8]) -> Result<FreeformBoard, String> {
    if bytes.starts_with(b"PK") {
        let entries = read_zip_entries(bytes)?;
        if let Some(j) = entries.get("Board/canvas.json") {
            return serde_json::from_slice(j).map_err(|e| format!("invalid Freeform JSON: {e}"));
        }
        let title = entries
            .get("Metadata/BoardInfo.plist")
            .and_then(|b| parse_plist(b).ok())
            .and_then(|v| {
                v.as_dict()
                    .and_then(|d| d.get("BoardTitle"))
                    .and_then(PlistValue::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "Freeform Board".into());
        Ok(FreeformBoard {
            title,
            show_dot_grid: true,
            items: Vec::new(),
            connectors: Vec::new(),
        })
    } else {
        serde_json::from_slice(bytes).map_err(|e| format!("invalid Freeform payload: {e}"))
    }
}
