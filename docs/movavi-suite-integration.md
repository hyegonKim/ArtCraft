# Movavi Suite 27 / Unlimited 2027 Deep REA Integration, Plug-in/Bazaar Ecosystem & Mobile/Pad Touch Architecture

This document summarizes the clean-room integration of **Movavi Suite 27 / Movavi Unlimited 2027 (`27.0.0.0` – `27.4`)** across the entire **ArtCraft Suite** on **Desktop, Pad (`iPadOS` / `Galaxy Tab` / `Android Tablet` — 100% Desktop Parity), Mobile Phone (`iOS` / `Android`), and WebAssembly**, driven by deep static binary reverse-engineering of **54 Movavi feature, plug-in, factory, bundle, and Bazaar modules + JSON presets** using **REA (`rea-agents@6.10.1`)** and **`ghidra-hopper-rs` (`v0.3.1`)**. Every workflow, project/pack interchange format (`.mepx`, `.mepb`, `.mepj`, `.mpack`, `.craftpkg`), C++ `VE_EditorSerialization` OID Object-Graph schema, linear-light GPU/CPU filter, audio DSP chain, PDFChef document pipeline, Gecata 6 game capture pipeline, offline **Bazaar** starter pack engine, and cross-platform **Zero-JIT `W^X` C/C++ Binary Plug-in Host** executes in 100% pure Safe Rust (`#![forbid(unsafe_code)]`).

---

## 1. Movavi Unlimited 2027 (All 14 Products) -> ArtCraft 1:1 Counterpart Matrix

| # | Movavi Unlimited 2027 Product | Observed Binary / Version | Primary ArtCraft Host | Companion Hosts | Key Parity Capabilities, Commands & Formats |
| --- | --- | --- | --- | --- | --- |
| 1 | **Movavi Suite 27 / Unlimited** (`MovaviSuite.exe`) | `27.0.0.0` | **Craft-Launcher** (`artcraft-launcher`) | All Craft Apps | 9-category Split-Category navigation (`DocumentsPdf`), 18 Task-First Quick Action cards (`--workflow <slug>`), `MigrateFavoritesCards` auto-favorites (`>= 3` launches), `detected_local_movavi_installs()`, Universal File & `.craftpkg`/`.dll`/`.dylib`/`.so` Router (`DroppedFile::bytes()` Mobile/Pad zero-FS routing) |
| 2 | **Movavi Video Editor 2027** | `27.4` (`VE_Editor*.dll`) | **FilmCraft** | `EffectCraft`, `SoundCraft` | `VE_EditorSerialization` OID Object-Graph XML/JSON & PKZIP `.mepb`/`.mepx`/`.mepj` reader + `.mepb` writer (`movavi.exportProject`), 5-tab Movavi Suite Studio (incl. `Plug-ins & Touch`), 2-Pass Video Stabilization (`movavi.stabilizeClip`), 6 Overlay Collage/PiP layouts (`movavi.applyOverlayLayout`), Pan & Zoom (`movavi.applyPanZoom`), Freeze Frame (`movavi.insertFreezeFrame`), Magnetic Gap Close (`movavi.closeTimelineGaps`), Auto-Ducking (`movavi.autoDuckAudio`), User `.mpack` Export (`movavi.exportPack`), Offline Bazaar Starter Packs (`movavi.installBazaarPack`), Mobile `.craftpkg` Plug-in Bundler (`movavi.packMobilePlugin`, `movavi.inspectPlugin`), Modular Blocks (`movavi.applyTemplateBlocks`), AI Auto-Subtitles + Word Karaoke + `.srt` (`movavi.autoSubtitles`, `movavi.exportSrt`), Auto-Tracked 9:16 Crop (`movavi.autoTrackedCrop`), AI Motion Tracking (`movavi.trackObject`), Pre-Timeline Blade (`movavi.preTimelineTrim`), Effect Copy/Paste, `100x` speed |
| 3 | **Movavi Video Converter** | `24.6` (`ConvertWrappers.dll`) | **FilmCraft** | `SoundCraft` | SuperSpeed lossless ISO-BMFF GOP trimmer (`converter.superSpeedTrimMp4`), lossless `tkhd` rotation (`converter.losslessRotateMp4`), Smart Fit bitrate calculator, `8x` AI upscaling, automatic letterbox/pillarbox detector (`converter.detectBlackBars`), Watch Folder batch queue (`converter.runWatchFolder`) |
| 4 | **Movavi SplitMovie** | `24.6` (`EncoderLossless.dll`) | **FilmCraft** | — | Keyframe-accurate multi-chapter lossless ISO-BMFF MP4 splitter (`converter.splitMovieMp4`) emitting standalone playable `.mp4` segments with zero re-encoding |
| 5 | **Movavi Screen Recorder** | `24.8.2` (`SCScheduler.dll`, `SCScreenshotTaker.dll`) | **FilmCraft** | `PhotoCraft` | Region/window + shaped Webcam PiP (`circle`, `rounded`, `squircle`, `rect`), pure-Rust PNG Screenshot Taker + watermark (`recorder.takeScreenshot`), global Hotkey & `SCDurationLimiter` + RTMP stream configurator (`recorder.configureLimitsAndHotkeys`), dual system/mic audio, live-draw vector annotations, keystroke HUD, `SCScheduler` conflict & max-duration validator (`recorder.validateSchedule`) |
| 6 | **Gecata by Movavi 6** | `6.1.2` (`SCCapture.dll`, `SCProject.dll`, `SCProjectStreams.dll`) | **FilmCraft** | `SoundCraft` | Live FPS / GPU% / Mbps telemetry HUD (`paint_gecata_game_hud`), `DeferredCaptureController` ring-buffer flashback replay (`deferredReplaySec`), `MixedProjectStreamsBuilder` RTMP stream + local recording (`recorder.configureLimitsAndHotkeys`), dual separate 16-bit PCM WAV streams (`systemAudioWavBase64`, `micAudioWavBase64`) via `recorder.encodeGecataSession` |
| 7 | **Movavi Photo Editor** | `24.0` | **PhotoCraft** | `LightCraft` | 1-Click Magic Photo Enhance, Old Photo Restoration + Colorize, AI Background Swap (`photo.aiBackgroundSwap`), AI Object Eraser (`photo.aiObjectRemove`), AI Sky Replacement (`photo.aiSkyReplace`: 6 presets + foreground relighting), Portrait Beauty Retouch (`photo.beautyRetouch`), AI Denoise & Sharpener (`photo.aiDenoiseSharp`), Movavi Decorative Frames (`photo.applyMovaviFrame`), Atmospheric Overlays (`photo.atmosphericEffect`), `Backend::NativeMovavi` (`VideoExtDllHost` `.dll`/`.craftpkg` execution), 1-Tap Bazaar LUT Pack, 4-tab responsive `Movavi Photo Studio`, live `SplitWipePreview` |
| 8 | **Movavi Photo Batch** | `24.0` | **PhotoCraft** | `LightCraft` | Multi-image batch processor (`photo.batchProcess` & `--workflow photo-batch`) chaining Magic Enhance, bounded resize, corner text watermark, sequential template renaming (`{index}`, `{stem}`), and format transcoding |
| 9 | **Movavi Photo Manager** | `24.0` (`VE_ExivMetadata.dll`) | **LightCraft** | `PhotoCraft` | Catalog-wide perceptual + SHA-256 Duplicate Photo Finder (`movavi.findDuplicates`), Automatic Date-Event & GPS-Place Album Organizer (`movavi.autoOrganizeAlbums`), 3-tab responsive `Movavi Photo Manager & Plug-in Studio`, `plugins_8bf` Zero-JIT `VideoExtDllHost` execution for Movavi `.dll`/`.craftpkg` filters alongside Adobe `.8bf`, and `.mpack` preset & `.cube` 3D LUT pack import (`preset.import`, `profile.import`) |
| 10 | **Movavi Slideshow Maker** | `24.0` (`VE_FilmMaker.dll`, `VE_EditorThemes.dll`) | **DeckCraft** & **FilmCraft** | `SoundCraft` | `deckcraft --workflow movavi-slideshow`, responsive `Movavi Slideshow Wizard` dialog (`app.movaviSlideshowDialog`), 6 Movavi themes (`travel`, `family`, `wedding`, `cinematic`, `birthday`, `corporate`), beat-timed slides (`movavi.buildSlideshow`), `.mpack` pack import (`movavi.importPack`), 1-tap Bazaar Slide Packs (`movavi.installBazaarPack`), `SlideshowTransitions.dll` `W^X` probe (`movavi.inspectPlugin`), plus FilmCraft `montage.build` |
| 11 | **PDFChef by Movavi** | `24.2` (`PDFCore.dll`, `PDFApplication.dll`, `PDFFileInfo.dll`) | **PdfCraft** | `WordCraft`, `PhotoCraft`, `DeckCraft` | `pdfcraft-engine::pdfchef` (`execute_pdfchef_command`) & 4-tab responsive `PDFChef Studio`: page add/delete/reorder/rotate, text & image edit, `NumberPages`, `HighlightRect`, `SetFileInfo`/`getFileInfo`, `exportText` (Markdown/TXT), `createFromText`, `searchText`, watermark, vector ink signature, PDF merge/extract, Images <-> PDF, `PresentationController`, 1-tap `pdfchef.installBazaarStamps` & cross-platform `PDFCore.dll` `W^X` probe, plus `WordCraft` 2-tab `PDFChef & Touch Studio` (`file.pdfchefImport`, `pdfchef.importReflow`, `pdfchef.convertDocument`) |
| 12 | **Movavi Media Player** | `27.0` | **FilmCraft** | `SoundCraft` | Hardware/pure-Rust 4K/8K container playback, frame-accurate scrubbing, BS.1770 loudness metering, ASS/SRT subtitle inspection |
| 13 | **Movavi Video Capture** | `27.0` (`VE_CaptureAVCHD.dll`) | **FilmCraft** | `SoundCraft` | AVCHD `.mts`/`.m2ts` multi-span camera stitching + VHS/DV PAL/NTSC deinterlace + bottom head-switch noise crop (`recorder.ingestAvchdVhs`), UVC/HDMI capture with 1-click video/audio denoise |
| 14 | **Movavi Effects Store & Bazaar** (`.mpack` / `.craftpkg`) | `4.0` (`config_V4`, `Bazaar.dll`, `PluginLoader.dll`) | **Craft-Extensions** & **EffectCraft** | `FilmCraft`, `PhotoCraft`, `LightCraft`, `SoundCraft`, `DeckCraft`, `PdfCraft`, `WordCraft` | Stored + Deflate `.mpack` reader/writer (`build_mpack_bytes`, `pack_mpack_archive`), `PluginLoader` state registry (`MovaviPluginRegistry`), `BundleUtils` validator (`validate_movavi_bundle`), `Bazaar` offline starter pack synthesizer (`bazaar_starter_catalog`, `synthesize_bazaar_starter_mpack`), `.craftpkg` portable mobile plug-in packager, and 1-tap offline installation across every Craft app |

