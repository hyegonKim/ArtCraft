//! Clean-room **PDFChef by Movavi** workflow engine over `pdfcraft`'s native ISO 32000-2 stack.
//!
//! Mirrors the binary architecture recovered via static REA (`ghidra-hopper-rs` v0.3.1) from:
//! - `PDFCore.dll` (`UndoRedo::NewPageOperation`, `DeletePageOperation`, `MovePagesOperation`,
//!   `RotationOperation`, `AddTextOperation`, `AddImageOperation`, `IWatermarkAnnotation`,
//!   `IDocumentSearchObserver`)
//! - `PDFApplication.dll` (`MetadataWindow`, `ConvertWindow`, `MergeWindow`, `SignatureWindow`,
//!   `HighlightTextPageObject`)
//! - `PDFFileInfo.dll` (`PDF::FileInfo` document metadata dictionary reader/writer)
//! - `PDFFonts.dll` (`PDF::FontRegistry` embedded font & glyph handling)
//! - `PDFMerger.dll` (`PDFMerger` multi-document & page-range combiner)
//! - `ImageConverter.dll` (`ImageConverter` bidirectional `PDF <-> PNG/JPEG` pipeline)
//! - `PresentationMode.dll` (`PresentationController` full-screen view + ISO 32000-2 `/Trans` & `/Dur`)

use std::sync::Arc;

use pdfcraft_render::{PageRenderer, text::TextFilter};
use serde_json::{Value, json};

use crate::export::{Exporter, ImageFormat};
use crate::native_vm::{Limits, VideoExtDllHost, VideoExtDllSummary};
use crate::{
    AddedText, CombineSource, DocId, Edit, EditError, FontFamily, HeaderFooter, ImageResolution, InitialLayout, InitialView, Magnification, MarkFile,
    Markup, Navigation, NewAnnotation, Session, Shape, Style, TextAlign, Transition, TransitionSpec, Watermark, rect_quad, source_page_count,
};

/// Undoable document operation corresponding to `PDFCore.dll` (`Movavi::UndoRedo::*Operation`),
/// `PDFApplication.dll` (`MetadataWindow`, `SignatureWindow`, `HighlightTextPageObject`),
/// `PDFFileInfo.dll` (`PDF::FileInfo`), and `PresentationMode.dll` (`PresentationController`).
#[derive(Clone, Debug, PartialEq)]
pub enum PdfChefOp {
    /// `UndoRedo::NewPageOperation`: inserts a blank page (`width_pt` x `height_pt`) at 0-based `at`.
    NewPage { at: usize, width_pt: f64, height_pt: f64 },
    /// `UndoRedo::DeletePageOperation`: deletes 0-based `pages`.
    DeletePages { pages: Vec<usize> },
    /// `UndoRedo::MovePagesOperation`: moves 0-based `pages` to destination index `to`.
    MovePages { pages: Vec<usize>, to: usize },
    /// `UndoRedo::RotationOperation`: rotates 0-based `pages` by `degrees` (`90`, `180`, `270`, `-90`).
    RotatePages { pages: Vec<usize>, degrees: i64 },
    /// `UndoRedo::AddTextOperation`: places formatted text on `page` (`rect` in display points).
    AddText { page: usize, rect: [f64; 4], text: String, font_size: f64, rgb: [f64; 3], bold: bool },
    /// `UndoRedo::AddImageOperation`: places a PNG/JPEG image on `page`.
    AddImage { page: usize, rect: Option<[f64; 4]>, name: String, bytes: Arc<Vec<u8>> },
    /// `IWatermarkAnnotation`: stamps a rotated translucent text watermark across `pages`.
    AddWatermark { pages: Vec<usize>, text: String, opacity: f64, rotation_deg: f64 },
    /// `SignatureWindow`: stamps a visual signature image (`PNG`/`JPEG`) with signer caption on `page`.
    StampSignature { page: usize, rect: [f64; 4], signer: String, image_bytes: Arc<Vec<u8>> },
    /// `PresentationController` (`PresentationMode.dll`): configures full-screen initial view and page transitions.
    PresentationMode { transition_style: String, auto_advance_sec: Option<f32> },
    /// `PDFFileInfo.dll` / `MetadataWindow`: updates document `/Info` fields (`Title`, `Author`, `Subject`, `Keywords`).
    SetFileInfo { title: Option<String>, author: Option<String>, subject: Option<String>, keywords: Option<String> },
    /// `AddHeaderFooter` pagination stamp (`<<Page 1 of n>>` by default) across `pages` (or all pages when empty).
    NumberPages { pages: Vec<usize>, template: String, start_number: u32, font_size: f64 },
    /// `HighlightTextPageObject` (`PDFApplication.dll`): adds an undoable highlight markup annotation over `rect` on `page`.
    HighlightRect { page: usize, rect: [f64; 4], note: String, author: String },
}

/// Inspects a compiled `PDFChef by Movavi` C++ module (`PDFCore.dll`, `PDFMerger.dll`,
/// `ImageConverter.dll`, `PresentationMode.dll`, `libPDFCore.dylib`, or `libPDFCore.so`) inside
/// the Zero-JIT VM without executing host native code.
pub fn inspect_pdfchef_module(bytes: &[u8], file_hint: Option<&str>) -> std::result::Result<VideoExtDllSummary, String> {
    let hint = file_hint.unwrap_or("PDFCore.dll");
    let host = VideoExtDllHost::from_bytes(bytes.to_vec(), Some(hint), Limits::default()).map_err(|e| e.to_string())?;
    Ok(host.summary().clone())
}

/// Applies one [`PdfChefOp`] onto `id` inside `session` as a native undoable [`Edit`].
pub fn apply_pdfchef_op(session: &mut Session, id: DocId, op: PdfChefOp) -> std::result::Result<(), EditError> {
    let page_count = session.get(id).ok_or(EditError::NoDocument)?.info.pages.len();
    let edit = build_edit_for_op(session, page_count, op);
    session.apply(id, edit)
}

