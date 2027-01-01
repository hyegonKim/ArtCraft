//! Apple Creator Studio & Apple Creative App Suite (14 products + `AudioUnit` `.component`
//! `AUv2`/`AUv3` + `FxPlug4` `.fxplug` binary plug-ins) counterpart catalog, macOS `/Applications`
//! & `/System/Applications` bundle discovery metadata, iPadOS Universal bundle IDs, and Task-First
//! Quick Action workflow cards.
//!
//! Pure data and deterministic logic (zero filesystem or process I/O), shared unchanged across
//! desktop, mobile/pad, and `wasm32-unknown-unknown` builds.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::CraftApp;
use crate::counterpart::{route_file_extension, route_secondary_file_extensions};

/// Product identifier across the 14-product Apple Creator Studio & Apple Creative App ecosystem.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AppleProductId {
    FinalCutPro13,
    Motion7,
    Compressor6,
    LogicPro13,
    MainStage5,
    GarageBand,
    PixelmatorPro5,
    Photomator,
    ApplePhotos,
    Keynote16,
    Pages16,
    Numbers16,
    Freeform,
    MacPreview,
}

/// Static 1:1 counterpart specification mapping an Apple Creator Studio / Apple Creative app to ArtCraft.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppleProductSpec {
    pub id: AppleProductId,
    /// Canonical Apple product name.
    pub apple_name: &'static str,
    /// Target Apple Creator Studio release version.
    pub release_version: &'static str,
    /// Canonical macOS/iPadOS CFBundleIdentifier.
    pub bundle_identifier: &'static str,
    /// macOS bundle paths under `/Applications` or `/System/Applications`.
    pub mac_bundle_paths: &'static [&'static str],
    /// Whether an iPadOS (`>= 600pt`) Touch / Apple Pencil counterpart exists.
    pub has_ipad_counterpart: bool,
    /// Primary ArtCraft counterpart label.
    pub primary_artcraft_name: &'static str,
    /// Primary catalog `app_id`.
    pub primary_app_id: &'static str,
    /// Secondary ArtCraft catalog `app_id`s participating in cross-app workflows.
    pub secondary_app_ids: &'static [&'static str],
    /// Clean-room feature parity summary.
    pub parity_notes: &'static str,
    /// Project, bundle, media, and binary plug-in extensions handled by this counterpart.
    pub supported_extensions: &'static [&'static str],
}

impl AppleProductSpec {
    pub fn by_id(id: AppleProductId) -> &'static Self {
        APPLE_CREATOR_STUDIO_PRODUCTS.iter().find(|p| p.id == id).unwrap_or(&APPLE_CREATOR_STUDIO_PRODUCTS[0])
    }
}

