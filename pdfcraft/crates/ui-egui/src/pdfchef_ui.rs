//! Interactive **PDFChef Studio** floating window (`Window ▸ PDFChef Studio` / `--workflow pdfchef-*`)
//! and control-channel `pdfchef.*` RPC dispatcher over `pdfcraft_engine::pdfchef`.
//!
//! Exposes every clean-room `PDFCore.dll`, `PDFMerger.dll`, `ImageConverter.dll`, and
//! `PresentationMode.dll` workflow in the GUI while keeping the underlying PDF canvas live and
//! undoable (`Ctrl+Z` / `Ctrl+Shift+Z`) through [`PdfCraftApp::apply_edit`].

use std::sync::Arc;

use egui::{RichText, vec2};
use pdfcraft_engine::pdfchef::{
    PdfChefOp, build_bazaar_stamp_pack_edit, build_edit_for_op, execute_pdfchef_command, inspect_pdfchef_module, pdfchef_create_from_text,
    pdfchef_export_text, pdfchef_extract_pages, pdfchef_images_to_pdf, pdfchef_merge, pdfchef_pdf_to_images, pdfchef_search_text,
    synthesize_sample_pdfcore_pe64,
};
use serde_json::{Value, json};

use crate::PdfCraftApp;
use crate::tablet_host::{
    SwipeDirection, TabletGestureAction, TabletModePref, apply_touch_style, configure_studio_window, cycle_tab, touch_quick_bar, touch_tab_strip,
};

const TRANSITION_STYLES: [&str; 7] = ["Fade", "Push", "Wipe", "Split", "Cover", "Uncover", "Dissolve"];

/// Persistent UI state for the movable **PDFChef Studio** window.
#[derive(Clone, Debug)]
pub struct PdfChefStudioState {
    pub open: bool,
    pub tab: u8,
    pub tablet_mode: TabletModePref,
    pub touch_style_applied: bool,
    pub page_width_pt: f64,
    pub page_height_pt: f64,
    pub blank_pages: usize,
    pub add_text: String,
    pub font_size: f64,
    pub bold: bool,
    pub watermark_text: String,
    pub watermark_opacity: f64,
    pub watermark_angle: f64,
    pub signer_name: String,
    pub doc_title: String,
    pub doc_author: String,
    pub doc_keywords: String,
    pub transition_style: String,
    pub auto_advance_on: bool,
    pub auto_advance_sec: f32,
    pub search_query: String,
    pub export_dpi: f64,
    pub module_path: String,
    pub last_rendered_png: Option<Vec<u8>>,
    pub last_exported_markdown: Option<String>,
    pub status: String,
}

impl Default for PdfChefStudioState {
    fn default() -> Self {
        Self {
            open: false,
            tab: 0,
            tablet_mode: TabletModePref::Auto,
            touch_style_applied: false,
            page_width_pt: 612.0,
            page_height_pt: 792.0,
            blank_pages: 1,
            add_text: "PDFChef Note".to_string(),
            font_size: 16.0,
            bold: false,
            watermark_text: "CONFIDENTIAL".to_string(),
            watermark_opacity: 0.35,
            watermark_angle: 45.0,
            signer_name: "Approved".to_string(),
            doc_title: String::new(),
            doc_author: String::new(),
            doc_keywords: String::new(),
            transition_style: "Fade".to_string(),
            auto_advance_on: true,
            auto_advance_sec: 5.0,
            search_query: String::new(),
            export_dpi: 144.0,
            module_path: String::new(),
            last_rendered_png: None,
            last_exported_markdown: None,
            status: String::new(),
        }
    }
}

/// Processes multi-touch & stylus gestures (`2-finger tap Undo`, `3-finger tap Redo`, `PinchZoom`
/// on active PDF view, `LongPress` -> PDFChef Studio, `3-finger swipe` -> Studio tabs or PDF page
/// navigation) and in-memory Mobile/Pad C++ binary module drops.
pub fn tick_tablet_gestures(app: &mut PdfCraftApp, ctx: &egui::Context) {
    app.tablet_gestures.set_mode_pref(app.pdfchef.tablet_mode);
    let actions = ctx.input(|i| app.tablet_gestures.ingest_egui_events(&i.events, i.time));
    let want_touch = app.tablet_gestures.is_touch_mode_active();
    if want_touch != app.pdfchef.touch_style_applied {
        if want_touch {
            let dark = ctx.global_style().visuals.dark_mode;
            apply_touch_style(ctx, app.tablet_gestures.form_factor(), dark);
        } else {
            crate::theme::apply(ctx, app.theme);
        }
        app.pdfchef.touch_style_applied = want_touch;
    }

    for act in actions {
        match act {
            TabletGestureAction::Undo => {
                let _ = app.execute("edit.undo");
            }
            TabletGestureAction::Redo => {
                let _ = app.execute("edit.redo");
            }
            TabletGestureAction::PinchZoom { factor, .. } => {
                if let Some(i) = app.active
                    && let Some(view) = app.views.get_mut(i)
                {
                    view.zoom = (view.zoom * factor).clamp(0.08, 64.0);
                    view.fit = crate::canvas::Fit::None;
                }
            }
            TabletGestureAction::TwoFingerPan { .. } => {}
            TabletGestureAction::LongPress { .. } => {
                app.pdfchef.open = true;
            }
            TabletGestureAction::ThreeFingerSwipe { dir, .. } => {
                if app.pdfchef.open {
                    cycle_tab(&mut app.pdfchef.tab, 5, dir);
                } else if let Some(i) = app.active
                    && let Some(view) = app.views.get_mut(i)
                    && let Some(doc) = app.session.get(view.id)
                {
                    let count = doc.info.pages.len();
                    if count > 0 {
                        let next = match dir {
                            SwipeDirection::Right => view.current.saturating_sub(1),
                            SwipeDirection::Left => (view.current + 1).min(count - 1),
                        };
                        view.current = next;
                        view.goto = Some((next, 0.0));
                    }
                }
            }
        }
    }

    claim_mobile_module_drops(app, ctx);
}