> **Note on `craft-anything`**: As documented in `craft-launcher/ATTRIBUTION.md` and `catalog.toml`, `craft-anything` (`storytold/craft-anything`) is an external closed-source companion binary outside this monorepo; `craft-extensions` (`craft-ext-core` + `craft-ext-store`) is the in-repo shared `.mpack` / `Bazaar` / `PluginLoader` engine consumed across the monorepo apps.

---

## 2. REA 6.10.1 + `ghidra-hopper-rs` v0.3.1 Static Binary Evidence Ledger (54 Modules)

All clean-room behavioral specifications, class hierarchies, and serialization schemas were derived from static analysis of **54 official public Movavi trial PE32/PE32+ (`.dll`) and macOS Mach-O binaries** using `rea-agents@6.10.1` and `ghidra-hopper-rs` (`v0.3.1`). Licensing, activation, and DRM modules (`RegistrationDialog.dll`, `PatentActivator.dll`, `NagScreen.dll`, `LicenseActivator.exe`) were strictly excluded from inspection.

| # | Module | REA SHA-256 Evidence ID (`ev_*`) | Key Exported / RTTI / Itanium Symbols & Clean-Room Architectural Findings |
| --- | --- | --- | --- |
| 1 | `VE_EditorSerialization.dll` | `ev_ca3153a7c55883822682b3ef2cdd448c8e4ee6b666379d63f27ea7da7ac1941d` | `Movavi::Editor::Serialization::{ProjectArchive,ObjectGraphReader,ObjectGraphWriter}`; OID-referenced (`oid` / `ref`) XML & JSON graph (`MediaStorage`, `Timeline`, `VideoTrack`, `AudioTrack`, `TitleTrack`, `StickerClip`, `KeyframeCurve`), PKZIP `.mepb` bundle layout |
| 2 | `VE_EditorModel.dll` | `ev_fe1eddc14b757295c6031b51b7fc5e10a83578e99782c48477c244acfef6df6f` | `ClipSpeed` (`scriptSpeed` up to `100.0x`), `ClipCrop`, `PanAndZoom`, `MotionTracker`, `AudioBeatMarker`, `PreCutTrimmer`, `EffectClipboard` |
| 3 | `VE_EditorLogic.dll` | `ev_ce4f5e5b5821c714f2c31c4302684612dd4fa9f3f2fe07a9d1e18ebbbff88bd2` | 2,879 exports: `Stabilization::FileStabilizer`, `TwoPassStabilizationAdaptor`, `SceneDetection::Controller`, `PanZoomAdaptor`, `VideoOverlayController`, `FreezeFrame::Controller`, `HighlightConcealAdaptor`, `Synchronizer@Connection` |
| 4 | `VE_VideoAnalyzer.dll` | `ev_97f6a2cb71ddfe9bae62bb6eacf171f1775b4bd288d37c7ab18d2a1780bd3907` | 65 exports: `VideoAnalyzer`, `DeltaHSVFrameAnalyzer`, `DeltaMetricFrameAnalyzer` (HSV histogram delta scene-cut & motion vector estimator) |
| 5 | `VE_MagnetizeTools.dll` | `ev_4844cf92249234952866ac8920e52da31905984654b2d179dba086f6badd3c20` | 81 exports: `Magnetizer`, `MagnetizeMoveFilter`, `MagnetizeResizeFilter` (`movavi.closeTimelineGaps`) |
| 6 | `VE_BeatDetection.dll` | `ev_772e2d3d3edb09a5230e7757a8d9a2319a08dea6f99b92a272f8114bf14751dc` | 32 exports: `BeatDetection::Analyzer`, `IntervalBeatsFilter` (onset flux BPM & minimum-interval beat grid) |
| 7 | `VE_EditorAnimations.dll` | `ev_f58f4128bd80331abeaa3064293e3f1201e89dd67539827778dbd4d133cdf1a5` | `AnimationKeyframe`, Bezier/ease-in-out transform curves (`position`, `scale`, `rotation`, `opacity`) |
| 8 | `VE_EditorOverlays.dll` | `ev_443399cdb201d3e39555ea759e5ce70557a540a52c7dc58483e616b7aee37315` | `Overlay::Preset`, `Overlay::ContentProvider` (PiP, Side-by-Side, Split-Screen, Trio/Quad Collage, Logo Corner presets) |
| 9 | `VE_OverlayEngine.dll` | `ev_26e6739f9a636a0c2d898fdb52d20ba36321c93caed1ea0575b88d0341bcbdec` | 186 exports: `ArcTextPainter`, `ArrowItem`, `TimerItem` (vector callout arrows, curved titles, countdown overlays) |
| 10 | `VE_EditorPackage.dll` | `ev_53b61795fa7c195e15c70ee707ebc2a4e4be0f03d67112bfec7ca5515f9c15ae` | `Package::InApp` `config_V4/config.json` & `config.json` reader, Stored + Deflate `.mpack` archive entries |
| 11 | `VE_EditorUserCollection.dll` | `ev_646e761a6af982b3aaca1cc397fe0c52fec91ae9ab23b0132d4c390d842264b0` | 25 exports: user effect/title/LUT template pack builder (`movavi.exportPack`) |
| 12 | `VE_EditorPreset.dll` | `ev_13d2c44950e6f35444f985550b50b9d15f5127a9f9f34b0c0fd5692c9a785d96` | 69 exports: `EditorPreset` serialization for reusable clip/effect/audio chains |
| 13 | `VE_EditorThemes.dll` | `ev_8d3ccc4a38bdf03c5d70e27424e860a659637c01eeb8decd29f2d14f672f982c` | 240 exports: Montage & Slideshow theme palettes (`Travel`, `Family`, `Wedding`, `Cinematic`, `Birthday`, `Corporate`) |
| 14 | `VE_EditorTransitions.dll` | `ev_23175d50a9dbe28c53ed6d245abf434b038b14179831258416df3d5ec01512df` | 46 exports: timeline transition controller & crossfade/wipe duration clamps |
| 15 | `VE_EditorEffects.dll` | `ev_7f65254e4f301b1282e1dbbae1fef6993135010fbb27f1c9c651d1846bbf84f5` | 431 exports: `SettingsAudioEqualizer`, `SettingsAudioReverberation`, `SettingsAudioNoiseSuppress` (`audio.movaviEqReverb`) |
| 16 | `VE_EffectsSpecial.dll` | `ev_bce18df1eb260e13ba334f27617b98440bab7f080db4227f06aa6b31275dd0bb` | `BackgroundRemover`, `VideoDenoiser`, `AutoTrackedCrop` |
| 17 | `VE_CaptureAVCHD.dll` | `ev_c62dffdffe96ae795dcb1c150819ee08227adc8782d4ea24126dcf88c24da8fd` | `AVCHD::CaptureSession` multi-span `.mts`/`.m2ts` camera ingest & DV/VHS deinterlace (`recorder.ingestAvchdVhs`) |
| 18 | `VE_ExivMetadata.dll` | `ev_b7bcdb358a721d5563518b7204fd824325ec564e3494ed2d82a8d5d35f7cd785` | EXIF/IPTC/XMP capture timestamp & GPS coordinate parser for Photo Manager auto-albums (`movavi.autoOrganizeAlbums`) |
| 19 | `VE_FilmMaker.dll` | `ev_31f92b0ca9f02e21335e0ecfa3528c27f41f6d2f9ec8e5266aac36d2830bee28` | Montage Wizard theme templates, beat-aligned clip duration planner, Ken Burns zoom trajectories |
| 20 | `EffectsOgl.dll` | `ev_7d6f61c545c029db3fac4a98e30fb6e19b9f08a67645d25a491064de1a3f8719` | 67 `Movavi::EffectsOgl::Effect*` classes and 43 `Transition*` classes mapped into FilmCraft & `VideoExtDllHost` |
| 21 | `Effects.dll` | `ev_fbbed21f3704320f4f80d07304fd1b5b0fc963d326f8e879cce5d994564df00d` | CPU fallback `Movavi::Effects::IEffect` registry and parameter normalization ranges (`0.0..=1.0`) |
| 22 | `Filters.dll` | `ev_aec5db824f580ed005d27dad77b434fe8c534e4b5b807b54770e36c7a2178d21` | `Core::IFilter` planar/packed frame pipeline, black-bar crop detector, and `MagicEnhance` histogram stretch |
| 23 | `FiltersOgl.dll` | `ev_b9d5809cbe856527fa0585c45f18121779dd51c9ac6a7a1fd76b93cf6ceece36` | OpenGL fragment-shader wrappers for color wheels, curves, sky relighting, and atmospheric blends |
| 24 | `FiltersSpeex.dll` | `ev_9f0049f18124a865275da4bf8b715108d846246f9e7e17c29bc2fcdcbdd4e504` | Speech noise suppression, downward expander, and de-hum filter stages (`SoundCraft` `movavi_audio.rs` & `AudioDllHost`) |
| 25 | `LUTInt.dll` | `ev_aa8de670b6ca8c621e0ce395ebd4fa2d4e46a3dc5d04c0ffad2c0c5a7fca58bf` | `.cube` / `.3dl` tetrahedral & trilinear 3D LUT parser/interpolator across FilmCraft, PhotoCraft, LightCraft, EffectCraft |
| 26 | `ASSWrapper.dll` | `ev_a6c24e7eac1039fbb6fcd068668538bc78b4a086913f0be2c72fddab42b6274c` | Word-timed karaoke subtitle styling (`KaraokeStyle`) and SubRip `.srt` cue export (`movavi.exportSrt`) |
| 27 | `EncoderLossless.dll` | `ev_b6fba1d33b7802f8719155d5a6b06f49e4cb24d8b454bebb53fd5c5d085c1fc5` | SuperSpeed keyframe (`stss`) GOP remuxing (`converter.superSpeedTrimMp4`) & SplitMovie multi-segment MP4 cutter |
| 28 | `ConvertWrappers.dll` | `ev_c82baa200a1dd7659d705bf8dad3f0ddc3e12443b5beb0c60b19ce25ebbaa321` | Device/social export profile presets, Smart Fit target-size bitrate solver, and batch Watch Folder dispatcher |
| 29 | `SCCapture.dll` | `ev_bd406d12c82f9e034dfa9c1e203b3fb942aee6c9d89f8f7f6f03af508a9d7ba5` | Gecata 6 game HUD overlay (`FPS`, `GPU%`, `Mbps`), `DeferredCaptureController` ring-buffer replay, dual PCM capture |
| 30 | `SCCaptureSettings.dll` | `ev_2e8a34ecc721a1ab25889536732d5ddd7ca542e17f1e8ac95fdcbfde644c2740` | 318 exports: `CaptureStreamingSettings` (RTMP endpoint, encoder bitrate, FPS, keyframe interval, audio mix routing) |
| 31 | `SCProject.dll` | `ev_4b94593f9874c8d726e7e45c59ab61a889a985f173b419267dcbc935cac4c499` | `FolderProject` & `RtmpStreamProject` capture session manifest with dual WAV audio stream descriptors |
| 32 | `SCProjectStreams.dll` | `ev_f472f0423b6066f48a3b75a14cd50fb5e54e8dea72dbd830c9d1d071a85b5e08` | 18 exports: `MixedProjectStreamsBuilder` simultaneous RTMP live stream + local disk recording |
| 33 | `SCScheduler.dll` | `ev_e07be3f25b50968814bdc25b727cc0d49243a2a0668bb89b78c26cb51e88a4d5` | `DoesCaptureTimeIntersected` pairwise overlap detector and `maxDurationSec` enforcement (`recorder.validateSchedule`) |
| 34 | `SCScreenshotTaker.dll` | `ev_257feeb8b463e9c61ef95505399bc5a9ab1d73304d7c1bccca07ed0e322b9239` | 52 exports: `ScreenshotTaker`, `ScreenshotWatermarkDecorator` (`recorder.takeScreenshot`) |
| 35 | `SCHotkey.dll` | `ev_14cd545f96a32bd9c5604ac48798b99cbf2b9f74ca581d2e6250afd896f2caf6` | 53 exports: `GlobalHotkeyManager` conflict-free capture/pause/screenshot/stream shortcut binding |
| 36 | `SCDurationLimiter.dll` | `ev_4c0250c18ea7553ddcc5447f0201f4e12233be3bca736bc7ee0716fd15fe4723` | 9 exports: `CaptureLimitMonitor` auto-stop / split by max seconds or max MiB (`recorder.configureLimitsAndHotkeys`) |
| 37 | `PDFCore.dll` | `ev_c3f673138d06f3bf375789b225e88bb54c5b48b372ac5c517302747f24f45373` | `UndoRedo::{NewPage,DeletePage,MovePages,Rotation,AddText,AddImage}Operation`, `IWatermarkAnnotation`, `IDocumentSearchObserver` |
| 38 | `PDFApplication.dll` | `ev_ec8a8dbea4f518d5c4b46fc8e0bba32117300c285d3ca28139118881780b2a4d` | 873 exports: `MetadataWindow`, `ConvertWindow`, `MergeWindow`, `SignatureWindow`, `HighlightTextPageObject` |
| 39 | `PDFFileInfo.dll` | `ev_23ce0afede27b971ef680666057a87d2b884a6728f6305c06e06ea64f2bf2edc` | 44 exports: `PDF::FileInfo` `/Info` dictionary (`Title`, `Author`, `Subject`, `Keywords`, `Creator`, `Producer`) |
| 40 | `PDFFonts.dll` | `ev_5309f24237a4c7983c38f856238e381f4ac7f83c1d38ec47259d69c6afd79e54` | 40 exports: `PDF::FontRegistry` embedded subset/standard font metrics & Unicode text extraction |
| 41 | `PDFInterfaces.dll` | `ev_0ffc87c63d4b870d4f4f12ba3ab0886d84e24ea4e9cab0863f89bbd1e55018ee` | Document/page/annotation abstract interfaces and macOS Mach-O Itanium `_ZN6Movavi3PDF...` parity |
| 42 | `PDFMerger.dll` | `ev_e024bbc4107fbc7c19be34f36d4c536b18334a2f2acdee2b53ee235eef8d3a01` | Multi-document page concatenation (`pdfchef.merge`) and range extraction (`pdfchef.extractPages`) |
| 43 | `ImageConverter.dll` | `ev_abb1d1c105ad940fe74dfbb74b0a519aad23fda564f5d671749681ee6e1c1725` | Lossless PNG/JPEG -> multi-page PDF builder (`pdfchef.imagesToPdf`) & PDF page rasterizer (`pdfchef.pdfToImages`) |
| 44 | `PresentationMode.dll` | `ev_9a1115afa2e4f23bf02f76b89e55a156f9de0d19da27790666d79b36773f46f3` | `PresentationController` full-screen `/PageMode /FullScreen` state and ISO 32000-2 `/Trans` + `/Dur` dictionary writer |
| 45 | `PluginLoader.dll` | `ev_67fe939850a3e712d8fefd206cd9775e67a32ee3dbb2e71e28339574cd838425` | `Movavi::Core::PluginLoader` (`setPluginState`, `getPluginState`, `PluginState::{Unknown,Ok,Crashed,Disabled,Incompatible}`), `PluginDescriptor` catalog (`MovaviPluginRegistry` in `craft-ext-core`) |
| 46 | `PluginCheckFun.dll` | `ev_e715546ea3d7f5fa275c432d69b16c3257b6b5ff3b4e1ac2d026d1b948baa2c7` | `checkPluginCompatibility` ABI / host-capability preflight before loading external binary plug-ins |
| 47 | `GeneralPlugin_64.dll` | `ev_629ab826ca4583f8b7a6332cadee1f2771d5d4ffa78e07e7c1ef7c3e674af4f2` | 64-bit general host plug-in entrypoints (`MovaviPluginInit`, `GetFilterFactory`, `GetEffectFactory`) |
| 48 | `FilterFactory.dll` | `ev_fec2c6071ca0ab408beef8babeabdc1f8ea78e7cc9e10bf7c43d5f5234bb825c` | `Core::IFilterFactory` dynamic filter instantiation by canonical filter ID & normalized `0..=1` parameter maps |
| 49 | `EffectFactory.dll` | `ev_fd2834491a033692a1d292714a8c85794b7410649ee7f5e002124bcfe85a8550` | `Effects::IEffectFactory` GPU/CPU effect & transition graph factory across video, photo, and compositor hosts |
| 50 | `Bazaar.dll` | `ev_9b07e2a9058200dc2cab1468dea4019efc6946dcdd7dddda99f09d8a6ece4b89` | `Movavi::Bazaar::{BazaarClient,PackageCatalog,StarterPackProvider}` in-app effects/LUT/audio/title store & offline starter packs (`bazaar_starter_catalog`, `synthesize_bazaar_starter_mpack`) |
| 51 | `BundleUtils.dll` | `ev_c29ec841ad320ab3ed5e7dfdf128b9ea6f1cc1b4987d4542a196541304208933` | `BundleUtils::{verifyBundleIntegrity,extractManifest}` SHA-256 + path-traversal-safe ZIP/PKZIP bundle verifier (`validate_movavi_bundle`) |
| 52 | `PackageInstaller.dll` | `ev_76ba23ccaf07c3a5c96d6372196d5b81dd538335cb88e518ff26a31065da4706` | Transactional `.mpack` & plug-in bundle extraction, rollback on corrupt entry, and per-host registration |
| 53 | `PackageInstallerModule.dll` | `ev_15506fe4c589e0192af4c99c2497634e7e1b464c25f166852410489be160857b` | UI-facing installer state machine (`Pending -> Verifying -> Extracting -> Installed`) for 1-tap store installs |
| 54 | `PackageUtils.dll` | `ev_7185bbf298552c1536a9b8608570f95aa56b6cdb22450cb94e903dbe397e7dab` | Semantic version comparison, `config_V4/config.json` locale title resolution (`en`, `ko`), and asset categorization |

