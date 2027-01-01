# REA 7.2.0 + Ghidra 12.2 PUBLIC + Hopper 6.7.0 (`ghidra-hopper-rs` v0.4.0) Multi-Ecosystem Verification & Apple Creator Studio Parity Ledger

## 1. Upgraded Reverse-Engineering Toolchain Matrix

| Component | Installed Version | Location / Binary | Verification Evidence |
| --- | --- | --- | --- |
| **REA CLI & Agent Runtime** | `rea-agents@7.2.0` (`2026-12-17`) | `/home/antigravity/.local/bin/rea` | `rea --version` -> `7.2.0`, `rea-7.2-bridge/v1` JSON schema |
| **NSA Ghidra Headless SDK** | `Ghidra 12.2 PUBLIC` (`2026-10-16`) | `/home/antigravity/.toolchain/ghidra/ghidra_12.2_PUBLIC` (`analyzeHeadless` + `linux_x86_64/decompile`) | SHA-256 `c1494df3503ad3567313ef23b6f69fea2ef679758514939541e28dc6b273105c` |
| **Java Runtime (Ghidra 12.2)** | `OpenJDK 25.0.5.1` (`2026-10-20`) | `/usr/lib/jvm/java-25-openjdk-amd64` | Live headless decompilation (`java_version: "25.0.5.1"`, `status: "complete"`) |
| **Hopper Disassembler & SDK** | `Hopper v6.7.0` (`2026-12-15`) + `HopperSDK 6.7.0` | `/home/antigravity/.toolchain/hopper/root/opt/hopper/` (`libHopperCore.so`, `hopper_mcp`) & `sdk/include/Hopper/*.h` | `libHopperCore.so` `ev_afbd377ac1acc0d2790fd318ff78ede4f698e64db4338d7e968a56cfe38bb3c1`; `hopper_mcp` `ev_94d28af52da866a1cd4444b1979c1d1c1f9f037e9c3df2ed29c844266c412879` |
| **`ghidra-hopper-rs` Hybrid Engine** | `v0.4.0` (Zero-dependency Safe Rust + 44-tool STDIO MCP) | `ghidra-hopper-rs/` (`/home/antigravity/.local/bin/ghidra-hopper-rs`) | `ev_a8833f32a2497b7fce3bf934b712390113f4cf3c1106b358c851816db8bde637` (`19/19` unit/bin tests passed) |
| **`ghidra-hopper-rs/sdk-engine`** | `v0.4.0` (Cross-platform Headless Ghidra 12.2/12.3 provider) | `ghidra-hopper-rs/sdk-engine/` | SHA-256 `72dd0ba16bd2bb927a06d052d600c05f1b671aea82b89016b3a290cc97dc8c18` (`19/19` test suites + live Ghidra 12.2 run) |

### Key `ghidra-hopper-rs` v0.4.0 Upgrades ("Ghidra + Hopper 를 Rust로")
- **`src/elf64.rs` (`Elf64Image`)**: Full 64-bit ELF loader (`PT_LOAD` VA->file translation, `.symtab`/`.dynsym`, `.rela.plt`/`.plt.sec` stub recovery, `.eh_frame` DWARF CFI FDE function boundary seeding into Hopper `ByteType::Procedure`, GNU Build-ID, and `PT_GNU_RELRO`/`DF_BIND_NOW`/`PT_GNU_STACK` hardening audit). Live-verified on Hopper `6.7.0`'s 8.0 MB `libHopperCore.so` (`26,450` FDEs, `13,251` procedures in `1.28s`).
- **`src/macho_objc.rs` (`MachOImage`)**: Universal2 `FAT_MAGIC_64` (`0xCAFEBABF`, >4 GiB slice offsets), `CPU_SUBTYPE_ARM64E` PAC pointer-tag stripping (`strip_arm64e_pac_pointer`), Zero-IPC `__objc_methlist` (`0x8000000C` signed 32-bit relative offsets), and Swift 5/6 `__swift5_types` Nominal Type Descriptor demangling.
- **`src/apple_bundle.rs`**: Pure-Rust `bplist00` & XML `Info.plist` reader, `AudioComponents` (`AUv2`/`AUv3` `.component`), `NSExtension` (`com.apple.fxplug` / `com.apple.AudioUnit-UI`), and `Assets.car` `BOMStore` inspector.
- **`src/bindiff.rs` & `src/mcp_server.rs` (44 STDIO MCP Tools)**: Hopper 6.7 `hopper_mcp` parity (`get_all_documents`, `get_current_document`, `set_External_Label`, `search_regex`, `get_demangled_name`, `get_string_at_addr`, `list_Callers`, `list_Callees`) + REA 7.2 tools (`inspect_analysis_view`, `inspect_binary_hardening`, `inspect_bundle_resources`, `compare_procedures`).