fn claim_mobile_module_drops(app: &mut PdfCraftApp, ctx: &egui::Context) {
    let claimed: Vec<(String, Vec<u8>)> = ctx.input_mut(|i| {
        let mut out = Vec::new();
        let mut keep = Vec::with_capacity(i.raw.dropped_files.len());
        for f in i.raw.dropped_files.drain(..) {
            let name = f.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let lower = if name.is_empty() { f.path().to_string_lossy().to_ascii_lowercase() } else { name.to_ascii_lowercase() };
            let is_module = lower.ends_with(".dll") || lower.ends_with(".dylib") || lower.ends_with(".so") || lower.ends_with(".craftpkg");
            if !f.path().exists()
                && is_module
                && let Ok(bytes) = f.bytes()
                && !bytes.is_empty()
            {
                let disp = if name.is_empty() { "PDFCore.dll".to_string() } else { name };
                out.push((disp, bytes));
            } else {
                keep.push(f);
            }
        }
        i.raw.dropped_files = keep;
        out
    });

    for (name, bytes) in claimed {
        match inspect_pdfchef_module(&bytes, Some(&name)) {
            Ok(sum) => {
                app.pdfchef.status = format!(
                    "{} ({:?}) · category={} · RTTI classes={}",
                    sum.identifier,
                    sum.arch,
                    sum.module_category,
                    sum.rtti_classes.len()
                );
                app.pdfchef.open = true;
                app.pdfchef.tab = 3;
            }
            Err(e) => {
                app.pdfchef.status = e;
                app.pdfchef.open = true;
                app.pdfchef.tab = 3;
            }
        }
    }
}

/// Draws the movable / responsive **PDFChef & Preview Studio** window when `app.pdfchef.open` is `true`.
pub fn show(app: &mut PdfCraftApp, ctx: &egui::Context) {
    if !app.pdfchef.open {
        return;
    }
    let mut open = app.pdfchef.open;
    let base = egui::Window::new(tl!("PDFChef Studio")).id(egui::Id::unique("pdfchef_studio_window"));
    let win = configure_studio_window(base, ctx, &app.tablet_gestures, 520.0);
    win.open(&mut open).show(ctx, |ui| {
        let bar = touch_quick_bar(ui, &mut app.tablet_gestures, &mut app.pdfchef.tablet_mode);
        if bar.undo {
            let _ = app.execute("edit.undo");
        } else if bar.redo {
            let _ = app.execute("edit.redo");
        }
        ui.separator();

        let labels = [
            tl!("Pages & Edit"),
            tl!("Watermark & Sign"),
            tl!("Merge & Convert"),
            tl!("Present, Plug-ins & Touch"),
            tl!("Preview Quartz & Redact"),
        ];
        let label_refs: [&str; 5] = [&labels[0], &labels[1], &labels[2], &labels[3], &labels[4]];
        touch_tab_strip(ui, &mut app.pdfchef.tab, &label_refs, app.tablet_gestures.is_touch_mode_active());
        ui.separator();

        egui::ScrollArea::vertical().id_salt("pdfchef_studio_body").auto_shrink([false, true]).show(ui, |ui| match app.pdfchef.tab {
            0 => show_pages_edit_tab(app, ui),
            1 => show_watermark_sign_tab(app, ui),
            2 => show_merge_convert_tab(app, ui),
            3 => show_present_module_tab(app, ui),
            _ => show_preview_quartz_redact_tab(app, ui),
        });

        if !app.pdfchef.status.is_empty() {
            ui.separator();
            ui.label(RichText::new(&app.pdfchef.status).small());
        }
    });
    app.pdfchef.open = open;
}

