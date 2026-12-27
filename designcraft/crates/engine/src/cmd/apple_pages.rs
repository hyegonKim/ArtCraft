//! Apple Pages 16 (Page-Layout Mode) clean-room workflows for DesignCraft:
//! - `pages.importLayoutBundle`: Imports an Apple Pages 16 `.pages` (PKZIP + Snappy `.iwa` +
//!   Protobuf) bundle onto DesignCraft spreads as positioned editorial headline and body text frames.
//! - `pages.exportLayoutBundle`: Packages the active DesignCraft layout document's stories and
//!   spread objects into an Apple Pages 16 `.pages` bundle (complementing `designcraft-epub`
//!   fixed-layout & reflowable EPUB 3 export).

use craft_apple_formats::{
    IWorkAppKind, IWorkDocument, KeynoteObject, KeynoteSlide, base64_decode, base64_encode,
    encode_iwork_bundle, parse_iwork_bundle,
};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, has_doc, str_param};
use crate::{EngineError, Result, Session};

const MAX_PAGES_LAYOUT_BYTES: usize = 128 * 1024 * 1024;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "pages.importLayoutBundle",
            "Import Apple Pages Layout (.pages)…",
            ["File"],
            None,
            "{path?: string, base64?: string, data?: string, createNewDoc?: bool} → {title, version, framesPlaced, iwaArchiveCount}",
            always,
            import_layout_bundle
        ),
        cmd!(
            query "pages.exportLayoutBundle",
            "Export Apple Pages Layout (.pages)…",
            ["File", "Export"],
            None,
            "{outPath?: string, title?: string} → {title, version, spreadCount, storyCount, byteLen, base64}",
            has_doc,
            export_layout_bundle
        ),
    ]
}

fn import_layout_bundle(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "pages.importLayoutBundle";
    let raw = if let Some(b64) = str_param(p, "base64")
        .or_else(|| str_param(p, "data"))
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let decoded = base64_decode(b64);
        if decoded.is_empty() {
            return Err(bad(CMD, "invalid or empty base64 in `base64`/`data`"));
        }
        decoded
    } else if let Some(path) = str_param(p, "path").map(str::trim).filter(|v| !v.is_empty()) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::fs::read(path).map_err(|e| EngineError::Other(format!("{path}: {e}")))?
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = path;
            return Err(bad(CMD, "`base64` is required on wasm32"));
        }
    } else {
        return Err(bad(CMD, "provide `path`, `base64`, or `data` for Apple Pages `.pages` layout bundle"));
    };
    if raw.len() > MAX_PAGES_LAYOUT_BYTES {
        return Err(bad(CMD, "`.pages` layout bundle exceeds 128 MiB limit"));
    }

    let parsed = parse_iwork_bundle(&raw, Some(IWorkAppKind::Pages)).map_err(|e| bad(CMD, e))?;
    let create_new = p.get("createNewDoc").and_then(Value::as_bool).unwrap_or(s.active().is_none());
    if create_new {
        let _ = s.execute("file.new", &json!({ "width": 612.0, "height": 792.0, "pages": 1 }))?;
    }

    let mut frames_placed = 0usize;

    // 1. Place explicit positioned layout frames if present in `slides` / layout canvas objects
    for page_spec in &parsed.slides {
        for obj in &page_spec.objects {
            let x0 = obj.x.max(36.0);
            let y0 = obj.y.max(36.0);
            let x1 = (x0 + obj.width.max(120.0)).min(576.0);
            let y1 = (y0 + obj.height.max(36.0)).min(756.0);
            let _ = s.execute(
                "frame.create",
                &json!({
                    "rect": [x0, y0, x1, y1],
                    "content": "text",
                    "text": obj.text,
                }),
            )?;
            frames_placed += 1;
        }
    }

    // 2. Otherwise lay out title masthead + multi-paragraph editorial body frames on Spread 0
    if frames_placed == 0 {
        let _ = s.execute(
            "frame.create",
            &json!({
                "rect": [54.0, 54.0, 558.0, 126.0],
                "content": "text",
                "text": parsed.title,
            }),
        )?;
        frames_placed += 1;

        let body: Vec<&str> = parsed
            .extracted_paragraphs
            .iter()
            .map(String::as_str)
            .filter(|t| !t.trim().is_empty() && *t != parsed.title)
            .collect();
        if !body.is_empty() {
            let _ = s.execute(
                "frame.create",
                &json!({
                    "rect": [54.0, 144.0, 558.0, 720.0],
                    "content": "text",
                    "text": body.join("\n\n"),
                }),
            )?;
            frames_placed += 1;
        }
    }

    Ok(json!({
        "title": parsed.title,
        "version": parsed.version,
        "framesPlaced": frames_placed,
        "iwaArchiveCount": parsed.iwa_archive_count,
    }))
}

