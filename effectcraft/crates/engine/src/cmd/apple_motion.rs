//! Apple Motion 7 (`<ozml>`) & Apple `FxPlug4` (`.fxplug`) Zero-JIT `W^X` workflows for EffectCraft:
//! - **OZML Project & Final Cut Template Import / Export** (`motion.importOzml`, `motion.exportOzml`
//!   for `.motn` projects, `.moti` FCP Titles, `.motr` FCP Transitions, and `.mott` FCP Effects)
//! - **Procedural Motion Behaviors** (`motion.applyBehavior`: `oscillate`, `spin`, `throw`, `spring`,
//!   `fade_in_fade_out`) evaluated into keyframe curves on layer `Transform`
//! - **2D/3D Replicators** (`motion.buildReplicator`: `grid`, `circle`, `spiral`, `wave`)
//! - **Rig Parameter Publishing** (`motion.publishRigParam` -> `Comp::essential` Essential Graphics)
//! - **Apple FxPlug4 (`.fxplug`) Zero-JIT `W^X` Inspector & Frame Evaluator** (`motion.inspectFxPlug`)

use std::collections::BTreeMap;
use std::path::Path;

use craft_apple_formats::{
    MotionBehavior, MotionLayer, MotionOzmlDocument, MotionReplicator, MotionTemplateKind,
    PublishedRigParam, base64_decode, base64_encode, encode_motion_ozml, evaluate_motion_behavior,
    evaluate_replicator_points, parse_motion_ozml,
};
use craft_native_plugin_host::{Limits, RgbaFrame, VideoExtDllHost, inspect_plugin_binary};
use effectcraft_color::Label;
use effectcraft_keyframe::Value as KV;
use effectcraft_project::build;
use effectcraft_project::essential::{EgControl, EgKind, EssentialGraphics};
use effectcraft_project::{Comp, ItemId, ItemKind, LayerId, LayerSource, Solid};
use effectcraft_time::{FrameRate, Tick};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, comp_id, f_p, has_comp, layer_p, str_p};
use crate::{EngineError, Result, Session, cmd, query};

const MAX_OZML_BYTES: u64 = 64 << 20;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "motion.importOzml",
            "Apple Motion 7 Project / Template (.motn / .moti / .motr / .mott)...",
            ["File", "Import"],
            None,
            "{path?, base64?, ozml?, fileName?}",
            always,
            cmd_import_ozml
        ),
        query!(
            "motion.exportOzml",
            "Export Apple Motion 7 OZML (.motn / .moti / .motr / .mott)",
            "{comp?, templateKind?, outPath?}",
            cmd_export_ozml
        ),
        cmd!(
            "motion.applyBehavior",
            "Apply Apple Motion 7 Behavior",
            ["Animation"],
            None,
            "{comp?, layer?, kind?, amplitude?, speedHz?, sampleCount?}",
            has_comp,
            cmd_apply_behavior
        ),
        cmd!(
            "motion.buildReplicator",
            "Build Apple Motion 7 Replicator",
            ["Layer"],
            None,
            "{comp?, name?, shape?, columns?, rows?, radius?, angleStepDeg?}",
            has_comp,
            cmd_build_replicator
        ),
        cmd!(
            "motion.publishRigParam",
            "Publish Final Cut Pro Rig Parameter",
            ["Composition"],
            None,
            "{comp?, name, targetPath?, defaultValue?, minValue?, maxValue?}",
            has_comp,
            cmd_publish_rig_param
        ),
        query!(
            "motion.inspectFxPlug",
            "Inspect & Test-Render Apple FxPlug4 (.fxplug W^X)",
            "{path?, base64?, sample?, fileName?}",
            cmd_inspect_fxplug
        ),
    ]
}