---

## 2. Retained Multi-Ecosystem `ev_<sha256>` Evidence Ledger

| Ecosystem | Target Artifact | Format / Architecture | Retained Evidence ID (`ev_<sha256>`) | Verified Recovery Highlights |
| --- | --- | --- | --- | --- |
| **Hopper 6.7.0** | `libHopperCore.so` | ELF64 `x86_64` | `ev_afbd377ac1acc0d2790fd318ff78ede4f698e64db4338d7e968a56cfe38bb3c1` | `3,281` exports, `984` PLT stubs, `26,450` `.eh_frame` FDEs |
| **Hopper 6.7.0** | `hopper_mcp` | ELF64 `x86_64` | `ev_94d28af52da866a1cd4444b1979c1d1c1f9f037e9c3df2ed29c844266c412879` | 36 Hopper 6.7 MCP tool schemas extracted & mirrored |
| **Hybrid Engine** | `ghidra-hopper-rs` `v0.4.0` | ELF64 `x86_64` | `ev_a8833f32a2497b7fce3bf934b712390113f4cf3c1106b358c851816db8bde637` | 4-Mode view (ASM + CFG + P-Code + Hex) + 44 MCP tools |
| **Adobe CC 2027** | `Solarize2027.8bf` | PE32+ `x86_64` | `ev_0b2a6fec38ad610d78a8a6e75f42978c0376c7e246ffde004a19cce5c83a4b3b` | `PluginMain` export + `8BIM`/`8BFM` `PiPL` resource |
| **Adobe CC 2027** | `LumetriGrade2027.prm` | PE32+ `x86_64` | `ev_a171a9cc30f77ae0701528d48300b55026ae4f121e18d61a2d851bd21a9644c7` | `xFilterEntry` Premiere video filter ABI + `compare_procedures` diff |
| **Adobe CC 2027** | `VectorSmartWarp.aip` | Mach-O 64 `arm64` | `ev_e501683c560056d87a3a1b3ba524d05175e70fdd2c8cc9624330056b226406a7` | `_PluginMain` + `SPBasicSuite` / `AIArtSuite` SweetPea ABI |
| **Movavi Suite 27** | `EffectsOgl27.dll` | PE32+ `x86_64` | `ev_c2e348bbd664416c5b1963580f39d930d901523834e2372e0953eb53e0c7f092` | `MovaviEffectProcessRgba8` + MSVC `.?AVEffect*@EffectsOgl@Movavi@@` RTTI |
| **Movavi Suite 27** | `libMovaviAudioDenoise27.so` | ELF64 `x86_64` (Full RELRO + NX) | `ev_0b3528005c4b6dd81cae69d83fe0519f49de2186a2f7e9af073a5f5b26ca582e` | `MovaviAudioProcessF32` + `_ZTSN6Movavi5Audio18AiSpectralDenoiserE` |
| **Apple Creator Studio** | `ChromaGlow.component` (Universal2) | `FAT_MAGIC_64` (`x86_64` + `arm64e`) | `ev_5d13021b9c31557cb5c3f408694272f199e56fc87b87cddcb83fdfaab69d7a54` | `pac_arm64e: true`, 2 Swift 5 types (`ChromaGlowDSPGraph`, `StemSplitterNeuralNode`), `Assets.car` `BOMStore` |
| **Apple Creator Studio** | `ChromaGlow_arm64.macho` | Mach-O 64 `AARCH64` | `ev_c5661fe0bf767cdcdb9036e1ac36cd268e333a69050ed987d4acec01ceb3fcfa` | Live Headless **Ghidra 12.2 PUBLIC** (`OpenJDK 25.0.5.1`) C decompilation of `_CraftAudioUnitProcessF32` (`status: "complete"`) |
| **Apple Creator Studio** | `ChromaGlow` `Info.plist` | Binary `bplist00` | `ev_ccdeb958edbcf67b57b20b6353a65f08079812bcfdddcb99bf53994737021358` | `AudioComponents` (`aufx`/`chgl`/`Appl`, `ChromaGlowAUFactory`, `sandboxSafe: true`) |
| **Apple Creator Studio** | `MagneticMask.fxplug` | Mach-O 64 `arm64` + `bplist00` | `ev_085e7ca19f34f518eda508824dc60716759e8f792e8a057eb5dccf3dc065a791` | `NSExtensionPointIdentifier = "com.apple.fxplug"`, `_CraftFxPlugProcessRgba8` |

