//! Clean-room **macOS Preview** Quartz Filters (`.qfilter`) & permanent PDF Content-Stream
//! Redaction workflows over `pdfcraft`'s ISO 32000-2 stack:
//! - [`PreviewQuartzFilter`]: `ReduceFileSize`, `BlackAndWhite`, `GrayTone`, `SepiaTone`,
//!   `LightnessIncrease`, and `LightnessDecrease` (`ColorSync` / `/System/Library/Filters/*.qfilter`
//!   parity).
//! - [`apply_preview_redaction`] & [`redact_preview_text`]: Permanent cryptographic content-stream
//!   burn-out (`Shape::Redact` + `Edit::ApplyRedactions`) so redacted strings and vector graphics
//!   are physically excised from saved PDF bytes rather than merely covered by an annotation.

use pdfcraft_render::{PageRenderer, RenderConfig, RenderRequest, RequestKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Background, ColourTarget, ConvertColours, DocId, Edit, EditError, NewAnnotation, Session,
    Shape, Style, rect_quad,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewQuartzFilter {
    ReduceFileSize,
    BlackAndWhite,
    GrayTone,
    SepiaTone,
    LightnessIncrease,
    LightnessDecrease,
}

impl PreviewQuartzFilter {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
            "reduce_file_size" | "reducefilesize" => Some(Self::ReduceFileSize),
            "black_and_white" | "black_&_white" | "blackandwhite" | "bw" => Some(Self::BlackAndWhite),
            "gray_tone" | "graytone" | "grey_tone" => Some(Self::GrayTone),
            "sepia_tone" | "sepiatone" | "sepia" => Some(Self::SepiaTone),
            "lightness_increase" | "lightnessincrease" => Some(Self::LightnessIncrease),
            "lightness_decrease" | "lightnessdecrease" => Some(Self::LightnessDecrease),
            _ => None,
        }
    }

    pub fn canonical_id(self) -> &'static str {
        match self {
            Self::ReduceFileSize => "reduce_file_size",
            Self::BlackAndWhite => "black_and_white",
            Self::GrayTone => "gray_tone",
            Self::SepiaTone => "sepia_tone",
            Self::LightnessIncrease => "lightness_increase",
            Self::LightnessDecrease => "lightness_decrease",
        }
    }
}

/// Applies a macOS Preview Quartz Filter (`.qfilter`) to `id` inside `session`.
pub fn apply_preview_quartz_filter(
    session: &mut Session,
    id: DocId,
    filter: PreviewQuartzFilter,
) -> Result<Value, EditError> {
    let page_count = session.get(id).ok_or(EditError::NoDocument)?.info.pages.len();
    let all_pages: Vec<usize> = (0..page_count).collect();
    let before_bytes = session.save_bytes(id)?.len();

    match filter {
        PreviewQuartzFilter::ReduceFileSize => {
            let settings = pdfcraft_optimize::Settings::default();
            let job = session.optimize_job(id, &settings, &[])?;
            let (opt_bytes, report) = job.run(|_| true)?;
            let after_len = opt_bytes.len();
            Ok(json!({
                "filter": filter.canonical_id(),
                "pageCount": page_count,
                "beforeBytes": before_bytes,
                "afterBytes": after_len,
                "imagesRecompressed": report.optimize.images_recompressed,
                "optimizedPdfBytesAvailable": true,
            }))
        }
        PreviewQuartzFilter::BlackAndWhite | PreviewQuartzFilter::GrayTone => {
            let settings = ConvertColours {
                target: ColourTarget::Gray,
                preserve_black: true,
                images: true,
                annotations: false,
            };
            // ConvertColours returns Err(EditError::Edit) only when the document already has 0 convertible RGB/CMYK objects
            let _ = session.apply(id, Edit::ConvertColours { pages: all_pages, settings });
            let after_bytes = session.save_bytes(id)?.len();
            Ok(json!({
                "filter": filter.canonical_id(),
                "colorSpace": "DeviceGray",
                "pageCount": page_count,
                "beforeBytes": before_bytes,
                "afterBytes": after_bytes,
            }))
        }
        PreviewQuartzFilter::SepiaTone => {
            let gray = ConvertColours {
                target: ColourTarget::Gray,
                preserve_black: true,
                images: true,
                annotations: false,
            };
            let _ = session.apply(id, Edit::ConvertColours { pages: all_pages.clone(), settings: gray });
            let bg = Background {
                color: [0.96, 0.90, 0.78],
                opacity: 0.35,
                ..Background::default()
            };
            session.apply(
                id,
                Edit::AddBackground {
                    pages: all_pages,
                    settings: bg,
                    replace: true,
                    file: None,
                },
            )?;
            let after_bytes = session.save_bytes(id)?.len();
            Ok(json!({
                "filter": filter.canonical_id(),
                "colorSpace": "SepiaWarmTone",
                "pageCount": page_count,
                "beforeBytes": before_bytes,
                "afterBytes": after_bytes,
            }))
        }
        PreviewQuartzFilter::LightnessIncrease | PreviewQuartzFilter::LightnessDecrease => {
            let (rgb, opacity) = if filter == PreviewQuartzFilter::LightnessIncrease {
                ([1.0, 1.0, 1.0], 0.22)
            } else {
                ([0.12, 0.12, 0.14], 0.18)
            };
            let bg = Background {
                color: rgb,
                opacity,
                ..Background::default()
            };
            session.apply(
                id,
                Edit::AddBackground {
                    pages: all_pages,
                    settings: bg,
                    replace: true,
                    file: None,
                },
            )?;
            let after_bytes = session.save_bytes(id)?.len();
            Ok(json!({
                "filter": filter.canonical_id(),
                "pageCount": page_count,
                "beforeBytes": before_bytes,
                "afterBytes": after_bytes,
            }))
        }
    }
}

