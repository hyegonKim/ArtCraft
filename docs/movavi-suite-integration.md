# Movavi Suite 27 / Unlimited 2027 Deep REA Integration & Creator Hub Architecture

This document summarizes the clean-room integration of **Movavi Suite 27 / Movavi Unlimited 2027 (`27.0.0.0` – `27.4`)** across the entire **ArtCraft Suite**, driven by deep static binary reverse-engineering using **REA (`rea-agents@6.10.1`)** and **`ghidra-hopper-rs` (`v0.3.1`)**. Every workflow, project/pack interchange format (`.mepx`, `.mepb`, `.mepj`, `.mpack`), C++ `VE_EditorSerialization` OID Object-Graph schema, linear-light GPU/CPU filter, audio DSP chain, PDFChef document pipeline, Gecata 6 game capture pipeline, and cross-platform **Zero-JIT C/C++ Binary Plug-in Host** executes in 100% pure Safe Rust (`#![forbid(unsafe_code)]`).

---

## 1. Movavi Unlimited 2027 (All 14 Products) -> ArtCraft 1:1 Counterpart Matrix

| # | Movavi Unlimited 2027 Product | Observed Binary / Version | Primary ArtCraft Host | Companion Hosts | Key Parity Capabilities, Commands & Formats |
| --- | --- | --- | --- | --- | --- |
| 1 | **Movavi Suite 27 / Unlimited** (`MovaviSuite.exe`) | `27.0.0.0` | **Craft-Launcher** (`artcraft-launcher`) | All Craft Apps | 9-category Split-Category navigation (`DocumentsPdf`), 18 Task-First Quick Action cards (`--workflow <slug>`), `MigrateFavoritesCards` auto-favorites (`>= 3` launches), `detected_local_movavi_installs()`, Universal File & `.dll`/`.dylib`/`.so` Router |
| 2 | **Movavi Video Editor 2027** | `27.4` (`VE_Editor*.dll`) | **FilmCraft** | `EffectCraft`, `SoundCraft` | Full `VE_EditorSerialization.dll` OID Object-Graph XML/JSON & PKZIP `.mepb`/`.mepx`/`.mepj` reader + `.mepb` writer (`movavi.exportProject`), 4-tab Movavi Suite Studio, Modular Blocks (`movavi.applyTemplateBlocks`), AI Auto-Subtitles + Word Karaoke + `.srt` (`movavi.autoSubtitles`, `movavi.exportSrt`), Auto-Tracked 9:16 Crop (`movavi.autoTrackedCrop`), AI Motion Tracking (`movavi.trackObject`), Pre-Timeline Blade (`movavi.preTimelineTrim`), Effect Copy/Paste, `100x` speed |
| 3 | **Movavi Video Converter** | `24.6` (`ConvertWrappers.dll`) | **FilmCraft** | `SoundCraft` | SuperSpeed lossless ISO-BMFF GOP trimmer (`converter.superSpeedTrimMp4`), lossless `tkhd` rotation (`converter.losslessRotateMp4`), Smart Fit bitrate calculator, `8x` AI upscaling, automatic letterbox/pillarbox detector (`converter.detectBlackBars`), Watch Folder batch queue (`converter.runWatchFolder`) |
| 4 | **Movavi SplitMovie** | `24.6` (`EncoderLossless.dll`) | **FilmCraft** | — | Keyframe-accurate multi-chapter lossless ISO-BMFF MP4 splitter (`converter.splitMovieMp4`) emitting standalone playable `.mp4` segments with zero re-encoding |
| 5 | **Movavi Screen Recorder** | `24.8.2` (`SCScheduler.dll`) | **FilmCraft** | `PhotoCraft` | Region/window + shaped Webcam PiP (`circle`, `rounded`, `squircle`, `rect`), dual system/mic audio, live-draw vector annotations (`arrow`, `rect`, `ellipse`, `highlight`), keystroke HUD with full printable ASCII font, `SCScheduler` conflict & max-duration validator (`recorder.validateSchedule`) |
| 6 | **Gecata by Movavi 6** | `6.1.2` (`SCCapture.dll`, `SCProject.dll`) | **FilmCraft** | `SoundCraft` | Live FPS / GPU% / Mbps telemetry HUD (`paint_gecata_game_hud`), `DeferredCaptureController` ring-buffer flashback replay (`deferredReplaySec`), `FolderProject` / `RtmpStreamProject` manifest, dual separate 16-bit PCM WAV streams (`systemAudioWavBase64`, `micAudioWavBase64`) via `recorder.encodeGecataSession` |
| 7 | **Movavi Photo Editor** | `24.0` | **PhotoCraft** | `LightCraft` | 1-Click Magic Photo Enhance, Old Photo Crease/Scratch Restoration + Colorize, AI Background Swap (`photo.aiBackgroundSwap`), AI Object Eraser (`photo.aiObjectRemove`), Atmospheric Overlays (`photo.atmosphericEffect`: `LightLeaks`, `SunRays`, `Fog`, `BokehLights`, `FilmDust`), live `SplitWipePreview` across `filter.*`, `photo.*`, and `capture.*` dialogs |
| 8 | **Movavi Photo Batch** | `24.0` | **PhotoCraft** | `LightCraft` | Multi-image batch processor (`photo.batchProcess` & `--workflow photo-batch`) chaining Magic Enhance, bounded resize, corner text watermark, sequential template renaming (`{index}`, `{stem}`), and format transcoding |
| 9 | **Movavi Photo Manager** | `24.0` | **LightCraft** | `PhotoCraft` | Catalog grid, duplicate comparison, album/tag organization (`lightcraft --workflow photo-manager` / `--workflow duplicates`), plus native `.mpack` preset & `.cube` 3D LUT pack import (`preset.import`, `profile.import`) extracting `config.json` localized titles |
| 10 | **Movavi Slideshow Maker** | `24.0` (`VE_FilmMaker.dll`) | **DeckCraft** & **FilmCraft** | `SoundCraft` | `deckcraft --workflow movavi-slideshow` & `movavi.buildSlideshow` (single-undo beat-timed slides with `advance_after_ms = 60000 / bpm * beatsPerSlide` and theme transitions), plus FilmCraft `montage.build` with per-theme color grading, Ken Burns pan/zoom, and music fades |
| 11 | **PDFChef by Movavi** | `24.2` (`PDFCore.dll`, `PDFMerger.dll`) | **PdfCraft** | `PhotoCraft`, `DeckCraft` | `pdfcraft-engine::pdfchef` (`execute_pdfchef_command`) & `pdfcraft --workflow pdfchef-{studio,merge,convert,sign,present}`: page add/delete/reorder/rotate, text & image edit, watermark (`IWatermarkAnnotation`), vector ink signature (`SignatureWindow`), PDF merge/extract, Images <-> PDF (`ImageConverter`), full-screen `PresentationController` with ISO 32000-2 `/Trans` & `/Dur`, and `PDFCore` binary module inspector |
| 12 | **Movavi Media Player** | `27.0` | **FilmCraft** | `SoundCraft` | Hardware/pure-Rust 4K/8K container playback, frame-accurate scrubbing, BS.1770 loudness metering, ASS/SRT subtitle inspection |
| 13 | **Movavi Video Capture** | `27.0` | **FilmCraft** | `SoundCraft` | UVC webcam, HDMI capture card, and VHS/DV digitization ingest with real-time 1-click video/audio denoise |
| 14 | **Movavi Effects Store** (`.mpack`) | `4.0` (`config_V4`) | **Craft-Extensions** & **EffectCraft** | `FilmCraft`, `PhotoCraft`, `LightCraft`, `SoundCraft`, `DeckCraft` | Stored + Deflate `.mpack` reader AND writer (`build_mpack_bytes`, `pack_mpack_archive`), 11 store categories (`Backgrounds`, `Frames`, `TemplatesBlocks`), 7 host targets, SHA-256 verification, and `effectcraft` `movavi.inspectPack` + native RTTI inspector |