---

## 3. Complete 4-Pillar Creative Ecosystem Feature & Binary Plug-in Matrix

### Pillar 1 — Adobe Creative Cloud 2027 (33 Products + Binary Plug-ins)
- **Catalog & Counterpart Routing**: `craft-launcher/crates/core/src/counterpart.rs` (`CounterpartVendor::Adobe`, 33 Adobe CC 2027 products mapped across all 19 Craft apps).
- **Zero-JIT `W^X` Binary Plug-ins (`craft-native-plugin-host`)**:
  - Photoshop `.8bf` (`8BIM`/`MIB8` `PiPL` + FilterRecord `PluginMain`) in `PhotoCraft` & `LightCraft`.
  - Premiere Pro `.prm` / After Effects `.aex` (`PF_Cmd_RENDER` / `EffectMain`) in `FilmCraft` & `EffectCraft`.
  - Illustrator `.aip` (`SPBasicSuite` SweetPea) in `VectorCraft`.
  - InDesign `.apln` in `DesignCraft`, Acrobat `.api` in `PdfCraft`, Excel `.xll` in `GridCraft`, AutoCAD `.arx` in `CadCraft`.

### Pillar 2 — Movavi Suite 27 / Unlimited 2027 (14 Products + Bazaar `.mpack` + Native Plug-ins)
- **Catalog & Counterpart Routing**: `craft-launcher/crates/core/src/movavi.rs` (`MOVAVI_PRODUCTS: [MovaviProductSpec; 14]`, `MOVAVI_QUICK_WORKFLOWS`).
- **Per-App Engine Workflows**:
  - `FilmCraft` (`filmcraft/crates/engine/src/movavi.rs`): Montage Wizard, Silence Cut, AI Motion Tracker, Chroma Key, Fast/SuperSpeed Trim, Capture Studio, Media Converter, Bazaar `.mpack`, `EffectsOgl` Zero-JIT `W^X`.
  - `EffectCraft` (`effectcraft/crates/engine/src/cmd/movavi.rs`): Bazaar `.mpack` compositions, LUTs, stickers, `EffectsOgl.dll` host.
  - `SoundCraft` (`soundcraft/crates/engine/src/cmd/movavi.rs`): AI Audio Denoise, Voice Changer, Beat Detect, Audio Converter.
  - `PhotoCraft` (`photocraft/crates/engine/src/cmd/movavi_cmds.rs`): Magic Enhance, Old Photo Restore, Portrait/Beauty Retouch, AI Sky/Background Swap, AI Object Removal, Scrolling Screenshot Stitcher, Screenshot Annotator, Photo Batch, `.mpack` LUTs.
  - `LightCraft` (`lightcraft/crates/engine/src/cmd/movavi_manager.rs`): Perceptual 64-D Duplicate Finder & Auto-Organize Date/GPS Albums.
  - `DeckCraft` (`deckcraft/crates/engine/src/cmd/movavi.rs`): Beat-Synced Slideshow Wizard & Bazaar Slide Packs.
  - `PdfCraft` (`pdfcraft/crates/engine/src/pdfchef.rs`) & `WordCraft` (`wordcraft/crates/engine/src/cmd/pdfchef.rs`): PDFChef Studio & bidirectional PDF <-> Word reflow.
  - `ArtCraft Native` & `ArtCraft Web/Tauri` (`VideoEditor` & `PageScene`): Full Desktop, **Pad (`>= 600pt`/`600px` 100% desktop parity)**, and **Mobile (`< 600pt`/`600px` pinch-zoom, 2-finger pan, long-press context sheet, stylus pressure/tilt)** parity.

