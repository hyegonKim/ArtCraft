---
name: ghidra-hopper-rs
description: >-
  Rust-native reverse engineering engine (v0.4.0) combining Ghidra 12.2 PUBLIC / 12.3_DEV
  P-Code/SLEIGH decompiler (JDK 25) and REA 7.2.0 retained-evidence bridge parity with
  Hopper Disassembler 6.7.0's O(1) ByteType state machine, Mach-O/FAT64 (macOS 27 arm64e/X1)
  + ELF64 (.eh_frame/PLT) + PE64 (.pdata) + Apple Bundle (bplist00/Assets.car/AudioUnit/FxPlug4)
  loaders, BinDiff compare_procedures, 4-Mode CFG + SVG/DOT export, Linux/Windows/macOS
  headless Ghidra provider, and 44-tool Multi-Document STDIO MCP server.
---

# ghidra-hopper-rs (v0.4.0)

Use `ghidra-hopper-rs` for high-speed Zero-IPC Mach-O / FAT64 (`arm64e` & macOS 27 `X1`) / ELF64 / PE64 / Apple Bundle (`bplist00`, `Info.plist`, `Assets.car`, `AudioUnit` `.component`, `FxPlug4` `.fxplug`) analysis, 4-mode unified disassembly/CFG/pseudocode/hex inspection, SVG/DOT CFG export, Hopper 6.7.0 BinDiff procedure similarity, Linux/macOS/Windows headless Ghidra 12.2/12.3 decompilation, and REA 7.2.0 retained `ev_<sha256>` evidence parity.

## Locations

- **Repository**: `ghidra-hopper-rs/` (`C:\ct\artcraft\ghidra-hopper-rs` / `/home/antigravity/hyegonKim/ArtCraft/ghidra-hopper-rs`)
- **Main Release Binary (Mach-O/FAT64 + ELF64 + PE64 + Apple Bundle + 44-tool Multi-Doc MCP)**: `ghidra-hopper-rs/target/release/ghidra-hopper-rs` (`~/.local/bin/ghidra-hopper-rs`)
- **SDK Engine Release Binary (Full ARM64 Verifier + Linux/macOS/Windows Headless Ghidra 12.2/12.3 Provider)**: `ghidra-hopper-rs/sdk-engine/target/release/ghidra-hopper-rs`
- **Ghidra 12.2/12.3 Java Extension**: `ghidra-hopper-rs/sdk-engine/ghidra-extension/ArtCraftDecompile.java`

## CLI Usage

1. **Analyze ELF64 / Mach-O / PE64 / Apple Bundle with REA 7.2.0 `ev_<sha256>` Evidence**:
   ```bash
   ghidra-hopper-rs elf-scan /path/to/libTarget.so --json
   ghidra-hopper-rs macho-scan /path/to/TargetBinary --json
   ghidra-hopper-rs pe-scan /path/to/TargetPlugin.dll
   ghidra-hopper-rs apple-bundle /path/to/Plugin.component --json
   ghidra-hopper-rs cfg-svg /tmp/proc_cfg.svg
   ```

2. **Run Headless External Ghidra 12.2/12.3 Decompiler (`sdk-engine`, Linux x86_64/aarch64, macOS arm64, Windows x86_64 + JDK 25)**:
   ```bash
   ./ghidra-hopper-rs/sdk-engine/target/release/ghidra-hopper-rs ghidra-decompile \
     /absolute/path/to/binary 0x401126 \
     --ghidra-home /home/antigravity/.toolchain/ghidra/ghidra_12.2_PUBLIC \
     --java-home /usr/lib/jvm/java-25-openjdk-amd64
   ```

3. **Run Built-in 44-Tool Multi-Document STDIO MCP Server**:
   ```bash
   ghidra-hopper-rs mcp
   ```
   Exposes Hopper 6.7.0 multi-document tools (`list_documents`, `current_document`, `set_current_document`, `open_document`, `list_segments`, `list_procedures`, `procedure_info`, `procedure_assembly`, `procedure_pseudo_code`, `procedure_callers`, `procedure_callees`, `xrefs`, `list_strings`, `search_strings`, `set_comment`, `set_inline_comment`, `set_address_name`, `set_addresses_names`, `list_bookmarks`, `compare_procedures`, `export_cfg_svg`) and REA 7.2.0 retained-evidence tools (`inspect_native_load_image`, `inspect_native_instruction`, `resolve_native_call_targets`, `annotate_native_function`, `rea_caller_scan_page`, `inspect_elf_dependencies`, `inspect_binary_hardening`, `inspect_bundle_resources`, `inspect_analysis_view`).