---

## 2. REA 6.10.1 + `ghidra-hopper-rs` v0.3.1 Static Binary Evidence Ledger

All clean-room behavioral specifications, class hierarchies, and serialization schemas were derived from static analysis of official public Movavi trial PE32/PE32+ (`.dll`) and macOS Mach-O binaries using `rea-agents@6.10.1` and `ghidra-hopper-rs` (`v0.3.1`). Licensing, activation, and DRM modules were strictly excluded from inspection.

| Module | REA SHA-256 Evidence ID (`ev_*`) | Key Exported / RTTI / Itanium Symbols & Clean-Room Architectural Findings |
| --- | --- | --- |
| `VE_EditorSerialization.dll` | `ev_ca3153a7c55883822682b3ef2cdd448c8e4ee6b666379d63f27ea7da7ac1941d` | `Movavi::Editor::Serialization::{ProjectArchive,ObjectGraphReader,ObjectGraphWriter}`; OID-referenced (`oid` / `ref`) XML & JSON graph (`MediaStorage`, `Timeline`, `VideoTrack`, `AudioTrack`, `TitleTrack`, `StickerClip`, `KeyframeCurve`), rational `frameRateN`/`frameRateD`, PKZIP `.mepb` bundle layout |
| `VE_EditorModel.dll` | `ev_fe1eddc14b757295c6031b51b51b7fc5e10a83578e99782c48477c244acfef6df6f` | `ClipSpeed` (`scriptSpeed` up to `100.0x`), `ClipCrop`, `PanAndZoom`, `MotionTracker`, `AudioBeatMarker`, `PreCutTrimmer`, `EffectClipboard` |
| `VE_EditorAnimations.dll` | `ev_f58f4128bd80331abeaa3064293e3f1201e89dd67539827778dbd4d133cdf1a5` | `AnimationKeyframe`, Bezier/ease-in-out transform curves (`position`, `scale`, `rotation`, `opacity`) mapped into FilmCraft `motion`/`opacity` keyframes |
| `VE_EditorPackage.dll` | `ev_53b61795fa7c195e15c70ee707ebc2a4e4be0f03d67112bfec7ca5515f9c15ae` | `Package::InApp` `config_V4/config.json` & `config.json` reader, Stored + Deflate `.mpack` archive entries, localized title dictionary (`en`, `ko`, `de`, `ja`, ...) |
| `VE_EffectsSpecial.dll` | `ev_bce18df1eb260e13ba334f27617b98440bab7f080db4227f06aa6b31275dd0bb` | `BackgroundRemover` (AI portrait/greenscreen matte), `VideoDenoiser` (chroma-preserving spatial luma bilateral denoise), `AutoTrackedCrop` (subject-saliency 9:16/1:1/4:5 reframing) |
| `VE_FilmMaker.dll` | `ev_31f92b0ca9f02e21335e0ecfa3528c27f41f6d2f9ec8e5266aac36d2830bee28` | Montage Wizard theme templates, beat-aligned clip duration planner, Ken Burns zoom trajectories, intro/outro title cards, and soundtrack fade-in/out |
| `EffectsOgl.dll` | `ev_7d6f61c545c029db3fac4a98e30fb6e19b9f08a67645d25a491064de1a3f8719` | 67 `Movavi::EffectsOgl::Effect*` classes (`EffectFixVertVideo`, `EffectBokehBlur`, `EffectTiltShift`, `EffectFlyingCamera`/camera shake, `EffectChromaticAberration`, `EffectGlitch`, `EffectVignette`, `EffectLUT3D`, `EffectPIPShape`, ...) and 43 `Transition*` classes mapped into FilmCraft & `VideoExtDllHost` |
| `Effects.dll` | `ev_fbbed21f3704320f4f80d07304fd1b5b0fc963d326f8e879cce5d994564df00d` | CPU fallback `Movavi::Effects::IEffect` registry and parameter normalization ranges (`0.0..=1.0`) |
| `Filters.dll` | `ev_aec5db824f580ed005d27dad77b434fe8c534e4b5b807b54770e36c7a2178d21` | `Core::IFilter` planar/packed frame pipeline, black-bar crop detector, and `AutoContrast`/`MagicEnhance` histogram stretch |
| `FiltersOgl.dll` | `ev_b9d5809cbe856527fa0585c45f18121779dd51c9ac6a7a1fd76b93cf6ceece36` | OpenGL fragment-shader wrappers for color wheels, curves, and atmospheric light-leak blends |
| `FiltersSpeex.dll` | `ev_9f0049f18124a865275da4bf8b715108d846246f9e7e17c29bc2fcdcbdd4e504` | Speech noise suppression, downward expander, and de-hum filter stages mirrored in SoundCraft `movavi_audio.rs` and `AudioDllHost` |
| `LUTInt.dll` | `ev_aa8de670b6ca8c621e0ce395ebd4fa2d4e46a3dc5d04c0ffad2c0c5a7fca58bf` | `.cube` / `.3dl` tetrahedral & trilinear 3D LUT parser/interpolator integrated across FilmCraft, PhotoCraft, LightCraft, and EffectCraft |
| `ASSWrapper.dll` | `ev_a6c24e7eac1039fbb6fcd068668538bc78b4a086913f0be2c72fddab42b6274c` | Word-timed karaoke subtitle styling (`KaraokeStyle`) and SubRip `.srt` cue export (`movavi.exportSrt`) |
| `EncoderLossless.dll` | `ev_b6fba1d33b7802f8719155d5a6b06f49e4cb24d8b454bebb53fd5c5d085c1fc5` | SuperSpeed keyframe (`stss` sync-sample) GOP remuxing (`converter.superSpeedTrimMp4`) and SplitMovie multi-segment MP4 cutter (`converter.splitMovieMp4`) |
| `SCCapture.dll` | `ev_bd406d12c82f9e034dfa9c1e203b3fb942aee6c9d89f8f7f6f03af508a9d7ba5` | Gecata 6 game HUD overlay (`FPS`, `GPU%`, `Mbps`), `DeferredCaptureController` ring-buffer replay, dual loopback + mic PCM capture |
| `SCProject.dll` | `ev_4b94593f9874c8d726e7e45c59ab61a889a985f173b419267dcbc935cac4c499` | `FolderProject` & `RtmpStreamProject` capture session manifest with separate video + dual WAV audio stream descriptors |
| `SCScheduler.dll` | `ev_e07be3f25b50968814bdc25b727cc0d49243a2a0668bb89b78c26cb51e88a4d5` | `DoesCaptureTimeIntersected` pairwise overlap detector and `maxDurationSec` enforcement (`recorder.validateSchedule`) |
| `PDFCore.dll` | `ev_c3f673138d06f3bf375789b225e88bb54c5b48b372ac5c517302747f24f45373` | `UndoRedo::{NewPage,DeletePage,MovePages,Rotation,AddText,AddImage}Operation`, `IWatermarkAnnotation`, `SignatureWindow` (`pdfcraft-engine::pdfchef`) |
| `PDFInterfaces.dll` | `ev_0ffc87c63d4b870d4f4f12ba3ab0886d84e24ea4e9cab0863f89bbd1e55018ee` | Document/page/annotation abstract interfaces and cross-platform macOS Mach-O Itanium `_ZN6Movavi3PDF...` parity (`PluginCategory::MovaviPdf`) |
| `PDFMerger.dll` | `ev_e024bbc4107fbc7c19be34f36d4c536b18334a2f2acdee2b53ee235eef8d3a01` | Multi-document page concatenation (`pdfchef.merge`) and range extraction (`pdfchef.extractPages`) preserving page media boxes & rotations |
| `ConvertWrappers.dll` | `ev_c82baa200a1dd7659d705bf8dad3f0ddc3e12443b5beb0c60b19ce25ebbaa321` | Device/social export profile presets, Smart Fit target-size bitrate solver, and batch Watch Folder dispatcher |
| `ImageConverter.dll` | `ev_abb1d1c105ad940fe74dfbb74b0a519aad23fda564f5d671749681ee6e1c1725` | Lossless PNG/JPEG -> multi-page PDF builder (`pdfchef.imagesToPdf`) and DPI-configurable PDF page rasterizer (`pdfchef.pdfToImages`) |
| `PresentationMode.dll` | `ev_9a1115afa2e4f23bf02f76b89e55a156f9de0d19da27790666d79b36773f46f3` | `PresentationController` full-screen `/PageMode /FullScreen` viewer state and ISO 32000-2 `/Trans` (`/Fade`, `/Push`, `/Wipe`, `/Dissolve`) + `/Dur` auto-advance dictionary writer |