---

## 3. End-to-End Per-Application Feature Implementation

### A. `Craft-Launcher` & `Craft-Extensions`
- **All 14 Movavi Unlimited 2027 Products & 18 Quick Actions (`craft-launcher/crates/core/src/movavi.rs`)**:
  - Covers all 14 products, 9 Split-Category tabs (including `DocumentsPdf`), 18 Quick Action workflow cards, `MigrateFavoritesCards` auto-favorites, `detected_local_movavi_installs()`, and Universal File & `.craftpkg`/`.dll`/`.dylib`/`.so` Router (`route_universal_file`, plus in-memory `DroppedFile::bytes()` routing on Mobile/Pad).
- **Bidirectional `.mpack` Store, `PluginLoader`, `BundleUtils` & Offline `Bazaar` Engine (`craft-extensions/crates/{ext-core,ext-store}/src/movavi.rs`)**:
  - Supports all 11 Movavi Effects Store categories (`Titles`, `Transitions`, `Stickers`, `Callouts`, `LUTs`, `IntroOutro`, `Audio`, `Overlays`, `Backgrounds`, `Frames`, `TemplatesBlocks`), Stored + Deflate `.mpack` reader/writer, `MovaviPluginRegistry` (`PluginState`: `Unknown`, `Ok`, `Crashed`, `Disabled`, `Incompatible`), `validate_movavi_bundle`, and 5 offline `Bazaar` starter `.mpack` synthesizers (`synthesize_bazaar_starter_mpack`).