/// Builds a native undoable [`Edit`] from a [`PdfChefOp`] so frontends (`pdfcraft-ui-egui`) can
/// route PDFChef Studio mutations through `PdfCraftApp::apply_edit`.
pub fn build_edit_for_op(session: &Session, page_count: usize, op: PdfChefOp) -> Edit {
    match op {
        PdfChefOp::NewPage { at, width_pt, height_pt } => Edit::InsertBlankPage {
            at: at.min(page_count),
            width: width_pt.clamp(36.0, 14_400.0),
            height: height_pt.clamp(36.0, 14_400.0),
        },
        PdfChefOp::DeletePages { pages } => Edit::DeletePages { pages },
        PdfChefOp::MovePages { pages, to } => Edit::MovePages { pages, to },
        PdfChefOp::RotatePages { pages, degrees } => Edit::RotatePages { pages, degrees },
        PdfChefOp::AddText { page, rect, text, font_size, rgb, bold } => Edit::AddText {
            page,
            text: AddedText {
                rect,
                text,
                family: FontFamily::Helvetica,
                bold,
                italic: false,
                size: font_size.clamp(4.0, 288.0),
                color: [rgb[0].clamp(0.0, 1.0), rgb[1].clamp(0.0, 1.0), rgb[2].clamp(0.0, 1.0)],
                ink: None,
                align: TextAlign::Left,
                char_spacing: 0.0,
                aligns: Vec::new(),
            },
        },
        PdfChefOp::AddImage { page, rect, name, bytes } => Edit::AddImage { page, rect, name, bytes },
        PdfChefOp::AddWatermark { pages, text, opacity, rotation_deg } => {
            let target_pages = if pages.is_empty() { (0..page_count).collect() } else { pages };
            let wm = Watermark {
                text,
                opacity: opacity.clamp(0.05, 1.0),
                rotation: rotation_deg,
                ..Watermark::default()
            };
            Edit::AddWatermark { pages: target_pages, settings: wm, replace: true, file: None }
        }
        PdfChefOp::StampSignature { page, rect, signer, image_bytes } => {
            let caption = (!signer.trim().is_empty()).then(|| session.stamp_by_line(signer.trim()));
            Edit::AddCustomStamp {
                page,
                rect,
                name: "PDFChefSignature".into(),
                file: MarkFile { name: "signature.png".into(), bytes: image_bytes, page: 0 },
                author: signer,
                line: caption,
            }
        }
        PdfChefOp::PresentationMode { transition_style, auto_advance_sec } => build_presentation_batch(page_count, &transition_style, auto_advance_sec),
        PdfChefOp::SetFileInfo { title, author, subject, keywords } => build_file_info_batch(title, author, subject, keywords),
        PdfChefOp::NumberPages { pages, template, start_number, font_size } => {
            let target_pages = if pages.is_empty() { (0..page_count).collect() } else { pages };
            let tpl = if template.trim().is_empty() { "<<Page 1 of n>>".to_string() } else { template };
            let mut settings = HeaderFooter {
                font_size: font_size.clamp(6.0, 48.0),
                start_number: start_number.max(1),
                ..HeaderFooter::default()
            };
            settings.text[4] = tpl;
            Edit::AddHeaderFooter { pages: target_pages, settings, replace: true }
        }
        PdfChefOp::HighlightRect { page, rect, note, author } => {
            let shape = Shape::TextMarkup {
                kind: Markup::Highlight,
                quads: vec![rect_quad(rect)],
            };
            let style = Style::default_for(&shape);
            Edit::AddAnnotation(NewAnnotation {
                page,
                shape,
                style,
                contents: note,
                author: if author.trim().is_empty() { "PDFChef".into() } else { author },
            })
        }
    }
}

fn build_file_info_batch(title: Option<String>, author: Option<String>, subject: Option<String>, keywords: Option<String>) -> Edit {
    let mut edits = Vec::new();
    for (key, val) in [("Title", title), ("Author", author), ("Subject", subject), ("Keywords", keywords)] {
        if let Some(value) = val {
            edits.push(Edit::SetInfo { key: key.into(), value });
        }
    }
    if edits.len() == 1
        && let Some(single) = edits.pop()
    {
        return single;
    }
    Edit::Batch { label: "PDFChef File Info".into(), edits }
}

fn build_presentation_batch(page_count: usize, transition_style: &str, auto_advance_sec: Option<f32>) -> Edit {
    let view = InitialView {
        navigation: Navigation::PageOnly,
        layout: InitialLayout::SinglePage,
        magnification: Magnification::FitPage,
        page: 0,
        fit_window: true,
        center_window: true,
        full_screen: true,
        display_title: true,
        hide_menubar: false,
        hide_toolbar: false,
        hide_window_ui: false,
        language: None,
        right_to_left: false,
        non_full_screen: Navigation::Pages,
    };
    let normalized_style = normalize_transition_style(transition_style);
    let spec = TransitionSpec {
        transition: Some(Transition::new(normalized_style)),
        display: auto_advance_sec.filter(|&s| s.is_finite() && s > 0.0),
    };
    let all_pages: Vec<usize> = (0..page_count).collect();
    let mut edits = vec![Edit::SetInitialView(Box::new(view))];
    if !all_pages.is_empty() {
        edits.push(Edit::SetTransition { pages: all_pages, spec });
    }
    Edit::Batch { label: "PDFChef Presentation Mode".into(), edits }
}

fn normalize_transition_style(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "split" => "Split",
        "blinds" => "Blinds",
        "box" => "Box",
        "wipe" => "Wipe",
        "dissolve" => "Dissolve",
        "glitter" => "Glitter",
        "replace" | "none" | "r" => "R",
        "fly" => "Fly",
        "push" => "Push",
        "cover" => "Cover",
        "uncover" => "Uncover",
        _ => "Fade",
    }
}

/// `PDFMerger.dll` parity: combines multiple PDFs (each with an optional 1-based page range such as
/// `"1-3, 5"`) into one clean, verified PDF byte buffer with per-source bookmarks.
pub fn pdfchef_merge(session: &Session, sources: &[CombineSource]) -> std::result::Result<Arc<Vec<u8>>, EditError> {
    session.combine_ranges(sources)
}

/// `PDFCore` split/extract parity: extracts 0-based `pages` from `id` into a standalone PDF.
pub fn pdfchef_extract_pages(session: &Session, id: DocId, pages: &[usize]) -> std::result::Result<Arc<Vec<u8>>, EditError> {
    session.extract(id, pages)
}

/// `ImageConverter.dll` parity (`PNG`/`JPEG` -> `PDF`): creates a multi-page PDF with one page per
/// image without lossy pixel resampling.
pub fn pdfchef_images_to_pdf(
    session: &Session,
    images: &[(String, Vec<u8>)],
    dpi: Option<f64>,
) -> std::result::Result<Arc<Vec<u8>>, EditError> {
    let resolution = match dpi {
        Some(d) => ImageResolution::Dpi(d.clamp(18.0, 1200.0)),
        None => ImageResolution::Embedded,
    };
    session.create_from_images_with_resolution(images, resolution)
}