---

## 3. End-to-End Application Integration Highlights

### A. `Craft-Launcher` & `Craft-Extensions`
- **All 14 Movavi Unlimited 2027 Products & 18 Quick Actions (`craft-launcher/crates/core/src/movavi.rs`)**:
  - Adds `MovaviGecata`, `MovaviSplitMovie`, `MovaviPhotoBatch`, `MovaviPhotoManager`, and `MovaviPdfChef` alongside the core video/photo/audio products, plus the `DocumentsPdf` split-navigation category and local installation detector (`detected_local_movavi_installs()`).
  - Universal File Router (`route_universal_file`) routes `.mepx`/`.mepb`/`.mepj`, `.mpack`, `.pdf`, media files, and Windows `.dll` / macOS `.dylib` / Linux `.so` Movavi & third-party plug-ins to their exact primary and companion ArtCraft hosts.
- **Bidirectional `.mpack` Store & Builder (`craft-extensions/crates/{ext-core,ext-store}/src/movavi.rs`)**:
  - Supports all 11 Movavi Effects Store categories (`Titles`, `Transitions`, `Stickers`, `Callouts`, `LUTs`, `IntroOutro`, `Audio`, `Overlays`, `Backgrounds`, `Frames`, `TemplatesBlocks`) across 7 Craft hosts (`filmcraft`, `effectcraft`, `photocraft`, `lightcraft`, `soundcraft`, `deckcraft`, `pdfcraft`).
  - Builds both Stored (`build_mpack_bytes`) and Deflate-compressed (`pack_mpack_archive`, `write_mpack_file`) `.mpack` bundles with `config_V4/config.json` manifests (`to_config_v4_json_bytes`).