/// Dispatches a `pdfchef.*` / `preview.*` RPC command from the UI control channel, keeping open tab views in sync
/// when new documents (`pdfchef.createBlank`, `pdfchef.createFromText`, `pdfchef.merge`) are created.
pub fn execute_control_rpc(app: &mut PdfCraftApp, method: &str, params: &Value) -> Result<Value, String> {
    if method == "pdfchef.studio" {
        if let Some(open) = params.get("open").and_then(Value::as_bool) {
            app.pdfchef.open = open;
        } else {
            app.pdfchef.open = !app.pdfchef.open;
        }
        if let Some(tab) = params.get("tab").and_then(Value::as_u64) {
            app.pdfchef.tab = (tab as u8).min(4);
        }
        return Ok(json!({ "open": app.pdfchef.open, "tab": app.pdfchef.tab }));
    }

    if method == "pdfchef.createBlank" {
        let width = params.get("widthPt").and_then(Value::as_f64).unwrap_or(612.0);
        let height = params.get("heightPt").and_then(Value::as_f64).unwrap_or(792.0);
        let pages = params.get("pages").and_then(Value::as_u64).unwrap_or(1).clamp(1, 500) as usize;
        let name = params.get("name").and_then(Value::as_str).unwrap_or("PDFChef Blank.pdf");
        let bytes = app.session.create_blank(width, height, pages).map_err(|e| e.to_string())?;
        app.open_bytes(name, None, (*bytes).clone())?;
        let doc_id = app.active.and_then(|i| app.views.get(i)).map(|v| v.id.0);
        return Ok(json!({
            "docId": doc_id,
            "pages": pages,
            "bytes": bytes.len(),
        }));
    }

    if method == "pdfchef.createFromText" {
        let text = params.get("text").and_then(Value::as_str).ok_or_else(|| "`pdfchef.createFromText` requires `text`".to_string())?;
        let title = params.get("title").and_then(Value::as_str).unwrap_or("PDFChef Document");
        let name = params.get("name").and_then(Value::as_str).unwrap_or("PDFChef Text.pdf");
        let bytes = pdfchef_create_from_text(&app.session, title, text).map_err(|e| e.to_string())?;
        let open_after = params.get("openInSession").and_then(Value::as_bool).unwrap_or(true);
        let (doc_id, pages) = if open_after {
            app.open_bytes(name, None, (*bytes).clone())?;
            let id = app.active.and_then(|i| app.views.get(i)).map(|v| v.id);
            let count = id.and_then(|d| app.session.get(d)).map_or(1, |doc| doc.info.pages.len());
            (id.map(|d| d.0), count)
        } else {
            (None, pdfcraft_engine::source_page_count(&bytes, None).unwrap_or(1))
        };
        return Ok(json!({
            "docId": doc_id,
            "pages": pages,
            "bytes": bytes.len(),
        }));
    }

    execute_pdfchef_command(&mut app.session, method, params)
}

fn active_doc_page_info(app: &PdfCraftApp) -> Option<(pdfcraft_engine::DocId, usize, usize)> {
    let idx = app.active?;
    let view = app.views.get(idx)?;
    let doc = app.session.get(view.id)?;
    let count = doc.info.pages.len();
    let cur = view.current.min(count.saturating_sub(1));
    Some((view.id, cur, count))
}

fn apply_op_to_active(app: &mut PdfCraftApp, op: PdfChefOp, ok_msg: String) {
    let Some((_, _, page_count)) = active_doc_page_info(app) else {
        app.pdfchef.status = "Open or create a PDF tab first.".to_string();
        return;
    };
    let edit = build_edit_for_op(&app.session, page_count, op);
    if app.apply_edit(edit) {
        app.pdfchef.status = ok_msg;
    } else {
        app.pdfchef.status = "Operation could not be applied to the active PDF.".to_string();
    }
}

fn show_pages_edit_tab(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
    egui::Grid::new("pdfchef-pages-grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label(tl!("Blank Page Size (pt):"));
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut app.pdfchef.page_width_pt).range(72.0..=2880.0).suffix(" W"));
            ui.add(egui::DragValue::new(&mut app.pdfchef.page_height_pt).range(72.0..=2880.0).suffix(" H"));
            ui.add(egui::DragValue::new(&mut app.pdfchef.blank_pages).range(1..=100).prefix("x"));
        });
        ui.end_row();
        ui.label(tl!("Text Stamp:"));
        ui.text_edit_singleline(&mut app.pdfchef.add_text);
        ui.end_row();
        ui.label(tl!("Font Size / Style:"));
        ui.horizontal(|ui| {
            ui.add(egui::Slider::new(&mut app.pdfchef.font_size, 8.0..=72.0).suffix(" pt"));
            ui.checkbox(&mut app.pdfchef.bold, tl!("Bold"));
        });
        ui.end_row();
    });

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(RichText::new(tl!("Create Blank PDF Tab")).strong()).clicked() {
            match app.session.create_blank(app.pdfchef.page_width_pt, app.pdfchef.page_height_pt, app.pdfchef.blank_pages) {
                Ok(bytes) => match app.open_bytes("PDFChef Blank.pdf", None, (*bytes).clone()) {
                    Ok(()) => app.pdfchef.status = format!("Created blank PDF ({} page(s)).", app.pdfchef.blank_pages),
                    Err(e) => app.pdfchef.status = e,
                },
                Err(e) => app.pdfchef.status = e.to_string(),
            }
        }
        if ui.button(tl!("Insert Page After")).clicked() {
            let at = active_doc_page_info(app).map_or(0, |(_, cur, count)| (cur + 1).min(count));
            let op = PdfChefOp::NewPage {
                at,
                width_pt: app.pdfchef.page_width_pt,
                height_pt: app.pdfchef.page_height_pt,
            };
            apply_op_to_active(app, op, format!("Inserted blank page at #{}.", at + 1));
        }
        if ui.button(tl!("Rotate +90°")).clicked()
            && let Some((_, cur, _)) = active_doc_page_info(app)
        {
            apply_op_to_active(app, PdfChefOp::RotatePages { pages: vec![cur], degrees: 90 }, format!("Rotated page #{} +90°.", cur + 1));
        }
        if ui.button(tl!("Rotate -90°")).clicked()
            && let Some((_, cur, _)) = active_doc_page_info(app)
        {
            apply_op_to_active(app, PdfChefOp::RotatePages { pages: vec![cur], degrees: -90 }, format!("Rotated page #{} -90°.", cur + 1));
        }
    });

    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Move Page to Front")).clicked()
            && let Some((_, cur, _)) = active_doc_page_info(app)
        {
            apply_op_to_active(app, PdfChefOp::MovePages { pages: vec![cur], to: 0 }, format!("Moved page #{} to front.", cur + 1));
        }
        let can_delete = active_doc_page_info(app).is_some_and(|(_, _, count)| count > 1);
        if ui.add_enabled(can_delete, egui::Button::new(tl!("Delete Current Page"))).clicked()
            && let Some((_, cur, _)) = active_doc_page_info(app)
        {
            apply_op_to_active(app, PdfChefOp::DeletePages { pages: vec![cur] }, format!("Deleted page #{}.", cur + 1));
        }
        if ui.button(tl!("Add Text to Page")).clicked()
            && let Some((_, cur, _)) = active_doc_page_info(app)
        {
            let text = app.pdfchef.add_text.trim().to_string();
            if !text.is_empty() {
                let op = PdfChefOp::AddText {
                    page: cur,
                    rect: [72.0, 96.0, 520.0, 148.0],
                    text: text.clone(),
                    font_size: app.pdfchef.font_size,
                    rgb: [0.06, 0.12, 0.24],
                    bold: app.pdfchef.bold,
                };
                apply_op_to_active(app, op, format!("Added text `{text}` on page #{}.", cur + 1));
            }
        }
        if ui.button(tl!("Number All Pages")).clicked() {
            let op = PdfChefOp::NumberPages {
                pages: Vec::new(),
                template: "<<Page 1 of n>>".to_string(),
                start_number: 1,
                font_size: 9.0,
            };
            apply_op_to_active(app, op, "Added `<<Page 1 of n>>` footer numbering across all pages.".to_string());
        }
        if ui.button(tl!("Highlight Area")).clicked()
            && let Some((_, cur, _)) = active_doc_page_info(app)
        {
            let note = app.pdfchef.add_text.trim().to_string();
            let op = PdfChefOp::HighlightRect {
                page: cur,
                rect: [72.0, 96.0, 360.0, 132.0],
                note,
                author: "PDFChef".to_string(),
            };
            apply_op_to_active(app, op, format!("Added highlight markup on page #{}.", cur + 1));
        }
        if ui.button(tl!("Undo")).clicked() {
            let _ = app.execute("edit.undo");
        }
    });
}