/// `ImageConverter.dll` parity (`PDF` -> `PNG`/`JPEG`): renders selected 0-based `pages` (or all
/// pages when `pages` is empty) at `dpi`. Pass `jpeg_quality = Some(1..=100)` for JPEG or `None` for PNG.
pub fn pdfchef_pdf_to_images(
    session: &Session,
    id: DocId,
    pages: &[usize],
    dpi: f64,
    jpeg_quality: Option<u8>,
) -> std::result::Result<Vec<(usize, Vec<u8>)>, String> {
    let doc = session.get(id).ok_or_else(|| "document is not open".to_string())?;
    let total = doc.info.pages.len();
    let wanted: Vec<usize> = if pages.is_empty() { (0..total).collect() } else { pages.to_vec() };
    let format = match jpeg_quality {
        Some(q) => ImageFormat::Jpeg { quality: q.clamp(1, 100) },
        None => ImageFormat::Png,
    };
    let mut exporter = Exporter::new(doc);
    let mut rendered = Vec::with_capacity(wanted.len());
    exporter.images(&wanted, dpi.clamp(18.0, 600.0), format, |page_idx, bytes| {
        rendered.push((page_idx, bytes));
        Ok(())
    })?;
    Ok(rendered)
}

/// `PDFFileInfo.dll` parity: reads `/Info` document metadata (`Title`, `Author`, `Subject`,
/// `Keywords`, `Creator`, `Producer`) and page count for `id`.
pub fn pdfchef_get_file_info(session: &Session, id: DocId) -> std::result::Result<Value, String> {
    let doc = session.get(id).ok_or_else(|| "document is not open".to_string())?;
    Ok(json!({
        "docId": id.0,
        "name": doc.name,
        "pages": doc.info.pages.len(),
        "title": doc.info.title,
        "author": doc.info.author,
        "subject": doc.info.subject,
        "keywords": doc.info.keywords,
        "creator": doc.info.creator,
        "producer": doc.info.producer,
    }))
}

/// `PDFApplication.dll` (`ConvertWindow` `PDF -> TXT / Markdown`): extracts reading-order text per
/// page across `pages` (or all pages when `pages` is empty) without rasterization.
pub fn pdfchef_export_text(
    session: &Session,
    id: DocId,
    pages: &[usize],
    markdown: bool,
) -> std::result::Result<(String, Vec<(usize, String)>), String> {
    let doc = session.get(id).ok_or_else(|| "document is not open".to_string())?;
    let src = doc.export_source();
    let title = doc.info.title.clone().unwrap_or_else(|| doc.name.clone());
    let wanted: Vec<usize> = if pages.is_empty() { (0..src.pages).collect() } else { pages.to_vec() };
    let mut renderer = PageRenderer::new(src.bytes, src.config);
    let mut per_page = Vec::with_capacity(wanted.len());
    for &p in &wanted {
        if p >= src.pages {
            return Err(format!("page {} does not exist", p + 1));
        }
        let txt = renderer.filtered_text(p, TextFilter::default()).map_err(|e| format!("page {}: {e}", p + 1))?.plain_text();
        per_page.push((p, txt));
    }
    let mut combined = String::new();
    if markdown {
        combined.push_str("# ");
        combined.push_str(title.trim());
        combined.push_str("\n\n");
        for (idx, (p, txt)) in per_page.iter().enumerate() {
            if idx > 0 {
                combined.push_str("\n\n---\n\n");
            }
            combined.push_str(&format!("## Page {}\n\n{}", p + 1, txt.trim()));
        }
    } else {
        for (idx, (_, txt)) in per_page.iter().enumerate() {
            if idx > 0 {
                combined.push_str("\n\n");
            }
            combined.push_str(txt.trim());
        }
    }
    Ok((combined, per_page))
}

/// `PDFApplication.dll` (`ConvertWindow` `TXT / Markdown -> PDF`): generates a multi-page PDF document
/// from `title` and `text`.
pub fn pdfchef_create_from_text(session: &Session, title: &str, text: &str) -> std::result::Result<Arc<Vec<u8>>, EditError> {
    session.create_from_text(title, text)
}

/// `PDFCore.dll` (`IDocumentSearchObserver`): searches extracted page text for `query`, returning
/// `(total_matches, Vec<(page, count, snippet)>)`.
pub fn pdfchef_search_text(
    session: &Session,
    id: DocId,
    query: &str,
    case_sensitive: bool,
) -> std::result::Result<(usize, Vec<(usize, usize, String)>), String> {
    let needle = query.trim();
    if needle.is_empty() {
        return Err("search `query` must not be empty".to_string());
    }
    let (_, pages) = pdfchef_export_text(session, id, &[], false)?;
    let needle_cmp = if case_sensitive { needle.to_string() } else { needle.to_lowercase() };
    let mut total = 0usize;
    let mut hits = Vec::new();
    for (page, text) in pages {
        let hay = if case_sensitive { text.clone() } else { text.to_lowercase() };
        let count = hay.matches(&needle_cmp).count();
        if count > 0 {
            total = total.saturating_add(count);
            let snippet = build_search_snippet(&text, &hay, &needle_cmp);
            hits.push((page, count, snippet));
        }
    }
    Ok((total, hits))
}

fn build_search_snippet(original: &str, hay: &str, needle_cmp: &str) -> String {
    let Some(byte_pos) = hay.find(needle_cmp) else {
        return original.chars().take(120).collect();
    };
    let char_pos = hay[..byte_pos].chars().count();
    let start = char_pos.saturating_sub(32);
    original.chars().skip(start).take(96).collect::<String>().replace('\n', " ").trim().to_string()
}