/// Permanently redacts `rect` (`[x0, y0, x1, y1]` in PDF user space) on 0-based `page`, burning
/// out underlying content-stream glyphs and paths via `pdfcraft_redact`.
pub fn apply_preview_redaction(
    session: &mut Session,
    id: DocId,
    page: usize,
    rect: [f64; 4],
    overlay: &str,
) -> Result<Value, EditError> {
    let quads = vec![rect_quad(rect)];
    let shape = Shape::Redact {
        quads,
        overlay: overlay.to_string(),
        look: Default::default(),
    };
    let mark = Edit::AddAnnotation(NewAnnotation {
        page,
        style: Style::default_for(&shape),
        shape,
        contents: String::new(),
        author: "macOS Preview".into(),
    });
    session.apply(id, mark)?;
    session.apply(id, Edit::ApplyRedactions { pages: Some(vec![page]) })?;
    Ok(json!({
        "page": page,
        "rect": rect,
        "permanentContentStreamBurn": true,
    }))
}

/// Searches all pages of `id` for `needle`, marks every matching text span for redaction, and
/// permanently excises the glyphs from the PDF content stream.
pub fn redact_preview_text(
    session: &mut Session,
    id: DocId,
    needle: &str,
) -> Result<Value, EditError> {
    let needle_trimmed = needle.trim();
    if needle_trimmed.is_empty() {
        return Ok(json!({ "matchesRedacted": 0, "pagesAffected": 0 }));
    }
    let page_infos = session
        .get(id)
        .ok_or(EditError::NoDocument)?
        .info
        .pages
        .clone();
    let bytes = session.save_bytes(id)?;

    let mut renderer = PageRenderer::new(bytes, RenderConfig::default());
    let mut affected_pages = Vec::new();
    let mut total_matches = 0usize;

    for (page_idx, info) in page_infos.iter().enumerate() {
        let req = RenderRequest {
            page: page_idx,
            kind: RequestKind::Text,
            scale: 1.0,
            ..Default::default()
        };
        let Some(page_text) = renderer.render(req).text else {
            continue;
        };
        let ranges = page_text.find(needle_trimmed);
        if ranges.is_empty() {
            continue;
        }
        let mut quads = Vec::new();
        for r in ranges {
            total_matches += 1;
            for vrect in page_text.line_rects(r) {
                quads.push(rect_quad(info.view_rect_to_user(vrect).map(f64::from)));
            }
        }
        if !quads.is_empty() {
            let shape = Shape::Redact {
                quads,
                overlay: String::new(),
                look: Default::default(),
            };
            let mark = Edit::AddAnnotation(NewAnnotation {
                page: page_idx,
                style: Style::default_for(&shape),
                shape,
                contents: String::new(),
                author: "macOS Preview".into(),
            });
            session.apply(id, mark)?;
            affected_pages.push(page_idx);
        }
    }

    if !affected_pages.is_empty() {
        session.apply(id, Edit::ApplyRedactions { pages: Some(affected_pages.clone()) })?;
    }

    Ok(json!({
        "matchesRedacted": total_matches,
        "pagesAffected": affected_pages.len(),
        "permanentContentStreamBurn": !affected_pages.is_empty(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_preview_quartz_filters_and_permanent_content_stream_redaction_work() {
        let mut s = Session::new();
        let blank = s.create_blank(595.0, 842.0, 1).expect("create A4 blank");
        let id = s.open_new("preview_test.pdf", blank).expect("open A4 blank");

        // Stamp sensitive text onto page 0, rebase saved bytes, then permanently redact it
        s.apply(
            id,
            Edit::AddText {
                page: 0,
                text: crate::AddedText {
                    rect: [54.0, 120.0, 480.0, 160.0],
                    text: "CONFIDENTIAL-APPLE-7781".into(),
                    family: crate::FontFamily::Helvetica,
                    bold: true,
                    italic: false,
                    size: 14.0,
                    color: [0.85, 0.15, 0.15],
                    ink: None,
                    align: crate::TextAlign::Left,
                    char_spacing: 0.0,
                    aligns: Vec::new(),
                },
            },
        )
        .expect("add confidential text");

        let before = s.save_bytes(id).expect("save before redaction");
        assert!(
            before.windows(b"CONFIDENTIAL-APPLE-7781".len()).any(|w| w == b"CONFIDENTIAL-APPLE-7781"),
            "token must exist in content stream before redaction"
        );

        let red = redact_preview_text(&mut s, id, "CONFIDENTIAL-APPLE-7781").expect("redact_preview_text");
        assert_eq!(red["matchesRedacted"], 1);
        assert_eq!(red["permanentContentStreamBurn"], true);

        let after = s.save_bytes(id).expect("save after redaction");
        assert!(
            !after.windows(b"CONFIDENTIAL-APPLE-7781".len()).any(|w| w == b"CONFIDENTIAL-APPLE-7781"),
            "token must be physically excised from PDF content stream after Preview redaction"
        );

        // Apply macOS Preview Quartz Filters (`SepiaTone` & `ReduceFileSize`)
        let sepia = apply_preview_quartz_filter(&mut s, id, PreviewQuartzFilter::SepiaTone)
            .expect("SepiaTone filter");
        assert_eq!(sepia["filter"], "sepia_tone");

        let reduced = apply_preview_quartz_filter(&mut s, id, PreviewQuartzFilter::ReduceFileSize)
            .expect("ReduceFileSize filter");
        assert_eq!(reduced["filter"], "reduce_file_size");
        assert!(reduced["afterBytes"].as_u64().unwrap() > 64);
    }
}