fn bake_behavior_into_layer(layer: &mut effectcraft_project::Layer, b: &MotionBehavior, dur_sec: f64, samples: usize) {
    let Some(tr) = layer.transform_mut() else { return };
    let base_pos = match tr.get("position").map(|p| &p.value) {
        Some(KV::Vec3(v)) => *v,
        _ => [960.0, 540.0, 0.0],
    };
    let base_rot = match tr.get("rotation").map(|p| &p.value) {
        Some(KV::Scalar(v)) => *v,
        _ => 0.0,
    };
    let base_op = match tr.get("opacity").map(|p| &p.value) {
        Some(KV::Scalar(v)) => *v,
        _ => 100.0,
    };

    let n = samples.clamp(2, 240);
    let kind_low = b.kind.to_ascii_lowercase();
    for step in 0..=n {
        let t_sec = dur_sec * (step as f64 / n as f64);
        let tick = Tick::from_seconds_f64(t_sec);
        let (dx, dy, drot, op_mul) = evaluate_motion_behavior(b, t_sec, dur_sec);
        match kind_low.as_str() {
            "spin" => {
                if let Some(p) = tr.get_mut("rotation") {
                    p.set_animated(true, Tick::ZERO);
                    p.set_value_at(tick, KV::Scalar(base_rot + drot));
                }
            }
            "fade_in_fade_out" => {
                if let Some(p) = tr.get_mut("opacity") {
                    p.set_animated(true, Tick::ZERO);
                    p.set_value_at(tick, KV::Scalar((base_op * op_mul).clamp(0.0, 100.0)));
                }
            }
            _ => {
                if let Some(p) = tr.get_mut("position") {
                    p.set_animated(true, Tick::ZERO);
                    p.set_value_at(tick, KV::Vec3([base_pos[0] + dx, base_pos[1] + dy, base_pos[2]]));
                }
            }
        }
    }
}