/// Synthesizes a clean-room, spec-valid 64-bit PE32+ `PDFCore.dll` binary header + `.rdata` RTTI
/// table in memory so Desktop, iPadOS, Android, and `wasm32` builds can verify Zero-JIT `W^X`
/// PDFChef C++ module inspection without external binary files.
pub fn synthesize_sample_pdfcore_pe64() -> Vec<u8> {
    let mut img = vec![0u8; 0x0600];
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
    img[opt + 36..opt + 40].copy_from_slice(&0x0200u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x2000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0200u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    let sec = opt + 0xF0;
    img[sec..sec + 6].copy_from_slice(b".rdata");
    img[sec + 8..sec + 12].copy_from_slice(&0x0400u32.to_le_bytes());
    img[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
    img[sec + 16..sec + 20].copy_from_slice(&0x0400u32.to_le_bytes());
    img[sec + 20..sec + 24].copy_from_slice(&0x0200u32.to_le_bytes());
    img[sec + 36..sec + 40].copy_from_slice(&0x4000_0040u32.to_le_bytes());
    let rtti = b".?AVNewPageOperation@UndoRedo@Movavi@@\0.?AVDeletePageOperation@UndoRedo@Movavi@@\0.?AVPDFMerger@Movavi@@\0.?AVPresentationController@Movavi@@\0.?AVPluginLoader@Movavi@@\0";
    img[0x0210..0x0210 + rtti.len()].copy_from_slice(rtti);
    img
}

/// Dispatches JSON-parameterized **PDFChef by Movavi** workflow commands over [`Session`]:
/// - `"pdfchef.inspectBinary"`
/// - `"pdfchef.installBazaarStamps"`
/// - `"pdfchef.createBlank"`
/// - `"pdfchef.createFromText"`
/// - `"pdfchef.merge"`
/// - `"pdfchef.extractPages"`
/// - `"pdfchef.applyOp"`
/// - `"pdfchef.getFileInfo"`
/// - `"pdfchef.exportText"`
/// - `"pdfchef.searchText"`
/// - `"pdfchef.imagesToPdf"`
/// - `"pdfchef.pdfToImages"`
pub fn execute_pdfchef_command(session: &mut Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    match cmd_id {
        "pdfchef.inspectBinary" => cmd_inspect_binary(cmd_id, params),
        "pdfchef.installBazaarStamps" => cmd_install_bazaar_stamps(session, cmd_id, params),
        "pdfchef.createBlank" => cmd_create_blank(session, params),
        "pdfchef.createFromText" => cmd_create_from_text(session, cmd_id, params),
        "pdfchef.merge" => cmd_merge(session, cmd_id, params),
        "pdfchef.extractPages" => cmd_extract_pages(session, cmd_id, params),
        "pdfchef.applyOp" => cmd_apply_op(session, cmd_id, params),
        "pdfchef.getFileInfo" => cmd_get_file_info(session, cmd_id, params),
        "pdfchef.exportText" => cmd_export_text(session, cmd_id, params),
        "pdfchef.searchText" => cmd_search_text(session, cmd_id, params),
        "pdfchef.imagesToPdf" => cmd_images_to_pdf(session, cmd_id, params),
        "pdfchef.pdfToImages" => cmd_pdf_to_images(session, cmd_id, params),
        other => Err(format!("unknown PDFChef command `{other}`")),
    }
}

fn cmd_inspect_binary(cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let sample_name = params.get("sample").and_then(Value::as_str);
    let bytes = match params.get("hex").and_then(Value::as_str) {
        Some(hex) if !hex.trim().is_empty() => decode_hex(cmd_id, hex)?,
        _ => synthesize_sample_pdfcore_pe64(),
    };
    let hint = params.get("name").and_then(Value::as_str).or(sample_name).or(Some("PDFCore.dll"));
    let summary = inspect_pdfchef_module(&bytes, hint)?;
    let is_movavi_pdf = summary.module_category == "MovaviPdf"
        || summary
            .rtti_classes
            .iter()
            .any(|c| c.contains("PDF") || c.contains("PageOperation") || c.contains("Presentation"));
    Ok(json!({
        "summary": summary,
        "isMovaviPdf": is_movavi_pdf,
    }))
}

/// Builds an undoable [`Edit`] for a Movavi Bazaar Editorial Stamp & Pagination Pack.
pub fn build_bazaar_stamp_pack_edit(session: &Session, page_count: usize, pack_id: &str) -> (&'static str, Edit) {
    let (title, wm_text, opacity, angle, footer_tpl) = match pack_id {
        "bazaar.approved_release" => ("Bazaar Approved Release Pack", "APPROVED FOR RELEASE", 0.22, 30.0, "Approved Release · <<Page 1 of n>>"),
        "bazaar.draft_review" => ("Bazaar Draft Review Pack", "DRAFT REVIEW", 0.28, 45.0, "PDFChef Draft Review · <<Page 1 of n>>"),
        _ => ("Bazaar Editorial Confidential Pack", "CONFIDENTIAL · PDFCHEF", 0.25, 45.0, "Confidential · <<Page 1 of n>>"),
    };
    let wm = build_edit_for_op(
        session,
        page_count,
        PdfChefOp::AddWatermark {
            pages: Vec::new(),
            text: wm_text.to_string(),
            opacity,
            rotation_deg: angle,
        },
    );
    let hf = build_edit_for_op(
        session,
        page_count,
        PdfChefOp::NumberPages {
            pages: Vec::new(),
            template: footer_tpl.to_string(),
            start_number: 1,
            font_size: 9.0,
        },
    );
    (title, Edit::Batch { label: title.into(), edits: vec![wm, hf] })
}

fn cmd_install_bazaar_stamps(session: &mut Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let id = parse_doc_id(cmd_id, params)?;
    let pack_id = params.get("packId").and_then(Value::as_str).unwrap_or("bazaar.editorial_confidential");
    let page_count = session.get(id).ok_or_else(|| "document is not open".to_string())?.info.pages.len();
    let (title, batch) = build_bazaar_stamp_pack_edit(session, page_count, pack_id);
    session.apply(id, batch).map_err(|e| e.to_string())?;
    Ok(json!({
        "docId": id.0,
        "packId": pack_id,
        "packTitle": title,
        "pages": page_count,
    }))
}

fn cmd_create_blank(session: &mut Session, params: &Value) -> std::result::Result<Value, String> {
    let width = params.get("widthPt").and_then(Value::as_f64).unwrap_or(612.0);
    let height = params.get("heightPt").and_then(Value::as_f64).unwrap_or(792.0);
    let pages = params.get("pages").and_then(Value::as_u64).unwrap_or(1).clamp(1, 500) as usize;
    let name = params.get("name").and_then(Value::as_str).unwrap_or("Untitled.pdf");
    let bytes = session.create_blank(width, height, pages).map_err(|e| e.to_string())?;
    let doc_id = session.open(name, None, bytes.clone(), None).map_err(|e| e.to_string())?;
    Ok(json!({
        "docId": doc_id.0,
        "pages": pages,
        "bytes": bytes.len(),
        "pdfHex": encode_hex(&bytes),
    }))
}

fn cmd_merge(session: &mut Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let arr = params.get("sources").and_then(Value::as_array).ok_or_else(|| format!("`{cmd_id}` requires `sources` array"))?;
    let mut sources: Vec<CombineSource> = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let name = item.get("name").and_then(Value::as_str).unwrap_or("source.pdf").to_string();
        let hex = item.get("hex").and_then(Value::as_str).ok_or_else(|| format!("`sources[{idx}]` requires `hex`"))?;
        let bytes = Arc::new(decode_hex(cmd_id, hex)?);
        let range = item.get("range").and_then(Value::as_str).map(str::to_string);
        sources.push((name, bytes, range));
    }
    let merged = pdfchef_merge(session, &sources).map_err(|e| e.to_string())?;
    let pages = source_page_count(&merged, None).unwrap_or(0);
    let open_after = params.get("openInSession").and_then(Value::as_bool).unwrap_or(false);
    let doc_id = if open_after {
        Some(session.open("Merged.pdf", None, merged.clone(), None).map_err(|e| e.to_string())?.0)
    } else {
        None
    };
    Ok(json!({
        "docId": doc_id,
        "pages": pages,
        "bytes": merged.len(),
        "pdfHex": encode_hex(&merged),
    }))
}

fn cmd_extract_pages(session: &Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let id = parse_doc_id(cmd_id, params)?;
    let pages = parse_usize_list(params.get("pages"));
    if pages.is_empty() {
        return Err(format!("`{cmd_id}` requires non-empty 0-based `pages` array"));
    }
    let out = pdfchef_extract_pages(session, id, &pages).map_err(|e| e.to_string())?;
    Ok(json!({
        "pages": source_page_count(&out, None).unwrap_or(pages.len()),
        "bytes": out.len(),
        "pdfHex": encode_hex(&out),
    }))
}

fn cmd_apply_op(session: &mut Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let id = parse_doc_id(cmd_id, params)?;
    let op = parse_pdfchef_op(cmd_id, params)?;
    apply_pdfchef_op(session, id, op).map_err(|e| e.to_string())?;
    let saved = session.save_bytes(id).map_err(|e| e.to_string())?;
    let pages = session.get(id).map_or(0, |d| d.info.pages.len());
    Ok(json!({
        "docId": id.0,
        "pages": pages,
        "bytes": saved.len(),
    }))
}

fn parse_pdfchef_op(cmd_id: &str, params: &Value) -> std::result::Result<PdfChefOp, String> {
    let op_name = params.get("op").and_then(Value::as_str).ok_or_else(|| format!("`{cmd_id}` requires `op`"))?;
    match op_name {
        "newPage" => Ok(PdfChefOp::NewPage {
            at: params.get("at").and_then(Value::as_u64).unwrap_or(0) as usize,
            width_pt: params.get("widthPt").and_then(Value::as_f64).unwrap_or(612.0),
            height_pt: params.get("heightPt").and_then(Value::as_f64).unwrap_or(792.0),
        }),
        "deletePages" => Ok(PdfChefOp::DeletePages { pages: parse_usize_list(params.get("pages")) }),
        "movePages" => Ok(PdfChefOp::MovePages {
            pages: parse_usize_list(params.get("pages")),
            to: params.get("to").and_then(Value::as_u64).unwrap_or(0) as usize,
        }),
        "rotatePages" => Ok(PdfChefOp::RotatePages {
            pages: parse_usize_list(params.get("pages")),
            degrees: params.get("degrees").and_then(Value::as_i64).unwrap_or(90),
        }),
        "addText" => Ok(PdfChefOp::AddText {
            page: params.get("page").and_then(Value::as_u64).unwrap_or(0) as usize,
            rect: parse_rect(params.get("rect")).unwrap_or([72.0, 72.0, 460.0, 120.0]),
            text: params.get("text").and_then(Value::as_str).unwrap_or_default().to_string(),
            font_size: params.get("fontSize").and_then(Value::as_f64).unwrap_or(14.0),
            rgb: parse_rgb(params.get("rgb")),
            bold: params.get("bold").and_then(Value::as_bool).unwrap_or(false),
        }),
        "addImage" => {
            let hex = params.get("hex").and_then(Value::as_str).ok_or_else(|| format!("`{cmd_id}` addImage requires `hex`"))?;
            Ok(PdfChefOp::AddImage {
                page: params.get("page").and_then(Value::as_u64).unwrap_or(0) as usize,
                rect: parse_rect(params.get("rect")),
                name: params.get("name").and_then(Value::as_str).unwrap_or("image.png").to_string(),
                bytes: Arc::new(decode_hex(cmd_id, hex)?),
            })
        }
        "watermark" => Ok(PdfChefOp::AddWatermark {
            pages: parse_usize_list(params.get("pages")),
            text: params.get("text").and_then(Value::as_str).unwrap_or("CONFIDENTIAL").to_string(),
            opacity: params.get("opacity").and_then(Value::as_f64).unwrap_or(0.35),
            rotation_deg: params.get("rotationDeg").and_then(Value::as_f64).unwrap_or(45.0),
        }),
        "signature" => {
            let hex = params.get("hex").and_then(Value::as_str).ok_or_else(|| format!("`{cmd_id}` signature requires `hex`"))?;
            Ok(PdfChefOp::StampSignature {
                page: params.get("page").and_then(Value::as_u64).unwrap_or(0) as usize,
                rect: parse_rect(params.get("rect")).unwrap_or([360.0, 60.0, 540.0, 130.0]),
                signer: params.get("signer").and_then(Value::as_str).unwrap_or("Approved").to_string(),
                image_bytes: Arc::new(decode_hex(cmd_id, hex)?),
            })
        }
        "presentationMode" => Ok(PdfChefOp::PresentationMode {
            transition_style: params.get("transition").and_then(Value::as_str).unwrap_or("Fade").to_string(),
            auto_advance_sec: params.get("autoAdvanceSec").and_then(Value::as_f64).map(|v| v as f32),
        }),
        "setFileInfo" => Ok(PdfChefOp::SetFileInfo {
            title: params.get("title").and_then(Value::as_str).map(str::to_string),
            author: params.get("author").and_then(Value::as_str).map(str::to_string),
            subject: params.get("subject").and_then(Value::as_str).map(str::to_string),
            keywords: params.get("keywords").and_then(Value::as_str).map(str::to_string),
        }),
        "numberPages" => Ok(PdfChefOp::NumberPages {
            pages: parse_usize_list(params.get("pages")),
            template: params.get("template").and_then(Value::as_str).unwrap_or("<<Page 1 of n>>").to_string(),
            start_number: params.get("startNumber").and_then(Value::as_u64).unwrap_or(1).clamp(1, 999_999) as u32,
            font_size: params.get("fontSize").and_then(Value::as_f64).unwrap_or(9.0),
        }),
        "highlight" => Ok(PdfChefOp::HighlightRect {
            page: params.get("page").and_then(Value::as_u64).unwrap_or(0) as usize,
            rect: parse_rect(params.get("rect")).unwrap_or([72.0, 96.0, 320.0, 128.0]),
            note: params.get("note").and_then(Value::as_str).unwrap_or_default().to_string(),
            author: params.get("author").and_then(Value::as_str).unwrap_or("PDFChef").to_string(),
        }),
        other => Err(format!("unknown PDFChef operation `{other}`")),
    }
}

fn cmd_create_from_text(session: &mut Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let text = params.get("text").and_then(Value::as_str).ok_or_else(|| format!("`{cmd_id}` requires `text`"))?;
    let title = params.get("title").and_then(Value::as_str).unwrap_or("PDFChef Document");
    let name = params.get("name").and_then(Value::as_str).unwrap_or("PDFChef Text.pdf");
    let bytes = pdfchef_create_from_text(session, title, text).map_err(|e| e.to_string())?;
    let pages = source_page_count(&bytes, None).unwrap_or(1);
    let open_after = params.get("openInSession").and_then(Value::as_bool).unwrap_or(true);
    let doc_id = if open_after {
        Some(session.open(name, None, bytes.clone(), None).map_err(|e| e.to_string())?.0)
    } else {
        None
    };
    Ok(json!({
        "docId": doc_id,
        "pages": pages,
        "bytes": bytes.len(),
        "pdfHex": encode_hex(&bytes),
    }))
}

fn cmd_get_file_info(session: &Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let id = parse_doc_id(cmd_id, params)?;
    pdfchef_get_file_info(session, id)
}

fn cmd_export_text(session: &Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let id = parse_doc_id(cmd_id, params)?;
    let pages = parse_usize_list(params.get("pages"));
    let fmt = params.get("format").and_then(Value::as_str).unwrap_or("text");
    let markdown = fmt.eq_ignore_ascii_case("md") || fmt.eq_ignore_ascii_case("markdown");
    let (combined, per_page) = pdfchef_export_text(session, id, &pages, markdown)?;
    let page_items: Vec<Value> = per_page
        .into_iter()
        .map(|(page, text)| json!({ "page": page, "text": text }))
        .collect();
    Ok(json!({
        "docId": id.0,
        "format": if markdown { "markdown" } else { "text" },
        "text": combined,
        "pages": page_items,
    }))
}

fn cmd_search_text(session: &Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let id = parse_doc_id(cmd_id, params)?;
    let query = params.get("query").and_then(Value::as_str).ok_or_else(|| format!("`{cmd_id}` requires `query`"))?;
    let case_sensitive = params.get("caseSensitive").and_then(Value::as_bool).unwrap_or(false);
    let (total, hits) = pdfchef_search_text(session, id, query, case_sensitive)?;
    let matches: Vec<Value> = hits
        .into_iter()
        .map(|(page, count, snippet)| json!({ "page": page, "count": count, "snippet": snippet }))
        .collect();
    Ok(json!({
        "docId": id.0,
        "query": query,
        "totalMatches": total,
        "matches": matches,
    }))
}

fn cmd_images_to_pdf(session: &Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let arr = params.get("images").and_then(Value::as_array).ok_or_else(|| format!("`{cmd_id}` requires `images` array"))?;
    let mut images = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let name = item.get("name").and_then(Value::as_str).unwrap_or("page.png").to_string();
        let hex = item.get("hex").and_then(Value::as_str).ok_or_else(|| format!("`images[{idx}]` requires `hex`"))?;
        images.push((name, decode_hex(cmd_id, hex)?));
    }
    let dpi = params.get("dpi").and_then(Value::as_f64);
    let pdf = pdfchef_images_to_pdf(session, &images, dpi).map_err(|e| e.to_string())?;
    Ok(json!({
        "pages": source_page_count(&pdf, None).unwrap_or(images.len()),
        "bytes": pdf.len(),
        "pdfHex": encode_hex(&pdf),
    }))
}