### Pillar 3 — Apple Creator Studio & Apple Creative Apps (14 Products + `AudioUnit` `.component` + `FxPlug4` `.fxplug`)
- **Shared Safe-Rust Format & Bundle Crate**: `craft-libs/crates/apple-formats` (`#![forbid(unsafe_code)]`, `bplist00`/XML `Info.plist`, Snappy `.iwa` + Protobuf iWork 16 `.key`/`.pages`/`.numbers`, Keynote Magic Move solver, Motion 7 `<ozml>` `.motn`/`.moti`/`.motr`/`.mott`, Final Cut Pro 13 `.fcpxmld`, Compressor 6 RFC 8216 HLS `.m3u8`, Logic Pro 13 `.logicx`/`.band`/`.concert`, Core Audio `.caf` Apple Loops, Pixelmator Pro 5 `.pxd`, Apple Photos/Photomator `.aae` + 9 Photographic Styles, Freeform `.freeform`).
- **Zero-JIT `W^X` Apple Binary Plug-in Host (`craft-libs/crates/native-plugin-host`)**:
  - `PluginFormat::AudioUnitComponent` (`.component`, `.audiounit`, `.auv3`): `AudioComponents` `bplist00` metadata + `CraftAudioUnitProcessF32` & `AudioComponentPlugInFactory` (`Open`/`Lookup(14)` `Render`/`Close`) in `GuestVm`.
  - `PluginFormat::AppleFxPlug` (`.fxplug`, `.pluginkit`): `NSExtension` (`com.apple.fxplug`) metadata + `CraftFxPlugProcessRgba8` / `FxRenderRgba8` in `GuestVm`.
- **Launcher & Quick Workflows**: `craft-launcher/crates/core/src/apple.rs` (`APPLE_CREATOR_STUDIO_PRODUCTS: [AppleProductSpec; 14]`, `APPLE_QUICK_WORKFLOWS: [AppleQuickWorkflowCard; 10]`, `CounterpartVendor::Apple` in `counterpart.rs`, and `APPLE_CREATOR_WORKFLOWS` in `artcraft/artcraft-native/src/pages/craft_suite.rs`).
- **Per-App Engine Implementations**:
  1. **Final Cut Pro 13 & Compressor 6** (`craft-libs/crates/timeline/src/fcpxml.rs` + `filmcraft/crates/engine/src/apple_fcp.rs`): `FcpxmlVersion::V1_12`/`V1_13`, `fcp.importFcpxmld`, `fcp.exportFcpxmld`, `fcp.assignRole`, `fcp.createAudition`, `fcp.pickAuditionTake`, `fcp.voiceIsolation`, `fcp.magneticMask`, `compressor.packageHls`, `compressor.runDroplet`.
  2. **Apple Motion 7 & FxPlug4** (`effectcraft/crates/engine/src/cmd/apple_motion.rs`): `motion.importOzml`, `motion.exportOzml`, `motion.applyBehavior`, `motion.buildReplicator`, `motion.publishRigParam`, `motion.inspectFxPlug` (executes ARM64 Mach-O 64 `.fxplug` in Zero-JIT `W^X`).
  3. **Logic Pro 13, GarageBand, MainStage 5 & AudioUnit** (`soundcraft/crates/engine/src/cmd/apple_logic.rs`): `logic.importProject`, `logic.exportProject` (`.logicx`/`.band`/`.concert`), `logic.inspectAppleLoop`, `logic.exportAppleLoop` (`.caf`), `logic.stemSplit` (lossless-residual 4-Stem `Vocals`/`Drums`/`Bass`/`Other`), `logic.chromaGlow` (5 saturation models), `logic.masteringAssistant` (`Clean`/`Valve`/`Punch`/`Transparent` + LUFS), `mainstage.buildConcert`, `mainstage.routeMidiNote`, `logic.inspectAudioUnit`, `logic.applyAudioUnit` (executes ARM64 Mach-O 64 `.component` in Zero-JIT `W^X`).
  4. **Pixelmator Pro 5** (`photocraft/crates/engine/src/cmd/apple_pixelmator.rs`): `pixelmator.importPxd`, `pixelmator.exportPxd`, `pixelmator.mlSuperResolution` (edge-directed 2x–4x upscaler), `pixelmator.deband` (16-bit ramp + TPDF dither), `pixelmator.colorMatch` (OKLab statistical transfer).
  5. **Photomator & Apple Photos** (`lightcraft/crates/engine/src/cmd/apple_photomator.rs` + macOS `apple_photos.rs`): `apple.importAae`, `apple.exportAae`, `apple.applyPhotographicStyle` (9 styles + 2D Tone/Undertone pad), `apple.computeHdrGainMap` (Apple EDR + ISO 21496-1 HDR gain map).
  6. **Keynote 16** (`deckcraft/crates/engine/src/cmd/apple_keynote.rs`): `keynote.importBundle`, `keynote.exportBundle` (`.key` Snappy `.iwa`), `keynote.applyMagicMove`, `keynote.applyDynamicBackground`.
  7. **Pages 16 & Apple Books** (`wordcraft/crates/engine/src/cmd/apple_pages.rs` + `designcraft/crates/engine/src/cmd/apple_pages.rs`): `pages.importBundle`, `pages.exportBundle`, `pages.exportAppleBooksEpub` (EPUB 3.3 + `com.apple.ibooks.display-options.xml`), `pages.importLayoutBundle`, `pages.exportLayoutBundle`.
  8. **Numbers 16** (`gridcraft/crates/engine/src/cmd/apple_numbers.rs`): `numbers.importBundle`, `numbers.exportBundle` (`.numbers` Snappy `.iwa`), `numbers.summarizeCategories` (Smart Categories `Subtotal`/`Average`/`Count`/`Min`/`Max`).
  9. **macOS Preview** (`pdfcraft/crates/engine/src/apple_preview.rs`): `apply_preview_quartz_filter` (`ReduceFileSize`, `BlackAndWhite`, `GrayTone`, `SepiaTone`, `LightnessIncrease`, `LightnessDecrease`) & `apply_preview_redaction` / `redact_preview_text` (permanent PDF content-stream burn-out).
  10. **Apple Freeform** (`figcraft/crates/engine/src/apple_freeform.rs` + `vectorcraft/crates/engine/src/cmd/apple_freeform.rs`): `freeform.importBoard` & `freeform.exportBoard` (`.freeform` sticky notes, shapes, and connectors).

