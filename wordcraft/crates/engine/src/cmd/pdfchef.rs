//! **PDFChef by Movavi** companion workflows for `wordcraft-engine` (`MovaviPdfChef` secondary app).
//!
//! Bridges `PDFChef` (`PDFCore.dll`, `PDFApplication.dll` `ConvertWindow`, `PDFFileInfo.dll`) with
//! WordCraft's native PDF reflow (`wordcraft_formats::pdf_reflow`) and `.docx` / `.pdf` / `.md` / `.txt`
//! conversion pipeline so Craft-Launcher's `PDFChef by Movavi` workflows (`--workflow pdfchef-*`)
//! work seamlessly across both `PdfCraft` and `WordCraft`.

use std::sync::Arc;

use serde_json::{Value, json};
use wordcraft_doc::Document;

use crate::{CmdError, CmdResult, CommandSpec, Session, p};

const MAX_METADATA_CHARS: usize = 4096;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("file.pdfchefImport", "PDFChef PDF to Word Reflow", "File › Open", file_pdfchef_import)
            .params(r#"{"path"?: string, "data"?: base64 (PDF bytes), "markdown"?: string, "title"?: string, "author"?: string, "subject"?: string, "keywords"?: string}"#)
            .pure(),
        CommandSpec::new("pdfchef.importReflow", "PDFChef Inline Reflow", "File › Open", pdfchef_import_reflow)
            .params(r#"{"data"?: base64 (PDF bytes), "markdown"?: string, "title"?: string, "author"?: string, "subject"?: string, "keywords"?: string}"#)
            .pure(),
        CommandSpec::new("pdfchef.convertDocument", "PDFChef Convert Document", "File › Export", pdfchef_convert_document)
            .params(r#"{"format": "pdf|docx|md|txt"}"#)
            .pure(),
    ]
}

fn file_pdfchef_import(s: &mut Session, v: &Value) -> CmdResult {
    let path = p::str(v, "path");
    let data = p::str(v, "data");
    let md = p::str(v, "markdown");
    if path.is_none() && data.is_none() && md.is_none() {
        s.push_ui_request(json!({"open": "importPdf"}));
        return Ok(json!({"imported": false}));
    }
    let mut doc = if let Some(md_text) = md {
        let (d, _) = crate::io::open_bytes_in("pdfchef.md", md_text.as_bytes(), None, &s.region()).map_err(CmdError::Failed)?;
        d
    } else {
        let bytes = read_pdf_source(path, data)?;
        reflow_pdf_bytes(s, &bytes)?
    };
    apply_pdfchef_metadata(&mut doc, v);
    install_imported_doc(s, doc, path)
}

fn pdfchef_import_reflow(s: &mut Session, v: &Value) -> CmdResult {
    let data = p::str(v, "data");
    let md = p::str(v, "markdown");
    if data.is_none() && md.is_none() {
        return Err(CmdError::Params("give `data` (base64 PDF) or `markdown`".into()));
    }
    let mut doc = if let Some(md_text) = md {
        let (d, _) = crate::io::open_bytes_in("pdfchef.md", md_text.as_bytes(), None, &s.region()).map_err(CmdError::Failed)?;
        d
    } else if let Some(b64) = data {
        let bytes = super::insert::base64_decode(b64).ok_or_else(|| CmdError::Params("bad base64 in `data`".into()))?;
        reflow_pdf_bytes(s, &bytes)?
    } else {
        return Err(CmdError::Params("give `data` or `markdown`".into()));
    };
    apply_pdfchef_metadata(&mut doc, v);
    install_imported_doc(s, doc, None)
}

fn pdfchef_convert_document(s: &mut Session, v: &Value) -> CmdResult {
    let raw_fmt = p::str(v, "format").ok_or_else(|| CmdError::Params("give `format` (`pdf`, `docx`, `md`, or `txt`)".into()))?;
    let (canonical, target_name) = match raw_fmt.trim().to_ascii_lowercase().as_str() {
        "pdf" => ("pdf", "pdfchef-export.pdf"),
        "docx" => ("docx", "pdfchef-export.docx"),
        "md" | "markdown" => ("md", "pdfchef-export.md"),
        "txt" | "text" => ("txt", "pdfchef-export.txt"),
        other => return Err(CmdError::Params(format!("unsupported PDFChef format `{other}` (use `pdf`, `docx`, `md`, or `txt`)"))),
    };
    let bytes = crate::io::save_bytes(target_name, &s.doc).map_err(CmdError::Failed)?;
    Ok(json!({
        "format": canonical,
        "bytes": bytes.len(),
        "base64": super::insert::base64_encode(&bytes),
        "paragraphs": s.doc.paragraph_count(),
        "words": s.doc.word_count(),
        "title": s.doc.core.title,
        "author": s.doc.core.creator,
    }))
}

fn read_pdf_source(path: Option<&str>, data: Option<&str>) -> Result<Vec<u8>, CmdError> {
    if let Some(b64) = data {
        return super::insert::base64_decode(b64).ok_or_else(|| CmdError::Params("bad base64".into()));
    }
    if let Some(p_str) = path {
        #[cfg(not(target_arch = "wasm32"))]
        {
            return crate::io::read_document(std::path::Path::new(p_str)).map_err(CmdError::Failed);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = p_str;
            return Err(CmdError::Params("`data` is required on the web".into()));
        }
    }
    Err(CmdError::Params("give `path` or `data`".into()))
}

fn reflow_pdf_bytes(s: &Session, bytes: &[u8]) -> Result<Document, CmdError> {
    let page = crate::io::region_page(&s.region());
    let mut doc = wordcraft_formats::pdf_reflow::import_on(bytes, &page).map_err(CmdError::Failed)?;
    crate::io::fit_pictures(&mut doc);
    doc.ensure_nonempty();
    super::references::refresh_date_fields(&mut doc);
    if doc.styles.default_chr.lang.is_none()
        && let Some(lang) = s.prefs.default_language.as_ref().or(s.editing_lang.as_ref())
    {
        Arc::make_mut(&mut doc.styles).default_chr.lang = Some(lang.clone());
    }
    Ok(doc)
}

fn apply_pdfchef_metadata(doc: &mut Document, v: &Value) {
    let clean = |raw: &str| -> String { raw.trim().chars().filter(|c| !c.is_control()).take(MAX_METADATA_CHARS).collect() };
    if let Some(t) = p::str(v, "title") {
        doc.core.title = clean(t);
    }
    if let Some(a) = p::str(v, "author") {
        doc.core.creator = clean(a);
    }
    if let Some(subj) = p::str(v, "subject") {
        doc.core.subject = clean(subj);
    }
    if let Some(kw) = p::str(v, "keywords") {
        doc.core.keywords = clean(kw);
    }
}

fn install_imported_doc(s: &mut Session, doc: Document, path: Option<&str>) -> CmdResult {
    let stem =
        path.and_then(|p_str| std::path::Path::new(p_str).file_stem()).map(|st| st.to_string_lossy().trim().to_string()).filter(|st| !st.is_empty());
    match s.used_because() {
        None => s.set_document(doc),
        Some(_) => {
            let _ = s.add_opened_document(doc);
        }
    }
    if let Some(name) = stem {
        s.file_name = Some(name);
    }
    s.dirty = true;
    Ok(json!({
        "imported": true,
        "path": path,
        "paragraphs": s.doc.paragraph_count(),
        "words": s.doc.word_count(),
        "title": s.doc.core.title,
        "author": s.doc.core.creator,
        "id": s.document_id(),
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

    #[test]
    fn pdfchef_markdown_import_pdf_export_and_pdf_reflow_roundtrip() {
        let mut s = Session::new(wordcraft_doc::Document::new());

        // 1. Import PDFChef Markdown with PDFFileInfo metadata (`title`, `author`, `keywords`).
        let imported = s
            .run(
                "pdfchef.importReflow",
                &json!({
                    "markdown": "# Movavi PDFChef Report\n\nClean-room bidirectional WordCraft <-> PDFChef workflow.",
                    "title": "Movavi PDFChef Report",
                    "author": "ArtCraft Suite",
                    "keywords": "pdfchef, wordcraft, movavi"
                }),
            )
            .unwrap();
        assert_eq!(imported["imported"], true);
        assert_eq!(imported["title"], "Movavi PDFChef Report");
        assert_eq!(imported["author"], "ArtCraft Suite");
        assert!(s.doc.word_count() >= 6);

        // 2. Convert WordCraft document -> PDF bytes via `pdfchef.convertDocument`, then reflow PDF -> WordCraft!
        let pdf_out = s.run("pdfchef.convertDocument", &json!({ "format": "pdf" })).unwrap();
        let pdf_b64 = pdf_out["base64"].as_str().unwrap();
        assert!(pdf_out["bytes"].as_u64().unwrap() > 128);

        let mut s2 = Session::new(wordcraft_doc::Document::new());
        let reflowed = s2
            .run(
                "pdfchef.importReflow",
                &json!({
                    "data": pdf_b64,
                    "title": "Reflowed From PDFChef"
                }),
            )
            .unwrap();
        assert_eq!(reflowed["imported"], true);
        assert_eq!(reflowed["title"], "Reflowed From PDFChef");
        let plain = s2.doc.plain_text(wordcraft_doc::StoryRef::Body);
        assert!(plain.contains("PDFChef"), "reflowed text: {plain}");

        // 3. Convert reflowed document -> `.docx` bytes in memory.
        let docx_out = s2.run("pdfchef.convertDocument", &json!({ "format": "docx" })).unwrap();
        assert!(docx_out["bytes"].as_u64().unwrap() > 256);
    }
}
