//! Apple Pages 16 (Word-Processing Mode) & Apple Books EPUB 3.3 clean-room workflows for WordCraft:
//! - `pages.importBundle`: Imports Apple Pages 16 `.pages` (PKZIP + Snappy `.iwa` + Protobuf archive)
//!   into a full WordCraft document with paragraphs, headings, and document title metadata.
//! - `pages.exportBundle`: Exports the active WordCraft document as an Apple Pages 16 `.pages` bundle.
//! - `pages.exportAppleBooksEpub`: Packages the active WordCraft document into an Apple Books
//!   EPUB 3.3 (`.epub`) e-book archive (`mimetype`, `META-INF/container.xml`,
//!   `META-INF/com.apple.ibooks.display-options.xml`, `OEBPS/content.opf`, `OEBPS/nav.xhtml`,
//!   and `OEBPS/chapter1.xhtml`).

use craft_apple_formats::zip_snappy::write_zip_entries;
use craft_apple_formats::{
    IWorkAppKind, IWorkDocument, base64_decode, base64_encode, encode_iwork_bundle,
    parse_iwork_bundle,
};
use serde_json::{Value, json};
use wordcraft_doc::StoryRef;

use crate::{CmdError, CmdResult, CommandSpec, Session, p};

const MAX_PAGES_BYTES: usize = 128 * 1024 * 1024;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("pages.importBundle", "Import Apple Pages Document (.pages)", "File › Open", pages_import_bundle)
            .params(r#"{"path"?: string, "base64"?: string, "data"?: string, "title"?: string, "author"?: string}"#)
            .pure(),
        CommandSpec::new("pages.exportBundle", "Export Apple Pages Document (.pages)", "File › Export", pages_export_bundle)
            .params(r#"{"outPath"?: string, "title"?: string}"#)
            .pure(),
        CommandSpec::new("pages.exportAppleBooksEpub", "Publish to Apple Books (EPUB 3.3)", "File › Export", pages_export_apple_books_epub)
            .params(r#"{"outPath"?: string, "title"?: string, "author"?: string, "fixedLayout"?: bool, "language"?: string}"#)
            .pure(),
    ]
}

fn escape_xhtml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn pages_import_bundle(s: &mut Session, v: &Value) -> CmdResult {
    let path = p::str(v, "path");
    let b64 = p::str(v, "base64").or_else(|| p::str(v, "data"));
    let raw = if let Some(encoded) = b64.map(str::trim).filter(|x| !x.is_empty()) {
        let decoded = base64_decode(encoded);
        if decoded.is_empty() {
            return Err(CmdError::Params("bad or empty base64 in `base64`/`data`".into()));
        }
        decoded
    } else if let Some(p_str) = path.map(str::trim).filter(|x| !x.is_empty()) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::io::read_document(std::path::Path::new(p_str)).map_err(CmdError::Failed)?
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = p_str;
            return Err(CmdError::Params("`base64` is required on wasm32".into()));
        }
    } else {
        return Err(CmdError::Params("give `path` or `base64` for Apple Pages `.pages` bundle".into()));
    };
    if raw.len() > MAX_PAGES_BYTES {
        return Err(CmdError::Params("`.pages` bundle exceeds 128 MiB limit".into()));
    }

    let parsed = parse_iwork_bundle(&raw, Some(IWorkAppKind::Pages)).map_err(CmdError::Params)?;
    let title = p::str(v, "title")
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| parsed.title.clone());

    let mut md = format!("# {title}\n\n");
    for para in &parsed.extracted_paragraphs {
        let t = para.trim();
        if !t.is_empty() && t != title {
            md.push_str(t);
            md.push_str("\n\n");
        }
    }
    let (mut doc, _) = crate::io::open_bytes_in("pages_import.md", md.as_bytes(), None, &s.region())
        .map_err(CmdError::Failed)?;
    doc.core.title = title.clone();
    if let Some(author) = p::str(v, "author").map(str::trim).filter(|x| !x.is_empty()) {
        doc.core.creator = author.to_string();
    }

    match s.used_because() {
        None => s.set_document(doc),
        Some(_) => {
            let _ = s.add_opened_document(doc);
        }
    }
    s.file_name = Some(title.clone());
    s.dirty = true;

    Ok(json!({
        "imported": true,
        "format": "pages",
        "version": parsed.version,
        "title": title,
        "iwaArchiveCount": parsed.iwa_archive_count,
        "paragraphs": s.doc.paragraph_count(),
        "words": s.doc.word_count(),
        "id": s.document_id(),
    }))
}

