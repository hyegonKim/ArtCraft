//! Apple Freeform (`.freeform`) infinite vector whiteboard import/export for VectorCraft:
//! - `freeform.importBoard`: Imports an Apple Freeform `.freeform` bundle (`Metadata/BoardInfo.plist`
//!   + `Board/canvas.json`) onto the active VectorCraft artboard as rounded-rect sticky cards,
//!   vector shapes, text labels (`text.create`), and connector paths (`shape.line` / `path.create`).
//! - `freeform.exportBoard`: Exports the active VectorCraft document's artboard objects into an
//!   Apple Freeform `.freeform` bundle.

use std::collections::HashMap;

use craft_apple_formats::{
    FreeformBoard, FreeformConnector, FreeformItem, base64_decode, base64_encode,
    encode_freeform_board, parse_freeform_board,
};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use super::{CommandSpec, Result, Session, always, bad, bool_or, cmd, has_doc, str_param};

const MAX_FREEFORM_BYTES: usize = 64 * 1024 * 1024;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "freeform.importBoard",
            "Import Apple Freeform Board (.freeform)…",
            ["File"],
            None,
            "{path?: string, base64?: string, data?: string, createNewDoc?: bool} → {title, itemsCreated, connectorsCreated}",
            always,
            import_freeform_board
        ),
        cmd!(
            query "freeform.exportBoard",
            "Export Apple Freeform Board (.freeform)…",
            ["File", "Export"],
            None,
            "{outPath?: string, title?: string, showDotGrid?: bool} → {title, itemCount, connectorCount, byteLen, base64}",
            has_doc,
            export_freeform_board
        ),
    ]
}

fn import_freeform_board(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "freeform.importBoard";
    let raw = if let Some(b64) = str_param(p, "base64")
        .or_else(|| str_param(p, "data"))
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let decoded = base64_decode(b64);
        if decoded.is_empty() {
            return Err(bad(CMD, "`base64` decoded to 0 bytes"));
        }
        decoded
    } else if let Some(path) = str_param(p, "path").map(str::trim).filter(|v| !v.is_empty()) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::fs::read(path).map_err(|e| bad(CMD, format!("{path}: {e}")))?
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = path;
            return Err(bad(CMD, "`base64` is required on wasm32"));
        }
    } else {
        return Err(bad(CMD, "provide `path` or `base64` for Apple Freeform `.freeform` bundle"));
    };
    if raw.len() > MAX_FREEFORM_BYTES {
        return Err(bad(CMD, "`.freeform` bundle exceeds 64 MiB limit"));
    }

    let parsed = parse_freeform_board(&raw).map_err(|e| bad(CMD, e))?;
    let need_doc = bool_or(p, "createNewDoc", s.active().is_none());
    if need_doc {
        let _ = s.execute("file.new", &json!({ "width": 1600.0, "height": 1000.0 }))?;
    }

    let mut centers: HashMap<String, (f64, f64)> = HashMap::new();
    let mut items_created = 0usize;

    for item in &parsed.items {
        let w = item.width.max(80.0);
        let h = item.height.max(60.0);
        if !item.fill_hex.trim().is_empty() {
            let _ = s.execute("paint.setFill", &json!({ "color": item.fill_hex.trim() }));
        }
        if item.kind.eq_ignore_ascii_case("ellipse") || item.kind.eq_ignore_ascii_case("circle") {
            let _ = s.execute(
                "shape.ellipse",
                &json!({ "x": item.x, "y": item.y, "width": w, "height": h }),
            )?;
        } else {
            let radius = if item.kind.contains("sticky") { 10.0 } else { 14.0 };
            let _ = s.execute(
                "shape.rectangle",
                &json!({ "x": item.x, "y": item.y, "width": w, "height": h, "radius": radius }),
            )?;
        }
        if !item.text.trim().is_empty() {
            let _ = s.execute(
                "text.create",
                &json!({
                    "x": item.x + 16.0,
                    "y": item.y + 28.0,
                    "text": item.text,
                    "size": 14.0,
                }),
            )?;
        }
        centers.insert(item.id.clone(), (item.x + w * 0.5, item.y + h * 0.5));
        items_created += 1;
    }

    let mut connectors_created = 0usize;
    for conn in &parsed.connectors {
        if let (Some(&(x1, y1)), Some(&(x2, y2))) = (centers.get(&conn.from_id), centers.get(&conn.to_id)) {
            let _ = s.execute(
                "shape.line",
                &json!({ "x1": x1, "y1": y1, "x2": x2, "y2": y2 }),
            )?;
            connectors_created += 1;
        }
    }

    Ok(json!({
        "title": parsed.title,
        "showDotGrid": parsed.show_dot_grid,
        "itemsCreated": items_created,
        "connectorsCreated": connectors_created,
    }))
}