fn cmd_import_ozml(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "motion.importOzml";
    let (file_name, xml_text) = if let Some(ozml) = str_p(p, "ozml").filter(|v| !v.trim().is_empty()) {
        (str_p(p, "fileName").unwrap_or("Motion7Scene.motn").to_string(), ozml.to_string())
    } else if let Some(b64) = str_p(p, "base64").map(str::trim).filter(|v| !v.is_empty()) {
        let raw = base64_decode(b64);
        if raw.is_empty() {
            return Err(bad(CMD, "invalid or empty base64 payload"));
        }
        let txt = String::from_utf8(raw).map_err(|e| bad(CMD, format!("OZML is not valid UTF-8: {e}")))?;
        (str_p(p, "fileName").unwrap_or("Motion7Scene.motn").to_string(), txt)
    } else if let Some(path) = str_p(p, "path").map(str::trim).filter(|v| !v.is_empty()) {
        let raw = s.services.read_file_bounded(path, MAX_OZML_BYTES).map_err(|e| bad(CMD, format!("{path}: {e}")))?;
        let txt = String::from_utf8(raw).map_err(|e| bad(CMD, format!("{path}: OZML is not valid UTF-8: {e}")))?;
        let fname = Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string());
        (fname, txt)
    } else {
        return Err(bad(CMD, "provide `ozml`, `base64`, or `path`"));
    };

    let doc = parse_motion_ozml(&xml_text).map_err(|e| bad(CMD, e))?;
    let fps = FrameRate::from_f64(doc.frame_rate.clamp(1.0, 240.0));
    let dur_sec = (f64::from(doc.duration_frames.max(1)) / doc.frame_rate.max(1.0)).max(0.1);
    let comp_dur = fps.snap_nearest(Tick::from_seconds_f64(dur_sec)).max(fps.frame_duration());
    let stem = Path::new(&file_name).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Motion 7 Comp".into());

    let (cid, layer_count, rep_cells, pub_count) = s.edit("Import Apple Motion 7 OZML", None, |proj, st| {
        let comp_name = proj.unique_item_name(&stem, |_| false);
        let comp = Comp::new(doc.width.clamp(16, 16_384), doc.height.clamp(16, 16_384), fps, comp_dur);
        let cid = proj.add_item(&comp_name, Label::Lavender, None, ItemKind::Comp(comp.into()));
        let solids_folder = proj.folder_named("Motion Solids").unwrap_or_else(|| proj.add_item("Motion Solids", Label::Lavender, None, ItemKind::Folder));

        let mut created_layers: Vec<LayerId> = Vec::new();
        for ml in &doc.layers {
            let comp_snap = proj.comp(cid).ok_or(EngineError::NoComp)?.clone();
            let sid = proj.add_item(
                &ml.name,
                Label::Cyan,
                Some(solids_folder),
                ItemKind::Solid(Solid {
                    color: [0.18, 0.56, 0.98],
                    width: (comp_snap.width / 3).max(64),
                    height: (comp_snap.height / 4).max(48),
                    pixel_aspect: 1.0,
                }),
            );
            let mut l = build::layer(
                proj,
                &comp_snap,
                &ml.name,
                LayerSource::Solid { item: sid },
                ((comp_snap.width / 3).max(64), (comp_snap.height / 4).max(48)),
                None,
            );
            if let Some(ref txt) = ml.text {
                l.comment = format!("OZML Text: {txt}");
            }
            if let Some(tr) = l.transform_mut() {
                if let Some(pos) = tr.get_mut("position") {
                    let cx = f64::from(comp_snap.width) * 0.5 + ml.position[0];
                    let cy = f64::from(comp_snap.height) * 0.5 - ml.position[1];
                    pos.value = KV::Vec3([cx, cy, ml.position[2]]);
                }
                if let Some(op) = tr.get_mut("opacity") {
                    op.value = KV::Scalar((ml.opacity * 100.0).clamp(0.0, 100.0));
                }
            }
            for beh in &ml.behaviors {
                bake_behavior_into_layer(&mut l, beh, dur_sec, 16);
            }
            let lid = l.id;
            proj.comp_mut(cid).ok_or(EngineError::NoComp)?.layers.push(l);
            created_layers.push(lid);
        }

        let mut total_rep_cells = 0usize;
        for rep in &doc.replicators {
            let comp_snap = proj.comp(cid).ok_or(EngineError::NoComp)?.clone();
            let pts = evaluate_replicator_points(rep, f64::from(comp_snap.width) * 0.5, f64::from(comp_snap.height) * 0.5);
            for (idx, (x, y, ang)) in pts.into_iter().take(64).enumerate() {
                let cell_name = format!("{} Cell {}", rep.name, idx + 1);
                let sid = proj.add_item(
                    &cell_name,
                    Label::Aqua,
                    Some(solids_folder),
                    ItemKind::Solid(Solid { color: [0.25, 0.82, 0.95], width: 48, height: 48, pixel_aspect: 1.0 }),
                );
                let mut l = build::layer(proj, &comp_snap, &cell_name, LayerSource::Solid { item: sid }, (48, 48), None);
                if let Some(tr) = l.transform_mut() {
                    if let Some(pos) = tr.get_mut("position") {
                        pos.value = KV::Vec3([x, y, 0.0]);
                    }
                    if let Some(rot) = tr.get_mut("rotation") {
                        rot.value = KV::Scalar(ang);
                    }
                }
                proj.comp_mut(cid).ok_or(EngineError::NoComp)?.layers.push(l);
                total_rep_cells += 1;
            }
        }

        let mut published = 0usize;
        if !doc.published_params.is_empty() {
            let mut controls = Vec::with_capacity(doc.published_params.len());
            for rp in &doc.published_params {
                let ctl_id = proj.next_id;
                proj.next_id += 1;
                controls.push(EgControl {
                    id: ctl_id,
                    name: rp.name.clone(),
                    kind: EgKind::Comment {
                        text: format!(
                            "FCP Rig `{}` = {:.3} [{:.3}..{:.3}]",
                            rp.target_path, rp.default_value, rp.min_value, rp.max_value
                        ),
                    },
                    as_type: None,
                });
                published += 1;
            }
            if let Some(c) = proj.comp_mut(cid) {
                c.essential = Some(EssentialGraphics { name: comp_name, controls });
            }
        }

        st.project_selection = vec![cid];
        st.selected_layers = created_layers.clone();
        Ok((cid, created_layers.len(), total_rep_cells, published))
    })?;
    s.open_comp(cid);

    Ok(json!({
        "comp": cid.0,
        "ozmlVersion": doc.ozml_version,
        "templateKind": doc.template_kind,
        "layersCreated": layer_count,
        "replicatorCellsCreated": rep_cells,
        "publishedParams": pub_count,
    }))
}

