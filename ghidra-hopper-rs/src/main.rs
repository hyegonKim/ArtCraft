use ghidra_hopper_rs::apple_bundle::inspect_apple_bundle;
use ghidra_hopper_rs::elf64::Elf64Image;
use ghidra_hopper_rs::ghidra_port::{GhidraJumpTable, GhidraProgram, HopperHybridObjcAnalyzerRs};
use ghidra_hopper_rs::macho_objc::MachOImage;
use ghidra_hopper_rs::mcp_server::{self, escape_json};
use ghidra_hopper_rs::pe_x64::Pe64Image;
use ghidra_hopper_rs::segment::{OperandFormat, OperandFormatKind, Segment, Tag};
use std::env;
use std::fs;
use std::path::Path;
use std::time::Instant;

/// Builds a synthetic ARM64 `GhidraProgram` containing:
/// - ADRP + ADD loading an ASCII string (`"Hopper+Ghidra Rust Engine"`)
/// - MOVZ setting an argument
/// - `BL` to an Objective-C selector stub (`objc_msgSend$initWithUTF8String:`)
/// - `CBZ` conditional branch
/// - `BR` indirect jump resolved via `GhidraJumpTable` (`DecompilerSwitchAnalysisCmd` port)
/// - `RET`
fn build_demo_ghidra_program() -> (GhidraProgram, Vec<GhidraJumpTable>) {
    let base: u64 = 0x100000000;
    let mut bytes = vec![0u8; 0x200];

    let msg = b"Hopper+Ghidra Rust Engine\0";
    bytes[0x100..0x100 + msg.len()].copy_from_slice(msg);

    let words: [u32; 7] = [
        0x90000002, // 0x100000000: adrp x2, 0x100000000
        0x91040042, // 0x100000004: add  x2, x2, #0x100 ("Hopper+Ghidra Rust Engine")
        0x52800541, // 0x100000008: mov  w1, #0x2a (42)
        0x94000020, // 0x10000000c: bl   0x10000008c (objc_msgSend$initWithUTF8String:)
        0xb4000060, // 0x100000010: cbz  x0, 0x10000001c
        0xd61f0060, // 0x100000014: br   x3 (Switch jump table!)
        0xd65f03c0, // 0x100000018: ret
    ];
    for (i, w) in words.iter().enumerate() {
        bytes[i * 4..(i + 1) * 4].copy_from_slice(&w.to_le_bytes());
    }
    let epilogue: [u32; 2] = [
        0x52800000, // 0x10000001c: mov w0, #0x0
        0xd65f03c0, // 0x100000020: ret
    ];
    for (i, w) in epilogue.iter().enumerate() {
        let off = 0x1c + i * 4;
        bytes[off..off + 4].copy_from_slice(&w.to_le_bytes());
    }

    let mut seg = Segment::new("__TEXT", base, 0, bytes);
    seg.scan_ascii_strings(4);

    seg.operand_formats.insert(
        (base + 8, 1),
        OperandFormat {
            base: OperandFormatKind::Decimal,
            ..Default::default()
        },
    );

    let mut prog = GhidraProgram::new("HopperHybridDemo", seg);
    prog.objc_stub_selectors
        .insert(base + 0x8c, "initWithUTF8String:".to_string());

    let jump_table = GhidraJumpTable::new(base + 0x14, vec![base + 0x18, base + 0x1c]);
    (prog, vec![jump_table])
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("demo");

    if mode == "mcp" {
        let summary = r#"{"engine":"ghidra-hopper-rs","version":"0.4.0","status":"ready","ghidra_version":"12.2 PUBLIC / 12.3_DEV","hopper_version":"6.7.0","rea_version":"7.2.0","ported_analyzers":["ObjcMessageAnalyzer","DecompilerSwitchAnalysisCmd","HopperHybridObjcAnalyzer","ReaGhidraBridge","Elf64EhFrameAnalyzer","AppleBundlePlistCarInspector","HopperBinDiff"]}"#;
        let _ = mcp_server::run_stdio_mcp_loop(summary);
        return;
    }

    if mode == "elf-scan" {
        let Some(target_path) = args.get(2) else {
            eprintln!("Usage: ghidra-hopper-rs elf-scan <elf64-binary-path> [--json]");
            std::process::exit(1);
        };
        let as_json = args.iter().any(|a| a == "--json");
        let t0 = Instant::now();
        match fs::read(target_path) {
            Ok(raw_file) => match Elf64Image::parse(&raw_file) {
                Ok(elf) => {
                    let prog = GhidraProgram::from_elf_image(target_path, &elf);
                    if as_json {
                        let libs: Vec<String> =
                            elf.needed_libs.iter().map(|s| escape_json(s)).collect();
                        let exps: Vec<String> = elf
                            .exported_symbols
                            .iter()
                            .take(32)
                            .map(|(a, n)| {
                                format!(r#"{{"address":"0x{:x}","name":{}}}"#, a, escape_json(n))
                            })
                            .collect();
                        println!(
                            r#"{{"schema":"rea-7.2-bridge/v1","evidence_id":{},"target":{},"format":"ELF64","architecture":{},"entry_point":"0x{:x}","gnu_build_id":{},"soname":{},"needed_libs":[{}],"sections":{},"segments":{},"exported_symbols":{},"imported_symbols":{},"plt_stubs":{},"eh_frame_functions":{},"procedures_marked":{},"hardening":{{"pie":{},"nx_stack":{},"relro":{},"stack_canary":{},"fortify_source":{},"rpath_or_runpath":{}}},"sample_exports":[{}]}}"#,
                            escape_json(&elf.evidence_id),
                            escape_json(target_path),
                            escape_json(elf.arch_name),
                            elf.entry_point,
                            elf.gnu_build_id
                                .as_deref()
                                .map(escape_json)
                                .unwrap_or_else(|| "null".into()),
                            elf.soname
                                .as_deref()
                                .map(escape_json)
                                .unwrap_or_else(|| "null".into()),
                            libs.join(","),
                            elf.sections.len(),
                            prog.segments.len(),
                            elf.exported_symbols.len(),
                            elf.imported_symbols.len(),
                            elf.plt_stubs.len(),
                            elf.eh_frame_functions.len(),
                            elf.procedures_marked,
                            elf.hardening.pie,
                            elf.hardening.nx_stack,
                            escape_json(elf.hardening.relro.as_str()),
                            elf.hardening.stack_canary,
                            elf.hardening.fortify_source,
                            elf.hardening.rpath_or_runpath_present,
                            exps.join(",")
                        );
                    } else {
                        println!("=== ghidra-hopper-rs v0.4.0 ELF64 Analysis: `{target_path}` ===");
                        print_elf_summary(&elf, &prog);
                        println!("    - Elapsed          : {:.3?}", t0.elapsed());
                    }
                }
                Err(e) => {
                    eprintln!("ELF64 parse error: {e}");
                    std::process::exit(1);
                }
            },
            Err(e) => {
                eprintln!("File read error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if mode == "macho-scan" {
        let Some(target_path) = args.get(2) else {
            eprintln!("Usage: ghidra-hopper-rs macho-scan <macho-binary-path> [--json]");
            std::process::exit(1);
        };
        let as_json = args.iter().any(|a| a == "--json");
        match fs::read(target_path) {
            Ok(raw_file) => match MachOImage::parse(&raw_file) {
                Ok(img) => {
                    let prog = GhidraProgram::from_macho_image(target_path, &img);
                    if as_json {
                        let dylibs: Vec<String> = img
                            .dependent_dylibs
                            .iter()
                            .map(|d| escape_json(d))
                            .collect();
                        println!(
                            r#"{{"schema":"rea-7.2-bridge/v1","evidence_id":{},"target":{},"format":"Mach-O 64","is_universal":{},"is_fat64":{},"selected_arch":{},"selected_subtype":{},"segments":{},"objc_classes":{},"objc_stubs":{},"swift_nominal_types":{},"dependent_dylibs":[{}],"hardening":{{"pie":{},"no_heap_exec":{},"code_signature":{},"pac_arm64e":{}}}}}"#,
                            escape_json(&img.evidence_id),
                            escape_json(target_path),
                            img.is_universal,
                            img.is_fat64,
                            escape_json(img.selected_arch),
                            escape_json(img.selected_subtype),
                            prog.segments.len(),
                            img.objc.class_names.len(),
                            prog.objc_stub_selectors.len(),
                            img.objc.swift_nominal_types.len(),
                            dylibs.join(","),
                            img.hardening.pie,
                            img.hardening.no_heap_execution,
                            img.hardening.has_code_signature,
                            img.hardening.pac_arm64e
                        );
                    } else {
                        println!(
                            "=== ghidra-hopper-rs v0.4.0 Mach-O Analysis: `{target_path}` ===\n\
                             - Evidence ID : {}\n\
                             - Subtype     : {} (Universal={}, FAT64={}, Slices={})\n\
                             - Segments    : {}\n\
                             - ObjC Classes: {:?}\n\
                             - Swift Types : {:?}\n\
                             - Dylibs      : {:?}",
                            img.evidence_id,
                            img.selected_subtype,
                            img.is_universal,
                            img.is_fat64,
                            img.slices.len(),
                            prog.segments.len(),
                            img.objc.class_names,
                            img.objc.swift_nominal_types,
                            img.dependent_dylibs
                        );
                    }
                }
                Err(e) => {
                    eprintln!("Mach-O parse error: {e}");
                    std::process::exit(1);
                }
            },
            Err(e) => {
                eprintln!("File read error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if mode == "apple-bundle" {
        let Some(target_path) = args.get(2) else {
            eprintln!("Usage: ghidra-hopper-rs apple-bundle <bundle-or-plist-path> [--json]");
            std::process::exit(1);
        };
        let as_json = args.iter().any(|a| a == "--json");
        match inspect_apple_bundle(Path::new(target_path)) {
            Ok(b) => {
                if as_json {
                    let aus: Vec<String> = b
                        .audio_units
                        .iter()
                        .map(|au| {
                            format!(
                                r#"{{"type":{},"subtype":{},"manufacturer":{},"name":{},"factory":{},"sandbox_safe":{}}}"#,
                                escape_json(&au.component_type),
                                escape_json(&au.component_subtype),
                                escape_json(&au.manufacturer),
                                escape_json(&au.name),
                                au.factory_function
                                    .as_deref()
                                    .map(escape_json)
                                    .unwrap_or_else(|| "null".into()),
                                au.sandbox_safe
                            )
                        })
                        .collect();
                    println!(
                        r#"{{"schema":"rea-7.2-bridge/v1","evidence_id":{},"plist_format":{},"bundle_id":{},"bundle_name":{},"bundle_version":{},"executable":{},"audio_units":[{}],"pluginkit_extension":{},"has_assets_car":{}}}"#,
                        escape_json(&b.evidence_id),
                        escape_json(b.plist_format),
                        b.bundle_identifier
                            .as_deref()
                            .map(escape_json)
                            .unwrap_or_else(|| "null".into()),
                        b.bundle_name
                            .as_deref()
                            .map(escape_json)
                            .unwrap_or_else(|| "null".into()),
                        b.bundle_version
                            .as_deref()
                            .map(escape_json)
                            .unwrap_or_else(|| "null".into()),
                        b.executable_name
                            .as_deref()
                            .map(escape_json)
                            .unwrap_or_else(|| "null".into()),
                        aus.join(","),
                        b.pluginkit
                            .as_ref()
                            .map(|p| escape_json(&p.extension_point_identifier))
                            .unwrap_or_else(|| "null".into()),
                        b.assets_car.is_some()
                    );
                } else {
                    println!(
                        "=== ghidra-hopper-rs v0.4.0 Apple Bundle Analysis: `{}` ===\n\
                         - Evidence ID : {}\n\
                         - Plist Format: {}\n\
                         - Bundle ID   : {:?}\n\
                         - Name / Ver  : {:?} ({:?})\n\
                         - Executable  : {:?} -> {:?}\n\
                         - AudioUnits  : {:?}\n\
                         - PlugInKit   : {:?}\n\
                         - Assets.car  : {:?}",
                        b.bundle_path.display(),
                        b.evidence_id,
                        b.plist_format,
                        b.bundle_identifier,
                        b.bundle_name,
                        b.bundle_version,
                        b.executable_name,
                        b.resolved_executable,
                        b.audio_units,
                        b.pluginkit,
                        b.assets_car
                    );
                }
            }
            Err(e) => {
                eprintln!("Apple bundle parse error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if mode == "cfg-svg" {
        let Some(out_svg) = args.get(2) else {
            eprintln!("Usage: ghidra-hopper-rs cfg-svg <output.svg> [macho-arm64-path] [entry-hex]");
            std::process::exit(1);
        };
        let svg = if let Some(bin_path) = args.get(3) {
            let raw = fs::read(bin_path).expect("failed to read ARM64 Mach-O");
            let img = MachOImage::parse(&raw).expect("failed to parse Mach-O");
            let entry = args
                .get(4)
                .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
                .or(img.entry_point)
                .unwrap_or(0x1_0000_0000);
            let mut prog = GhidraProgram::from_macho_image(bin_path, &img);
            let mut analyzer = HopperHybridObjcAnalyzerRs::new();
            let proc = analyzer.analyze_function_zero_ipc(&mut prog, "entry", entry, 24, &[]);
            proc.render_cfg_svg()
        } else {
            let (mut prog, jts) = build_demo_ghidra_program();
            let mut analyzer = HopperHybridObjcAnalyzerRs::new();
            let proc = analyzer.analyze_function_zero_ipc(
                &mut prog,
                "-[HopperGhidraBridge bootstrapEngine:]",
                0x100000000,
                9,
                &jts,
            );
            proc.render_cfg_svg()
        };
        fs::write(out_svg, svg.as_bytes()).expect("failed to write SVG");
        println!("Exported CFG SVG ({} bytes) -> {}", svg.len(), out_svg);
        return;
    }

    if mode == "pe-slice" {
        let usage = "Usage: ghidra-hopper-rs pe-slice <file> [offset=0] [length=4096]";
        let Some(target_path) = args.get(2) else {
            eprintln!("{usage}");
            return;
        };
        let number_arg = |idx: usize, default: usize| -> Result<usize, String> {
            match args.get(idx) {
                None => Ok(default),
                Some(s) => s.parse().map_err(|e| format!("Invalid number `{s}`: {e}")),
            }
        };
        let (offset, length) = match (number_arg(3, 0), number_arg(4, 4096)) {
            (Ok(offset), Ok(length)) => (offset, length),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("{e}\n{usage}");
                return;
            }
        };
        match fs::read(target_path) {
            Ok(raw_file) => {
                let end = offset.saturating_add(length).min(raw_file.len());
                match raw_file.get(offset..end) {
                    Some(slice) if offset < raw_file.len() => {
                        println!(
                            "=== ghidra-hopper-rs Byte Slice: `{}` [offset={}..{}] ===",
                            target_path, offset, end
                        );
                        println!("{}", String::from_utf8_lossy(slice));
                    }
                    _ => eprintln!(
                        "Offset {} out of bounds (file size {})",
                        offset,
                        raw_file.len()
                    ),
                }
            }
            Err(e) => eprintln!("File read error: {}", e),
        }
        return;
    }

    if mode == "pe-scan" {
        let Some(target_path) = args.get(2) else {
            eprintln!("Usage: ghidra-hopper-rs pe-scan <pe-binary-path> [kw1,kw2,...]");
            return;
        };
        let kw_arg = args.get(3).map(String::as_str).unwrap_or("");
        let keywords: Vec<&str> = kw_arg.split(',').filter(|s| !s.is_empty()).collect();
        let t0 = Instant::now();
        match fs::read(target_path) {
            Ok(raw_file) => match Pe64Image::parse(&raw_file) {
                Ok(pe) => {
                    let ghidra_prog = GhidraProgram::from_pe_image(target_path, &pe);
                    println!("=== ghidra-hopper-rs PE64 Analysis: `{}` ===", target_path);
                    print_pe_summary(&pe, &ghidra_prog);
                    if !keywords.is_empty() {
                        let matches = Pe64Image::scan_matching_strings(&raw_file, &keywords, 80);
                        println!(
                            "    - Keyword Matches  : {:?}: {} hits",
                            keywords,
                            matches.len()
                        );
                        for m in matches {
                            println!("      * {}", m);
                        }
                    } else {
                        let shown = pe.notable_strings.len().min(20);
                        println!(
                            "    - Notable Strings  : {:?}",
                            &pe.notable_strings[..shown]
                        );
                    }
                    println!("    - Elapsed          : {:.3?}", t0.elapsed());
                }
                Err(e) => eprintln!("PE64 parse error: {}", e),
            },
            Err(e) => eprintln!("File read error: {}", e),
        }
        return;
    }

    let start_time = Instant::now();
    println!("╔════════════════════════════════════════════════════════════════════════╗");
    println!("║  Ghidra 12.2/12.3 + Hopper 6.7.0 + REA 7.2.0 Hybrid Engine (v0.4.0)    ║");
    println!("║  Synced: Ghidra 12.2 PUBLIC (JDK 25) | HopperSDK 6.7.0 | REA 7.2.0     ║");
    println!("╚════════════════════════════════════════════════════════════════════════╝");

    let default_hopper_bin = "/home/antigravity/.toolchain/hopper/root/opt/hopper/lib/libHopperCore.so";
    let target_path = if mode != "demo" && Path::new(mode).exists() {
        mode
    } else {
        args.get(2)
            .map(String::as_str)
            .unwrap_or(default_hopper_bin)
    };

    if let Ok(raw_file) = fs::read(target_path) {
        let t0 = Instant::now();
        if let Ok(img) = MachOImage::parse(&raw_file) {
            let ghidra_prog = GhidraProgram::from_macho_image(target_path, &img);
            println!(
                "\n[1] Zero-Copy Rust Mach-O -> GhidraProgram Loader: `{}`",
                target_path
            );
            println!("    - REA Evidence ID  : {}", img.evidence_id);
            println!(
                "    - Universal Binary : {} (FAT64={}, {} slices, selected `{}`)",
                img.is_universal,
                img.is_fat64,
                img.slices.len(),
                img.selected_subtype
            );
            println!("    - Segments Loaded  : {}", ghidra_prog.segments.len());
            println!(
                "    - ObjC Stubs Bound : {} stubs pre-indexed in SymbolTable (Zero-IPC)",
                ghidra_prog.objc_stub_selectors.len()
            );
            println!("    - Load Latency     : {:.3?}", t0.elapsed());
        } else if let Ok(elf) = Elf64Image::parse(&raw_file) {
            let ghidra_prog = GhidraProgram::from_elf_image(target_path, &elf);
            println!(
                "\n[1] Zero-Copy Rust ELF64 -> GhidraProgram Loader: `{}`",
                target_path
            );
            print_elf_summary(&elf, &ghidra_prog);
            println!("    - Load Latency     : {:.3?}", t0.elapsed());
        } else if let Ok(pe) = Pe64Image::parse(&raw_file) {
            let ghidra_prog = GhidraProgram::from_pe_image(target_path, &pe);
            println!("\n[1] Rust PE64 -> GhidraProgram Loader: `{}`", target_path);
            print_pe_summary(&pe, &ghidra_prog);
            println!("    - Load Latency     : {:.3?}", t0.elapsed());
        }
    }

    println!(
        "\n[2] Running Ported `HopperHybridObjcAnalyzerRs` (ObjcMessageAnalyzer + DecompilerSwitchAnalysisCmd)..."
    );
    let (mut prog, jump_tables) = build_demo_ghidra_program();
    let mut analyzer = HopperHybridObjcAnalyzerRs::new();
    let mut proc = analyzer.analyze_function_zero_ipc(
        &mut prog,
        "-[HopperGhidraBridge bootstrapEngine:]",
        0x100000000,
        9,
        &jump_tables,
    );

    if let Some(first_bb) = proc.basic_blocks.first_mut() {
        first_bb
            .tags
            .insert(Tag::new("entry-objc-bridge", "#FF6B6B"));
    }

    println!(
        "    - Discovered ObjC Messages : {:?}",
        analyzer.discovered_messages
    );
    if let Some(seg) = prog.text_segment() {
        println!("\n{}", proc.render_four_modes(seg));
    }

    println!(
        "Total execution time: {:.3?} (Zero GC pauses, Zero Decompiler IPC pipe overhead)",
        start_time.elapsed()
    );
}

fn print_elf_summary(elf: &Elf64Image, prog: &GhidraProgram) {
    println!("    - REA Evidence ID  : {}", elf.evidence_id);
    println!(
        "    - Architecture     : {} (machine=0x{:04x}, type={})",
        elf.arch_name, elf.machine, elf.elf_type
    );
    println!("    - Entry Point      : 0x{:x}", elf.entry_point);
    println!("    - GNU Build-ID     : {:?}", elf.gnu_build_id);
    println!("    - SONAME / Interp  : {:?} / {:?}", elf.soname, elf.interpreter);
    println!(
        "    - DT_NEEDED Libs   : {} {:?}",
        elf.needed_libs.len(),
        &elf.needed_libs[..elf.needed_libs.len().min(12)]
    );
    println!(
        "    - Hardening        : PIE={}, NX={}, RELRO={}, Canary={}, FORTIFY={}",
        elf.hardening.pie,
        elf.hardening.nx_stack,
        elf.hardening.relro.as_str(),
        elf.hardening.stack_canary,
        elf.hardening.fortify_source
    );
    println!(
        "    - Symbols & Unwind : {} exports, {} imports, {} PLT stubs, {} .eh_frame FDEs, {} ByteType::Procedure heads",
        elf.exported_symbols.len(),
        elf.imported_symbols.len(),
        elf.plt_stubs.len(),
        elf.eh_frame_functions.len(),
        elf.procedures_marked
    );
    println!(
        "    - Ghidra Program   : {} segments, {} indexed symbols, {} bookmarks",
        prog.segments.len(),
        prog.symbol_table.len(),
        prog.bookmarks.len()
    );
}

fn print_pe_summary(pe: &Pe64Image, prog: &GhidraProgram) {
    println!(
        "    - Architecture     : {} (machine=0x{:04x})",
        pe.arch_name, pe.machine
    );
    println!("    - ImageBase        : 0x{:x}", pe.image_base);
    println!(
        "    - Entry Point      : RVA 0x{:x} (VA 0x{:x})",
        pe.entry_point_rva,
        pe.va(pe.entry_point_rva)
    );
    let sections: Vec<String> = pe
        .sections
        .iter()
        .map(|s| format!("{}(0x{:x})", s.name, s.virtual_size))
        .collect();
    println!("    - Sections         : {} {:?}", sections.len(), sections);
    println!(
        "    - .pdata Functions : {} {} entries; {} procedure heads marked as ByteType::Procedure",
        pe.runtime_functions.len(),
        pe.arch_name,
        pe.procedures_marked
    );
    let sample: Vec<&String> = pe.exports.values().take(12).collect();
    println!(
        "    - Exports          : {} named at {} addresses, {} forwarded (sample: {:?})",
        pe.named_export_count,
        pe.exports.len(),
        pe.forwarded_exports.len(),
        sample
    );
    let dlls = &pe.imported_dlls[..pe.imported_dlls.len().min(20)];
    println!(
        "    - Imports          : {} functions from {} DLLs {:?}",
        pe.imported_functions.len(),
        pe.imported_dlls.len(),
        dlls
    );
    println!(
        "    - Ghidra Program   : {} symbols, {} bookmarks",
        prog.symbol_table.len(),
        prog.bookmarks.len()
    );
    for note in &pe.notes {
        println!("    - Note             : {}", note);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghidra_hopper_rs::ghidra_port::GhidraRefType;
    use ghidra_hopper_rs::segment::{demangle_symbol, ByteType};

    #[test]
    fn test_ported_ghidra_objc_switch_svg_and_demangler() {
        let (mut prog, jump_tables) = build_demo_ghidra_program();
        let mut analyzer = HopperHybridObjcAnalyzerRs::new();
        let proc = analyzer.analyze_function_zero_ipc(
            &mut prog,
            "test_proc",
            0x100000000,
            9,
            &jump_tables,
        );

        let states = HopperHybridObjcAnalyzerRs::verify_byte_state_slice(&prog, 0x100000000, 8);
        assert_eq!(states[0], ByteType::Procedure);
        assert_eq!(states[1], ByteType::Next);
        assert_eq!(states[4], ByteType::Code);

        assert_eq!(analyzer.discovered_messages.len(), 1);
        assert_eq!(
            prog.eol_comments.get(&0x10000000c).map(String::as_str),
            Some("[HopperGhidraBridge initWithUTF8String:@\"Hopper+Ghidra Rust Engine\"]")
        );
        assert!(prog.references.iter().any(|r| r.from_addr == 0x10000000c
            && r.ref_type == GhidraRefType::CallOverrideUnconditional));

        let computed_jumps: Vec<_> = prog
            .references
            .iter()
            .filter(|r| r.from_addr == 0x100000014 && r.ref_type == GhidraRefType::ComputedJump)
            .collect();
        assert_eq!(computed_jumps.len(), 2);

        let seg = prog.text_segment().unwrap();
        let rendered = proc.render_four_modes(seg);
        assert!(rendered.contains("objc_msgSend$initWithUTF8String:"));
        assert!(rendered.contains("Hopper SwitchHint recovered 2 cases"));

        let svg = proc.render_cfg_svg();
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("BB#0"));
        let dot = proc.render_cfg_dot();
        assert!(dot.contains("digraph ProcedureCFG"));

        assert_eq!(
            demangle_symbol("_$s6Hopper16HybridDecompilerC7analyzeSbSS_tF"),
            "swift::Hopper.HybridDecompiler.analyze"
        );
    }
}
