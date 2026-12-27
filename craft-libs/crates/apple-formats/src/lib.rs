//! Clean-room Safe-Rust Apple Creator Studio & Apple Creative App Format Engine (`craft-apple-formats`).
//!
//! Shared across all ArtCraft / Craft Suite desktop, iPad (`>= 600pt`), Mobile (`< 600pt`), and
//! WebAssembly targets with `#![forbid(unsafe_code)]`:
//! - **Property Lists (`plist`)**: Binary `bplist00` & XML `<plist version="1.0">` read/write.
//! - **Apple iWork 16 (`iwork`)**: Keynote 16 (`.key`), Pages 16 (`.pages`), and Numbers 16
//!   (`.numbers`) PKZIP + Snappy `.iwa` + Protobuf archives, plus **Keynote Magic Move** solver.
//! - **Apple Pro Video & Motion (`pro_apps`)**: Final Cut Pro 13 `.fcpxmld` bundles, Compressor 6
//!   RFC 8216 HLS ABR `.m3u8` packaging, and Motion 7 `<ozml>` (`.motn`/`.moti`/`.motr`/`.mott`)
//!   with procedural Behaviors, 2D/3D Replicators, and Published Rig Parameters.
//! - **Apple Pro Audio (`pro_apps`)**: Logic Pro 13 (`.logicx`), GarageBand (`.band`), MainStage 5
//!   (`.concert`) project bundles, and Core Audio Format (`.caf`) Apple Loops.
//! - **Apple Imaging & Infinite Canvas (`pro_apps`)**: Pixelmator Pro 5 (`.pxd`), Apple Photos /
//!   Photomator (`.aae`) sidecar + 8 **Apple Photographic Styles**, and Apple Freeform (`.freeform`).

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod iwork;
pub mod plist;
pub mod pro_apps;
pub mod zip_snappy;