fn cmd_export_ozml(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "motion.exportOzml";
    let cid: ItemId = comp_id(s, p)?;
    let comp = s.project.comp(cid).ok_or(EngineError::NoComp)?;
    let kind = match str_p(p, "templateKind").unwrap_or("project") {
        "fcp_title" | "moti" | "title" => MotionTemplateKind::FinalCutTitleMoti,
        "fcp_transition" | "motr" | "transition" => MotionTemplateKind::FinalCutTransitionMotr,
        "fcp_effect" | "mott" | "effect" => MotionTemplateKind::FinalCutEffectMott,
        _ => MotionTemplateKind::ProjectMotn,
    };
    let fps = comp.frame_rate.as_f64().max(1.0);
    let dur_frames = ((comp.duration.seconds() * fps).round() as u32).max(1);

    let mut layers = Vec::with_capacity(comp.layers.len());
    for l in comp.layers.iter() {
        let mut pos = [0.0, 0.0, 0.0];
        let mut opacity = 1.0;
        if let Some(tr) = l.transform() {
            if let Some(KV::Vec3(v)) = tr.get("position").map(|pr| &pr.value) {
                pos = [v[0] - f64::from(comp.width) * 0.5, f64::from(comp.height) * 0.5 - v[1], v[2]];
            }
            if let Some(KV::Scalar(v)) = tr.get("opacity").map(|pr| &pr.value) {
                opacity = (*v / 100.0).clamp(0.0, 1.0);
            }
        }
        let text = l.comment.strip_prefix("OZML Text: ").map(str::to_string);
        let mut behaviors = Vec::new();
        if l.transform().and_then(|tr| tr.get("position")).is_some_and(|pr| pr.is_animated()) {
            behaviors.push(MotionBehavior {
                name: "Keyframe Motion".into(),
                kind: "oscillate".into(),
                amplitude: 24.0,
                speed_hz: 1.0,
            });
        }
        layers.push(MotionLayer {
            id: l.id.0 as u32,
            name: l.name.clone(),
            kind: if text.is_some() { "text".into() } else { "layer".into() },
            text,
            position: pos,
            opacity,
            behaviors,
        });
    }

    let mut published_params = Vec::new();
    if let Some(ref eg) = comp.essential {
        for ctl in &eg.controls {
            published_params.push(PublishedRigParam {
                name: ctl.name.clone(),
                target_path: format!("essential.{}", ctl.id),
                default_value: 0.5,
                min_value: 0.0,
                max_value: 1.0,
            });
        }
    }

    let doc = MotionOzmlDocument {
        ozml_version: "7.0".into(),
        template_kind: kind,
        width: comp.width,
        height: comp.height,
        frame_rate: fps,
        duration_frames: dur_frames,
        layers,
        replicators: Vec::new(),
        published_params,
    };
    let ozml_xml = encode_motion_ozml(&doc);
    let out_path = str_p(p, "outPath").map(str::to_string);
    if let Some(ref path) = out_path {
        s.services.write_file(path, ozml_xml.as_bytes()).map_err(|e| bad(CMD, format!("{path}: {e}")))?;
    }

    Ok(json!({
        "comp": cid.0,
        "ozmlVersion": "7.0",
        "templateKind": kind,
        "layerCount": doc.layers.len(),
        "publishedParamCount": doc.published_params.len(),
        "ozml": ozml_xml,
        "base64": base64_encode(ozml_xml.as_bytes()),
        "outPath": out_path,
    }))
}