fn show_watermark_sign_tab(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
    egui::Grid::new("pdfchef-wm-sign-grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label(tl!("Watermark Text:"));
        ui.text_edit_singleline(&mut app.pdfchef.watermark_text);
        ui.end_row();
        ui.label(tl!("Opacity:"));
        ui.add(egui::Slider::new(&mut app.pdfchef.watermark_opacity, 0.05..=1.0));
        ui.end_row();
        ui.label(tl!("Rotation Angle:"));
        ui.add(egui::Slider::new(&mut app.pdfchef.watermark_angle, -90.0..=90.0).suffix("°"));
        ui.end_row();
        ui.label(tl!("Signer Name:"));
        ui.text_edit_singleline(&mut app.pdfchef.signer_name);
        ui.end_row();
        ui.label(tl!("Document Title:"));
        ui.text_edit_singleline(&mut app.pdfchef.doc_title);
        ui.end_row();
        ui.label(tl!("Author / Keywords:"));
        ui.horizontal(|ui| {
            ui.add_sized(vec2(120.0, 22.0), egui::TextEdit::singleline(&mut app.pdfchef.doc_author));
            ui.add_sized(vec2(150.0, 22.0), egui::TextEdit::singleline(&mut app.pdfchef.doc_keywords));
        });
        ui.end_row();
    });

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(RichText::new(tl!("Apply Watermark to All Pages")).strong()).clicked() {
            let op = PdfChefOp::AddWatermark {
                pages: Vec::new(),
                text: app.pdfchef.watermark_text.clone(),
                opacity: app.pdfchef.watermark_opacity,
                rotation_deg: app.pdfchef.watermark_angle,
            };
            let label = app.pdfchef.watermark_text.clone();
            apply_op_to_active(app, op, format!("Applied watermark `{label}`."));
        }
        if ui.button(tl!("Stamp Signature on Current Page")).clicked()
            && let Some((_, cur, _)) = active_doc_page_info(app)
        {
            let signer = app.pdfchef.signer_name.trim().to_string();
            let badge_png = build_signature_badge_png();
            let op = PdfChefOp::StampSignature {
                page: cur,
                rect: [350.0, 64.0, 540.0, 132.0],
                signer: if signer.is_empty() { "Approved".to_string() } else { signer.clone() },
                image_bytes: Arc::new(badge_png),
            };
            apply_op_to_active(app, op, format!("Stamped signature on page #{}.", cur + 1));
        }
        if ui.button(tl!("Load Metadata")).clicked() {
            if let Some((doc_id, _, _)) = active_doc_page_info(app)
                && let Some(doc) = app.session.get(doc_id)
            {
                app.pdfchef.doc_title = doc.info.title.clone().unwrap_or_default();
                app.pdfchef.doc_author = doc.info.author.clone().unwrap_or_default();
                app.pdfchef.doc_keywords = doc.info.keywords.clone().unwrap_or_default();
                app.pdfchef.status = "Loaded PDFFileInfo metadata from active PDF.".to_string();
            } else {
                app.pdfchef.status = "Open a PDF tab first.".to_string();
            }
        }
        if ui.button(tl!("Apply Metadata")).clicked() {
            let op = PdfChefOp::SetFileInfo {
                title: Some(app.pdfchef.doc_title.trim().to_string()),
                author: Some(app.pdfchef.doc_author.trim().to_string()),
                subject: None,
                keywords: Some(app.pdfchef.doc_keywords.trim().to_string()),
            };
            apply_op_to_active(app, op, "Updated PDFFileInfo Title, Author & Keywords.".to_string());
        }
    });
}