pub use iwork::{
    IWorkAppKind, IWorkDocument, KeynoteObject, KeynoteSlide, MagicMoveTrack, NumbersSheet,
    encode_iwork_bundle, parse_iwork_bundle, solve_keynote_magic_move,
};
pub use plist::{PlistValue, base64_decode, base64_encode, encode_bplist00, encode_xml_plist, parse_plist};
pub use pro_apps::{
    AppleAaeSidecar, AppleLoopCaf, ApplePhotographicStyle, CompressorHlsPackage, FreeformBoard,
    FreeformConnector, FreeformItem, HlsVariantRung, LogicProjectBundle, LogicTrackSpec,
    MainStageMidiZone, MotionBehavior, MotionLayer, MotionOzmlDocument, MotionReplicator,
    MotionTemplateKind, PixelmatorLayer, PixelmatorPxdDocument, PublishedRigParam,
    build_compressor_hls_package, decode_fcpxmld_or_xml, encode_apple_aae, encode_apple_loop_caf,
    encode_fcpxmld_bundle, encode_freeform_board, encode_logic_project_bundle, encode_motion_ozml,
    encode_pixelmator_pxd, evaluate_motion_behavior, evaluate_replicator_points, parse_apple_aae,
    parse_apple_loop_caf, parse_freeform_board, parse_logic_project_bundle, parse_motion_ozml,
    parse_pixelmator_pxd,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn bplist00_and_xml_plist_roundtrip() {
        let mut dict = BTreeMap::new();
        dict.insert("bundleId".into(), PlistValue::String("com.apple.FinalCut".into()));
        dict.insert("version".into(), PlistValue::Integer(13));
        dict.insert("proRes".into(), PlistValue::Bool(true));
        dict.insert("headroom".into(), PlistValue::Real(2.5));
        let root = PlistValue::Dict(dict);

        let bin = encode_bplist00(&root);
        assert!(bin.starts_with(b"bplist00"));
        assert_eq!(parse_plist(&bin), Ok(root.clone()));

        let xml = encode_xml_plist(&root);
        let from_xml = parse_plist(xml.as_bytes());
        assert!(from_xml.is_ok());
    }

    #[test]
    fn iwork_keynote_pages_numbers_and_magic_move_roundtrip() {
        let s1 = KeynoteSlide {
            title: "Apple Creator Studio".into(),
            body_lines: vec!["Keynote 16 Magic Move".into()],
            speaker_notes: "Intro cue".into(),
            transition: Some("magic_move".into()),
            objects: vec![KeynoteObject {
                id: "hero".into(),
                name: "HeroCard".into(),
                text: "ArtCraft".into(),
                x: 100.0,
                y: 120.0,
                width: 400.0,
                height: 200.0,
                rotation_deg: 0.0,
                opacity: 1.0,
            }],
        };
        let s2 = KeynoteSlide {
            title: "Apple Creator Studio".into(),
            body_lines: vec!["Morphed State".into()],
            speaker_notes: String::new(),
            transition: None,
            objects: vec![KeynoteObject {
                id: "hero".into(),
                name: "HeroCard".into(),
                text: "ArtCraft".into(),
                x: 520.0,
                y: 260.0,
                width: 800.0,
                height: 400.0,
                rotation_deg: 15.0,
                opacity: 0.85,
            }],
        };
        let tracks = solve_keynote_magic_move(&s1, &s2, 1.2);
        assert_eq!(tracks.len(), 1);
        assert!((tracks[0].scale_x - 2.0).abs() < 1e-6);
        assert!((tracks[0].delta_rotation_deg - 15.0).abs() < 1e-6);

        let doc = IWorkDocument {
            kind: IWorkAppKind::Keynote,
            title: "Keynote Deck".into(),
            version: "16.0".into(),
            iwa_archive_count: 2,
            extracted_paragraphs: vec!["Hello iWork".into()],
            slides: vec![s1, s2],
            sheets: Vec::new(),
            has_preview_jpg: false,
        };
        let zip_bytes = encode_iwork_bundle(&doc).unwrap_or_default();
        let parsed = parse_iwork_bundle(&zip_bytes, None).unwrap();
        assert_eq!(parsed.kind, IWorkAppKind::Keynote);
        assert_eq!(parsed.slides.len(), 2);
        assert!(parsed.iwa_archive_count >= 2);
        assert!(parsed.extracted_paragraphs.iter().any(|p| p.contains("Keynote Deck")));
    }

    #[test]
    fn motion_ozml_fcpxmld_compressor_logic_caf_pxd_aae_and_freeform_roundtrip() {
        // 1. Motion 7 OZML
        let motn = MotionOzmlDocument {
            ozml_version: "5.14".into(),
            template_kind: MotionTemplateKind::FinalCutTitleMoti,
            width: 3840,
            height: 2160,
            frame_rate: 60.0,
            duration_frames: 300,
            layers: vec![MotionLayer {
                id: 1,
                name: "LowerThird".into(),
                kind: "text".into(),
                text: Some("Director's Cut".into()),
                position: [0.0, -360.0, 0.0],
                opacity: 1.0,
                behaviors: vec![MotionBehavior {
                    name: "Gentle Bounce".into(),
                    kind: "oscillate".into(),
                    amplitude: 24.0,
                    speed_hz: 1.5,
                }],
            }],
            replicators: vec![MotionReplicator {
                name: "Starburst".into(),
                shape: "circle".into(),
                columns: 8,
                rows: 1,
                radius: 240.0,
                angle_step_deg: 45.0,
            }],
            published_params: vec![PublishedRigParam {
                name: "Glow Intensity".into(),
                target_path: "1.glow.amount".into(),
                default_value: 0.75,
                min_value: 0.0,
                max_value: 1.0,
            }],
        };
        let ozml = encode_motion_ozml(&motn);
        let parsed_motn = parse_motion_ozml(&ozml).unwrap();
        assert_eq!(parsed_motn.template_kind, MotionTemplateKind::FinalCutTitleMoti);
        assert_eq!(parsed_motn.layers[0].behaviors.len(), 1);
        assert_eq!(evaluate_replicator_points(&parsed_motn.replicators[0], 0.0, 0.0).len(), 8);

        // 2. Final Cut Pro 13 .fcpxmld + Compressor 6 HLS
        let fcpxmld = encode_fcpxmld_bundle("<fcpxml version=\"1.13\"></fcpxml>", "1.13");
        let (xml, ver) = decode_fcpxmld_or_xml(&fcpxmld).unwrap();
        assert_eq!(ver, "1.13");
        assert!(xml.contains("fcpxml"));
        let hls = build_compressor_hls_package(15.0, 4, true);
        assert_eq!(hls.variants.len(), 4);
        assert!(hls.master_m3u8.contains("hvc1"));

        // 3. Logic Pro 13 .logicx & Apple Loops .caf
        let logic = LogicProjectBundle {
            bundle_kind: "logicx".into(),
            title: "Spatial Session".into(),
            tempo_bpm: 128.0,
            sample_rate: 48_000,
            key_signature: "A minor".into(),
            time_signature: "4/4".into(),
            tracks: vec![LogicTrackSpec {
                name: "Lead Vocal".into(),
                kind: "stem_vocals".into(),
                gain_db: -1.5,
                pan: 0.0,
                plugins: vec!["ChromaGlow".into()],
            }],
            mainstage_zones: vec![MainStageMidiZone {
                patch_name: "Warm Rhodes".into(),
                instrument: "Vintage Electric Piano".into(),
                low_note: 36,
                high_note: 96,
                transpose_semitones: 0,
            }],
        };
        let logic_bytes = encode_logic_project_bundle(&logic).unwrap();
        assert_eq!(parse_logic_project_bundle(&logic_bytes).unwrap().tempo_bpm, 128.0);

        let caf = AppleLoopCaf {
            sample_rate: 48_000.0,
            channels: 2,
            tempo_bpm: 128.0,
            beat_count: 8,
            root_key: "Am".into(),
            category: "Drums".into(),
            frames: 4,
            samples_f32: vec![0.25, -0.25, 0.5, -0.5, 0.1, -0.1, 0.0, 0.0],
        };
        let caf_bytes = encode_apple_loop_caf(&caf);
        let parsed_caf = parse_apple_loop_caf(&caf_bytes).unwrap();
        assert_eq!(parsed_caf.beat_count, 8);
        assert_eq!(parsed_caf.root_key, "Am");
        assert_eq!(parsed_caf.samples_f32.len(), 8);

        // 4. Pixelmator Pro 5 .pxd, Apple Photos .aae, and Freeform .freeform
        let pxd = PixelmatorPxdDocument {
            title: "Poster".into(),
            width: 2048,
            height: 2048,
            color_profile: "Display P3".into(),
            bit_depth: 16,
            layers: vec![PixelmatorLayer {
                id: "l1".into(),
                name: "Background".into(),
                kind: "raster".into(),
                opacity: 1.0,
                blend_mode: "normal".into(),
                visible: true,
                width: 2,
                height: 2,
                rgba_preview: vec![255; 16],
            }],
        };
        let pxd_bytes = encode_pixelmator_pxd(&pxd).unwrap();
        assert_eq!(parse_pixelmator_pxd(&pxd_bytes).unwrap().layers.len(), 1);

        let aae = AppleAaeSidecar {
            exposure_ev: 0.45,
            photographic_style: Some("rich_contrast".into()),
            ..AppleAaeSidecar::default()
        };
        let aae_xml = encode_apple_aae(&aae).unwrap();
        assert_eq!(
            parse_apple_aae(aae_xml.as_bytes()).unwrap().photographic_style.as_deref(),
            Some("rich_contrast")
        );

        let board = FreeformBoard {
            title: "Sprint Brainstorm".into(),
            show_dot_grid: true,
            items: vec![FreeformItem {
                id: "n1".into(),
                kind: "sticky_note".into(),
                text: "Ship Apple Creator Studio Parity".into(),
                x: 40.0,
                y: 60.0,
                width: 220.0,
                height: 180.0,
                fill_hex: "#FFD60A".into(),
            }],
            connectors: Vec::new(),
        };
        let board_bytes = encode_freeform_board(&board).unwrap();
        assert_eq!(parse_freeform_board(&board_bytes).unwrap().items.len(), 1);
    }
}