fn cmd_apply_behavior(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "motion.applyBehavior";
    let (cid, lid) = if p.get("layer").is_some() {
        layer_p(s, p, CMD)?
    } else {
        let cid = comp_id(s, p)?;
        let lid = s
            .state
            .selected_layers
            .first()
            .copied()
            .or_else(|| s.project.comp(cid).and_then(|c| c.layers.first().map(|l| l.id)))
            .ok_or_else(|| bad(CMD, "active composition has no layers"))?;
        (cid, lid)
    };
    let kind = str_p(p, "kind").unwrap_or("spring").to_string();
    if !matches!(kind.to_ascii_lowercase().as_str(), "oscillate" | "spin" | "throw" | "spring" | "fade_in_fade_out") {
        return Err(bad(CMD, format!("unknown Motion 7 behavior `{kind}`: expected oscillate, spin, throw, spring, or fade_in_fade_out")));
    }
    let amplitude = f_p(p, "amplitude").unwrap_or(120.0);
    let speed_hz = f_p(p, "speedHz").unwrap_or(1.5).clamp(0.05, 30.0);
    let samples = (p.get("sampleCount").and_then(Value::as_u64).unwrap_or(20) as usize).clamp(2, 240);
    let dur_sec = s.project.comp(cid).map(|c| c.duration.seconds().max(0.2)).unwrap_or(5.0);
    let behavior = MotionBehavior { name: format!("Motion {kind}"), kind: kind.clone(), amplitude, speed_hz };

    s.edit("Apply Motion 7 Behavior", None, |proj, _| {
        let c = proj.comp_mut(cid).ok_or(EngineError::NoComp)?;
        let l = c.layers.iter_mut().find(|l| l.id == lid).ok_or_else(|| bad(CMD, "layer not found"))?;
        bake_behavior_into_layer(l, &behavior, dur_sec, samples);
        Ok(())
    })?;

    Ok(json!({
        "comp": cid.0,
        "layer": lid.0,
        "behaviorKind": kind,
        "amplitude": amplitude,
        "speedHz": speed_hz,
        "keyframesBaked": samples + 1,
    }))
}

fn cmd_build_replicator(s: &mut Session, p: &Value) -> Result<Value> {
    let cid = comp_id(s, p)?;
    let name = str_p(p, "name").unwrap_or("Motion Replicator").to_string();
    let shape = str_p(p, "shape").unwrap_or("circle").to_string();
    let columns = (p.get("columns").and_then(Value::as_u64).unwrap_or(4).clamp(1, 16)) as u32;
    let rows = (p.get("rows").and_then(Value::as_u64).unwrap_or(3).clamp(1, 16)) as u32;
    let radius = f_p(p, "radius").unwrap_or(220.0).clamp(16.0, 4096.0);
    let angle_step_deg = f_p(p, "angleStepDeg").unwrap_or(15.0);

    let rep = MotionReplicator { name: name.clone(), shape: shape.clone(), columns, rows, radius, angle_step_deg };
    let created_ids = s.edit("Build Motion 7 Replicator", None, |proj, st| {
        let comp_snap = proj.comp(cid).ok_or(EngineError::NoComp)?.clone();
        let pts = evaluate_replicator_points(&rep, f64::from(comp_snap.width) * 0.5, f64::from(comp_snap.height) * 0.5);
        let folder = proj.folder_named("Motion Replicators").unwrap_or_else(|| proj.add_item("Motion Replicators", Label::Aqua, None, ItemKind::Folder));
        let mut ids = Vec::with_capacity(pts.len());
        for (idx, (x, y, ang)) in pts.into_iter().take(64).enumerate() {
            let cell_name = format!("{name} Cell {}", idx + 1);
            let sid = proj.add_item(
                &cell_name,
                Label::Aqua,
                Some(folder),
                ItemKind::Solid(Solid { color: [0.22, 0.78, 1.0], width: 56, height: 56, pixel_aspect: 1.0 }),
            );
            let mut l = build::layer(proj, &comp_snap, &cell_name, LayerSource::Solid { item: sid }, (56, 56), None);
            if let Some(tr) = l.transform_mut() {
                if let Some(pos) = tr.get_mut("position") {
                    pos.value = KV::Vec3([x, y, 0.0]);
                }
                if let Some(rot) = tr.get_mut("rotation") {
                    rot.value = KV::Scalar(ang);
                }
            }
            let lid = l.id;
            proj.comp_mut(cid).ok_or(EngineError::NoComp)?.layers.insert(0, l);
            ids.push(lid);
        }
        st.selected_layers = ids.clone();
        Ok(ids)
    })?;

    Ok(json!({
        "comp": cid.0,
        "replicatorName": name,
        "shape": shape,
        "cellCount": created_ids.len(),
        "layers": created_ids.iter().map(|i| i.0).collect::<Vec<_>>(),
    }))
}

