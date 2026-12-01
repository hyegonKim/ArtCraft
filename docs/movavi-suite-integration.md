# Movavi Suite 27 Integration & Creator Hub Architecture

This document summarizes the clean-room integration of **Movavi Suite 27 (`27.0.0.0`)** workflows, project/effect package formats (`.mepx` / `.mpack`), 1-click audio restoration DSP, Creator Hub UI/UX patterns, and expanded **17-format Zero-JIT C/C++ Binary Plug-in Host** across the ArtCraft Suite.

---

## 1. Movavi Suite 27 -> ArtCraft 1:1 Counterpart Matrix

| Movavi Suite 27 Product | Observed Version | Primary ArtCraft Counterpart | Companion Apps | Key Parity Capabilities & Supported Formats |
| --- | --- | --- | --- | --- |
| **Movavi Suite 27** (`MovaviSuite.exe`) | `27.0.0.0` | **Craft-Launcher** (`artcraft-launcher`) | `FilmCraft`, `PhotoCraft`, `SoundCraft`, `Craft-Anything` | Split-Category navigation, Task-First Quick Action workflow cards, `MigrateFavoritesCards` usage-based auto-favorites (`>= 3` launches), Universal File Drop / Open Router |
| **Movavi Video Editor** | `27.4` | **FilmCraft** | `EffectCraft`, `SoundCraft` | Multi-track timeline editing, `.mepx` / `.mepb` / `.mepj` import, AI motion tracking, chroma key, `.mpack` overlays/titles/LUTs, `.prm` / `.aex` / `.ofx` / `.frei0r` / `.vpydll` C/C++ plug-ins |
| **Movavi Video Converter** | `24.6` | **FilmCraft** | `SoundCraft` | SuperSpeed lossless stream-copy remuxing, batch hardware transcode queue, AI upscale, multi-track audio extraction (`.mp4`, `.mkv`, `.mov`, `.webm`, `.avi`, `.ts`, `.flac`, `.opus`) |
| **Movavi Screen Recorder** | `24.8.2` | **FilmCraft** | `PhotoCraft` | Region/window + webcam PiP capture, dual system/mic audio capture, cursor/keystroke highlights, scrolling screenshot stitching |
| **Movavi Photo Editor** | `24.0` | **PhotoCraft** | `LightCraft` | 1-click Magic Photo Enhance, old photo crease/scratch restoration, AI background & object removal, RAW develop handoff, `.8bf` / `.8bi` C++ plug-ins |
| **Movavi Slideshow Maker** | `24.0` | **FilmCraft** | `DeckCraft`, `SoundCraft` | Quick Montage Wizard, beat-synced transitions, Ken Burns pan/zoom, music duration remix (`.mepx`, `.fcproj`, `.mp4`, `.pptx`) |
| **Movavi Media Player** | `27.0` | **FilmCraft** | `SoundCraft` | Hardware-decoded 4K/8K container playback, frame-accurate scrubbing, BS.1770 loudness metering, subtitle inspection |
| **Movavi Video Capture** | `27.0` | **FilmCraft** | `SoundCraft` | UVC webcam, HDMI capture card, and VHS/DV digitization ingest with real-time 1-click denoise |
| **Movavi Effects Store** (`.mpack`) | `4.0` (`config_V4`) | **Craft-Extensions** & **Craft-Anything** | `FilmCraft`, `EffectCraft`, `PhotoCraft`, `SoundCraft` | Clean-room `Package::InApp` (`config_V4/config.json`) & ZIP `.mpack` discovery, SHA-256 verification, localized metadata, and multi-host routing |

---

## 2. Creator Hub UI/UX Patterns Adopted (`craft-launcher`)

Implemented in `craft-launcher/crates/core/src/movavi.rs` and surfaced interactively in `craft-launcher/crates/ui-egui`:

1. **Dark High-Contrast Creator Hub Palette Tokens (`MOVAVI_SUITE_27_PALETTE`)**:
   - Main canvas: `#191B23`
   - Card surface: `#222532`
   - Electric CTA accent: `#0090FF`
   - Link & active tab highlight: `#44ADFF`
   - Muted secondary copy: `#B4BAD0`
2. **Split-Category Navigation (`CreatorHubCategory`)**:
   - `All / Home`, `Video`, `Photo`, `Audio`, `Screen Capture`, `Converter`, `Favorites`, and `Effects & Plug-ins`.