fn collect_freeform_items(node: &vectorcraft_doc::Node, items: &mut Vec<FreeformItem>) {
    if !node.visible {
        return;
    }
    match &node.kind {
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. } => {
            for child in children {
                collect_freeform_items(child, items);
            }
        }
        NodeKind::Path { path, .. } => {
            let Some(b) = path.bounds() else {
                return;
            };
            if b.width() <= 0.5 && b.height() <= 0.5 {
                return;
            }
            items.push(FreeformItem {
                id: format!("vec_{}", node.id.0),
                kind: "shape".into(),
                text: node.name.clone().unwrap_or_default(),
                x: b.x0,
                y: b.y0,
                width: b.width().max(24.0),
                height: b.height().max(24.0),
                fill_hex: "#64D2FF".into(),
            });
        }
        NodeKind::Text(txt_obj) => {
            let origin = txt_obj.xf * vectorcraft_geom::Point::ZERO;
            let text: String = txt_obj.runs.iter().map(|r| r.text.as_str()).collect();
            items.push(FreeformItem {
                id: format!("txt_{}", node.id.0),
                kind: "sticky_note".into(),
                text,
                x: origin.x,
                y: origin.y,
                width: 200.0,
                height: 120.0,
                fill_hex: "#FFD60A".into(),
            });
        }
        _ => {}
    }
}

fn export_freeform_board(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "freeform.exportBoard";
    let st = s.active().ok_or(crate::EngineError::NoDocument)?;
    let title = str_param(p, "title")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .or_else(|| (!st.doc.title.trim().is_empty()).then(|| st.doc.title.clone()))
        .unwrap_or_else(|| "Freeform Artboard".into());
    let show_dot_grid = bool_or(p, "showDotGrid", true);

    let mut items = Vec::new();
    let connectors: Vec<FreeformConnector> = Vec::new();

    for layer in &st.doc.layers {
        collect_freeform_items(layer, &mut items);
    }

    let board = FreeformBoard {
        title: title.clone(),
        show_dot_grid,
        items,
        connectors,
    };
    let bytes = encode_freeform_board(&board).map_err(|e| bad(CMD, e))?;

    #[cfg(not(target_arch = "wasm32"))]
    if let Some(out_path) = str_param(p, "outPath").map(str::trim).filter(|v| !v.is_empty()) {
        std::fs::write(out_path, &bytes).map_err(|e| bad(CMD, format!("{out_path}: {e}")))?;
    }

    Ok(json!({
        "title": title,
        "itemCount": board.items.len(),
        "connectorCount": board.connectors.len(),
        "byteLen": bytes.len(),
        "base64": base64_encode(&bytes),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_freeform_board_roundtrips_through_vectorcraft_artboard() {
        let mut s = Session::new();
        let seed = FreeformBoard {
            title: "Vector Freeform Diagram".into(),
            show_dot_grid: true,
            items: vec![
                FreeformItem {
                    id: "a".into(),
                    kind: "sticky_note".into(),
                    text: "AudioUnit AUv3".into(),
                    x: 100.0,
                    y: 100.0,
                    width: 180.0,
                    height: 140.0,
                    fill_hex: "#FFD60A".into(),
                },
                FreeformItem {
                    id: "b".into(),
                    kind: "shape".into(),
                    text: "FxPlug 4 Host".into(),
                    x: 420.0,
                    y: 100.0,
                    width: 180.0,
                    height: 140.0,
                    fill_hex: "#30D158".into(),
                },
            ],
            connectors: vec![FreeformConnector {
                id: "c1".into(),
                from_id: "a".into(),
                to_id: "b".into(),
                style: "straight".into(),
            }],
        };
        let bytes = encode_freeform_board(&seed).expect("encode .freeform");

        let imp = s
            .execute(
                "freeform.importBoard",
                &json!({ "base64": base64_encode(&bytes), "createNewDoc": true }),
            )
            .expect("freeform.importBoard");
        assert_eq!(imp["itemsCreated"], 2);
        assert_eq!(imp["connectorsCreated"], 1);

        let exp = s
            .execute("freeform.exportBoard", &json!({ "title": "Vector Freeform Diagram" }))
            .expect("freeform.exportBoard");
        assert!(exp["itemCount"].as_u64().unwrap() >= 3);
        assert!(exp["byteLen"].as_u64().unwrap() > 100);
    }
}
