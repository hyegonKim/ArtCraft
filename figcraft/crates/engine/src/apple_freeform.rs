//! Apple Freeform (`.freeform`) infinite collaborative canvas import/export for FigCraft boards:
//! - `freeform.importBoard`: Reads an Apple Freeform `.freeform` bundle (`Metadata/BoardInfo.plist`
//!   `bplist00` + `Board/canvas.json`), creates or reuses a FigCraft `FileKind::Board`, places
//!   sticky notes (`board.sticky`) and vector shapes (`board.shape`), and wires smart curved/elbow/
//!   straight connectors (`board.connector`) between mapped node IDs.
//! - `freeform.exportBoard`: Serializes the active FigCraft board's sticky notes, shapes, frames,
//!   and connectors into an Apple Freeform `.freeform` bundle.

use std::collections::HashMap;

use craft_apple_formats::{
    FreeformBoard, FreeformConnector, FreeformItem, base64_decode, base64_encode,
    encode_freeform_board, parse_freeform_board,
};
use figcraft_doc::{BoardItem, End, FileKind, NodeKind, Routing};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::params::{boolean, string};
use crate::{Result, Session, bad, board, file_access, spec};

const MAX_FREEFORM_BYTES: usize = 64 * 1024 * 1024;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "freeform.importBoard",
            "Import Apple Freeform Board (.freeform)",
            "{path?, base64?, data?, createNewBoard?}",
            true,
            import_freeform_board
        ),
        spec!(
            "freeform.exportBoard",
            "Export Apple Freeform Board (.freeform)",
            "{outPath?, title?, showDotGrid?}",
            false,
            export_freeform_board
        ),
    ]
}