fn show_merge_convert_tab(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(tl!("Render / Import DPI:"));
        ui.add(egui::Slider::new(&mut app.pdfchef.export_dpi, 72.0..=300.0).suffix(" DPI"));
    });
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(RichText::new(tl!("Merge All Open PDF Tabs")).strong()).clicked() {
            let mut sources = Vec::new();
            for v in &app.views {
                if let (Some(doc), Ok(bytes)) = (app.session.get(v.id), app.session.save_bytes(v.id)) {
                    sources.push((doc.name.clone(), bytes, None));
                }
            }
            if sources.len() < 2 {
                app.pdfchef.status = "Open at least 2 PDF tabs to merge with PDFMerger.".to_string();
            } else {
                match pdfchef_merge(&app.session, &sources) {
                    Ok(merged) => match app.open_bytes("PDFChef Merged.pdf", None, (*merged).clone()) {
                        Ok(()) => app.pdfchef.status = format!("Merged {} PDF tabs into `PDFChef Merged.pdf`.", sources.len()),
                        Err(e) => app.pdfchef.status = e,
                    },
                    Err(e) => app.pdfchef.status = e.to_string(),
                }
            }
        }
        if ui.button(tl!("Extract Current Page to New Tab")).clicked() {
            if let Some((doc_id, cur, _)) = active_doc_page_info(app) {
                match pdfchef_extract_pages(&app.session, doc_id, &[cur]) {
                    Ok(out) => {
                        let tab_name = format!("Extracted Page {}.pdf", cur + 1);
                        match app.open_bytes(&tab_name, None, (*out).clone()) {
                            Ok(()) => app.pdfchef.status = format!("Extracted page #{} into `{tab_name}`.", cur + 1),
                            Err(e) => app.pdfchef.status = e,
                        }
                    }
                    Err(e) => app.pdfchef.status = e.to_string(),
                }
            } else {
                app.pdfchef.status = "Open a PDF tab first.".to_string();
            }
        }
    });

    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Render Current Page to PNG")).clicked() {
            if let Some((doc_id, cur, _)) = active_doc_page_info(app) {
                match pdfchef_pdf_to_images(&app.session, doc_id, &[cur], app.pdfchef.export_dpi, None) {
                    Ok(mut imgs) => {
                        if let Some((_, bytes)) = imgs.pop() {
                            let len = bytes.len();
                            app.pdfchef.last_rendered_png = Some(bytes);
                            app.pdfchef.status = format!("Rendered page #{} to PNG ({} bytes @ {:.0} DPI).", cur + 1, len, app.pdfchef.export_dpi);
                        }
                    }
                    Err(e) => app.pdfchef.status = e.to_string(),
                }
            } else {
                app.pdfchef.status = "Open a PDF tab first.".to_string();
            }
        }
        let has_png = app.pdfchef.last_rendered_png.is_some();
        if ui.add_enabled(has_png, egui::Button::new(tl!("Convert Rendered PNG -> New PDF Tab"))).clicked()
            && let Some(png) = app.pdfchef.last_rendered_png.clone()
        {
            match pdfchef_images_to_pdf(&app.session, &[("page.png".to_string(), png)], Some(app.pdfchef.export_dpi)) {
                Ok(pdf_bytes) => match app.open_bytes("PDFChef Image.pdf", None, (*pdf_bytes).clone()) {
                    Ok(()) => app.pdfchef.status = "Converted rendered PNG into `PDFChef Image.pdf`.".to_string(),
                    Err(e) => app.pdfchef.status = e,
                },
                Err(e) => app.pdfchef.status = e.to_string(),
            }
        }
    });

    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Export PDF -> Markdown")).clicked() {
            if let Some((doc_id, _, _)) = active_doc_page_info(app) {
                match pdfchef_export_text(&app.session, doc_id, &[], true) {
                    Ok((md, pages)) => {
                        let chars = md.chars().count();
                        app.pdfchef.last_exported_markdown = Some(md);
                        app.pdfchef.status = format!("Exported {} page(s) to Markdown ({chars} chars).", pages.len());
                    }
                    Err(e) => app.pdfchef.status = e,
                }
            } else {
                app.pdfchef.status = "Open a PDF tab first.".to_string();
            }
        }
        let has_md = app.pdfchef.last_exported_markdown.is_some();
        if ui.add_enabled(has_md, egui::Button::new(tl!("Convert Markdown -> New PDF Tab"))).clicked()
            && let Some(md) = app.pdfchef.last_exported_markdown.clone()
        {
            let title = if app.pdfchef.doc_title.trim().is_empty() { "PDFChef Converted" } else { app.pdfchef.doc_title.trim() };
            match pdfchef_create_from_text(&app.session, title, &md) {
                Ok(pdf_bytes) => match app.open_bytes("PDFChef Converted.pdf", None, (*pdf_bytes).clone()) {
                    Ok(()) => app.pdfchef.status = "Converted Markdown text into `PDFChef Converted.pdf`.".to_string(),
                    Err(e) => app.pdfchef.status = e,
                },
                Err(e) => app.pdfchef.status = e.to_string(),
            }
        }
    });
}