fn cmd_publish_rig_param(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "motion.publishRigParam";
    let cid = comp_id(s, p)?;
    let name = str_p(p, "name").ok_or_else(|| bad(CMD, "missing `name`"))?.to_string();
    let target_path = str_p(p, "targetPath").unwrap_or("rig.slider").to_string();
    let def_val = f_p(p, "defaultValue").unwrap_or(50.0);
    let min_val = f_p(p, "minValue").unwrap_or(0.0);
    let max_val = f_p(p, "maxValue").unwrap_or(100.0);

    let (ctl_id, total) = s.edit("Publish Motion 7 Rig Parameter", None, |proj, st| {
        st.essential_primary.get_or_insert(cid);
        let ctl_id = proj.next_id;
        proj.next_id += 1;
        let comp_title = proj.item(cid).map(|i| i.name.clone()).unwrap_or_else(|| "Motion Template".into());
        let c = proj.comp_mut(cid).ok_or(EngineError::NoComp)?;
        let eg = c.essential.get_or_insert_with(|| EssentialGraphics { name: comp_title, controls: Vec::new() });
        eg.controls.push(EgControl {
            id: ctl_id,
            name: name.clone(),
            kind: EgKind::Comment {
                text: format!("FCP Rig `{target_path}` = {def_val:.3} [{min_val:.3}..{max_val:.3}]"),
            },
            as_type: None,
        });
        Ok((ctl_id, eg.controls.len()))
    })?;

    Ok(json!({
        "comp": cid.0,
        "controlId": ctl_id,
        "name": name,
        "targetPath": target_path,
        "publishedCount": total,
    }))
}