fn collect_body_paragraphs(s: &Session) -> Vec<String> {
    let plain = s.doc.plain_text(StoryRef::Body);
    let mut paras: Vec<String> = plain
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    if paras.is_empty() {
        paras.push(if s.doc.core.title.trim().is_empty() {
            "Apple Pages Document".into()
        } else {
            s.doc.core.title.clone()
        });
    }
    paras
}

fn pages_export_bundle(s: &mut Session, v: &Value) -> CmdResult {
    let title = p::str(v, "title")
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .or_else(|| (!s.doc.core.title.trim().is_empty()).then(|| s.doc.core.title.clone()))
        .unwrap_or_else(|| "Pages Document".into());
    let paragraphs = collect_body_paragraphs(s);

    let iwork = IWorkDocument {
        kind: IWorkAppKind::Pages,
        title: title.clone(),
        version: "16.0".into(),
        iwa_archive_count: 2,
        extracted_paragraphs: paragraphs,
        slides: Vec::new(),
        sheets: Vec::new(),
        has_preview_jpg: false,
    };
    let archive = encode_iwork_bundle(&iwork).map_err(CmdError::Failed)?;

    #[cfg(not(target_arch = "wasm32"))]
    if let Some(out_path) = p::str(v, "outPath").map(str::trim).filter(|x| !x.is_empty()) {
        std::fs::write(out_path, &archive).map_err(|e| CmdError::Failed(format!("{out_path}: {e}")))?;
    }

    Ok(json!({
        "format": "pages",
        "version": "16.0",
        "title": title,
        "paragraphs": s.doc.paragraph_count(),
        "words": s.doc.word_count(),
        "byteLen": archive.len(),
        "base64": base64_encode(&archive),
    }))
}