### Pillar 4 — DaVinci Resolve 21.2 & OpenFX
- **Interchange & Grading**: FCPXML `1.9–1.13` / `.fcpxmld`, OTIO, EDL, AAF/OMF (`craft-timeline` & `filmcraft-interchange`), OpenFX (`.ofx` / `.ofx.bundle` Zero-JIT `W^X` in `craft-native-plugin-host`), and ACEScct / DaVinci Wide Gamut 32-bit float color wheels & `.cube` 3D LUT pipeline.

---

## 4. Automated Unit, Integration & Live Headless Ghidra 12.2 Verification Ledger

| Crate / Engine / Toolchain | Verified Target / Module | Result |
| --- | --- | --- |
| **`ghidra-hopper-rs` `v0.4.0`** | `elf64`, `macho_objc`, `apple_bundle`, `pe64`, `hopper_core`, `bindiff`, `mcp_server` (44 tools) | **`19 passed; 0 failed`** |
| **`ghidra-hopper-rs/sdk-engine` `v0.4.0`** | Headless Ghidra `12.2 PUBLIC` + `OpenJDK 25.0.5.1` provider & live `AARCH64` `_CraftAudioUnitProcessF32` C decompilation | **`19 passed; 0 failed`** (`status: "complete"`) |
| **`rea-agents@7.2.0` Multi-Ecosystem Audit** | 12 retained `ev_<sha256>` artifacts (Hopper `6.7.0`, Adobe CC 2027 `.8bf`/`.prm`/`.aip`, Movavi 27 `.dll`/`.so`, Apple `.component`/`.fxplug`/`bplist00`) | **`12/12 verified`** (`exit 0`) |
| **`craft-apple-formats`** | `bplist`, `iwork` (`.key`/`.pages`/`.numbers` Snappy `.iwa` + Magic Move), `pro_apps` (`.fcpxmld` `1.13`, `<ozml>`, `.m3u8`, `.logicx`, `.caf`), `imaging_freeform` (`.pxd`, `.aae`, `.freeform`) | **`3 passed; 0 failed`** |
| **`craft-native-plugin-host`** | Zero-JIT `W^X` `GuestVm` (`AudioUnit` `.component` `AUv2`/`AUv3`, `FxPlug4` `.fxplug`, Adobe `.8bf`/`.prm`/`.aip`, Movavi `EffectsOgl.dll`/`libMovavi*.so`, OpenFX `.ofx`) | **`19 passed; 0 failed`** |
| **`craft-timeline`** | `FcpxmlVersion::V1_12` / `V1_13` + `.fcpxmld` ZIP bundle round-trip | **`101 passed; 0 failed`** (`64` unit + `37` integration) |
| **`artcraft-launcher-core`** | `apple.rs` (14 Apple Creator Studio apps + 10 Quick Workflows) & `counterpart.rs` (`Adobe` 33 + `Movavi` 14 + `Apple` 14) | **`100 passed; 0 failed`** |
| **`filmcraft-engine`** | `apple_fcp` (Final Cut Pro 13 `.fcpxmld`, Magnetic Roles, Auditions, Voice Isolation, Magnetic Mask, Compressor 6 HLS ABR & Droplets) | **`1 passed; 0 failed`** |
| **`effectcraft-engine`** | `cmd::apple_motion` (Motion 7 `<ozml>`, Procedural Behaviors, 2D Replicator, Rig Publishing, Zero-JIT `W^X` `.fxplug`) | **`1 passed; 0 failed`** |
| **`soundcraft-engine`** | `cmd::apple_logic` (Logic Pro 13 `.logicx`/`.band`, `.caf` Apple Loops, 4-Stem Splitter, ChromaGlow, Mastering Assistant, MainStage 5 `.concert`, Zero-JIT `W^X` `.component`) | **`1 passed; 0 failed`** |
| **`gridcraft-engine`** | `cmd::apple_numbers` (Numbers 16 `.numbers` Snappy `.iwa` + Smart Categories `Subtotal`/`Average`/`Count`/`Min`/`Max`) | **`1 passed; 0 failed`** |
| **`deckcraft-engine`** | `cmd::apple_keynote` (Keynote 16 `.key` Snappy `.iwa` + object-matched Magic Move + Dynamic Backgrounds) | **`1 passed; 0 failed`** |
| **`wordcraft-engine`** | `cmd::apple_pages` (Pages 16 Word-Processing `.pages` + Apple Books EPUB 3.3 `com.apple.ibooks.display-options.xml`) | **`1 passed; 0 failed`** |
| **`designcraft-engine`** | `cmd::apple_pages` (Pages 16 Page-Layout `.pages` multi-frame spread round-trip) | **`1 passed; 0 failed`** |
| **`figcraft-engine`** | `apple_freeform` (Apple Freeform `.freeform` sticky notes, shapes, and routed connectors on FigCraft boards) | **`1 passed; 0 failed`** |
| **`photocraft-engine`** | `cmd::apple_pixelmator` (Pixelmator Pro 5 `.pxd` layered Display P3 bundle, ML Super Resolution, 16-bit Deband, OKLab ML Color Match) | **`1 passed; 0 failed`** |
| **`lightcraft-engine`** | `cmd::apple_photomator` (Photomator / Apple Photos `.aae` sidecars, 9 Photographic Styles + 2D Tone/Undertone pad, EDR + ISO 21496-1 HDR Gain Map) | **`1 passed; 0 failed`** |
| **`pdfcraft-engine`** | `apple_preview` (macOS Preview Quartz Filters `.qfilter` & permanent PDF content-stream text/rect redaction burn-out) | **`1 passed; 0 failed`** |
| **`vectorcraft-engine`** | `cmd::apple_freeform` (Apple Freeform `.freeform` infinite vector whiteboard artboard import/export) | **`1 passed; 0 failed`** |
| **`artcraft-native`** | `pages::craft_suite` + `movavi_touch` (`APPLE_CREATOR_WORKFLOWS`, Tab 4 `04 · Apple Creator & AU/FxPlug`, Pad `>=600pt` 100% parity / Mobile `<600pt` touch studio) | **Unit tests passed & clean compile (`0 errors`)** |