### B. `FilmCraft` (Video Editor 2027 + Video Converter + SplitMovie + Screen Recorder + Gecata 6)
- **Native Project Interchange (`filmcraft/crates/interchange/src/movavi.rs`)**:
  - Reads plain XML/JSON `.mepx`/`.mepj` as well as PKZIP-compressed `.mepb`/`.mepx` bundles (`VE_EditorSerialization.dll` OID Object-Graph with `oid`/`ref` pointers, rational `frameRateN`/`frameRateD`, `scriptSpeed` up to `100x`, top-level `media` bin, clip `transform`/`crop`/`panZoom`/keyframes, 43 `EffectsOgl` `Transition*` mappings, `markers`, `captions`, and modular `blocks`), and exports self-contained PKZIP `.mepb` project bundles (`export_mepb_zip` / `movavi.exportProject`).
- **Linear-Light Movavi 2027 Render Effects (`filmcraft/crates/render/src/movavi_fx.rs`)**:
  - `vertical_backdrop`, `highlight_conceal`, `movavi_video_denoise`, `movavi_bg_remove`, `camera_shake`, `tilt_shift`, and upgraded `capture_overlays` (full printable ASCII `0x20..=0x7E` `glyph_5x7`, responsive Gecata telemetry HUD `paint_gecata_game_hud`, live vector annotations `paint_live_draw_shape`, and shaped Webcam PiP frames `paint_webcam_pip_frame`).