fn import_freeform_board(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "freeform.importBoard";
    let b64 = string(p, "base64").or_else(|| string(p, "data"));
    let path = string(p, "path");
    let raw = if let Some(enc) = b64.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        let bytes = base64_decode(enc);
        if bytes.is_empty() {
            return Err(bad(CMD, "`base64` decoded to 0 bytes"));
        }
        bytes
    } else if let Some(path_str) = path.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        file_access::read_capped(std::path::Path::new(path_str), MAX_FREEFORM_BYTES as u64)?
    } else {
        return Err(bad(CMD, "provide `path` or `base64` for Apple Freeform `.freeform` bundle"));
    };
    if raw.len() > MAX_FREEFORM_BYTES {
        return Err(bad(CMD, "`.freeform` bundle exceeds 64 MiB limit"));
    }

    let parsed = parse_freeform_board(&raw).map_err(|e| bad(CMD, e))?;
    let need_new = boolean(p, "createNewBoard")
        .unwrap_or_else(|| s.doc().map_or(true, |d| d.kind != FileKind::Board));
    if need_new {
        let _ = s.execute("file.newBoard", &json!({}))?;
    }

    let mut id_map: HashMap<String, u64> = HashMap::new();
    let mut items_created = 0usize;

    for item in &parsed.items {
        let color = if item.fill_hex.trim().is_empty() {
            "#FFD60A"
        } else {
            item.fill_hex.trim()
        };
        let created = if item.kind.eq_ignore_ascii_case("sticky_note")
            || item.kind.eq_ignore_ascii_case("sticky")
        {
            s.execute(
                "board.sticky",
                &json!({
                    "x": item.x,
                    "y": item.y,
                    "text": item.text,
                    "color": color,
                }),
            )?
        } else {
            let shape_kind = match item.kind.trim().to_ascii_lowercase().as_str() {
                "ellipse" | "circle" => "ellipse",
                "diamond" => "diamond",
                _ => "roundedRectangle",
            };
            s.execute(
                "board.shape",
                &json!({
                    "shape": shape_kind,
                    "x": item.x,
                    "y": item.y,
                    "width": item.width.max(120.0),
                    "height": item.height.max(80.0),
                    "text": item.text,
                    "color": color,
                }),
            )?
        };
        if let Some(nid) = created.get("id").and_then(Value::as_u64) {
            id_map.insert(item.id.clone(), nid);
            items_created += 1;
        }
    }

    let mut connectors_created = 0usize;
    for conn in &parsed.connectors {
        if let (Some(&from_nid), Some(&to_nid)) =
            (id_map.get(&conn.from_id), id_map.get(&conn.to_id))
        {
            let style = match conn.style.trim().to_ascii_lowercase().as_str() {
                "straight" => "straight",
                "orthogonal" | "elbow" => "elbow",
                _ => "curved",
            };
            let _ = s.execute(
                "board.connector",
                &json!({
                    "from": from_nid,
                    "to": to_nid,
                    "style": style,
                }),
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

fn color_to_hex(r: f32, g: f32, b: f32) -> String {
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02X}{:02X}{:02X}", to_u8(r), to_u8(g), to_u8(b))
}

fn export_freeform_board(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "freeform.exportBoard";
    let page_id = s.page()?;
    let doc = s.doc()?;
    let title = string(p, "title")
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Freeform Board".into());
    let show_dot_grid = boolean(p, "showDotGrid").unwrap_or(true);

    let mut items = Vec::new();
    let mut connectors = Vec::new();

    if let Some(page_node) = doc.node(page_id) {
        for &child_id in &page_node.children {
            let Some(node) = doc.node(child_id) else { continue };
            if !node.visible {
                continue;
            }
            if let Some(BoardItem::Connector(ref c)) = node.board {
                let from_id = match c.from {
                    End::Node { node: nid, .. } => format!("node_{}", nid.0),
                    End::Point { .. } => continue,
                };
                let to_id = match c.to {
                    End::Node { node: nid, .. } => format!("node_{}", nid.0),
                    End::Point { .. } => continue,
                };
                let style = match c.routing {
                    Routing::Straight => "straight",
                    Routing::Elbow => "orthogonal",
                    Routing::Curved => "curved",
                };
                connectors.push(FreeformConnector {
                    id: format!("conn_{}", child_id.0),
                    from_id,
                    to_id,
                    style: style.into(),
                });
                continue;
            }
            if matches!(node.board, Some(BoardItem::Label { .. })) {
                continue;
            }

            let bounds = doc
                .world_bounds(child_id)
                .unwrap_or_else(|| figcraft_geom::Rect::new(0.0, 0.0, 200.0, 160.0));
            let fill_hex = node
                .fills
                .first()
                .and_then(|f| match f.kind {
                    figcraft_color::PaintKind::Solid { color: c } => {
                        Some(color_to_hex(c.r, c.g, c.b))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| "#FFD60A".into());

            let kind = match node.board {
                Some(BoardItem::Sticky { .. }) => "sticky_note",
                Some(BoardItem::Shape { .. }) => "shape",
                _ => "shape",
            };
            let text = board::text_of(doc, child_id)
                .and_then(|tid| doc.node(tid))
                .and_then(|tn| match &tn.kind {
                    NodeKind::Text(td) => Some(td.characters.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| node.name.clone());

            items.push(FreeformItem {
                id: format!("node_{}", child_id.0),
                kind: kind.into(),
                text,
                x: bounds.x0,
                y: bounds.y0,
                width: bounds.width().max(40.0),
                height: bounds.height().max(40.0),
                fill_hex,
            });
        }
    }

    let board_doc = FreeformBoard {
        title: title.clone(),
        show_dot_grid,
        items,
        connectors,
    };
    let bytes = encode_freeform_board(&board_doc).map_err(|e| bad(CMD, e))?;

    if let Some(out_path) = string(p, "outPath").filter(|v| !v.trim().is_empty()) {
        file_access::write(std::path::Path::new(&out_path), &bytes)?;
    }

    Ok(json!({
        "title": title,
        "showDotGrid": show_dot_grid,
        "itemCount": board_doc.items.len(),
        "connectorCount": board_doc.connectors.len(),
        "byteLen": bytes.len(),
        "base64": base64_encode(&bytes),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_freeform_board_sticky_notes_shapes_and_connectors_roundtrip_in_figcraft() {
        let mut s = Session::new();
        let seed = FreeformBoard {
            title: "Creator Studio Architecture".into(),
            show_dot_grid: true,
            items: vec![
                FreeformItem {
                    id: "n1".into(),
                    kind: "sticky_note".into(),
                    text: "Final Cut Pro 13".into(),
                    x: 80.0,
                    y: 100.0,
                    width: 200.0,
                    height: 200.0,
                    fill_hex: "#FFD60A".into(),
                },
                FreeformItem {
                    id: "n2".into(),
                    kind: "shape".into(),
                    text: "Motion 7 Rig".into(),
                    x: 380.0,
                    y: 120.0,
                    width: 220.0,
                    height: 140.0,
                    fill_hex: "#64D2FF".into(),
                },
            ],
            connectors: vec![FreeformConnector {
                id: "c1".into(),
                from_id: "n1".into(),
                to_id: "n2".into(),
                style: "curved".into(),
            }],
        };
        let bytes = encode_freeform_board(&seed).expect("encode .freeform");

        let imp = s
            .execute(
                "freeform.importBoard",
                &json!({ "base64": base64_encode(&bytes), "createNewBoard": true }),
            )
            .expect("freeform.importBoard");
        assert_eq!(imp["itemsCreated"], 2);
        assert_eq!(imp["connectorsCreated"], 1);

        let exp = s
            .execute(
                "freeform.exportBoard",
                &json!({ "title": "Creator Studio Architecture", "showDotGrid": true }),
            )
            .expect("freeform.exportBoard");
        assert_eq!(exp["itemCount"], 2);
        assert_eq!(exp["connectorCount"], 1);
        assert!(exp["byteLen"].as_u64().unwrap() > 100);
    }
}