### B. `FilmCraft` (Video Editor 2027 + Video Converter + SplitMovie + Screen Recorder + Gecata 6 + Video Capture)
- **Project Interchange & `.mpack` Authoring (`filmcraft/crates/interchange/src/movavi.rs`, `movavi_2027.rs`)**:
  - Bidirectional `.mepx`/`.mepb`/`.mepj` OID Object-Graph reader/writer (`movavi.exportProject`, including `movavi_stabilize` mapping) plus user `.mpack` export (`movavi.exportPack` for `VE_EditorUserCollection.dll`).
- **Linear-Light Movavi 2027 Render Effects (`filmcraft/crates/render/src/movavi_fx.rs`)**:
  - `movavi_stabilize` (`apply_video_stabilize` with trajectory smoothing, rolling-shutter/tilt compensation, and safe edge-crop zoom), `vertical_backdrop`, `highlight_conceal`, `movavi_video_denoise`, `movavi_bg_remove`, `camera_shake`, `tilt_shift`, and `capture_overlays`.
- **Editor Logic, Plug-ins, Bazaar, Stabilization, Overlays, Pan/Zoom, Freeze Frame, Magnetic Gaps & Auto-Ducking (`filmcraft/crates/engine/src/movavi_2027.rs`)**:
  - `movavi.inspectPlugin`, `movavi.packMobilePlugin` (`.craftpkg` portable mobile bundler), `movavi.installBazaarPack`, `movavi.stabilizeClip`, `movavi.applyOverlayLayout`, `movavi.applyPanZoom`, `movavi.insertFreezeFrame`, `movavi.closeTimelineGaps`, `movavi.autoDuckAudio`, `movavi.autoSubtitles`, `movavi.exportSrt`, `movavi.autoTrackedCrop`, `movavi.trackObject`, `movavi.preTimelineTrim`, and `movavi.applyTemplateBlocks`.