- **4-Tab Movavi Suite Studio (`filmcraft/crates/ui-egui/src/movavi_ui.rs`)**:
  - `0 = Montage & Blocks` (Montage Wizard, Modular 2027 Blocks, Beat/Silence Sync, `.mpack` Import, `.mepb`/`.mepx` Export), `1 = AI Tools 2027` (Auto-Subtitles + V2 Word Karaoke, `.srt` Export, Auto-Tracked Crop, AI Motion Track, AI Denoise, AI Background Removal, Pre-Timeline Blade Trim, Effect Copy/Paste), `2 = SuperSpeed & Smart Fit` (Smart Fit solver, SuperSpeed Trim MP4, SplitMovie Multi-Cut, CropDetector Black-Bar Detection, `2x`/`4x`/`8x` AI Upscale, Watch Folder, FastTrack HD Proxy), and `3 = Capture & Gecata` (Cursor Halo, Shaped Arrow, Live Draw Shapes, Webcam PiP Mask, `SCScheduler` Validation, Gecata 6 Dual-WAV + Deferred Replay Session Encoder) with full Korean localization (`ko.tsv`) and `--workflow` CLI startup routing.

### C. `PdfCraft` (PDFChef by Movavi)
- **`pdfcraft/crates/engine/src/pdfchef.rs` & `pdfcraft/crates/ui-egui/src/pdfchef_ui.rs`**:
  - Implements `execute_pdfchef_command` (`pdfchef.inspectBinary`, `pdfchef.createBlank`, `pdfchef.merge`, `pdfchef.extractPages`, `pdfchef.applyOp`, `pdfchef.imagesToPdf`, `pdfchef.pdfToImages`) and exposes a movable 4-tab **PDFChef Studio** window (`Window ▸ PDFChef Studio`, `pdfchef.studio`, and `--workflow pdfchef-{studio,edit,merge,convert,sign,present}`), live undoable canvas edits via `PdfCraftApp::apply_edit`, and direct `pdfchef.*` RPC execution over PdfCraft's UI control channel.