fn synthesize_sample_fxplug_arm64(sample_name: &str) -> Vec<u8> {
    use craft_apple_formats::{PlistValue, encode_bplist00};

    // Minimal AArch64 Mach-O 64 bundle exporting `_FxRenderRgba8` that inverts RGB and keeps Alpha!
    let insns: &[u32] = &[
        0x1B03_7C45, // mul w5, w2, w3
        0x7100_00BF, // subs wzr, w5, #0
        0x5400_01C9, // b.ls -> 16
        0x3940_0007, // ldrb w7, [x0, #0]
        0x2A27_03E7, // mvn w7, w7
        0x3900_0007, // strb w7, [x0, #0]
        0x3940_0407, // ldrb w7, [x0, #1]
        0x2A27_03E7, // mvn w7, w7
        0x3900_0407, // strb w7, [x0, #1]
        0x3940_0807, // ldrb w7, [x0, #2]
        0x2A27_03E7, // mvn w7, w7
        0x3900_0807, // strb w7, [x0, #2]
        0x9100_1000, // add x0, x0, #4
        0x5100_10A5, // sub w5, w5, #4
        0xD503_201F, // nop
        0x17FF_FFF2, // b -> 1
        0xD280_0000, // mov x0, #0
        0xD65F_03C0, // ret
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
    mo[sec + 40..sec + 48].copy_from_slice(&((insns.len() * 4) as u64).to_le_bytes());
    mo[sec + 48..sec + 52].copy_from_slice(&0x0400u32.to_le_bytes());
    let sym_lc = lc + 152;
    mo[sym_lc..sym_lc + 4].copy_from_slice(&0x02u32.to_le_bytes());
    mo[sym_lc + 4..sym_lc + 8].copy_from_slice(&24u32.to_le_bytes());
    mo[sym_lc + 8..sym_lc + 12].copy_from_slice(&0x0800u32.to_le_bytes());
    mo[sym_lc + 12..sym_lc + 16].copy_from_slice(&1u32.to_le_bytes());
    mo[sym_lc + 16..sym_lc + 20].copy_from_slice(&0x0820u32.to_le_bytes());
    mo[sym_lc + 20..sym_lc + 24].copy_from_slice(&0x0100u32.to_le_bytes());
    for (i, &insn) in insns.iter().enumerate() {
        let o = 0x0400 + i * 4;
        mo[o..o + 4].copy_from_slice(&insn.to_le_bytes());
    }
    let sym = b"_FxRenderRgba8";
    mo[0x0821..0x0821 + sym.len()].copy_from_slice(sym);
    mo[0x0800..0x0804].copy_from_slice(&1u32.to_le_bytes());
    mo[0x0804] = 0x0F;
    mo[0x0805] = 1;
    mo[0x0808..0x0810].copy_from_slice(&0x0000_0001_0000_0400u64.to_le_bytes());

    let mut ext = BTreeMap::new();
    ext.insert("NSExtensionPointIdentifier".into(), PlistValue::String("com.apple.fxplug".into()));
    let mut plist = BTreeMap::new();
    plist.insert("CFBundleIdentifier".into(), PlistValue::String("com.apple.motion.fxplug.Sample".into()));
    plist.insert("CFBundleDisplayName".into(), PlistValue::String(sample_name.to_string()));
    plist.insert("NSExtension".into(), PlistValue::Dict(ext));
    let bplist = encode_bplist00(&PlistValue::Dict(plist));
    craft_native_plugin_host::pack_portable_plugin_bundle("OpticalGlow.fxplug", &mo, &[], &[bplist])
}

fn cmd_inspect_fxplug(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "motion.inspectFxPlug";
    let (file_name, bytes) = if let Some(b64) = str_p(p, "base64").map(str::trim).filter(|v| !v.is_empty()) {
        let raw = base64_decode(b64);
        if raw.is_empty() {
            return Err(bad(CMD, "invalid or empty base64 payload"));
        }
        (str_p(p, "fileName").unwrap_or("Plugin.fxplug.craftpkg").to_string(), raw)
    } else if let Some(sample) = str_p(p, "sample").map(str::trim).filter(|v| !v.is_empty()) {
        (format!("{sample}.fxplug.craftpkg"), synthesize_sample_fxplug_arm64(sample))
    } else if let Some(path) = str_p(p, "path").map(str::trim).filter(|v| !v.is_empty()) {
        let raw = s.services.read_file_bounded(path, MAX_OZML_BYTES).map_err(|e| bad(CMD, format!("{path}: {e}")))?;
        (path.to_string(), raw)
    } else {
        return Err(bad(CMD, "provide `path`, `base64`, or `sample`"));
    };

    let desc = inspect_plugin_binary(&bytes, Some(&file_name)).map_err(|e| bad(CMD, e.to_string()))?;
    let host = VideoExtDllHost::from_bytes(bytes, Some(&file_name), Limits::default()).map_err(|e| bad(CMD, e.to_string()))?;
    let probe_in = RgbaFrame::new(1, 1, vec![[0.2, 0.4, 0.8, 1.0]]).map_err(|e| bad(CMD, e.to_string()))?;
    let probe_out = host.render_filter(None, &probe_in, 0, &BTreeMap::new()).map_err(|e| bad(CMD, e.to_string()))?;

    Ok(json!({
        "pluginFormat": desc.plugin_format,
        "binaryFormat": desc.binary_format,
        "arch": desc.arch,
        "guestOs": desc.guest_os,
        "identifier": host.summary().identifier,
        "filters": host.summary().registered_filters,
        "probeOutRgba": probe_out.pixels[0],
        "wxZeroJit": true,
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn apple_motion7_ozml_behaviors_replicators_rig_params_and_fxplug4_work() {
        let mut s = Session::default();

        // 1. Build a Motion 7 `.moti` Final Cut Title OZML with Spring behavior, Circle replicator & published rig slider
        let doc = MotionOzmlDocument {
            ozml_version: "7.0".into(),
            template_kind: MotionTemplateKind::FinalCutTitleMoti,
            width: 1920,
            height: 1080,
            frame_rate: 60.0,
            duration_frames: 180,
            layers: vec![MotionLayer {
                id: 1,
                name: "Hero Title".into(),
                kind: "text".into(),
                text: Some("Apple Creator Studio".into()),
                position: [0.0, 80.0, 0.0],
                opacity: 1.0,
                behaviors: vec![MotionBehavior {
                    name: "Title Spring".into(),
                    kind: "spring".into(),
                    amplitude: 140.0,
                    speed_hz: 2.0,
                }],
            }],
            replicators: vec![MotionReplicator {
                name: "Orbit Dots".into(),
                shape: "circle".into(),
                columns: 6,
                rows: 1,
                radius: 260.0,
                angle_step_deg: 60.0,
            }],
            published_params: vec![PublishedRigParam {
                name: "Glow Intensity".into(),
                target_path: "fx.glow.intensity".into(),
                default_value: 0.75,
                min_value: 0.0,
                max_value: 2.0,
            }],
        };
        let ozml = encode_motion_ozml(&doc);
        let imp = s
            .execute("motion.importOzml", json!({ "ozml": ozml, "fileName": "HeroTitle.moti" }))
            .unwrap();
        assert_eq!(imp["layersCreated"], 1);
        assert_eq!(imp["replicatorCellsCreated"], 6);
        assert_eq!(imp["publishedParams"], 1);

        // 2. Apply procedural Spin behavior, build Spiral replicator, and publish another Rig parameter
        let beh = s
            .execute("motion.applyBehavior", json!({ "kind": "spin", "amplitude": 90.0, "speedHz": 1.0, "sampleCount": 10 }))
            .unwrap();
        assert_eq!(beh["keyframesBaked"], 11);

        let rep = s
            .execute("motion.buildReplicator", json!({ "name": "Spiral Burst", "shape": "spiral", "columns": 4, "rows": 2, "radius": 180.0 }))
            .unwrap();
        assert_eq!(rep["cellCount"], 8);

        let rig = s
            .execute("motion.publishRigParam", json!({ "name": "Spring Tension", "targetPath": "rig.tension", "defaultValue": 0.6 }))
            .unwrap();
        assert_eq!(rig["publishedCount"], 2);

        // 3. Export active composition back to Apple Motion 7 `<ozml>` `.moti`
        let exp = s
            .execute("motion.exportOzml", json!({ "templateKind": "fcp_title" }))
            .unwrap();
        assert_eq!(exp["ozmlVersion"], "7.0");
        assert!(exp["ozml"].as_str().unwrap().contains("<ozml version=\"7.0\""));

        // 4. Inspect & Zero-JIT W^X execute ARM64 Mach-O 64 Apple FxPlug4 (`.fxplug`)
        let fx = s
            .execute("motion.inspectFxPlug", json!({ "sample": "OpticalInvert" }))
            .unwrap();
        assert_eq!(fx["pluginFormat"], "apple_fx_plug");
        assert_eq!(fx["wxZeroJit"], true);
        let out_rgba = fx["probeOutRgba"].as_array().unwrap();
        assert!((out_rgba[0].as_f64().unwrap() - 0.8).abs() < 0.03);
    }
}