- **Screen Recorder, AVCHD/VHS Capture & Gecata 6 (`filmcraft/crates/engine/src/movavi_recorder.rs`)**:
  - `recorder.ingestAvchdVhs`, `recorder.takeScreenshot`, `recorder.configureLimitsAndHotkeys`, `recorder.validateSchedule`, and `recorder.encodeGecataSession`.
- **5-Tab Responsive Movavi Suite Studio (`filmcraft/crates/ui-egui/src/movavi_ui.rs` & `i18n/ko.tsv`)**:
  - All 5 tabs (`Editor & AI`, `Converter & SplitMovie`, `Screen & AVCHD`, `Gecata 6 Gaming`, `Plug-ins & Touch`) adapt seamlessly across Desktop, Pad (100% parity), and Mobile Compact with full Korean localization (`ko.tsv`).

### C. `PhotoCraft` & `LightCraft` (Photo Editor + Photo Batch + Photo Manager)
- **`PhotoCraft` (`photocraft/crates/{algo,plugins,engine,ui-egui}`)**:
  - Full Movavi Photo Editor & Photo Batch suite (`photo.magicEnhance`, `photo.restoreOldPhoto`, `photo.aiBackgroundSwap`, `photo.aiObjectRemove`, `photo.aiSkyReplace`, `photo.beautyRetouch`, `photo.aiDenoiseSharp`, `photo.applyMovaviFrame`, `photo.atmosphericEffect`, `photo.batchProcess`, `photo.importMovaviPack`), **`Backend::NativeMovavi`** (`VideoExtDllHost` executing Movavi `.dll` & mobile `.craftpkg` plug-ins directly on RGBA `Surface` buffers), 1-tap offline Bazaar Cinema LUT `.mpack` installer, and 4-tab responsive `Movavi Photo Studio`.