fn show_present_module_tab(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
    egui::Grid::new("pdfchef-present-grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label(tl!("Slide Transition (/Trans):"));
        craft_ui::ComboBox::from_id_salt("pdfchef-transition-combo")
            .selected_text(&app.pdfchef.transition_style)
            .width(180.0)
            .show_ui(ui, |ui| {
                for st in TRANSITION_STYLES {
                    if ui.selectable_label(app.pdfchef.transition_style == st, st).clicked() {
                        app.pdfchef.transition_style = st.to_string();
                    }
                }
            });
        ui.end_row();
        ui.label(tl!("Auto-Advance (/Dur):"));
        ui.horizontal(|ui| {
            ui.checkbox(&mut app.pdfchef.auto_advance_on, tl!("Enable"));
            ui.add_enabled(app.pdfchef.auto_advance_on, egui::Slider::new(&mut app.pdfchef.auto_advance_sec, 1.0..=60.0).suffix(" s"));
        });
        ui.end_row();
        ui.label(tl!("Search Text:"));
        ui.add_sized(vec2(260.0, 22.0), egui::TextEdit::singleline(&mut app.pdfchef.search_query));
        ui.end_row();
        ui.label(tl!("PDFChef C++ Binary Path:"));
        ui.add_sized(vec2(260.0, 22.0), egui::TextEdit::singleline(&mut app.pdfchef.module_path));
        ui.end_row();
    });

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(RichText::new(tl!("Apply Presentation Mode")).strong()).clicked() {
            let op = PdfChefOp::PresentationMode {
                transition_style: app.pdfchef.transition_style.clone(),
                auto_advance_sec: app.pdfchef.auto_advance_on.then_some(app.pdfchef.auto_advance_sec),
            };
            let tr_name = app.pdfchef.transition_style.clone();
            apply_op_to_active(app, op, format!("Applied PresentationMode (`{tr_name}` transitions + FullScreen initial view)."));
        }
        if ui.button(tl!("Search PDF Text")).clicked() {
            if let Some((doc_id, _, _)) = active_doc_page_info(app) {
                let q = app.pdfchef.search_query.trim().to_string();
                match pdfchef_search_text(&app.session, doc_id, &q, false) {
                    Ok((total, hits)) => {
                        let first = hits.first().map(|(p, _, _)| format!(" (first on page #{})", p + 1)).unwrap_or_default();
                        app.pdfchef.status = format!("Found {total} match(es) across {} page(s){first}.", hits.len());
                    }
                    Err(e) => app.pdfchef.status = e,
                }
            } else {
                app.pdfchef.status = "Open a PDF tab first.".to_string();
            }
        }
        if ui.button(tl!("Probe Sample PDFCore.dll (W^X)")).clicked() {
            let sample = synthesize_sample_pdfcore_pe64();
            match inspect_pdfchef_module(&sample, Some("PDFCore.dll")) {
                Ok(sum) => {
                    app.pdfchef.status = format!(
                        "{} ({:?}) · category={} · RTTI classes={}",
                        sum.identifier,
                        sum.arch,
                        sum.module_category,
                        sum.rtti_classes.len()
                    );
                }
                Err(e) => app.pdfchef.status = e,
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if ui.button(tl!("Inspect C++ Module (Zero-JIT)")).clicked() {
            let path = app.pdfchef.module_path.trim().to_string();
            if path.is_empty() {
                app.pdfchef.status = "Enter a path to PDFCore.dll / PDFMerger.dll / libPDFCore.dylib.".to_string();
            } else {
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        let hint = std::path::Path::new(&path).file_name().and_then(|n| n.to_str());
                        match inspect_pdfchef_module(&bytes, hint) {
                            Ok(sum) => {
                                app.pdfchef.status = format!(
                                    "{} ({:?}) · category={} · RTTI classes={}",
                                    sum.identifier,
                                    sum.arch,
                                    sum.module_category,
                                    sum.rtti_classes.len()
                                );
                            }
                            Err(e) => app.pdfchef.status = e,
                        }
                    }
                    Err(e) => app.pdfchef.status = format!("{path}: {e}"),
                }
            }
        }
    });

    ui.separator();
    ui.label(RichText::new(tl!("Movavi Bazaar Editorial Stamp Packs & Mobile/Pad Touch UX")).strong());
    ui.horizontal_wrapped(|ui| {
        for (pack_id, label) in [
            ("bazaar.editorial_confidential", "Stamp Bazaar Confidential Pack"),
            ("bazaar.approved_release", "Stamp Bazaar Approved Pack"),
            ("bazaar.draft_review", "Stamp Bazaar Draft Review Pack"),
        ] {
            if ui.button(label).clicked() {
                if let Some((_, _, page_count)) = active_doc_page_info(app) {
                    let (title, batch) = build_bazaar_stamp_pack_edit(&app.session, page_count, pack_id);
                    if app.apply_edit(batch) {
                        app.pdfchef.status = format!("Applied `{title}` across {page_count} page(s).");
                    }
                } else {
                    app.pdfchef.status = "Open or create a PDF tab first.".to_string();
                }
            }
        }
    });
    let layout = app.tablet_gestures.responsive_layout(ui.ctx().content_rect().size());
    ui.label(
        RichText::new(format!(
            "Layout: {} · 2-finger tap Undo · 3-finger tap Redo · Pinch Zoom · Long-Press Studio · 3-finger Swipe Tabs/Pages",
            layout.badge()
        ))
        .small(),
    );
}