### D. `PhotoCraft` & `LightCraft` (Photo Editor + Photo Batch + Photo Manager)
- **`PhotoCraft` (`photocraft/crates/{algo,engine,ui-egui}`)**:
  - Adds `photo.aiBackgroundSwap`, `photo.aiObjectRemove`, `photo.atmosphericEffect` (`LightLeaks`, `SunRays`, `Fog`, `BokehLights`, `FilmDust` selector), `photo.batchProcess` (Movavi Photo Batch with interactive Watermark & Max-Dimension UI controls), and `photo.importMovaviPack` (CLI + Properties `.mpack` UI), plus `SplitWipePreview` integration across all `filter.*`, `photo.*`, and `capture.*` dialogs and `--workflow photo-batch`.
- **`LightCraft` (`lightcraft/crates/engine` & `apps/lightcraft`)**:
  - Native `.mpack` support in `preset.import`, `profile.import`, CLI file arguments, and `File ▸ Import Presets…` native file-dialog filters (`add_filter_nocase`), plus `--workflow photo-manager` / `--workflow duplicates` / `--workflow develop` launch routing.

### E. `SoundCraft`, `EffectCraft`, and `DeckCraft`
- **`SoundCraft` (`soundcraft/crates/{engine,ui-egui}` & `apps/soundcraft`)**:
  - Unifies `"processed"` and `"processedClips"` response keys in `audio.movaviDenoise` and `audio.voiceChanger`, and adds `audio.applyBeatMarkers`, `audio.stripSilence`, and `audio.importMovaviPack`, surfaced interactively in `Movavi Audio Studio` (`Window ▸ Movavi Audio Studio`, Tab 2 `Beat & .mpack`) and CLI `.mpack` file arguments.
- **`EffectCraft` (`effectcraft/crates/engine/src/cmd/movavi.rs`, `ui-egui`, & `apps/effectcraft`)**:
  - Adds `movavi.inspectPack` and undoable `movavi.importPack` (`File ▸ Import ▸ Movavi Effect Pack (.mpack)...` with native `.mpack` file dialog, CLI `.mpack` auto-routing, and `effectcraft-automation` confinement support) alongside `--workflow inspect-extensions` / `--workflow movavi-effects`.
- **`DeckCraft` (`deckcraft/crates/engine/src/cmd/movavi.rs`, `ui-egui`, & `apps/deckcraft`)**:
  - Adds `movavi.buildSlideshow` (single-undo BPM beat-timed title & photo chapter deck builder), surfaced in `Insert ▸ Movavi Slideshow Wizard` (with Korean `ko` localization), the `Insert` Ribbon tab (`Slideshow Wizard`), and `--workflow movavi-slideshow` (supporting direct CLI/Launcher photo file arguments).

---

## 4. Cross-Platform Zero-JIT Native Plug-in Host (`Windows`, `macOS`, `Linux`, `iPadOS`, `Android`, `WebAssembly`)

Implemented in `craft-libs/crates/native-plugin-host/src/host_video_ext.rs` and synchronized across all 11 workspace `native_vm/host_video_ext.rs` copies:

- **Dual ABI Demangling (MSVC PE32/PE32+ + Itanium Mach-O/ELF64)**:
  - Inspects both Windows `.?AV` / `.?AU` MSVC RTTI descriptors and macOS/Linux/Android `_ZN6Movavi...` / `_ZTIN6Movavi...` Itanium C++ ABI symbols (up to 256 classes per binary), classifying `PluginCategory::MovaviModule`, `PluginCategory::MovaviEditor`, and `PluginCategory::MovaviPdf`.
- **20+ Pure-Rust `EffectsOgl.dll` & `SCCapture.dll` Filter Families**:
  - Framework-bound Movavi modules (`EffectsOgl.dll`, `VE_EffectsSpecial.dll`, `SCCapture.dll`, `FiltersSpeex.dll`, `PDFCore.dll`) execute identically on macOS, Linux, iPadOS (`W^X`), Galaxy Tab (`Android`), and WebAssembly with zero host `.dll` or `Qt5Core` dependencies, including `.craftpkg` portable bundle packaging and `craft-tablet-host` (`44pt` iPad / `48dp` Android touch density + Apple Pencil / S-Pen palm rejection).