fn pages_export_apple_books_epub(s: &mut Session, v: &Value) -> CmdResult {
    let title = p::str(v, "title")
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .or_else(|| (!s.doc.core.title.trim().is_empty()).then(|| s.doc.core.title.clone()))
        .unwrap_or_else(|| "Apple Books Edition".into());
    let author = p::str(v, "author")
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .or_else(|| (!s.doc.core.creator.trim().is_empty()).then(|| s.doc.core.creator.clone()))
        .unwrap_or_else(|| "ArtCraft Author".into());
    let lang = p::str(v, "language").map(str::trim).filter(|x| !x.is_empty()).unwrap_or("en");
    let fixed_layout = v.get("fixedLayout").and_then(Value::as_bool).unwrap_or(false);
    let paragraphs = collect_body_paragraphs(s);

    let container_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;

    let ibooks_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <display_options>\n\
           <platform name=\"*\">\n\
             <option name=\"fixed-layout\">{fixed_layout}</option>\n\
             <option name=\"specified-fonts\">true</option>\n\
           </platform>\n\
         </display_options>"
    );

    let rendition_layout = if fixed_layout { "pre-paginated" } else { "reflowable" };
    let opf = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"bookid\">\n\
           <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n\
             <dc:identifier id=\"bookid\">urn:artcraft:pages16:{}</dc:identifier>\n\
             <dc:title>{}</dc:title>\n\
             <dc:creator>{}</dc:creator>\n\
             <dc:language>{}</dc:language>\n\
             <meta property=\"dcterms:modified\">2026-12-23T00:00:00Z</meta>\n\
             <meta property=\"rendition:layout\">{rendition_layout}</meta>\n\
           </metadata>\n\
           <manifest>\n\
             <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n\
             <item id=\"ch1\" href=\"chapter1.xhtml\" media-type=\"application/xhtml+xml\"/>\n\
           </manifest>\n\
           <spine>\n\
             <itemref idref=\"ch1\"/>\n\
           </spine>\n\
         </package>",
        paragraphs.len(),
        escape_xhtml(&title),
        escape_xhtml(&author),
        escape_xhtml(lang)
    );

    let nav_xhtml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE html>\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" xml:lang=\"{lang}\">\n\
           <head><title>{}</title></head>\n\
           <body>\n\
             <nav epub:type=\"toc\" id=\"toc\">\n\
               <h1>Contents</h1>\n\
               <ol><li><a href=\"chapter1.xhtml\">{}</a></li></ol>\n\
             </nav>\n\
           </body>\n\
         </html>",
        escape_xhtml(&title),
        escape_xhtml(&title)
    );

    let mut body_html = String::new();
    for p_txt in &paragraphs {
        body_html.push_str("    <p>");
        body_html.push_str(&escape_xhtml(p_txt));
        body_html.push_str("</p>\n");
    }
    let ch1_xhtml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE html>\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"{lang}\">\n\
           <head><title>{}</title></head>\n\
           <body>\n\
             <h1>{}</h1>\n\
         {}  </body>\n\
         </html>",
        escape_xhtml(&title),
        escape_xhtml(&title),
        body_html
    );

    let epub_bytes = write_zip_entries(&[
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", container_xml.as_bytes()),
        ("META-INF/com.apple.ibooks.display-options.xml", ibooks_xml.as_bytes()),
        ("OEBPS/content.opf", opf.as_bytes()),
        ("OEBPS/nav.xhtml", nav_xhtml.as_bytes()),
        ("OEBPS/chapter1.xhtml", ch1_xhtml.as_bytes()),
    ]);

    #[cfg(not(target_arch = "wasm32"))]
    if let Some(out_path) = p::str(v, "outPath").map(str::trim).filter(|x| !x.is_empty()) {
        std::fs::write(out_path, &epub_bytes).map_err(|e| CmdError::Failed(format!("{out_path}: {e}")))?;
    }

    Ok(json!({
        "format": "epub3",
        "appleBooksDisplayOptions": true,
        "renditionLayout": rendition_layout,
        "title": title,
        "author": author,
        "paragraphs": paragraphs.len(),
        "byteLen": epub_bytes.len(),
        "base64": base64_encode(&epub_bytes),
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

    #[test]
    fn apple_pages16_bundle_roundtrip_and_apple_books_epub3_export_work() {
        let mut s = Session::new(wordcraft_doc::Document::new());
        let seed = craft_apple_formats::IWorkDocument {
            kind: craft_apple_formats::IWorkAppKind::Pages,
            title: "Apple Creator Studio Handbook".into(),
            version: "16.0".into(),
            iwa_archive_count: 2,
            extracted_paragraphs: vec![
                "Chapter 1: Pages 16 Word-Processing & Page Layout.".into(),
                "Clean-room Snappy IWA + Protobuf document interchange.".into(),
            ],
            slides: Vec::new(),
            sheets: Vec::new(),
            has_preview_jpg: false,
        };
        let seed_bytes = craft_apple_formats::encode_iwork_bundle(&seed).expect("encode .pages");

        // 1. Import `.pages` bundle into WordCraft
        let imp = s
            .run(
                "pages.importBundle",
                &json!({
                    "base64": craft_apple_formats::base64_encode(&seed_bytes),
                    "author": "ArtCraft Publishing"
                }),
            )
            .expect("pages.importBundle");
        assert_eq!(imp["imported"], true);
        assert_eq!(imp["format"], "pages");
        assert_eq!(imp["title"], "Apple Creator Studio Handbook");
        assert!(s.doc.word_count() >= 8);

        // 2. Re-export `.pages` bundle and verify round-trip parse
        let exp = s.run("pages.exportBundle", &json!({})).expect("pages.exportBundle");
        assert_eq!(exp["format"], "pages");
        assert!(exp["byteLen"].as_u64().unwrap() > 100);
        let reparsed = craft_apple_formats::parse_iwork_bundle(
            &craft_apple_formats::base64_decode(exp["base64"].as_str().unwrap()),
            Some(craft_apple_formats::IWorkAppKind::Pages),
        )
        .expect("reparse .pages");
        assert_eq!(reparsed.kind, craft_apple_formats::IWorkAppKind::Pages);

        // 3. Publish to Apple Books EPUB 3.3
        let epub = s
            .run(
                "pages.exportAppleBooksEpub",
                &json!({ "fixedLayout": false, "language": "en" }),
            )
            .expect("pages.exportAppleBooksEpub");
        assert_eq!(epub["format"], "epub3");
        assert_eq!(epub["appleBooksDisplayOptions"], true);
        let epub_entries = craft_apple_formats::zip_snappy::read_zip_entries(
            &craft_apple_formats::base64_decode(epub["base64"].as_str().unwrap()),
        )
        .expect("read epub zip");
        assert_eq!(
            epub_entries.get("mimetype").map(Vec::as_slice),
            Some(&b"application/epub+zip"[..])
        );
        assert!(epub_entries.contains_key("META-INF/com.apple.ibooks.display-options.xml"));
        assert!(epub_entries.contains_key("OEBPS/content.opf"));
    }
}