fn refresh_active_pdf_view(app: &mut PdfCraftApp, doc_id: pdfcraft_engine::DocId) {
    if let (Some(idx), Some(doc)) = (app.active, app.session.get(doc_id))
        && let Some(view) = app.views.get_mut(idx)
    {
        view.document_changed(&doc.info);
    }
    if let Some(ctx) = &app.ctx {
        ctx.request_repaint();
    }
}

fn show_preview_quartz_redact_tab(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
    use pdfcraft_engine::apple_preview::{
        PreviewQuartzFilter, apply_preview_quartz_filter, apply_preview_redaction, redact_preview_text,
    };

    ui.label(RichText::new(tl!("macOS Preview Quartz Filters (.qfilter ColorSync Parity)")).strong());
    ui.horizontal_wrapped(|ui| {
        for (filter, label) in [
            (PreviewQuartzFilter::ReduceFileSize, "Reduce File Size"),
            (PreviewQuartzFilter::BlackAndWhite, "Black & White"),
            (PreviewQuartzFilter::GrayTone, "Gray Tone"),
            (PreviewQuartzFilter::SepiaTone, "Sepia Tone"),
            (PreviewQuartzFilter::LightnessIncrease, "Lightness Increase"),
            (PreviewQuartzFilter::LightnessDecrease, "Lightness Decrease"),
        ] {
            if ui.button(label).clicked() {
                if let Some((doc_id, _, _)) = active_doc_page_info(app) {
                    match apply_preview_quartz_filter(&mut app.session, doc_id, filter) {
                        Ok(v) => {
                            refresh_active_pdf_view(app, doc_id);
                            let before = v["beforeBytes"].as_u64().unwrap_or(0);
                            let after = v["afterBytes"].as_u64().unwrap_or(0);
                            app.pdfchef.status = format!(
                                "Applied Quartz Filter `{}` ({before} -> {after} bytes).",
                                filter.canonical_id()
                            );
                        }
                        Err(e) => app.pdfchef.status = e.to_string(),
                    }
                } else {
                    app.pdfchef.status = "Open or create a PDF tab first.".to_string();
                }
            }
        }
    });

    ui.add_space(6.0);
    ui.separator();
    ui.label(RichText::new(tl!("Permanent Content-Stream Redaction (Physical Glyph Burn-Out)")).strong());
    ui.horizontal(|ui| {
        ui.label(tl!("Sensitive Text:"));
        ui.text_edit_singleline(&mut app.pdfchef.search_query);
        if ui.button(RichText::new(tl!("Redact All Matches")).strong()).clicked() {
            let needle = app.pdfchef.search_query.trim().to_string();
            if needle.is_empty() {
                app.pdfchef.status = "Enter sensitive text to permanently redact.".to_string();
            } else if let Some((doc_id, _, _)) = active_doc_page_info(app) {
                match redact_preview_text(&mut app.session, doc_id, &needle) {
                    Ok(v) => {
                        refresh_active_pdf_view(app, doc_id);
                        let hits = v["matchesRedacted"].as_u64().unwrap_or(0);
                        let pages = v["pagesAffected"].as_u64().unwrap_or(0);
                        app.pdfchef.status = format!("Permanently excised {hits} match(es) across {pages} page(s).");
                    }
                    Err(e) => app.pdfchef.status = e.to_string(),
                }
            } else {
                app.pdfchef.status = "Open or create a PDF tab first.".to_string();
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button("Redact Current Page Header Zone ([54, 700, 540, 760])").clicked() {
            if let Some((doc_id, cur_page, _)) = active_doc_page_info(app) {
                match apply_preview_redaction(&mut app.session, doc_id, cur_page, [54.0, 700.0, 540.0, 760.0], "REDACTED") {
                    Ok(_) => {
                        refresh_active_pdf_view(app, doc_id);
                        app.pdfchef.status = format!("Permanently redacted header zone on page {}.", cur_page + 1);
                    }
                    Err(e) => app.pdfchef.status = e.to_string(),
                }
            } else {
                app.pdfchef.status = "Open or create a PDF tab first.".to_string();
            }
        }
    });
}

/// Builds a compact, spec-valid uncompressed RGBA PNG signature stamp (`64 x 20`) with a dark navy
/// border and signature stroke in pure Rust (zero external file dependency).
fn build_signature_badge_png() -> Vec<u8> {
    const W: u32 = 64;
    const H: u32 = 20;
    let mut raw = Vec::with_capacity((H as usize) * (1 + (W as usize) * 4));
    for y in 0..H {
        raw.push(0); // filter: None
        for x in 0..W {
            let border = x == 0 || x == W - 1 || y == 0 || y == H - 1;
            let wave_y = 10i32 + (((x as i32 * 3) % 7) - 3);
            let stroke = (4..60).contains(&x) && ((y as i32 - wave_y).abs() <= 1 || y == 15);
            if border || stroke {
                raw.extend_from_slice(&[18, 56, 132, 240]);
            } else {
                raw.extend_from_slice(&[246, 250, 255, 220]);
            }
        }
    }

    // Store raw scanlines in a valid zlib stored-deflate stream (`CMF=0x78, FLG=0x01`).
    let mut zlib = Vec::with_capacity(raw.len() + 16);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_last = idx + 1 == chunks.len();
        zlib.push(u8::from(is_last));
        let len = chunk.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&W.to_be_bytes());
    ihdr.extend_from_slice(&H.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    write_png_chunk(&mut png, *b"IHDR", &ihdr);
    write_png_chunk(&mut png, *b"IDAT", &zlib);
    write_png_chunk(&mut png, *b"IEND", &[]);
    png
}

fn write_png_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFFu32;
    for &b in kind.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if (crc & 1) != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn pdfchef_studio_window_workflow_commands_and_rpc_work_end_to_end() {
        let mut app = PdfCraftApp::new();
        assert!(!app.pdfchef.open);

        // 1. `--workflow pdfchef-studio` & `--workflow preview-quartz` open PDFChef/Preview Studio cleanly.
        app.set_option("workflow", "preview-quartz").unwrap();
        assert!(app.pdfchef.open);
        assert_eq!(app.pdfchef.tab, 4);

        app.set_option("workflow", "pdfchef-studio").unwrap();
        assert!(app.pdfchef.open);
        assert_eq!(app.pdfchef.tab, 0);

        // 2. Toggle via `pdfchef.studio` registered command.
        assert!(app.execute("pdfchef.studio"));
        assert!(!app.pdfchef.open);
        assert!(app.execute("pdfchef.studio"));
        assert!(app.pdfchef.open);

        // 3. Control RPC `pdfchef.createBlank` opens a live PDF tab, and `pdfchef.applyOp` mutates it.
        let created = execute_control_rpc(&mut app, "pdfchef.createBlank", &json!({ "pages": 2, "name": "Deck.pdf" })).unwrap();
        let doc_id = created["docId"].as_u64().unwrap();
        assert_eq!(app.views.len(), 1);

        // File menu / Cmd+K `preview.quartz_filter` & `preview.redact` execute cleanly when a doc is open.
        assert!(app.execute("preview.quartz_filter"));
        assert!(app.pdfchef.open);
        assert_eq!(app.pdfchef.tab, 4);
        assert!(app.execute("preview.redact"));
        assert_eq!(app.pdfchef.tab, 4);

        let rotated = execute_control_rpc(
            &mut app,
            "pdfchef.applyOp",
            &json!({ "docId": doc_id, "op": "rotatePages", "pages": [0], "degrees": 90 }),
        )
        .unwrap();
        assert_eq!(rotated["pages"], 2);

        let txt_doc = execute_control_rpc(
            &mut app,
            "pdfchef.createFromText",
            &json!({ "title": "PDFChef Notes", "text": "Movavi PDFChef Studio live tab", "name": "Notes.pdf" }),
        )
        .unwrap();
        let txt_id = txt_doc["docId"].as_u64().unwrap();
        assert_eq!(app.views.len(), 2);
        execute_control_rpc(
            &mut app,
            "pdfchef.applyOp",
            &json!({ "docId": txt_id, "op": "setFileInfo", "title": "PDFChef Notes 2027", "author": "ArtCraft" }),
        )
        .unwrap();
        let md = execute_control_rpc(&mut app, "pdfchef.exportText", &json!({ "docId": txt_id, "format": "markdown" })).unwrap();
        assert!(md["text"].as_str().unwrap().contains("Movavi PDFChef Studio"));
        let hits = execute_control_rpc(&mut app, "pdfchef.searchText", &json!({ "docId": txt_id, "query": "Studio" })).unwrap();
        assert_eq!(hits["totalMatches"], 1);

        // 4. Headless egui pass across all 5 PDFChef & Preview Studio tabs on both Pad (1024x768) and Mobile (390x844).
        let sig_png = build_signature_badge_png();
        assert!(sig_png.starts_with(b"\x89PNG\r\n\x1a\n"));

        let ctx = egui::Context::default();
        for (size, mode) in [([1024.0_f32, 768.0], TabletModePref::TabletTouch), ([390.0, 844.0], TabletModePref::MobileCompact)] {
            app.pdfchef.tablet_mode = mode;
            for tab in 0..=4u8 {
                app.pdfchef.tab = tab;
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]))),
                        ..Default::default()
                    },
                    |ui| {
                        let c = ui.ctx().clone();
                        tick_tablet_gestures(&mut app, &c);
                        show(&mut app, &c);
                    },
                );
                out.textures_delta.clear();
            }
        }
        assert!(app.pdfchef.open);

        // 5. Verify 1-tap Page Insert + 2-finger touch Undo on active PDF tab!
        let active_doc = app.views[app.active.unwrap()].id;
        assert_eq!(app.session.get(active_doc).unwrap().info.pages.len(), 1);
        apply_op_to_active(&mut app, PdfChefOp::NewPage { at: 1, width_pt: 612.0, height_pt: 792.0 }, "Inserted".into());
        assert_eq!(app.session.get(active_doc).unwrap().info.pages.len(), 2);

        let mk_touch = |id: u64, phase: egui::TouchPhase, x: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos: egui::pos2(x, 120.0),
            force: Some(0.5),
        };
        let _ = ctx.run_ui(
            egui::RawInput {
                time: Some(1.0),
                events: vec![mk_touch(1, egui::TouchPhase::Start, 100.0), mk_touch(2, egui::TouchPhase::Start, 160.0)],
                ..Default::default()
            },
            |ui| tick_tablet_gestures(&mut app, ui.ctx()),
        );
        let _ = ctx.run_ui(
            egui::RawInput {
                time: Some(1.1),
                events: vec![mk_touch(1, egui::TouchPhase::End, 100.0), mk_touch(2, egui::TouchPhase::End, 160.0)],
                ..Default::default()
            },
            |ui| tick_tablet_gestures(&mut app, ui.ctx()),
        );
        assert_eq!(app.session.get(active_doc).unwrap().info.pages.len(), 1, "2-finger tap should undo page insertion");
    }
}