fn cmd_pdf_to_images(session: &Session, cmd_id: &str, params: &Value) -> std::result::Result<Value, String> {
    let id = parse_doc_id(cmd_id, params)?;
    let pages = parse_usize_list(params.get("pages"));
    let dpi = params.get("dpi").and_then(Value::as_f64).unwrap_or(144.0);
    let fmt_str = params.get("format").and_then(Value::as_str).unwrap_or("png");
    let jpeg_q = if fmt_str.eq_ignore_ascii_case("jpg") || fmt_str.eq_ignore_ascii_case("jpeg") {
        Some(params.get("quality").and_then(Value::as_u64).unwrap_or(90).clamp(1, 100) as u8)
    } else {
        None
    };
    let ext = if jpeg_q.is_some() { "jpg" } else { "png" };
    let rendered = pdfchef_pdf_to_images(session, id, &pages, dpi, jpeg_q)?;
    let items: Vec<Value> = rendered
        .into_iter()
        .map(|(page, bytes)| {
            json!({
                "page": page,
                "format": ext,
                "bytes": bytes.len(),
                "hex": encode_hex(&bytes),
            })
        })
        .collect();
    Ok(json!({ "images": items }))
}

fn parse_doc_id(cmd_id: &str, params: &Value) -> std::result::Result<DocId, String> {
    params.get("docId").and_then(Value::as_u64).map(DocId).ok_or_else(|| format!("`{cmd_id}` requires numeric `docId`"))
}