3. **Task-First Quick Action Cards (`QUICK_ACTIONS`)**:
   - Launches users directly into task workflows (`--workflow <slug>`) rather than requiring manual app selection:
     - *Create Video Project* (`filmcraft --workflow new-project`)
     - *Quick Montage Wizard* (`filmcraft --workflow montage-wizard`)
     - *Convert Media (SuperSpeed)* (`filmcraft --workflow superspeed-convert`)
     - *Record Screen & Webcam* (`filmcraft --workflow screen-webcam-capture`)
     - *Scrolling Screenshot* (`photocraft --workflow scrolling-screenshot`)
     - *Magic Photo Enhance* (`photocraft --workflow magic-enhance`)
     - *Restore Old Photo* (`photocraft --workflow restore-old-photo`)
     - *Remove Audio Noise* (`soundcraft --workflow movavi-denoise`)
     - *Voice Changer & Beat Sync* (`soundcraft --workflow voice-changer-beats`)
     - *Inspect .mpack & C++ Plug-ins* (`filmcraft --workflow inspect-extensions`)
   - Every desktop binary (`filmcraft`, `photocraft`, `soundcraft`) parses `--workflow <slug>` natively on startup and opens directly into the matching Studio tab or 1-Click Enhance / Split-Wipe preset.
4. **`MigrateFavoritesCards` Usage-Based Auto-Favorites (`FavoriteUsageState`)**:
   - Tracks per-app (`Settings::launches`) and per-action (`FavoriteUsageState::action_launches`) launch counts.
   - Once an unpinned app or action card reaches `AUTO_FAVORITE_THRESHOLD` (`>= 3` launches), surfaces a non-intrusive banner (`"You use this often - pin to Favorites?"`) with 1-click **Pin to top** / **Dismiss**, alongside painter-drawn 5-point star toggles (`Glyph::StarFilled` / `Glyph::StarOutline`) on every app card and quick action card.
5. **Universal File Drop / Open Router (`route_universal_file`)**:
   - Accepts OS drag-and-drop files or manual path/extension entry and resolves primary + secondary ArtCraft hosts plus suggested Quick Actions across `.mepx` / `.mepb` / `.mepj`, `.mpack`, creative documents/media, and all 17 binary C/C++ plug-in formats.

---

## 3. Movavi `.mpack` & `Package::InApp` Interchange (`craft-extensions`)

Implemented in `craft-extensions/crates/ext-core/src/movavi.rs` (`wasm32`-compatible, zero filesystem I/O) and `craft-extensions/crates/ext-store/src/movavi.rs`:

- **Manifest Parsing (`MovaviPackageManifest`)**: Parses `config_V4/config.json` (and `config.json` / `package.json`) with strict byte caps (`256 KiB`), extracting package ID, normalized reverse-DNS `ExtensionId`, localized display titles (`en`, `de`, `ko`, `ja`, `ru`, ...), semantic version, author/vendor, and asset counts across all 8 Movavi effect categories:
  - `Titles`, `Transitions`, `Stickers`, `Callouts`, `LUTs`, `IntroOutro`, `Audio`, and `Overlays`.
- **Host Routing**: Automatically maps or infers target Craft Suite `AppId`s (`filmcraft`, `effectcraft`, `photocraft`, `soundcraft`) from explicit host declarations or asset category composition, bridging cleanly into native `craft_ext_core::manifest::Manifest` records with per-file SHA-256 digests and traversal/decompression-bomb guards.
- **Unified Discovery**: `inspect_package_bytes` (`ext-core`) and `inspect_any_archive` / `discover_movavi_packages` (`ext-store`) inspect `.mpack` bundles and unpacked `Package::InApp` directories alongside `.ccx`, `.zxp`, and native `craft-extension.json` packages.

---

## 4. SoundCraft Movavi 1-Click Audio DSP & LADSPA Binary Hosting (`soundcraft`)

Implemented in `soundcraft/crates/dsp/src/movavi.rs`, `soundcraft/crates/engine/src/cmd/movavi_audio.rs`, and `soundcraft/crates/engine/src/cmd/plugin_dll.rs`:

- **1-Click Denoise (`audio.movaviDenoise` / `MovaviDenoiseProfile`)**:
  - `Wind`: 4th-order Butterworth high-pass cascade + 190 Hz low-shelf rumble cut.
  - `Hiss`: 3.6 kHz band-split adaptive noise-floor downward expander + 6.8 kHz air shelf trim.
  - `Hum50Hz` / `Hum60Hz`: Cascaded narrow biquad peak/notch cuts across fundamental + 2nd/3rd/4th mains harmonics.
  - `RoomEcho`: Dual-envelope transient-preserving diffuse reverb tail expander + 280 Hz de-mud filter.
  - `SpeechClarity`: 80 Hz rumble high-pass, 260 Hz mud trim, 3.2 kHz presence boost, 7.5 kHz air shelf, soft gate, and gentle speech leveler.
- **Voice Changer (`audio.voiceChanger` / `VoiceChangerPreset`)**:
  - `Robot` (75 Hz ring-mod + tuned metallic comb), `Chipmunk` (`HighPitch`, +7 st WSOLA/sinc shift), `DeepVoice` (`LowPitch`, -5 st shift), `Radio` (`300..3200 Hz` band-pass + soft drive), `Telephone` (`400..2800 Hz` + nasal peak), `EchoCave` (multi-tap LP-damped cavern delay), and `Alien` (fractional-delay LFO vibrato + FM ring modulator).
- **Beat & Silence Detection (`audio.detectBeats`)**:
  - Combines multi-band onset novelty tempo/beat tracking (`BPM`, beat sample/second markers) with sub-threshold silence interval scanning for music-synced video/audio cuts.

---

## 5. Expanded 17-Format Zero-JIT C/C++ Binary Plug-in Host

Every binary plug-in executes inside ArtCraft's `#![forbid(unsafe_code)]` sandboxed `x86_64` / `AArch64` `PE32+`, `Mach-O`, and `ELF64` interpreter across Windows, macOS, Linux, iOS, Android, and WebAssembly:

| # | Extension | Format / SDK Family | Entrypoint ABI | Primary Host | Secondary Hosts |
| --- | --- | --- | --- | --- | --- |
| 1 | `.8bf` | Photoshop Filter Plug-in | `PluginMain` (`FilterRecord`) | `PhotoCraft` | `LightCraft` |
| 2 | `.8bi` | Photoshop Format / Camera Raw | `PluginMain` (`FormatRecord`) | `PhotoCraft` | `LightCraft` |
| 3 | `.prm` | Premiere Pro Video Filter / Importer | `xEffectEntry` / `xImportEntry` | `FilmCraft` | `EffectCraft` |
| 4 | `.aex` | After Effects Effect Plug-in | `EffectMain` / `EntryPointFunc` | `EffectCraft` | `FilmCraft` |
| 5 | `.aip` | Illustrator SweetPea / PICA | `PluginMain` (`SPBasicSuite`) | `VectorCraft` | — |
| 6 | `.ofx` | OpenFX Video Effect | `OfxGetPlugin` | `FilmCraft` | `EffectCraft` |
| 7 | `.frei0r` | Frei0r Video Effect | `f0r_init` / `f0r_update2` | `FilmCraft` | `EffectCraft` |
| 8 | `.vpydll` / `Avs*.dll` | VapourSynth R4 & AviSynth+ Video Filter | `VapourSynthPluginInit2` (`VSAPI` v4) / `AvisynthPluginInit3` (`IScriptEnvironment` + `IClip::GetFrame` BGRA32) | `FilmCraft` | `EffectCraft` |
| 9 | `.clap` | CLAP Audio Plug-in | `clap_entry` | `SoundCraft` | — |
| 10 | `.vst3` | Steinberg VST3 Audio Plug-in | `GetPluginFactory` | `SoundCraft` | — |
| 11 | `.ladspa` | LADSPA Audio Plug-in | `ladspa_descriptor` | `SoundCraft` | — |
| 12 | `.amio` | Audition AMIO Audio Module | `AmioEntryPoint` | `SoundCraft` | — |
| 13 | `.apln` | InDesign Architecture Plug-in | `GetPlugIn` | `DesignCraft` | — |
| 14 | `.api` | Acrobat HFT Plug-in | `PlugInMain` | `PdfCraft` | — |
| 15 | `.arx` | AutoCAD ObjectARX Plug-in | `acrxEntryPoint` | `CADCraft` | — |
| 16 | `.xll` | Excel Worksheet UDF Add-in | `xlAutoOpen` / `xlAddInManagerInfo12` | `GridCraft` | — |
| 17 | `Filters*.dll` | Movavi Native Filter / Speex Module | `Core::IFilter` / `FiltersSpeex` | `FilmCraft` | `SoundCraft`, `EffectCraft` |