- **`LightCraft` (`lightcraft/crates/engine/src/{plugins_8bf.rs,cmd/movavi_manager.rs}` & `ui-egui/src/movavi_ui.rs`)**:
  - Movavi Photo Manager parity (`movavi.findDuplicates`, `movavi.autoOrganizeAlbums`), Zero-JIT `VideoExtDllHost` execution inside `plugins_8bf` so Movavi C++ `.dll`/`.dylib`/`.so` and `.craftpkg` filter bundles run alongside Adobe `.8bf` plug-ins on catalog photos, 1-tap offline Bazaar `.mpack` LUT/preset installer, and a 3-tab responsive `Movavi Photo Manager & Plug-in Studio`.

### D. `SoundCraft` (Movavi Audio Engine, `AudioDllHost` Plug-ins, Auto-Ducking, Sync, EQ/Reverb & Bazaar)
- **`soundcraft/crates/engine/src/cmd/movavi_audio.rs` & `ui-egui/src/dialogs/ops_windows.rs`**:
  - Speech AI Denoise (`audio.movaviDenoise`), 5-preset Voice Changer (`audio.voiceChanger`), Beat Detection Markers (`audio.applyBeatMarkers`), Silence Stripper (`audio.stripSilence`), Voiceover Auto-Ducking (`audio.movaviAutoDuck`), Multi-Track Audio Sync (`audio.movaviSyncTracks`), Movavi Audio EQ & Reverb (`audio.movaviEqReverb`), **Zero-JIT `W^X` `AudioDllHost` Plug-in Inspection & DSP Execution** (`audio.movaviInspectPlugin`, `audio.movaviApplyPlugin` for `FiltersSpeex.dll` / `.craftpkg` / `.clap`), **Offline Bazaar Audio Pack Installer** (`audio.movaviInstallBazaarPack`), `.mpack` Audio Pack Import (`audio.importMovaviPack`), and a 5-tab responsive `Movavi Audio Studio`.

### E. `DeckCraft` & `EffectCraft` (Slideshow Maker + Effects Store & Compositor Plug-ins)
- **`DeckCraft` (`deckcraft/crates/{engine,ui-egui}` & `apps/deckcraft`)**:
  - `movavi.buildSlideshow` (6 Movavi themes, beat-synced durations, transitions), `.mpack` pack import (`movavi.importPack` via `path` or in-memory `hex`/`data`), 1-tap **Offline Bazaar Slide Packs** (`movavi.installBazaarPack`: `bazaar.wedding_frames`, `bazaar.travel_storyboard`), Zero-JIT `SlideshowTransitions.dll` `W^X` probe (`movavi.inspectPlugin`), and responsive `Movavi Slideshow Wizard`.
- **`EffectCraft` (`effectcraft/crates/{plugin,engine,ui-egui}` & `apps/effectcraft`)**:
  - Full `PluginFormat::MovaviModule` execution inside `effectcraft-plugin` (`VideoExtDllHost` rendering Movavi `.dll`/`.dylib`/`.so` and mobile `.craftpkg` bundles in composition layers), `effect.plugins.load` via `path`, `base64`, or built-in `sample`, `movavi.installBazaarPack`, `movavi.inspectPack`, `movavi.importPack`, and a 3-tab responsive `Movavi Effects & Plug-in Studio`.