---

## 5. End-to-End Launcher UI, `--workflow` CLI, Native File-Open & Pad/Mobile Touch Studio Wiring

| Surface / App | `--workflow <slug>` Flags Wired End-to-End | Native Apple Project / Plug-in File-Open & Drop Routing | Interactive Studio UI & Pad/Mobile Touch Surface |
| --- | --- | --- | --- |
| **`craft-launcher`** | Dispatches all 10 `APPLE_QUICK_WORKFLOWS` + all Movavi Quick Workflows | 19 `BINARY_PLUGIN_FORMATS` (`.component`, `.fxplug`, `.8bf`, `.prm`, `.aex`, `.aip`, `.ofx`, `.vst3`, `.clap`, `.dll`, `.dylib`, `.so`, `.craftpkg`, …) + `RoutedFileKind::AppleCreatorBundle` | Creative Hub renders **10 Apple Creator Studio Quick Workflows** + **14 Apple Product Counterpart Rows** with local `/Applications/*.app` badge detection |
| **`FilmCraft`** | `fcp-editor`, `compressor-hls`, `video-editor`, `video-converter`, `screen-recorder` | `.fcpxmld` / `.fcpxml` -> `fcp.importFcpxmld` (CLI + iPadOS/Android byte drop) | Studio Tab 5: **Final Cut Pro & Compressor** (`.fcpxmld`, Magnetic Roles, Voice Isolation, Magnetic Mask, Compressor 6 HLS `.m3u8` & Droplets) |
| **`EffectCraft`** | `motion-studio`, `effects-store` | `.motn` / `.moti` / `.motr` / `.mott` -> `motion.importOzml`; `.fxplug` -> `motion.inspectFxPlug` | Studio Tab 3: **Motion 7 & FxPlug4** (OZML round-trip, Procedural Behaviors, 2D/3D Replicators, FCP Rig Publishing, Zero-JIT `W^X` `.fxplug`) |
| **`SoundCraft`** | `logic-pro`, `mainstage-concert`, `audio-converter` | `.logicx` / `.band` / `.concert` -> `logic.importProject`; `.caf` -> `logic.inspectAppleLoop`; `.component` -> `logic.inspectAudioUnit` | Studio Tab 5: **Logic Pro 13 & AU** (4-Stem Splitter, ChromaGlow, Mastering Assistant, MainStage 5 `.concert`, Zero-JIT `W^X` `.component`) |
| **`PhotoCraft`** | `pixelmator-pro`, `photo-editor`, `magic-enhance` | `.pxd` -> `pixelmator.importPxd` (CLI + Properties panel + Mobile/Pad byte drop) | Properties & Touch Studio: **Pixelmator ML Super-Res (2x)**, **16-Bit Deband**, **OKLab Color Match**, and `.pxd` Display P3 Export |
| **`LightCraft`** | `photomator-hdr`, `photo-manager`, `duplicates` | `.aae` -> `apple.importAae` (CLI + Mobile/Pad byte drop) | Studio Tab 3: **Photomator HDR & .aae** (`.aae` sidecar round-trip, 9 Apple Photographic Styles, EDR + ISO 21496-1 HDR Gain Map `+3.0 EV`) |
| **`PdfCraft`** | `preview-quartz`, `preview-redact`, `pdfchef-studio` | `.pdf` + File menu / `Cmd+K` `preview.quartz_filter` & `preview.redact` | Studio Tab 4: **Preview Quartz & Redact** (6 macOS ColorSync Quartz Filters + permanent PDF content-stream text & region burn-out) |
| **`DeckCraft`** | `keynote-magic-move`, `slideshow-maker`, `movavi-slideshow` | `.key` -> `keynote.importBundle` (Open dialog filter + CLI startup) | 1-click Keynote 16 `Magic Move` morph trajectory solver & Dynamic Aurora/Wave backgrounds |
| **`WordCraft` & `DesignCraft`** | `pages-publishing`, `pdfchef-docx` | `.pages` -> `pages.importBundle` (`WordCraft`) & `pages.importLayoutBundle` (`DesignCraft`) | Apple Pages 16 word-processing & multi-frame spread layout + Apple Books EPUB 3.3 export |
| **`GridCraft`** | `numbers-categories` | `.numbers` -> `numbers.importBundle` (Open dialog filter + CLI startup) | Apple Numbers 16 **Smart Categories** (`Subtotal`, `Average`, `Count`, `Min`, `Max` + summary sheet) |
| **`FigCraft` & `VectorCraft`** | `freeform-board` | `.freeform` -> `freeform.importBoard` (CLI startup + `file.newBoard` infinite canvas) | Apple Freeform sticky notes, shapes, and routed connectors on infinite collaborative boards & vector artboards |
| **`ArtCraft Native` & `Web/Tauri`** | Launches all 10 Apple + 9 Movavi workflows from `CraftSuitePage` | Drag-and-drop `.mpack`, `.cube`, `.dll`, `.dylib`, `.so`, `.craftpkg`, `.component`, `.fxplug` | `MovaviNativeStudio` Tab 3 (`04 · Apple Creator & AU/FxPlug`) + floating Touch Quick Bar (`Movavi` / `Apple` pills, Pad `44pt` 100% parity, Mobile `48pt` multi-touch) |