---

## 6. End-to-End Pure-Rust FilmCraft Execution (`#![forbid(unsafe_code)]`)

- **Real-Time Linear-Light Movavi Video Effects (`filmcraft-project` + `filmcraft-render`)**:
  - `vertical_backdrop` (*Vertical Video Backdrop*): 2-pass separable blur, radial vignette, drop shadow, and crisp foreground fit compositing (`movavi_fx.rs`).
  - `highlight_conceal` (*Highlight & Conceal*): `Pixelate`, `Blur`, `Spotlight`, and `Outline` with animatable `Ellipse`/`Rectangle` masks.
  - `capture_overlays` (*Screen Capture Overlays*): cursor halo, click ripples, tapered `Shaped Arrow`, numbered step badges, and keystroke HUD pill.
- **Undoable Timeline & Preview Mutations (`filmcraft-engine/src/movavi_editor.rs`)**:
  - `montage.build` mixes sequence audio, detects beats, arranges `V1` clips, inserts centered transitions, trims `A1`, and creates `V2` Essential Graphics intro/outro titles in one `s.edit("Montage Wizard", ...)` step.
  - `edit.removeSilence` mixes sequence audio and ripple-slices all unlocked video/audio tracks across `KeepSegment` windows.
  - `audio.detectBeats` and `clip.detectScenes` sample live sequence audio/video and place markers or split clips undoably; `movavi.clearPreviewCache` purges rendered preview files via `PreviewStore::delete(None)`.
- **Lossless ISO-BMFF `tkhd` Rotation & H.264 `.mp4` Screen Capture Muxer**:
  - `converter.losslessRotateMp4` (`patch_mp4_tkhd_rotation_bytes`) walks `moov -> trak -> tkhd` (v0 & v1) and patches the 3×3 fixed-point rotation matrix in-place with zero re-encoding.
  - `recorder.encodeCaptureMp4` (`encode_capture_frames_h264_mp4`) burns `SCUtilCaptureOverlays`, converts RGBA8 -> BT.709 `YUV420p`, encodes H.264/AVC (`filmcraft-h264enc`), and muxes a fast-start `.mp4` (`filmcraft-isobmff`).
- **Interactive 3-Tab Movavi Suite Studio Modal (`filmcraft-ui-egui/src/movavi_ui.rs`) & SoundCraft Movavi Audio Studio (`soundcraft-ui-egui/src/dialogs/ops_windows.rs`)**:
  - `FilmCraft`: Accessible from `Sequence ▸ Movavi Quick Actions ▸ Movavi Suite Studio…` (`movavi.quick.openStudio`) or `--workflow` CLI flags with **Montage Wizard**, **SuperSpeed & Smart Fit**, and **Capture & Overlays** tabs, plus `movavi.importPack` (`.mpack` ZIP unpacking into Project Bins, Source Graphics, and `.cube` LUTs) and direct `file.open` / CLI support for `.mepx`, `.mepb`, and `.mepj`.
  - `SoundCraft`: Accessible from `Window ▸ Movavi Audio Studio` (`window.movavi_studio`) or `--workflow movavi-denoise` / `--workflow voice-changer-beats` with **1-Click Denoise** (6 profiles), **Voice Changer** (7 presets), and **Beat & Silence Sync** tabs.

---

## 7. Mac (`macOS`), iPad (`iPadOS`), and Galaxy Tab (`Android`) Zero-DLL Deployment Architecture

Windows `.dll` files and raw OS `dlopen` (`libloading`) cannot execute natively on **macOS (`aarch64-apple-darwin`)**, **iPadOS (`aarch64-apple-ios`, strict `W^X` App Store sandbox)**, or **Samsung Galaxy Tab (`aarch64-linux-android`, scoped storage)**. ArtCraft solves cross-platform deployment end-to-end with zero host `.dll` dependencies:

1. **Cross-Platform Bundle & Apple Resource Fork Loader (`craft-native-plugin-host/src/bundle.rs`, synced across all 11 workspace `native_vm` hosts)**:
   - **macOS CFBundle Directories**: Directly resolves primary Mach-O (`x86_64`, `arm64`, or Fat/Universal `0xCAFEBABE`) binaries, `Contents/Info.plist` (`CFBundleExecutable`), companion `Contents/Frameworks/*.dylib` / `*.framework`, and Apple Resource Fork **`Contents/Resources/*.rsrc` `PiPL`** descriptors across `*.plugin`, `*.bundle`, `*.vst3`, `*.clap`, `*.ofx.bundle`, `*.aex`, `*.prm`, `*.aip`, and `*.framework`.
   - **Portable `.craftpkg` / `.zip` Single-File Plugin Packages**: Packs multi-DLL Windows plugins or macOS CFBundles into deterministic Stored ZIP (`.craftpkg`) archives (`manifest.json` + primary binary + `companions/` + `resources/*.rsrc`) via `pack_craftpkg` / `to_portable_bundle_bytes` and executes them in-memory on iPad, Galaxy Tab, macOS, and WebAssembly with zero `.dll` files on disk (`unpack_craftpkg_bytes` / `prepare_plugin_input`).
   - **Automatic `.craftpkg` Project Embedding (`FilmCraft`, `EffectCraft`, `PhotoCraft`)**: Importing a multi-DLL plugin or directory bundle automatically embeds a self-contained `.craftpkg` payload inside `.fcproj` (`import_native_binary` + `pack_portable_native_plugin_if_needed`), while plugin scanners discover macOS `/Library/Audio/Plug-Ins`, `/Library/OFX/Plugins`, `/Library/Application Support/Adobe/Common/Plug-ins` and mobile `Documents/Plugins` roots.
2. **Pure-Rust `MovaviModule` Video & Audio Execution Without Windows DLLs**:
   - Projects referencing framework-bound Movavi `.dll`s (`EffectsOgl.dll`, `FiltersSpeex.dll`, `SCUtilCaptureOverlays.dll`, which depend on `Qt5Core.dll` / `opengl32.dll` on Windows) execute identically in 100% pure Safe Rust inside `VideoExtDllHost::render_filter` (`EffectFixVertVideo` 9:16 blurred backdrop, `EffectBokehBlur`, `EffectCensored` pixelate, `EffectAim` spotlight, `EffectGlitch` RGB scanline shift, `SCUtilCaptureOverlays` cursor halo) and `AudioDllHost::process_f32` (85 Hz rumble high-pass + adaptive downward noise expander + 2.8 kHz speech presence boost).
3. **Zero-`dlopen` iPadOS / Android & Cross-OS Mac VM Fallback in `SoundCraft` (`soundcraft-clap-host` & `soundcraft-vst3-host`)**:
   - `libloading`, `clap-sys`, `vst3`, and `mod ffi` are completely compiled out on `target_os = "ios"`, `target_os = "android"`, and `target_arch = "wasm32"`.
   - `VmClapPlugin` (`clap-host/src/vm_host.rs`) and `VmVst3Plugin` (`vst3-host/src/vm_host.rs`) execute CLAP and VST3 plugins (including `.craftpkg` packages and byte buffers via `instantiate_from_bytes`) through the `#![forbid(unsafe_code)]` Zero-JIT `AudioDllHost` interpreter, and serve as an automatic fallback on macOS/Windows/Linux whenever native `dlopen` rejects a cross-OS binary or `.craftpkg` archive.
4. **Tablet Touch & Stylus Host (`craft-tablet-host`) Across `FilmCraft`, `PhotoCraft`, `SoundCraft`, and `Craft-Launcher`**:
   - **Platform Ergonomics (`TouchMetrics`)**: Automatically applies Apple HIG **`44pt`** minimum touch targets on iPadOS and Material 3 **`48dp`** targets on Galaxy Tab (`AndroidTablet`), safe-area insets (`SafeAreaInsets`), and user-configurable `Touch & Stylus Density` (`Auto` / `Desktop Compact` / `Tablet Touch (44pt / 48dp)`) in `Craft-Launcher` (`Settings ▸ Appearance`) and app toggles (`tablet.toggleTouchMode`).
   - **Apple Pencil & Samsung S-Pen + Multi-Touch Gestures (`TabletGestureRecognizer`)**: Tracks pressure, tilt/altitude, hover, barrel/side-button erase, and a **280 ms palm-rejection window** while stylus contact is active, plus **2-finger quick tap -> Undo**, **3-finger quick tap -> Redo**, and 2-finger pinch-to-zoom / pan.
   - **Mobile Scoped-Storage Byte Router (`classify_mobile_payload`)**: Ingests Files.app (iPadOS) and SAF Content URI (Android) byte drops (`DroppedFile::bytes`) directly in memory without desktop filesystem paths.