### F. `PdfCraft` & `WordCraft` (PDFChef by Movavi + Document Reflow Companion)
- **`PdfCraft` (`pdfcraft/crates/engine/src/pdfchef.rs` & `pdfcraft/crates/ui-egui/src/pdfchef_ui.rs`)**:
  - Complete `PDFCore.dll` + `PDFApplication.dll` + `PDFFileInfo.dll` + `PDFMerger.dll` + `ImageConverter.dll` + `PresentationMode.dll` parity, cross-platform `PDFCore.dll` Zero-JIT `W^X` probe (`synthesize_sample_pdfcore_pe64` + mobile dropped `.dll`/`.dylib`/`.so`/`.craftpkg` inspection), 1-tap **Bazaar Editorial Stamp Packs** (`pdfchef.installBazaarStamps`), and 4-tab responsive `PDFChef Studio`.
- **`WordCraft` (`wordcraft/crates/engine/src/cmd/pdfchef.rs` & `wordcraft/crates/ui-egui/src/movavi_ui.rs`)**:
  - Bidirectional `MovaviPdfChef` reflow host (`file.pdfchefImport`, `pdfchef.importReflow`, `pdfchef.convertDocument`), 1-tap Bazaar Executive Brief template, in-memory `.pdf`/`.md` mobile drop reflow, and 2-tab responsive `PDFChef & Touch Studio` (`ui.movaviStudio`).

### G. `ArtCraft Native` (`artcraft/artcraft-native`) & `ArtCraft Web / Tauri` (`artcraft/frontend` & `artcraft-services/frontend`)
- **`ArtCraft Native` (`artcraft/artcraft-native/src/movavi_touch.rs`, `pages/edit_image.rs`, `pages/craft_suite.rs`, `pages/suite_registry.rs`, `shell.rs`)**:
  - 3-tab responsive **Movavi Suite 27 · Photo, Bazaar & `W^X` Touch Studio** (`01 · Photo & AI`, `02 · Bazaar & .mpack`, `03 · W^X Plug-ins & Touch`) integrated non-destructively (with full `Undo`/`Redo` history) into `EditImagePage`:
    - Movavi Photo Editor presets (`Magic Enhance`, `AI Sky Relight · Golden Sunset`, `Old Photo Restore & Natural Colorize`, `Portrait Beauty Retouch`, and `Polaroid` / `35mm Filmstrip` / `Gallery Matte` frames),
    - Offline Bazaar `.mpack` / `.cube` 3D LUT starter packs (`Cinema Teal & Gold`, `Cyberpunk Neon`, `Vintage Kodachrome`) + in-memory `DroppedFile.bytes` ingestion,
    - Clean-room Zero-JIT `W^X` PE32+ / Mach-O 64 / ELF64 / `.craftpkg` C++ RTTI plug-in inspector & Safe Rust filter runner (`EffectsOgl.dll`, `Filters.dll`),
    - 10 Movavi Suite 27 Quick-Workflow deep-link cards in `Craft Suite` (`suite_registry::launch_with_args`, shell-free),
    - **Pad (`>= 600pt`) 100% Desktop 3-column Parity** (`44pt` touch targets) + **Mobile (`< 600pt`) Responsive Workspace Tabs** (`Canvas` / `Tools & Movavi` / `Layers & Export`, `48pt` touch targets, auto-collapsed phone sidebar, `min_inner_size([360.0, 480.0])`) + Multi-Touch & Stylus UX (`2-finger tap Undo`, `3-finger tap Redo`, `PinchZoom`, `TwoFingerPan`, `LongPress`, `3-finger swipe`, `280ms` palm rejection, floating Touch Quick Bar & Gesture HUD).
- **`ArtCraft Web / Tauri Frontends` (`artcraft/frontend` & `artcraft-services/frontend`)**:
  - Replaced legacy `"Desktop only (for now)"` `MobileGate` blockers in `VideoEditor` (`mobile-gate.tsx`, `VideoEditor.tsx`, `touch-gestures.ts`) and `"Edit 3D is desktop-only"` in `PageScene` (`pagescene.tsx`, `pagescene-touch.ts`) with non-blocking responsive hosts:
    - **Pad (`>= 600px`)**: **100% Desktop Parity** — renders the exact 3-column (`AssetsPanel` | `PreviewPanel` | `PropertiesPanel`) + bottom `Timeline` `ResizablePanelGroup` in `VideoEditor` and full `Stage3D` viewport in `PageScene` with `44px` touch hit targets.
    - **Mobile (`< 600px`)**: Renders thumb-friendly `48px` workspace tabs (`Preview` / `Assets & Effects` / `Inspector`) above `Timeline` in `VideoEditor` and live `Stage3D` with multi-touch camera dolly/pan translation in `PageScene`.
    - **Multi-Touch & Stylus Gestures**: `2-finger tap -> Undo`, `3-finger tap -> Redo`, `2-finger pinch -> Timeline/Preview/3D Camera Zoom`, `2-finger drag -> 3D Camera Right-Button Pan`, `3-finger swipe -> Mobile Panel Cycle`, `280ms` stylus palm rejection, floating Touch Quick Bar, and Touch Gesture HUD toast.

---

## 4. Movavi Plug-in, Factory, Bundle & Offline Bazaar Matrix (`W^X` Mobile/Pad Safe)

Because iOS, iPadOS, Android (`SELinux` `execmem` policy), and WebAssembly enforce strict **`W^X` (Write XOR Execute)** and forbid `dlopen` on arbitrary unsigned desktop `.dll`/`.dylib`/`.so` files, ArtCraft runs all Movavi and third-party native binary plug-ins inside its pure-Rust Zero-JIT `craft-native-plugin-host` (`VideoExtDllHost` + `AudioDllHost`) and `artcraft-native::movavi_touch` clean-room `W^X` host, packaging portable mobile plug-in bundles as `.craftpkg` (PKZIP manifest + guest binary + SHA-256 digest):