fn export_layout_bundle(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "pages.exportLayoutBundle";
    let st = s.doc()?;
    let spread_count = st.doc.spreads.len();
    let story_count = st.doc.stories.len();

    let mut paragraphs: Vec<String> = st
        .doc
        .stories
        .values()
        .flat_map(|story| {
            story
                .text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();

    let title = str_param(p, "title")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .or_else(|| paragraphs.first().cloned())
        .unwrap_or_else(|| "DesignCraft Pages Layout".into());
    if paragraphs.is_empty() {
        paragraphs.push(title.clone());
    }

    // Also record positioned page-layout frame boxes as KeynoteObject geometry inside Page 1
    let mut layout_objects = Vec::new();
    for (idx, text) in paragraphs.iter().enumerate() {
        let y = 54.0 + (idx as f64) * 84.0;
        layout_objects.push(KeynoteObject {
            id: format!("frame_{}", idx + 1),
            name: format!("TextFrame {}", idx + 1),
            text: text.clone(),
            x: 54.0,
            y,
            width: 504.0,
            height: 72.0,
            rotation_deg: 0.0,
            opacity: 1.0,
        });
    }

    let iwork = IWorkDocument {
        kind: IWorkAppKind::Pages,
        title: title.clone(),
        version: "16.0".into(),
        iwa_archive_count: spread_count.saturating_add(1),
        extracted_paragraphs: paragraphs,
        slides: vec![KeynoteSlide {
            title: title.clone(),
            body_lines: Vec::new(),
            speaker_notes: String::new(),
            transition: None,
            objects: layout_objects,
        }],
        sheets: Vec::new(),
        has_preview_jpg: false,
    };
    let archive = encode_iwork_bundle(&iwork).map_err(|e| bad(CMD, e))?;

    #[cfg(not(target_arch = "wasm32"))]
    if let Some(out_path) = str_param(p, "outPath").map(str::trim).filter(|v| !v.is_empty()) {
        crate::io::write_file(out_path, &archive).map_err(EngineError::Other)?;
    }

    Ok(json!({
        "title": title,
        "version": "16.0",
        "spreadCount": spread_count,
        "storyCount": story_count,
        "byteLen": archive.len(),
        "base64": base64_encode(&archive),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_pages16_page_layout_bundle_roundtrips_through_designcraft_spreads() {
        let mut s = Session::new();
        let seed = IWorkDocument {
            kind: IWorkAppKind::Pages,
            title: "Cupertino Editorial Issue 16".into(),
            version: "16.0".into(),
            iwa_archive_count: 2,
            extracted_paragraphs: vec![
                "Cupertino Editorial Issue 16".into(),
                "Two-column magazine spread authored in Apple Pages Page-Layout mode.".into(),
            ],
            slides: Vec::new(),
            sheets: Vec::new(),
            has_preview_jpg: false,
        };
        let bytes = encode_iwork_bundle(&seed).expect("encode .pages");

        let imp = s
            .execute(
                "pages.importLayoutBundle",
                &json!({ "base64": base64_encode(&bytes), "createNewDoc": true }),
            )
            .expect("pages.importLayoutBundle");
        assert_eq!(imp["title"], "Cupertino Editorial Issue 16");
        assert!(imp["framesPlaced"].as_u64().unwrap() >= 2);
        assert!(s.doc().unwrap().doc.stories.len() >= 2);

        let exp = s
            .execute("pages.exportLayoutBundle", &json!({ "title": "Cupertino Editorial Issue 16" }))
            .expect("pages.exportLayoutBundle");
        assert!(exp["storyCount"].as_u64().unwrap() >= 2);
        assert!(exp["byteLen"].as_u64().unwrap() > 120);

        let reparsed = parse_iwork_bundle(
            &base64_decode(exp["base64"].as_str().unwrap()),
            Some(IWorkAppKind::Pages),
        )
        .expect("reparse .pages layout");
        assert_eq!(reparsed.kind, IWorkAppKind::Pages);
        assert!(reparsed.extracted_paragraphs.iter().any(|p| p.contains("magazine spread")));
    }
}