fn parse_usize_list(v: Option<&Value>) -> Vec<usize> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(|n| n as usize).collect()).unwrap_or_default()
}

fn parse_rect(v: Option<&Value>) -> Option<[f64; 4]> {
    let a = v?.as_array()?;
    if a.len() < 4 {
        return None;
    }
    Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?, a[3].as_f64()?])
}

fn parse_rgb(v: Option<&Value>) -> [f64; 3] {
    v.and_then(Value::as_array)
        .filter(|a| a.len() >= 3)
        .map(|a| [a[0].as_f64().unwrap_or(0.0), a[1].as_f64().unwrap_or(0.0), a[2].as_f64().unwrap_or(0.0)])
        .unwrap_or([0.08, 0.10, 0.14])
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for &b in bytes {
        out.push(char::from(HEX[(b >> 4) as usize]));
        out.push(char::from(HEX[(b & 0x0F) as usize]));
    }
    out
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex(cmd_id: &str, hex: &str) -> std::result::Result<Vec<u8>, String> {
    let clean: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let body = clean.strip_prefix(b"0x").or_else(|| clean.strip_prefix(b"0X")).unwrap_or(&clean);
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return Err(format!("`{cmd_id}`: `hex` must contain an even number of hexadecimal digits"));
    }
    let mut out = Vec::with_capacity(body.len() / 2);
    for &[hi, lo] in body.as_chunks::<2>().0 {
        let h = hex_nibble(hi).ok_or_else(|| format!("`{cmd_id}`: invalid hex digit"))?;
        let l = hex_nibble(lo).ok_or_else(|| format!("`{cmd_id}`: invalid hex digit"))?;
        out.push((h << 4) | l);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use serde_json::json;

    use super::{PdfChefOp, apply_pdfchef_op, decode_hex, encode_hex, execute_pdfchef_command, inspect_pdfchef_module};
    use crate::Session;
    use crate::native_vm::{GuestArch, GuestOs, PluginFormat};

    fn build_minimal_pdfcore_pe64() -> Vec<u8> {
        let mut img = vec![0u8; 0x0600];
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
        img[opt + 36..opt + 40].copy_from_slice(&0x0200u32.to_le_bytes());
        img[opt + 56..opt + 60].copy_from_slice(&0x2000u32.to_le_bytes());
        img[opt + 60..opt + 64].copy_from_slice(&0x0200u32.to_le_bytes());
        img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        let sec = opt + 0xF0;
        img[sec..sec + 6].copy_from_slice(b".rdata");
        img[sec + 8..sec + 12].copy_from_slice(&0x0400u32.to_le_bytes());
        img[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec + 16..sec + 20].copy_from_slice(&0x0400u32.to_le_bytes());
        img[sec + 20..sec + 24].copy_from_slice(&0x0200u32.to_le_bytes());
        img[sec + 36..sec + 40].copy_from_slice(&0x4000_0040u32.to_le_bytes());
        let rtti = b".?AVNewPageOperation@UndoRedo@Movavi@@\0.?AVDeletePageOperation@UndoRedo@Movavi@@\0.?AVPDFMerger@Movavi@@\0.?AVPresentationController@Movavi@@\0";
        img[0x0210..0x0210 + rtti.len()].copy_from_slice(rtti);
        img
    }

    fn build_minimal_pdfchef_macho_arm64() -> Vec<u8> {
        let mut mo = vec![0u8; 0x1000];
        mo[0..4].copy_from_slice(&0xFEED_FACFu32.to_le_bytes());
        mo[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes()); // CPU_TYPE_ARM64
        mo[12..16].copy_from_slice(&0x06u32.to_le_bytes()); // MH_DYLIB
        mo[16..20].copy_from_slice(&2u32.to_le_bytes()); // LC_SEGMENT_64 + LC_SYMTAB
        mo[20..24].copy_from_slice(&((152 + 24) as u32).to_le_bytes());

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
        mo[sec + 40..sec + 48].copy_from_slice(&0x0200u64.to_le_bytes());
        mo[sec + 48..sec + 52].copy_from_slice(&0x0400u32.to_le_bytes());

        let sym_lc = lc + 152;
        mo[sym_lc..sym_lc + 4].copy_from_slice(&0x02u32.to_le_bytes());
        mo[sym_lc + 4..sym_lc + 8].copy_from_slice(&24u32.to_le_bytes());
        mo[sym_lc + 8..sym_lc + 12].copy_from_slice(&0x0800u32.to_le_bytes());
        mo[sym_lc + 12..sym_lc + 16].copy_from_slice(&1u32.to_le_bytes());
        mo[sym_lc + 16..sym_lc + 20].copy_from_slice(&0x0820u32.to_le_bytes());
        mo[sym_lc + 20..sym_lc + 24].copy_from_slice(&0x0100u32.to_le_bytes());

        mo[0x0400..0x0404].copy_from_slice(&0xD65F_03C0u32.to_le_bytes()); // A64 RET
        let rtti = b"\0_ZTSN6Movavi3PDF10PDFManagerE\0_ZTSN6Movavi8UndoRedo16NewPageOperationE\0";
        mo[0x0410..0x0410 + rtti.len()].copy_from_slice(rtti);

        let sym_str = b"__ZN6Movavi3PDF10PDFManagerC1Ev\0";
        mo[0x0821..0x0821 + sym_str.len()].copy_from_slice(sym_str);
        mo[0x0800..0x0804].copy_from_slice(&1u32.to_le_bytes());
        mo[0x0804] = 0x0F;
        mo[0x0805] = 1;
        mo[0x0808..0x0810].copy_from_slice(&0x0000_0001_0000_0400u64.to_le_bytes());
        mo
    }

    #[test]
    fn pdfchef_binary_inspector_recognizes_movavi_pdfcore_pe_and_macho_rtti() {
        let pe = build_minimal_pdfcore_pe64();
        let summary = inspect_pdfchef_module(&pe, Some("PDFCore.dll")).unwrap();
        assert_eq!(summary.plugin_format, PluginFormat::MovaviModule);
        assert_eq!(summary.guest_os, GuestOs::Windows);
        assert_eq!(summary.arch, GuestArch::X86_64);
        assert_eq!(summary.module_category, "MovaviPdf");
        assert!(summary.rtti_classes.iter().any(|c| c == "NewPageOperation"));
        assert!(summary.rtti_classes.iter().any(|c| c == "PDFMerger"));

        let macho = build_minimal_pdfchef_macho_arm64();
        let mac_summary = inspect_pdfchef_module(&macho, Some("libPDFCore.dylib")).unwrap();
        assert_eq!(mac_summary.plugin_format, PluginFormat::MovaviModule);
        assert_eq!(mac_summary.guest_os, GuestOs::MacOs);
        assert_eq!(mac_summary.arch, GuestArch::AArch64);
        assert_eq!(mac_summary.module_category, "MovaviPdf");
        assert!(mac_summary.rtti_classes.iter().any(|c| c == "PDFManager"));
        assert!(mac_summary.rtti_classes.iter().any(|c| c == "NewPageOperation"));
    }

    #[test]
    fn pdfchef_merge_split_edit_watermark_signature_image_convert_and_presentation_roundtrip() {
        let mut session = Session::new().with_clock(|| 1_765_000_000);

        // 1. Create two source PDFs and add text via `PDFChef` (`UndoRedo::AddTextOperation`)
        let c1 = execute_pdfchef_command(&mut session, "pdfchef.createBlank", &json!({ "pages": 2, "name": "DocA.pdf" })).unwrap();
        let id1 = crate::DocId(c1["docId"].as_u64().unwrap());
        execute_pdfchef_command(
            &mut session,
            "pdfchef.applyOp",
            &json!({ "docId": id1.0, "op": "addText", "page": 0, "text": "PDFChef Chapter 1", "fontSize": 18.0, "bold": true }),
        )
        .unwrap();
        let pdf1_bytes = session.save_bytes(id1).unwrap();

        let c2 = execute_pdfchef_command(&mut session, "pdfchef.createBlank", &json!({ "pages": 1, "name": "DocB.pdf" })).unwrap();
        let id2 = crate::DocId(c2["docId"].as_u64().unwrap());
        let pdf2_bytes = session.save_bytes(id2).unwrap();

        // 2. Merge (`PDFMerger.dll`) DocA (2 pages) + DocB (1 page) -> 3-page merged PDF opened in session
        let merged = execute_pdfchef_command(
            &mut session,
            "pdfchef.merge",
            &json!({
                "openInSession": true,
                "sources": [
                    { "name": "DocA.pdf", "hex": encode_hex(&pdf1_bytes) },
                    { "name": "DocB.pdf", "hex": encode_hex(&pdf2_bytes) },
                ]
            }),
        )
        .unwrap();
        assert_eq!(merged["pages"], json!(3));
        let mid = crate::DocId(merged["docId"].as_u64().unwrap());

        // 3. `UndoRedo` page operations: NewPage -> 4 pages, RotatePages, MovePages, DeletePages -> 3 pages, plus Undo!
        apply_pdfchef_op(&mut session, mid, PdfChefOp::NewPage { at: 1, width_pt: 612.0, height_pt: 792.0 }).unwrap();
        assert_eq!(session.get(mid).unwrap().info.pages.len(), 4);
        apply_pdfchef_op(&mut session, mid, PdfChefOp::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
        apply_pdfchef_op(&mut session, mid, PdfChefOp::MovePages { pages: vec![3], to: 0 }).unwrap();
        apply_pdfchef_op(&mut session, mid, PdfChefOp::DeletePages { pages: vec![2] }).unwrap();
        assert_eq!(session.get(mid).unwrap().info.pages.len(), 3);
        session.undo(mid).unwrap();
        assert_eq!(session.get(mid).unwrap().info.pages.len(), 4, "DeletePageOperation is cleanly undoable");

        // 4. Watermark (`IWatermarkAnnotation`) & Presentation Mode (`PresentationMode.dll`)
        execute_pdfchef_command(&mut session, "pdfchef.applyOp", &json!({ "docId": mid.0, "op": "watermark", "text": "MOVAVI PDFCHEF" })).unwrap();
        execute_pdfchef_command(
            &mut session,
            "pdfchef.applyOp",
            &json!({ "docId": mid.0, "op": "presentationMode", "transition": "Fade", "autoAdvanceSec": 4.0 }),
        )
        .unwrap();

        // 5. `ImageConverter.dll`: Export page 0 to PNG, stamp it as a Signature (`SignatureWindow`), and convert PNG -> PDF
        let exported = execute_pdfchef_command(&mut session, "pdfchef.pdfToImages", &json!({ "docId": mid.0, "pages": [0], "dpi": 72.0, "format": "png" })).unwrap();
        let png_hex = exported["images"][0]["hex"].as_str().unwrap();
        let png_bytes = decode_hex("test", png_hex).unwrap();
        assert_eq!(&png_bytes[0..8], b"\x89PNG\r\n\x1a\n");

        execute_pdfchef_command(
            &mut session,
            "pdfchef.applyOp",
            &json!({ "docId": mid.0, "op": "signature", "page": 0, "signer": "ArtCraft PDFChef", "hex": png_hex }),
        )
        .unwrap();

        let img_pdf = execute_pdfchef_command(&mut session, "pdfchef.imagesToPdf", &json!({ "images": [{ "name": "page0.png", "hex": png_hex }], "dpi": 72.0 })).unwrap();
        assert_eq!(img_pdf["pages"], json!(1));

        // 6. Split / Extract (`pdfchef.extractPages`)
        let split = execute_pdfchef_command(&mut session, "pdfchef.extractPages", &json!({ "docId": mid.0, "pages": [0, 1] })).unwrap();
        assert_eq!(split["pages"], json!(2));
    }

    #[test]
    fn pdfchef_file_info_page_numbering_highlight_text_export_create_and_search_work() {
        let mut session = Session::new().with_clock(|| 1_765_000_000);

        // 1. `ConvertWindow` (`TXT -> PDF`): create a 2-page PDF from text (`\u{c}` form-feed splits pages)
        let created = execute_pdfchef_command(
            &mut session,
            "pdfchef.createFromText",
            &json!({
                "title": "Movavi Suite Manual",
                "name": "Manual.pdf",
                "text": "Chapter One covers AI Background Removal and Motion Tracking.\u{c}Chapter Two covers PDFChef FileInfo Metadata and Page Numbering.",
                "openInSession": true
            }),
        )
        .unwrap();
        assert_eq!(created["pages"], json!(2));
        let doc_id = crate::DocId(created["docId"].as_u64().unwrap());

        // 2. `PDFFileInfo.dll` / `MetadataWindow`: set Title, Author, Subject, Keywords & verify undoable roundtrip
        execute_pdfchef_command(
            &mut session,
            "pdfchef.applyOp",
            &json!({
                "docId": doc_id.0,
                "op": "setFileInfo",
                "title": "PDFChef 2027 Guide",
                "author": "ArtCraft Studio",
                "subject": "ISO 32000-2 Workflows",
                "keywords": "pdfchef, movavi, artcraft"
            }),
        )
        .unwrap();
        let info = execute_pdfchef_command(&mut session, "pdfchef.getFileInfo", &json!({ "docId": doc_id.0 })).unwrap();
        assert_eq!(info["title"], json!("PDFChef 2027 Guide"));
        assert_eq!(info["author"], json!("ArtCraft Studio"));
        assert_eq!(info["keywords"], json!("pdfchef, movavi, artcraft"));

        // 3. `AddHeaderFooter` page numbering & `HighlightTextPageObject` highlight markup
        execute_pdfchef_command(
            &mut session,
            "pdfchef.applyOp",
            &json!({ "docId": doc_id.0, "op": "numberPages", "template": "<<Page 1 of n>>", "fontSize": 9.0 }),
        )
        .unwrap();
        execute_pdfchef_command(
            &mut session,
            "pdfchef.applyOp",
            &json!({ "docId": doc_id.0, "op": "highlight", "page": 0, "rect": [72.0, 680.0, 320.0, 710.0], "note": "Key AI feature", "author": "Reviewer" }),
        )
        .unwrap();
        assert_eq!(session.get(doc_id).unwrap().info.annotations.len(), 1);

        // 4. `ConvertWindow` (`PDF -> Markdown`) & `IDocumentSearchObserver` (`pdfchef.searchText`)
        let md = execute_pdfchef_command(&mut session, "pdfchef.exportText", &json!({ "docId": doc_id.0, "format": "markdown" })).unwrap();
        let md_str = md["text"].as_str().unwrap();
        assert!(md_str.contains("# PDFChef 2027 Guide"), "{md_str}");
        assert!(md_str.contains("Motion Tracking"), "{md_str}");
        assert!(md_str.contains("Page 1 of 2"), "pagination footer extracted: {md_str}");

        let search = execute_pdfchef_command(&mut session, "pdfchef.searchText", &json!({ "docId": doc_id.0, "query": "FileInfo" })).unwrap();
        assert_eq!(search["totalMatches"], json!(1));
        assert_eq!(search["matches"][0]["page"], json!(1));
    }

    #[test]
    fn pdfchef_sample_binary_probe_and_bazaar_stamps_work_with_undo() {
        let mut session = Session::new().with_clock(|| 1_765_000_000);
        let probed = execute_pdfchef_command(&mut session, "pdfchef.inspectBinary", &json!({ "sample": "PDFCore.dll" })).unwrap();
        assert_eq!(probed["isMovaviPdf"], json!(true));
        assert!(!probed["summary"]["rttiClasses"].as_array().unwrap().is_empty());

        let blank = execute_pdfchef_command(&mut session, "pdfchef.createBlank", &json!({ "pages": 2 })).unwrap();
        let doc_id = crate::DocId(blank["docId"].as_u64().unwrap());
        let stamped = execute_pdfchef_command(
            &mut session,
            "pdfchef.installBazaarStamps",
            &json!({ "docId": doc_id.0, "packId": "bazaar.approved_release" }),
        )
        .unwrap();
        assert_eq!(stamped["packTitle"], json!("Bazaar Approved Release Pack"));
        let md = execute_pdfchef_command(&mut session, "pdfchef.exportText", &json!({ "docId": doc_id.0, "format": "markdown" })).unwrap();
        assert!(md["text"].as_str().unwrap().contains("Approved Release"), "stamped text: {}", md["text"]);

        assert!(session.undo(doc_id).is_ok());
    }
}