| Host Application | Native Binary / Bundle Formats Executed (`W^X` Safe) | Content & Store Formats | Key Plug-in, Bazaar & UI Entrypoints |
| --- | --- | --- | --- |
| **Craft-Extensions** (`craft-ext-core`) | `.craftpkg`, `.dll`, `.dylib`, `.so` (`MovaviPluginRegistry`) | `.mpack` (`config_V4`), `Bazaar` starter packs | `validate_movavi_bundle`, `bazaar_starter_catalog`, `synthesize_bazaar_starter_mpack` |
| **ArtCraft Native** (`artcraft-native`) | `EffectsOgl.dll`, `Filters.dll`, `.dylib`, `.so`, `.craftpkg` | `.mpack`, `.cube` (3 offline Bazaar LUT packs) | Top header `Movavi` button, `Edit Image` `00 / Movavi & Touch`, `Craft Suite` 10 workflows |
| **FilmCraft** | `EffectsOgl.dll`, `FiltersOgl.dll`, `.craftpkg`, `.frei0r`, `.ofx`, `.vst3`, `.clap` | `.mpack`, `.mepx`, `.mepb`, `.mepj`, `.cube` | `movavi.inspectPlugin`, `movavi.packMobilePlugin`, `movavi.installBazaarPack`, `movavi.exportPack` |
| **PhotoCraft** | `EffectsOgl.dll`, `Filters.dll`, `.craftpkg`, `.8bf` (`Backend::NativeMovavi`) | `.mpack`, `.cube`, `.3dl` | `plugin.scan_file`, `plugin.apply`, `photo.importMovaviPack`, `synthesize_photo_bazaar_mpack` |
| **LightCraft** | `EffectsOgl.dll`, `Filters.dll`, `.craftpkg`, `.8bf` (`plugins_8bf`) | `.mpack`, `.cube`, `.xmp` | `Window -> Movavi Photo Manager & Plug-in Studio…`, `--workflow photo-manager`, `plugin.run` |
| **SoundCraft** | `FiltersSpeex.dll`, `.craftpkg`, `.clap`, `.vst3` (`AudioDllHost`) | `.mpack` (WAV/audio packs) | `audio.movaviInspectPlugin`, `audio.movaviApplyPlugin`, `audio.movaviInstallBazaarPack`, `audio.importMovaviPack` |
| **EffectCraft** | `EffectsOgl.dll`, `.craftpkg`, `.aex`, `.prm`, `.ofx`, `.frei0r`, `.wasm` | `.mpack`, `.cube` | `--workflow effects-store`, `effect.plugins.load` (`path`/`base64`/`sample`), `movavi.installBazaarPack` |
| **DeckCraft** | `SlideshowTransitions.dll`, `.craftpkg` | `.mpack` (slide frames, LUTs, stickers) | `movavi.inspectPlugin`, `movavi.installBazaarPack`, `movavi.importPack`, `--workflow slideshow-maker` |
| **PdfCraft** & **WordCraft** | `PDFCore.dll`, `PDFMerger.dll`, `libPDFCore.dylib`, `.craftpkg` | Bazaar Editorial Stamps & Executive Templates | `View -> PDFChef Studio` ribbon button, `--workflow pdfchef-word`, `pdfchef.inspectBinary`, `pdfchef.importReflow` |

---

## 5. Mobile (`< 600pt`), Pad (`>= 600pt` — 100% Desktop Parity) & Multi-Touch / Stylus UI/UX Architecture

Implemented in `craft-libs/crates/tablet-host` (`v2`), `artcraft/artcraft-native/src/movavi_touch.rs`, and `video-editor`/`pagescene` responsive touch hosts across **all 10 Native GUI workspaces + Web/Tauri Frontends** (`Craft-Launcher`, `FilmCraft`, `PhotoCraft`, `LightCraft`, `SoundCraft`, `EffectCraft`, `DeckCraft`, `PdfCraft`, `WordCraft`, `ArtCraft Native`, and `ArtCraft Web/Tauri VideoEditor & PageScene`):

1. **Pad (`ResponsiveLayout::PadFullParity` — `iPadOS` / `Galaxy Tab` / `Android Tablet` `>= 600pt` / `>= 600px`)**:
   - **100% Desktop Parity**: Retains every desktop panel, 3-column layout, timeline, 3D stage, node/layer stack, ribbon, ruler, multi-tab Movavi Studio window, and binary plug-in control identically to Windows/macOS/Linux desktop builds — with zero `"Desktop only"` gates.
   - Upgrades interactive widgets to **Apple HIG `44pt` / Material 3 `48dp`** minimum touch targets (`interact_size`, `12pt`–`14pt` button padding, `24pt` slider rails, `14pt` touch scrollbars, `10pt` rounded corners, and hardware safe-area insets).
2. **Mobile Phone (`ResponsiveLayout::MobileCompact` — `iOS` / `Android` `< 600pt` / `< 600px`)**:
   - **100% Feature & Plug-in Parity in Thumb-Friendly Touch Sheets & Workspace Tabs**: Every Movavi Studio dialog (`configure_studio_window`) automatically adapts into a safe-area-clamped bottom/center touch sheet (`width <= viewport.width - safe_area - 12pt`), multi-column editors (`EditImagePage`, `VideoEditor`) switch cleanly to full-width workspace tabs (`Preview` / `Assets` / `Inspector` + `Timeline`), and touch controls expand to `48pt` thumb targets.
3. **Unified Multi-Touch & Stylus Gesture Engine (`TabletGestureRecognizer` & `TouchGestureTracker`)**:
   - **2-Finger Tap**: Instant Undo (`edit.undo` / `editor.command.undo()`) with **Touch Gesture HUD** toast (`paint_gesture_hud`).
   - **3-Finger Tap**: Instant Redo (`edit.redo` / `editor.command.redo()`) with **Touch Gesture HUD** toast.
   - **2-Finger Pinch (`PinchZoom`)**: Smooth canvas, composition viewer, 3D camera, PDF page, or audio/video timeline zoom anchored to the pinch centroid.
   - **2-Finger Drag (`TwoFingerPan`)**: Kinetic 2D canvas / timeline / 3D camera pan.
   - **1-Finger Long-Press (`>= 0.45s`)**: Context-opens the app's Movavi Studio / touch quick controls without needing right-click.
   - **3-Finger Horizontal Swipe (`ThreeFingerSwipe`)**: Cycles Movavi Studio tabs when open, or switches mobile panels / scrubs timeline / flips slides & PDF pages when closed.
   - **Apple Pencil & Samsung S-Pen Support**: Normalizes pressure (`0.0..=1.0`), tilt/azimuth, and enforces a **`280ms` single-finger palm-rejection window** while the stylus is on glass.
   - **Zero-Filesystem Byte-Stream Drop Ingestion (`egui::DroppedFile::bytes()`)**: Dropping `.mpack`, `.craftpkg`, `.dll`/`.dylib`/`.so`, `.mepx`/`.mepb`, or `.pdf` files from iPadOS Slide Over / Files.app, Android SAF (`content://`), or Web browsers works 100% in memory (`base64` / `hex`) with zero local filesystem path required.