/// Complete 14-product Apple Creator Studio & Apple Creative App -> ArtCraft counterpart matrix.
pub const APPLE_CREATOR_STUDIO_PRODUCTS: [AppleProductSpec; 14] = [
    AppleProductSpec {
        id: AppleProductId::FinalCutPro13,
        apple_name: "Final Cut Pro 13",
        release_version: "13.0",
        bundle_identifier: "com.apple.FinalCut",
        mac_bundle_paths: &["/Applications/Final Cut Pro.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "FilmCraft",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["effectcraft", "soundcraft"],
        parity_notes: "FCPXML 1.12/1.13 & .fcpxmld bundle round-trip, Magnetic Roles (dialogue/music/effects/captions/video), Multi-Take Clip Auditions, AI Magnetic Mask, Voice Isolation, ProRes 422/4444/XQ, and iPad Jog Wheel + Live Drawing parity.",
        supported_extensions: &[".fcpxml", ".fcpxmld", ".fcpbundle", ".mov", ".mp4", ".fxplug", ".component"],
    },
    AppleProductSpec {
        id: AppleProductId::Motion7,
        apple_name: "Apple Motion 7",
        release_version: "7.0",
        bundle_identifier: "com.apple.motionapp",
        mac_bundle_paths: &["/Applications/Motion.app"],
        has_ipad_counterpart: false,
        primary_artcraft_name: "EffectCraft",
        primary_app_id: "effectcraft",
        secondary_app_ids: &["filmcraft"],
        parity_notes: "OZML (.motn/.moti/.motr/.mott) project & Final Cut template interchange, procedural Behaviors (Oscillate, Spin, Throw, Spring, Fade), 2D/3D Replicators, Rig Parameter Publishing, and Zero-JIT W^X Apple FxPlug4 (.fxplug) execution.",
        supported_extensions: &[".motn", ".moti", ".motr", ".mott", ".fxplug", ".pluginkit"],
    },
    AppleProductSpec {
        id: AppleProductId::Compressor6,
        apple_name: "Apple Compressor 6",
        release_version: "6.0",
        bundle_identifier: "com.apple.Compressor",
        mac_bundle_paths: &["/Applications/Compressor.app"],
        has_ipad_counterpart: false,
        primary_artcraft_name: "FilmCraft",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["soundcraft"],
        parity_notes: "RFC 8216 Multi-Bitrate HLS ABR (.m3u8 master + variant playlists) packager, ProRes / HEVC 10-bit / AV1 broadcast droplets, loudness normalization, and watch-folder batch transcode.",
        supported_extensions: &[".m3u8", ".mov", ".mp4", ".mxf", ".mkv"],
    },
    AppleProductSpec {
        id: AppleProductId::LogicPro13,
        apple_name: "Logic Pro 13",
        release_version: "13.0",
        bundle_identifier: "com.apple.logic10",
        mac_bundle_paths: &["/Applications/Logic Pro.app", "/Applications/Logic Pro X.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "SoundCraft",
        primary_app_id: "soundcraft",
        secondary_app_ids: &["filmcraft"],
        parity_notes: ".logicx bundle round-trip, Core Audio Format (.caf) Apple Loops with tempo/key metadata, 4-Stem Splitter (Vocals/Drums/Bass/Other), ChromaGlow 5-mode saturation, Mastering Assistant (Clean/Valve/Punch/Transparent), and Zero-JIT W^X AudioUnit (.component AUv2/AUv3) host.",
        supported_extensions: &[".logicx", ".caf", ".component", ".audiounit", ".auv3", ".wav", ".aiff", ".mid"],
    },
    AppleProductSpec {
        id: AppleProductId::MainStage5,
        apple_name: "Apple MainStage 5",
        release_version: "5.0",
        bundle_identifier: "com.apple.mainstage3",
        mac_bundle_paths: &["/Applications/MainStage.app", "/Applications/MainStage 3.app"],
        has_ipad_counterpart: false,
        primary_artcraft_name: "SoundCraft",
        primary_app_id: "soundcraft",
        secondary_app_ids: &[],
        parity_notes: ".concert & .patch live performance setlists, multi-zone MIDI keyboard split/layer velocity & transpose router, seamless patch-tail transitions, and AudioUnit (.component) instrument hosting.",
        supported_extensions: &[".concert", ".patch", ".component", ".audiounit", ".mid"],
    },
    AppleProductSpec {
        id: AppleProductId::GarageBand,
        apple_name: "Apple GarageBand",
        release_version: "10.4.12",
        bundle_identifier: "com.apple.garageband10",
        mac_bundle_paths: &["/Applications/GarageBand.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "SoundCraft",
        primary_app_id: "soundcraft",
        secondary_app_ids: &[],
        parity_notes: ".band project bundle import/export, .caf Apple Loops browser, touch beat-grid & Smart Instrument chord strips on Pad/Mobile, and seamless upgrade path to Logic Pro .logicx projects.",
        supported_extensions: &[".band", ".caf", ".m4a", ".wav", ".aiff", ".component"],
    },
    AppleProductSpec {
        id: AppleProductId::PixelmatorPro5,
        apple_name: "Pixelmator Pro 5 (Apple Creator Studio)",
        release_version: "5.0",
        bundle_identifier: "com.pixelmatorteam.pixelmator.x",
        mac_bundle_paths: &["/Applications/Pixelmator Pro.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "PhotoCraft",
        primary_app_id: "photocraft",
        secondary_app_ids: &["lightcraft", "vectorcraft"],
        parity_notes: ".pxd / .pxm non-destructive layered bundle import/export, ML Super Resolution edge-directed upscaling, 16-bit TPDF Gradient Debanding, LAB Color Match transfer, and Apple Pencil hover/tilt brush engine.",
        supported_extensions: &[".pxd", ".pxm", ".psd", ".heic", ".avif", ".webp", ".png", ".tiff"],
    },
    AppleProductSpec {
        id: AppleProductId::Photomator,
        apple_name: "Apple Photomator",
        release_version: "3.5",
        bundle_identifier: "com.pixelmatorteam.photo",
        mac_bundle_paths: &["/Applications/Photomator.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "LightCraft",
        primary_app_id: "lightcraft",
        secondary_app_ids: &["photocraft"],
        parity_notes: "Non-destructive .aae edit sidecar interchange, AI Subject/Sky/Background smart masks, ISO 21496-1 / Apple EDR HDR Gain Map synthesis, and batch LUT/RAW grading across Desktop & iPad.",
        supported_extensions: &[".aae", ".dng", ".cr3", ".nef", ".arw", ".heic", ".cube"],
    },
    AppleProductSpec {
        id: AppleProductId::ApplePhotos,
        apple_name: "Apple Photos",
        release_version: "16.0",
        bundle_identifier: "com.apple.Photos",
        mac_bundle_paths: &["/System/Applications/Photos.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "LightCraft",
        primary_app_id: "lightcraft",
        secondary_app_ids: &["photocraft"],
        parity_notes: "macOS Photos.app direct album/selection bridge, .aae sidecar non-destructive parametric recipe sync, all 8 Apple Photographic Styles (Standard, Rich Contrast, Vibrant, Warm, Cool, Amber, Gold, Rose Gold), and HDR Gain Map headroom.",
        supported_extensions: &[".aae", ".heic", ".dng", ".jpg", ".mov"],
    },
    AppleProductSpec {
        id: AppleProductId::Keynote16,
        apple_name: "Apple Keynote 16",
        release_version: "16.0",
        bundle_identifier: "com.apple.iWork.Keynote",
        mac_bundle_paths: &["/Applications/Keynote.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "DeckCraft",
        primary_app_id: "deckcraft",
        secondary_app_ids: &[],
        parity_notes: "iWork 16 .key PKZIP + Snappy .iwa + Protobuf archive reader/writer, object-matched Magic Move morph transition solver (position, scale, rotation, opacity), Dynamic Wave backgrounds, and presenter notes.",
        supported_extensions: &[".key", ".pptx", ".pdf"],
    },
    AppleProductSpec {
        id: AppleProductId::Pages16,
        apple_name: "Apple Pages 16",
        release_version: "16.0",
        bundle_identifier: "com.apple.iWork.Pages",
        mac_bundle_paths: &["/Applications/Pages.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "WordCraft",
        primary_app_id: "wordcraft",
        secondary_app_ids: &["designcraft"],
        parity_notes: "Dual Word-Processing (WordCraft) and Page-Layout (DesignCraft) modes, iWork 16 .pages Snappy .iwa bundle import/export, Apple Books EPUB 3 reflowable/fixed-layout export, and Apple Pencil Scribble annotations.",
        supported_extensions: &[".pages", ".docx", ".epub", ".rtf", ".pdf"],
    },
    AppleProductSpec {
        id: AppleProductId::Numbers16,
        apple_name: "Apple Numbers 16",
        release_version: "16.0",
        bundle_identifier: "com.apple.iWork.Numbers",
        mac_bundle_paths: &["/Applications/Numbers.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "GridCraft",
        primary_app_id: "gridcraft",
        secondary_app_ids: &[],
        parity_notes: "iWork 16 .numbers Snappy .iwa multi-sheet table canvas import/export, Smart Categories automatic column grouping with live Subtotal/Average/Count/Min/Max rollups, and interactive touch sliders.",
        supported_extensions: &[".numbers", ".xlsx", ".csv", ".tsv"],
    },
    AppleProductSpec {
        id: AppleProductId::Freeform,
        apple_name: "Apple Freeform",
        release_version: "4.0",
        bundle_identifier: "com.apple.freeform",
        mac_bundle_paths: &["/System/Applications/Freeform.app", "/Applications/Freeform.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "FigCraft",
        primary_app_id: "figcraft",
        secondary_app_ids: &["vectorcraft"],
        parity_notes: "Infinite collaborative whiteboard (.freeform) import/export with sticky notes, vector shapes, Apple Pencil freehand ink strokes, and snap-routed smart connectors across FigCraft & VectorCraft.",
        supported_extensions: &[".freeform", ".fig", ".svg"],
    },
    AppleProductSpec {
        id: AppleProductId::MacPreview,
        apple_name: "macOS Preview",
        release_version: "15.0",
        bundle_identifier: "com.apple.Preview",
        mac_bundle_paths: &["/System/Applications/Preview.app"],
        has_ipad_counterpart: true,
        primary_artcraft_name: "PdfCraft",
        primary_app_id: "pdfcraft",
        secondary_app_ids: &["photocraft"],
        parity_notes: "Quartz Filter PDF tone/compression pipelines (Reduce File Size, Black & White, Sepia Tone, Gray Tone, Lightness Increase/Decrease), permanent cryptographic stream Redaction, and instant signature/form markup.",
        supported_extensions: &[".pdf", ".png", ".tiff", ".heic"],
    },
];

/// Task-first Quick Action card for launching Apple Creator Studio workflows directly from the hub.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppleQuickWorkflowCard {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub target_app_id: &'static str,
    pub apple_product: AppleProductId,
    pub cli_args: &'static [&'static str],
}

/// Canonical Apple Creator Studio Task-First Quick Action workflow cards.
pub const APPLE_QUICK_WORKFLOWS: [AppleQuickWorkflowCard; 10] = [
    AppleQuickWorkflowCard {
        id: "apple-fcp-magnetic",
        title: "Final Cut Pro 13 · Magnetic Roles, Auditions & .fcpxmld",
        subtitle: "FCPXML 1.13 bundle round-trip, Magnetic Mask, Voice Isolation & Compressor HLS ABR",
        target_app_id: "filmcraft",
        apple_product: AppleProductId::FinalCutPro13,
        cli_args: &["--workflow", "fcp-editor"],
    },
    AppleQuickWorkflowCard {
        id: "apple-motion-fxplug",
        title: "Apple Motion 7 · OZML Behaviors, Replicators & W^X FxPlug4",
        subtitle: "Open .motn/.moti/.motr/.mott templates, procedural Springs & Zero-JIT .fxplug effects",
        target_app_id: "effectcraft",
        apple_product: AppleProductId::Motion7,
        cli_args: &["--workflow", "motion-studio"],
    },
    AppleQuickWorkflowCard {
        id: "apple-logic-stems",
        title: "Logic Pro 13 & MainStage 5 · Stem Splitter, ChromaGlow & AudioUnits",
        subtitle: ".logicx/.concert/.caf Apple Loops, 4-Stem Splitter, Mastering Assistant & W^X .component AU",
        target_app_id: "soundcraft",
        apple_product: AppleProductId::LogicPro13,
        cli_args: &["--workflow", "logic-pro"],
    },
    AppleQuickWorkflowCard {
        id: "apple-pixelmator-pxd",
        title: "Pixelmator Pro 5 · .pxd Layers, ML Super Resolution & Deband",
        subtitle: "Non-destructive .pxd bundles, 2x edge-directed upscale, 16-bit deband & LAB Color Match",
        target_app_id: "photocraft",
        apple_product: AppleProductId::PixelmatorPro5,
        cli_args: &["--workflow", "pixelmator-pro"],
    },
    AppleQuickWorkflowCard {
        id: "apple-photomator-edr",
        title: "Photomator & Apple Photos · .aae Sidecars, Photographic Styles & EDR HDR",
        subtitle: "8 Apple Photographic Styles, ISO 21496-1 HDR Gain Map headroom & Photos.app sync",
        target_app_id: "lightcraft",
        apple_product: AppleProductId::Photomator,
        cli_args: &["--workflow", "photomator-hdr"],
    },
    AppleQuickWorkflowCard {
        id: "apple-keynote-magic-move",
        title: "Keynote 16 · .key iWork Bundles & Magic Move Morphing",
        subtitle: "Snappy .iwa Keynote decks, automatic object-matched Magic Move & Dynamic Backgrounds",
        target_app_id: "deckcraft",
        apple_product: AppleProductId::Keynote16,
        cli_args: &["--workflow", "keynote-magic-move"],
    },
    AppleQuickWorkflowCard {
        id: "apple-pages-publishing",
        title: "Pages 16 · .pages iWork Documents & Apple Books EPUB 3",
        subtitle: "Dual Word-Processing & Page-Layout .pages bundles with fixed/reflowable EPUB 3 export",
        target_app_id: "wordcraft",
        apple_product: AppleProductId::Pages16,
        cli_args: &["--workflow", "pages-publishing"],
    },
    AppleQuickWorkflowCard {
        id: "apple-numbers-categories",
        title: "Numbers 16 · .numbers Multi-Table Canvas & Smart Categories",
        subtitle: "Snappy .iwa spreadsheets with instant Smart Category subtotal/average/min/max groupings",
        target_app_id: "gridcraft",
        apple_product: AppleProductId::Numbers16,
        cli_args: &["--workflow", "numbers-categories"],
    },
    AppleQuickWorkflowCard {
        id: "apple-freeform-canvas",
        title: "Apple Freeform · Infinite Board, Sticky Notes & Smart Connectors",
        subtitle: ".freeform infinite canvas with Apple Pencil ink, sticky cards & snap-routed diagrams",
        target_app_id: "figcraft",
        apple_product: AppleProductId::Freeform,
        cli_args: &["--workflow", "freeform-board"],
    },
    AppleQuickWorkflowCard {
        id: "apple-preview-quartz",
        title: "macOS Preview · Quartz PDF Filters & Permanent Redaction",
        subtitle: "Reduce File Size / Sepia / Black & White Quartz filters & content-stream text redaction",
        target_app_id: "pdfcraft",
        apple_product: AppleProductId::MacPreview,
        cli_args: &["--workflow", "preview-quartz"],
    },
];

impl AppleQuickWorkflowCard {
    pub fn by_id(id: &str) -> Option<&'static Self> {
        APPLE_QUICK_WORKFLOWS.iter().find(|w| w.id == id)
    }
}

/// Pure path-list matcher resolving which Apple Creator Studio / Apple Creative products appear
/// in a set of candidate filesystem paths (for example `/Applications/*.app` or `/System/Applications/*.app`).
pub fn match_installed_apple_paths(existing_paths: &[String]) -> Vec<(AppleProductId, String)> {
    let mut found = Vec::new();
    for spec in &APPLE_CREATOR_STUDIO_PRODUCTS {
        let mut hit: Option<String> = None;
        for raw in existing_paths {
            let norm = raw.replace('\\', "/").to_ascii_lowercase();
            let matches_bundle = spec.mac_bundle_paths.iter().any(|bundle| {
                let b_norm = bundle.trim_start_matches('/').to_ascii_lowercase();
                let leaf = b_norm.rsplit('/').next().unwrap_or(b_norm.as_str());
                norm.ends_with(&b_norm) || norm.ends_with(&format!("/{leaf}")) || norm == leaf
            });
            if matches_bundle {
                hit = Some(raw.clone());
                break;
            }
        }
        if let Some(p) = hit {
            found.push((spec.id, p));
        }
    }
    found
}

/// Route an Apple project bundle, iWork archive, or AudioUnit / FxPlug4 package path to `(primary, secondaries)`.
pub fn route_apple_path(path: &Path) -> Option<(&'static CraftApp, Vec<&'static CraftApp>)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .or_else(|| path.file_name().and_then(|n| n.to_str()).and_then(|s| s.strip_prefix('.')))?;
    let primary_id = route_file_extension(ext)?;
    let primary = CraftApp::by_id(primary_id)?;
    let secondaries = route_secondary_file_extensions(ext).iter().copied().filter_map(CraftApp::by_id).collect();
    Some((primary, secondaries))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn apple_creator_studio_has_all_14_products_and_valid_routes() {
        assert_eq!(APPLE_CREATOR_STUDIO_PRODUCTS.len(), 14);
        let mut seen = HashSet::new();
        for spec in &APPLE_CREATOR_STUDIO_PRODUCTS {
            assert!(seen.insert(spec.id), "duplicate AppleProductId {:?}", spec.id);
            assert_eq!(AppleProductSpec::by_id(spec.id), spec);
            assert!(CraftApp::by_id(spec.primary_app_id).is_some(), "invalid primary_app_id {}", spec.primary_app_id);
            for &sec in spec.secondary_app_ids {
                assert!(CraftApp::by_id(sec).is_some(), "invalid secondary_app_id {sec}");
            }
            assert!(!spec.mac_bundle_paths.is_empty());
            assert!(!spec.supported_extensions.is_empty());
        }
        assert_eq!(APPLE_QUICK_WORKFLOWS.len(), 10);
        for wf in &APPLE_QUICK_WORKFLOWS {
            assert!(CraftApp::by_id(wf.target_app_id).is_some());
            assert_eq!(AppleQuickWorkflowCard::by_id(wf.id), Some(wf));
        }
        let detected = match_installed_apple_paths(&[
            "/Applications/Final Cut Pro.app".to_string(),
            "/Applications/Logic Pro.app".to_string(),
            "/Applications/Pixelmator Pro.app".to_string(),
            "/System/Applications/Preview.app".to_string(),
        ]);
        assert_eq!(detected.len(), 4);
        assert!(detected.iter().any(|(id, _)| *id == AppleProductId::FinalCutPro13));
        assert!(detected.iter().any(|(id, _)| *id == AppleProductId::LogicPro13));
        assert!(detected.iter().any(|(id, _)| *id == AppleProductId::PixelmatorPro5));
        assert!(detected.iter().any(|(id, _)| *id == AppleProductId::MacPreview));
    }

    #[test]
    fn apple_formats_and_binary_plugins_route_to_expected_craft_apps() {
        let cases = [
            ("Documentary.fcpxmld", "filmcraft"),
            ("TitleCard.moti", "effectcraft"),
            ("OpticalGlow.fxplug", "effectcraft"),
            ("AlbumMix.logicx", "soundcraft"),
            ("LiveRig.concert", "soundcraft"),
            ("BeatLoop.caf", "soundcraft"),
            ("ChromaGlow.component", "soundcraft"),
            ("HeroPoster.pxd", "photocraft"),
            ("IMG_0042.aae", "lightcraft"),
            ("Keynote2027.key", "deckcraft"),
            ("AnnualReport.pages", "wordcraft"),
            ("Budget2027.numbers", "gridcraft"),
            ("Brainstorm.freeform", "figcraft"),
        ];
        for (file, expected) in cases {
            let (primary, _) = route_apple_path(Path::new(file)).unwrap_or_else(|| panic!("failed to route {file}"));
            assert_eq!(primary.id, expected, "routing {file}");
        }
    }
}
