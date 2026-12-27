//! Hopper 6.7.0 (`hopper_mcp`) + REA 7.2.0 Retained-Evidence + Ghidra 12.2 / 12.3_DEV
//! Multi-Document STDIO MCP Server (`ghidra-hopper-rs` v0.4.0).
//!
//! Zero-dependency JSON-RPC 2.0 STDIO server implementing:
//! 1. Hopper 6.7.0 Multi-Document External API (`list_documents`, `current_document`,
//!    `set_current_document`, `open_document`, `list_segments`, `list_procedures`,
//!    `list_procedure_size`, `list_procedure_info`, `list_strings`, `search_strings`,
//!    `search_procedures`, `procedure_info`, `procedure_address`, `current_address`,
//!    `current_procedure`, `goto_address`, `procedure_assembly`, `procedure_pseudo_code`,
//!    `procedure_callers`, `procedure_callees`, `xrefs`, `get_comment`, `get_inline_comment`,
//!    `set_comment`, `set_inline_comment`, `next_address`, `prev_address`, `list_names`,
//!    `search_name`, `get_address_name`, `set_address_name`, `set_addresses_names`,
//!    `list_bookmarks`, `set_bookmark`, `unset_bookmark`).
//! 2. Hopper 6.6.2+ BinDiff (`compare_procedures`) & Vector CFG Export (`export_cfg_svg`).
//! 3. REA 7.2.0 Retained-Evidence Bridge (`ev_<sha256>`, `inspect_elf_dependencies`,
//!    `inspect_bundle_resources`, `inspect_binary_hardening`, `inspect_analysis_view`,
//!    `inspect_native_load_image`, `inspect_native_instruction`, `resolve_native_call_targets`,
//!    `annotate_native_function`, `rea_caller_scan_page`, `apply_address_names`).

use crate::apple_bundle::inspect_apple_bundle;
use crate::cfg_tags::Procedure;
use crate::elf64::Elf64Image;
use crate::ghidra_port::{
    GhidraBookmark, GhidraJumpTable, GhidraProgram, HopperHybridObjcAnalyzerRs,
};
use crate::hopper_types::{compare_procedures, rea_evidence_id};
use crate::macho_objc::MachOImage;
use crate::pe_x64::Pe64Image;
use crate::segment::Segment;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

pub fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn extract_raw_id(line: &str) -> String {
    if let Some(pos) = line.find("\"id\"") {
        let rest = line[pos + 4..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let v = after_colon.trim_start();
            if let Some(stripped) = v.strip_prefix('"') {
                let mut escaped = false;
                for (idx, ch) in stripped.char_indices() {
                    if escaped {
                        escaped = false;
                        continue;
                    }
                    if ch == '\\' {
                        escaped = true;
                    } else if ch == '"' {
                        return format!("\"{}\"", &stripped[..idx]);
                    }
                }
            } else {
                let end = v
                    .find(|c: char| matches!(c, ',' | '}' | ' ' | '\t' | '\r' | '\n'))
                    .unwrap_or(v.len());
                if end > 0 {
                    return v[..end].to_string();
                }
            }
        }
    }
    "1".to_string()
}

fn extract_str_field(line: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut search_from = 0;
    while let Some(rel) = line[search_from..].find(&needle) {
        let pos = search_from + rel + needle.len();
        let rest = line[pos..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let v = after_colon.trim_start();
            if let Some(stripped) = v.strip_prefix('"') {
                let mut out = String::new();
                let mut escaped = false;
                for ch in stripped.chars() {
                    if escaped {
                        out.push(ch);
                        escaped = false;
                    } else if ch == '\\' {
                        escaped = true;
                    } else if ch == '"' {
                        return Some(out);
                    } else {
                        out.push(ch);
                    }
                }
            }
        }
        search_from = pos;
    }
    None
}

fn extract_u64_field(line: &str, key: &str) -> Option<u64> {
    if let Some(s) = extract_str_field(line, key) {
        let clean = s.trim().trim_start_matches("0x").trim_start_matches("0X");
        return u64::from_str_radix(clean, 16)
            .ok()
            .or_else(|| s.trim().parse().ok());
    }
    let needle = format!("\"{key}\"");
    let pos = line.find(&needle)? + needle.len();
    let rest = line[pos..].trim_start().strip_prefix(':')?.trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    rest[..end].parse().ok()
}

#[derive(Debug, Clone)]
pub struct WorkspaceDocument {
    pub name: String,
    pub format: String,
    pub architecture: String,
    pub program: GhidraProgram,
    pub procedures: BTreeMap<u64, Procedure>,
    pub strings: BTreeMap<u64, String>,
    pub current_address: u64,
    pub hardening_json: String,
    pub dependencies_json: String,
    pub pseudocode_cache: String,
}

#[derive(Debug, Clone)]
pub struct McpWorkspace {
    pub current_document: String,
    pub documents: BTreeMap<String, WorkspaceDocument>,
    pub retained_evidence: BTreeMap<String, String>,
}

impl McpWorkspace {
    pub fn with_default_demo() -> Self {
        let (prog, proc, pseudo, strings) = build_demo_bundle();
        let doc = WorkspaceDocument {
            name: "HopperHybridDemo".into(),
            format: "Mach-O 64 (ARM64)".into(),
            architecture: "arm64".into(),
            current_address: 0x1_0000_0000,
            hardening_json:
                r#"{"format":"macho64","pie":true,"nx_heap":true,"pac_arm64e":false}"#.into(),
            dependencies_json: r#"{"format":"macho64","needed":["/usr/lib/libobjc.A.dylib"]}"#
                .into(),
            program: prog,
            procedures: BTreeMap::from([(0x1_0000_0000, proc)]),
            strings,
            pseudocode_cache: pseudo,
        };
        let mut documents = BTreeMap::new();
        documents.insert(doc.name.clone(), doc);
        Self {
            current_document: "HopperHybridDemo".into(),
            documents,
            retained_evidence: BTreeMap::new(),
        }
    }

    pub fn active_doc(&self, requested: Option<&str>) -> Option<&WorkspaceDocument> {
        let key = requested.unwrap_or(&self.current_document);
        self.documents
            .get(key)
            .or_else(|| self.documents.get(&self.current_document))
    }

    pub fn active_doc_mut(&mut self, requested: Option<&str>) -> Option<&mut WorkspaceDocument> {
        let key = requested
            .filter(|k| self.documents.contains_key(*k))
            .unwrap_or(&self.current_document)
            .to_string();
        self.documents.get_mut(&key)
    }

    pub fn record_evidence(&mut self, domain: &str, payload: &str) -> String {
        let ev_id = rea_evidence_id(domain, payload.as_bytes());
        self.retained_evidence
            .insert(ev_id.clone(), payload.to_string());
        ev_id
    }

    /// Opens a real binary (`Mach-O` / `FAT64` / `ELF64` / `PE32+`) into the multi-document session.
    pub fn open_file(&mut self, path_str: &str) -> Result<String, String> {
        let path = Path::new(path_str);
        let bytes = fs::read(path).map_err(|e| format!("Failed to read {path_str}: {e}"))?;
        let doc_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path_str)
            .to_string();

        let doc = if let Ok(macho) = MachOImage::parse(&bytes) {
            let mut prog = GhidraProgram::from_macho_image(&doc_name, &macho);
            let mut strings = BTreeMap::new();
            for seg in &mut prog.segments {
                for (a, s) in seg.scan_ascii_strings(4) {
                    strings.insert(a, s);
                }
            }
            let entry = macho.entry_point.unwrap_or_else(|| {
                prog.segments
                    .first()
                    .map(|s| s.start_address)
                    .unwrap_or(0x1_0000_0000)
            });
            let mut procedures = BTreeMap::new();
            let mut pseudo = String::new();
            if macho.selected_arch == "arm64" && prog.segment_at(entry).is_some() {
                let mut analyzer = HopperHybridObjcAnalyzerRs::new();
                let proc =
                    analyzer.analyze_function_zero_ipc(&mut prog, "entry", entry, 24, &[]);
                if let Some(seg) = prog.segment_at(entry) {
                    pseudo = proc.render_four_modes(seg);
                }
                procedures.insert(entry, proc);
            }
            let libs: Vec<String> = macho
                .dependent_dylibs
                .iter()
                .map(|d| escape_json(d))
                .collect();
            WorkspaceDocument {
                name: doc_name.clone(),
                format: if macho.is_fat64 {
                    "Mach-O Universal FAT64".into()
                } else if macho.is_universal {
                    "Mach-O Universal".into()
                } else {
                    "Mach-O 64".into()
                },
                architecture: macho.selected_subtype.into(),
                current_address: entry,
                hardening_json: format!(
                    r#"{{"format":"macho64","pie":{},"no_heap_exec":{},"code_signed":{},"pac_arm64e":{}}}"#,
                    macho.hardening.pie,
                    macho.hardening.no_heap_execution,
                    macho.hardening.has_code_signature,
                    macho.hardening.pac_arm64e
                ),
                dependencies_json: format!(
                    r#"{{"format":"macho64","evidence_id":{},"dylibs":[{}]}}"#,
                    escape_json(&macho.evidence_id),
                    libs.join(",")
                ),
                program: prog,
                procedures,
                strings,
                pseudocode_cache: pseudo,
            }
        } else if let Ok(elf) = Elf64Image::parse(&bytes) {
            let mut prog = GhidraProgram::from_elf_image(&doc_name, &elf);
            let mut strings = BTreeMap::new();
            for (idx, s) in elf.notable_strings.iter().enumerate() {
                strings.insert(idx as u64, s.clone());
            }
            for seg in &mut prog.segments {
                for (a, s) in seg.scan_ascii_strings(5) {
                    strings.entry(a).or_insert(s);
                }
            }
            let libs: Vec<String> = elf.needed_libs.iter().map(|d| escape_json(d)).collect();
            let rps: Vec<String> = elf
                .rpaths
                .iter()
                .chain(elf.runpaths.iter())
                .map(|p| escape_json(p))
                .collect();
            WorkspaceDocument {
                name: doc_name.clone(),
                format: "ELF64".into(),
                architecture: elf.arch_name.into(),
                current_address: elf.entry_point,
                hardening_json: format!(
                    r#"{{"format":"elf64","evidence_id":{},"pie":{},"nx_stack":{},"relro":{},"stack_canary":{},"fortify":{},"rpath_present":{}}}"#,
                    escape_json(&elf.evidence_id),
                    elf.hardening.pie,
                    elf.hardening.nx_stack,
                    escape_json(elf.hardening.relro.as_str()),
                    elf.hardening.stack_canary,
                    elf.hardening.fortify_source,
                    elf.hardening.rpath_or_runpath_present
                ),
                dependencies_json: format!(
                    r#"{{"format":"elf64","evidence_id":{},"soname":{},"needed":[{}],"search_paths":[{}],"gnu_build_id":{}}}"#,
                    escape_json(&elf.evidence_id),
                    elf.soname
                        .as_deref()
                        .map(escape_json)
                        .unwrap_or_else(|| "null".into()),
                    libs.join(","),
                    rps.join(","),
                    elf.gnu_build_id
                        .as_deref()
                        .map(escape_json)
                        .unwrap_or_else(|| "null".into())
                ),
                program: prog,
                procedures: BTreeMap::new(),
                strings,
                pseudocode_cache: String::new(),
            }
        } else if let Ok(pe) = Pe64Image::parse(&bytes) {
            let prog = GhidraProgram::from_pe_image(&doc_name, &pe);
            let mut strings = BTreeMap::new();
            for (idx, s) in pe.notable_strings.iter().enumerate() {
                strings.insert(pe.image_base + idx as u64, s.clone());
            }
            let dlls: Vec<String> = pe.imported_dlls.iter().map(|d| escape_json(d)).collect();
            let ev = rea_evidence_id("pe64_image", &bytes);
            WorkspaceDocument {
                name: doc_name.clone(),
                format: "PE32+".into(),
                architecture: pe.arch_name.into(),
                current_address: pe.va(pe.entry_point_rva),
                hardening_json: format!(
                    r#"{{"format":"pe64","evidence_id":{},"pdata_functions":{}}}"#,
                    escape_json(&ev),
                    pe.runtime_functions.len()
                ),
                dependencies_json: format!(
                    r#"{{"format":"pe64","evidence_id":{},"imported_dlls":[{}]}}"#,
                    escape_json(&ev),
                    dlls.join(",")
                ),
                program: prog,
                procedures: BTreeMap::new(),
                strings,
                pseudocode_cache: String::new(),
            }
        } else {
            return Err(format!(
                "Unsupported binary format for `{path_str}` (expected Mach-O, FAT64, ELF64, or PE32+)"
            ));
        };

        self.current_document = doc_name.clone();
        self.documents.insert(doc_name.clone(), doc);
        Ok(doc_name)
    }
}

fn build_demo_bundle() -> (GhidraProgram, Procedure, String, BTreeMap<u64, String>) {
    let base: u64 = 0x1_0000_0000;
    let mut bytes = vec![0u8; 0x200];
    let msg = b"Hopper+Ghidra Rust Engine\0";
    bytes[0x100..0x100 + msg.len()].copy_from_slice(msg);
    let words: [u32; 9] = [
        0x9000_0002,
        0x9104_0042,
        0x5280_0541,
        0x9400_0020,
        0xb400_0060,
        0xd61f_0060,
        0xd65f_03c0,
        0x5280_0000,
        0xd65f_03c0,
    ];
    for (i, w) in words.iter().enumerate() {
        bytes[i * 4..(i + 1) * 4].copy_from_slice(&w.to_le_bytes());
    }
    let mut seg = Segment::new("__TEXT", base, 0, bytes);
    let scanned = seg.scan_ascii_strings(4);
    let strings: BTreeMap<u64, String> = scanned.into_iter().collect();
    let mut prog = GhidraProgram::new("HopperHybridDemo", seg);
    prog.objc_stub_selectors
        .insert(base + 0x8c, "initWithUTF8String:".to_string());
    prog.symbol_table
        .insert(base + 0x8c, "objc_msgSend$initWithUTF8String:".to_string());
    let jt = GhidraJumpTable::new(base + 0x14, vec![base + 0x18, base + 0x1c]);
    let mut analyzer = HopperHybridObjcAnalyzerRs::new();
    let proc = analyzer.analyze_function_zero_ipc(
        &mut prog,
        "-[HopperGhidraBridge bootstrapEngine:]",
        base,
        9,
        &[jt],
    );
    let pseudo = prog
        .text_segment()
        .map(|s| proc.render_four_modes(s))
        .unwrap_or_default();
    (prog, proc, pseudo, strings)
}

#[cfg(test)]
fn build_active_program() -> (GhidraProgram, String) {
    let (prog, _, pseudo, _) = build_demo_bundle();
    (prog, pseudo)
}

fn wrap_tool_text(id_raw: &str, payload_json: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id_raw},"result":{{"content":[{{"type":"text","text":{}}}],"isError":false,"summary":{payload_json}}}}}"#,
        escape_json(payload_json)
    )
}

const TOOLS_LIST_JSON: &str = concat!(
    r#"[{"name":"binary_overview","description":"Return Hopper 6.7.0 + Ghidra 12.2/12.3 + REA 7.2.0 hybrid overview","inputSchema":{"type":"object"}},"#,
    r#"{"name":"list_documents","description":"Hopper 6.7.0: List all opened documents in workspace","inputSchema":{"type":"object"}},"#,
    r#"{"name":"current_document","description":"Hopper 6.7.0: Return active document name","inputSchema":{"type":"object"}},"#,
    r#"{"name":"set_current_document","description":"Hopper 6.7.0: Select active document by name","inputSchema":{"type":"object","properties":{"document":{"type":"string"}}}},"#,
    r#"{"name":"open_document","description":"Load Mach-O/FAT64/ELF64/PE32+ file into multi-document workspace","inputSchema":{"type":"object","properties":{"path":{"type":"string"}}}},"#,
    r#"{"name":"list_segments","description":"Hopper 6.7.0: List segments and sections in document","inputSchema":{"type":"object","properties":{"document":{"type":"string"}}}},"#,
    r#"{"name":"list_procedures","description":"Hopper 6.7.0: List procedure entry points and names","inputSchema":{"type":"object","properties":{"document":{"type":"string"}}}},"#,
    r#"{"name":"list_procedure_size","description":"Hopper 6.7.0: List procedure basic block count and byte size","inputSchema":{"type":"object","properties":{"document":{"type":"string"}}}},"#,
    r#"{"name":"list_procedure_info","description":"Hopper 6.7.0: Detailed procedure and basic block map","inputSchema":{"type":"object","properties":{"document":{"type":"string"}}}},"#,
    r#"{"name":"procedure_info","description":"Hopper 6.7.0: Inspect procedure info by address or name","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"procedure_address","description":"Hopper 6.7.0: Resolve procedure entry address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"current_address","description":"Hopper 6.7.0: Get current cursor virtual address","inputSchema":{"type":"object"}},"#,
    r#"{"name":"current_procedure","description":"Hopper 6.7.0: Get procedure name at current cursor","inputSchema":{"type":"object"}},"#,
    r#"{"name":"goto_address","description":"Hopper 6.7.0: Move cursor to virtual address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"procedure_assembly","description":"Hopper 6.7.0: Disassemble procedure to formatted assembly","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"procedure_pseudo_code","description":"Hopper 6.7.0: Decompile procedure into C/ObjC pseudocode","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"procedure_callers","description":"Hopper 6.7.0: List callers referencing procedure","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"procedure_callees","description":"Hopper 6.7.0: List callees called by procedure","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"xrefs","description":"Hopper 6.7.0: List XREFs to virtual address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"list_strings","description":"Hopper 6.7.0: List discovered strings in document","inputSchema":{"type":"object"}},"#,
    r#"{"name":"search_strings","description":"Hopper 6.7.0: Filter discovered strings by pattern","inputSchema":{"type":"object","properties":{"query":{"type":"string"}}}},"#,
    r#"{"name":"search_procedures","description":"Search primary symbols and objc_stub::<selector> aliases","inputSchema":{"type":"object","properties":{"query":{"type":"string"}}}},"#,
    r#"{"name":"get_comment","description":"Hopper 6.7.0: Get prefix comment at address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"get_inline_comment","description":"Hopper 6.7.0: Get inline/EOL comment at address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"set_comment","description":"Hopper 6.7.0: Set prefix comment at address","inputSchema":{"type":"object","properties":{"address":{"type":"string"},"comment":{"type":"string"}}}},"#,
    r#"{"name":"set_inline_comment","description":"Hopper 6.7.0: Set inline comment at address","inputSchema":{"type":"object","properties":{"address":{"type":"string"},"comment":{"type":"string"}}}},"#,
    r#"{"name":"next_address","description":"Hopper 6.7.0: Get next instruction/object address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"prev_address","description":"Hopper 6.7.0: Get previous instruction/object address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"list_names","description":"Hopper 6.7.0: List all named addresses in document","inputSchema":{"type":"object"}},"#,
    r#"{"name":"search_name","description":"Hopper 6.7.0: Search named labels by substring","inputSchema":{"type":"object","properties":{"query":{"type":"string"}}}},"#,
    r#"{"name":"get_address_name","description":"Hopper 6.7.0: Get label at address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"set_address_name","description":"Hopper 6.7.0: Set label at address","inputSchema":{"type":"object","properties":{"address":{"type":"string"},"name":{"type":"string"}}}},"#,
    r#"{"name":"set_addresses_names","description":"Hopper 6.7.0: Batch rename labels","inputSchema":{"type":"object"}},"#,
    r#"{"name":"list_bookmarks","description":"Hopper 6.7.0: List bookmarks in document","inputSchema":{"type":"object"}},"#,
    r#"{"name":"set_bookmark","description":"Hopper 6.7.0: Set bookmark at address","inputSchema":{"type":"object","properties":{"address":{"type":"string"},"name":{"type":"string"}}}},"#,
    r#"{"name":"unset_bookmark","description":"Hopper 6.7.0: Remove bookmark at address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"compare_procedures","description":"Hopper 6.6.2+ BinDiff CFG/P-Code procedure similarity comparison","inputSchema":{"type":"object","properties":{"lhs_address":{"type":"string"},"rhs_address":{"type":"string"}}}},"#,
    r#"{"name":"export_cfg_svg","description":"Export procedure Control Flow Graph as SVG or Graphviz DOT","inputSchema":{"type":"object","properties":{"address":{"type":"string"},"format":{"type":"string"}}}},"#,
    r#"{"name":"inspect_elf_dependencies","description":"REA 7.2.0: Return dynamic dependencies, RPATH/RUNPATH, and build-id with ev_<sha256>","inputSchema":{"type":"object"}},"#,
    r#"{"name":"inspect_binary_hardening","description":"REA 7.2.0: Return PIE/NX/RELRO/Canary/PAC hardening posture with ev_<sha256>","inputSchema":{"type":"object"}},"#,
    r#"{"name":"inspect_bundle_resources","description":"REA 7.2.0: Inspect Apple .app/.component/.fxplug Info.plist (bplist00/XML) and Assets.car","inputSchema":{"type":"object","properties":{"path":{"type":"string"}}}},"#,
    r#"{"name":"inspect_analysis_view","description":"REA 7.2.0: Recall retained analysis evidence bundle by parent_evidence_id","inputSchema":{"type":"object","properties":{"parent_evidence_id":{"type":"string"}}}},"#,
    r#"{"name":"decompile_objc","description":"Decompile procedure with Ghidra P-Code and Hopper CALL_OBJC selectors","inputSchema":{"type":"object"}},"#,
    r#"{"name":"inspect_native_instruction","description":"Inspect Hopper ByteType + Ghidra instruction context at address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"apply_address_names","description":"Apply validated symbol rename (UTF-16 <= 1024)","inputSchema":{"type":"object","properties":{"address":{"type":"string"},"symbol":{"type":"string"}}}},"#,
    r#"{"name":"rea_caller_scan_page","description":"Return bounded 512 KiB caller scan page for target address","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"inspect_native_load_image","description":"REA 7.2.0 load image segment & symbol inventory","inputSchema":{"type":"object"}},"#,
    r#"{"name":"resolve_native_call_targets","description":"REA 7.2.0 direct/override/switch call target resolution","inputSchema":{"type":"object","properties":{"address":{"type":"string"}}}},"#,
    r#"{"name":"annotate_native_function","description":"REA 7.2.0 native function label & comment annotation","inputSchema":{"type":"object","properties":{"address":{"type":"string"},"label":{"type":"string"},"comment":{"type":"string"}}}}}]"#
);

/// Multi-document Hopper 6.7.0 + REA 7.2.0 JSON-RPC dispatcher.
pub fn handle_mcp_workspace_line(
    line: &str,
    summary_json: &str,
    workspace: &mut McpWorkspace,
) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.contains("\"notifications/") {
        return None;
    }
    let id_raw = extract_raw_id(trimmed);
    let method = extract_str_field(trimmed, "method").unwrap_or_default();

    match method.as_str() {
        "initialize" => Some(format!(
            r#"{{"jsonrpc":"2.0","id":{id_raw},"result":{{"protocolVersion":"2024-11-05","serverInfo":{{"name":"ghidra-hopper-rs-mcp","version":"{}"}},"capabilities":{{"tools":{{}}}}}}}}"#,
            env!("CARGO_PKG_VERSION")
        )),
        "ping" => Some(format!(
            r#"{{"jsonrpc":"2.0","id":{id_raw},"result":{{}}}}"#
        )),
        "tools/list" => Some(format!(
            r#"{{"jsonrpc":"2.0","id":{id_raw},"result":{{"tools":{TOOLS_LIST_JSON}}}}}"#
        )),
        "tools/call" => {
            let tool = extract_str_field(trimmed, "name").unwrap_or_default();
            let doc_arg = extract_str_field(trimmed, "document");
            let cur_default = workspace
                .active_doc(doc_arg.as_deref())
                .map(|d| d.current_address)
                .unwrap_or(0x1_0000_0000);
            let addr = extract_u64_field(trimmed, "address").unwrap_or(cur_default);

            let payload = match tool.as_str() {
                "binary_overview" => summary_json.to_string(),
                "list_documents" => {
                    let docs: Vec<String> =
                        workspace.documents.keys().map(|k| escape_json(k)).collect();
                    format!(
                        r#"{{"documents":[{}],"current_document":{}}}"#,
                        docs.join(","),
                        escape_json(&workspace.current_document)
                    )
                }
                "current_document" => format!(
                    r#"{{"current_document":{}}}"#,
                    escape_json(&workspace.current_document)
                ),
                "set_current_document" => {
                    let target = doc_arg
                        .clone()
                        .or_else(|| extract_str_field(trimmed, "target"))
                        .unwrap_or_default();
                    if workspace.documents.contains_key(&target) {
                        workspace.current_document = target.clone();
                        format!(
                            r#"{{"selected":true,"current_document":{}}}"#,
                            escape_json(&target)
                        )
                    } else {
                        format!(
                            r#"{{"selected":false,"error":"document not found","requested":{}}}"#,
                            escape_json(&target)
                        )
                    }
                }
                "open_document" => {
                    let path = extract_str_field(trimmed, "path").unwrap_or_default();
                    match workspace.open_file(&path) {
                        Ok(doc_name) => {
                            let ev = workspace.record_evidence("open_document", &doc_name);
                            format!(
                                r#"{{"opened":true,"document":{},"evidence_id":{}}}"#,
                                escape_json(&doc_name),
                                escape_json(&ev)
                            )
                        }
                        Err(err) => format!(
                            r#"{{"opened":false,"error":{}}}"#,
                            escape_json(&err)
                        ),
                    }
                }
                "list_segments" => {
                    if let Some(doc) = workspace.active_doc(doc_arg.as_deref()) {
                        let segs: Vec<String> = doc
                            .program
                            .segments
                            .iter()
                            .map(|s| {
                                format!(
                                    r#"{{"name":{},"start":"0x{:x}","end":"0x{:x}","sections":{}}}"#,
                                    escape_json(&s.name),
                                    s.start_address,
                                    s.start_address.saturating_add(s.length()),
                                    s.sections.len()
                                )
                            })
                            .collect();
                        format!(r#"{{"document":{},"segments":[{}]}}"#, escape_json(&doc.name), segs.join(","))
                    } else {
                        r#"{"segments":[]}"#.into()
                    }
                }
                "list_procedures" | "list_names" => {
                    if let Some(doc) = workspace.active_doc(doc_arg.as_deref()) {
                        let items: Vec<String> = doc
                            .program
                            .symbol_table
                            .iter()
                            .take(128)
                            .map(|(a, n)| format!(r#""0x{:x}":{}"#, a, escape_json(n)))
                            .collect();
                        format!(r#"{{"document":{},"procedures":{{{}}}}}"#, escape_json(&doc.name), items.join(","))
                    } else {
                        r#"{"procedures":{}}"#.into()
                    }
                }
                "list_procedure_size" | "list_procedure_info" | "procedure_info" => {
                    if let Some(doc) = workspace.active_doc(doc_arg.as_deref()) {
                        if let Some(proc) = doc.procedures.get(&addr).or_else(|| doc.procedures.values().next()) {
                            let bbs: Vec<String> = proc
                                .basic_blocks
                                .iter()
                                .map(|b| format!(r#"{{"from":"0x{:x}","to":"0x{:x}"}}"#, b.start_address, b.end_address))
                                .collect();
                            let length = proc
                                .basic_blocks
                                .last()
                                .map(|b| b.end_address.saturating_sub(proc.entry_address))
                                .unwrap_or(0);
                            format!(
                                r#"{{"name":{},"entrypoint":"0x{:x}","basic_block_count":{},"length":{},"basic_blocks":[{}]}}"#,
                                escape_json(&proc.name),
                                proc.entry_address,
                                proc.basic_blocks.len(),
                                length,
                                bbs.join(",")
                            )
                        } else {
                            format!(r#"{{"entrypoint":"0x{:x}","basic_block_count":0,"length":0,"basic_blocks":[]}}"#, addr)
                        }
                    } else {
                        r#"{"error":"no_document"}"#.into()
                    }
                }
                "procedure_address" | "current_address" => format!(r#"{{"address":"0x{:x}"}}"#, addr),
                "current_procedure" => {
                    let sym = workspace
                        .active_doc(doc_arg.as_deref())
                        .and_then(|d| d.program.symbol_table.get(&addr).cloned())
                        .unwrap_or_else(|| format!("sub_{addr:x}"));
                    format!(r#"{{"address":"0x{:x}","procedure":{}}}"#, addr, escape_json(&sym))
                }
                "goto_address" => {
                    if let Some(doc) = workspace.active_doc_mut(doc_arg.as_deref()) {
                        doc.current_address = addr;
                    }
                    format!(r#"{{"current_address":"0x{:x}"}}"#, addr)
                }
                "next_address" => format!(r#"{{"address":"0x{:x}"}}"#, addr.saturating_add(4)),
                "prev_address" => format!(r#"{{"address":"0x{:x}"}}"#, addr.saturating_sub(4)),
                "procedure_assembly" => {
                    let asm = workspace
                        .active_doc(doc_arg.as_deref())
                        .and_then(|d| {
                            let proc = d.procedures.get(&addr).or_else(|| d.procedures.values().next())?;
                            let seg = d.program.segment_at(proc.entry_address)?;
                            let rows = proc.synchronized_address_map(seg);
                            Some(
                                rows.into_iter()
                                    .map(|r| format!("0x{:x}: {}", r.address, r.assembly))
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            )
                        })
                        .unwrap_or_default();
                    format!(r#"{{"address":"0x{:x}","assembly":{}}}"#, addr, escape_json(&asm))
                }
                "decompile_objc" | "procedure_pseudo_code" => {
                    let (proc_name, pseudo) = workspace
                        .active_doc(doc_arg.as_deref())
                        .map(|d| {
                            let pname = d
                                .procedures
                                .values()
                                .next()
                                .map(|p| p.name.clone())
                                .unwrap_or_else(|| "-[HopperGhidraBridge bootstrapEngine:]".into());
                            (pname, d.pseudocode_cache.clone())
                        })
                        .unwrap_or_default();
                    format!(
                        r#"{{"procedure":{},"entry":"0x{:x}","pseudocode":{}}}"#,
                        escape_json(&proc_name),
                        addr,
                        escape_json(&pseudo)
                    )
                }
                "list_strings" | "search_strings" => {
                    let q = extract_str_field(trimmed, "query")
                        .or_else(|| extract_str_field(trimmed, "pattern"))
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let items: Vec<String> = workspace
                        .active_doc(doc_arg.as_deref())
                        .map(|d| {
                            d.strings
                                .iter()
                                .filter(|(_, s)| q.is_empty() || s.to_ascii_lowercase().contains(&q))
                                .take(64)
                                .map(|(a, s)| format!(r#""0x{:x}":{}"#, a, escape_json(s)))
                                .collect()
                        })
                        .unwrap_or_default();
                    format!(r#"{{"strings":{{{}}}}}"#, items.join(","))
                }
                "procedure_callers" | "xrefs" | "rea_caller_scan_page" => {
                    if let Some(doc) = workspace.active_doc(doc_arg.as_deref()) {
                        let page = doc.program.caller_scan_page(addr, 0);
                        let callers: Vec<String> = page
                            .callers
                            .iter()
                            .map(|c| format!("\"0x{:x}\"", c))
                            .collect();
                        format!(
                            r#"{{"target":"0x{:x}","callers":[{}],"budget_bytes":{}}}"#,
                            page.target_address,
                            callers.join(","),
                            page.budget_bytes
                        )
                    } else {
                        r#"{"callers":[]}"#.into()
                    }
                }
                "procedure_callees" | "resolve_native_call_targets" => {
                    if let Some(doc) = workspace.active_doc(doc_arg.as_deref()) {
                        let targets = doc.program.resolve_native_call_targets(addr);
                        let items: Vec<String> = targets
                            .iter()
                            .map(|t| {
                                format!(
                                    r#"{{"to":"0x{:x}","ref_type":"{:?}","symbol":{}}}"#,
                                    t.to_addr,
                                    t.ref_type,
                                    t.symbol
                                        .as_deref()
                                        .map(escape_json)
                                        .unwrap_or_else(|| "null".into())
                                )
                            })
                            .collect();
                        format!(r#"{{"call_address":"0x{:x}","targets":[{}]}}"#, addr, items.join(","))
                    } else {
                        r#"{"targets":[]}"#.into()
                    }
                }
                "get_comment" | "get_inline_comment" => {
                    let c = workspace
                        .active_doc(doc_arg.as_deref())
                        .and_then(|d| d.program.eol_comments.get(&addr).cloned());
                    format!(
                        r#"{{"address":"0x{:x}","comment":{}}}"#,
                        addr,
                        c.as_deref().map(escape_json).unwrap_or_else(|| "null".into())
                    )
                }
                "set_comment" | "set_inline_comment" => {
                    let c = extract_str_field(trimmed, "comment").unwrap_or_default();
                    if let Some(doc) = workspace.active_doc_mut(doc_arg.as_deref()) {
                        let _ = doc.program.annotate_native_function(addr, None, Some(&c));
                    }
                    format!(r#"{{"address":"0x{:x}","comment_set":true}}"#, addr)
                }
                "get_address_name" => {
                    let n = workspace
                        .active_doc(doc_arg.as_deref())
                        .and_then(|d| d.program.symbol_table.get(&addr).cloned());
                    format!(
                        r#"{{"address":"0x{:x}","name":{}}}"#,
                        addr,
                        n.as_deref().map(escape_json).unwrap_or_else(|| "null".into())
                    )
                }
                "set_address_name" | "set_addresses_names" | "apply_address_names" => {
                    let sym_name = extract_str_field(trimmed, "symbol")
                        .or_else(|| extract_str_field(trimmed, "label"))
                        .unwrap_or_else(|| "renamed_proc".into());
                    if let Some(doc) = workspace.active_doc_mut(doc_arg.as_deref()) {
                        let rep = doc.program.apply_address_names(&[(addr, sym_name)]);
                        format!(
                            r#"{{"applied":{},"rejected":{}}}"#,
                            rep.applied.len(),
                            rep.rejected.len()
                        )
                    } else {
                        r#"{"applied":0,"rejected":1}"#.into()
                    }
                }
                "list_bookmarks" => {
                    let bms: Vec<String> = workspace
                        .active_doc(doc_arg.as_deref())
                        .map(|d| {
                            d.program
                                .bookmarks
                                .iter()
                                .map(|b| {
                                    format!(
                                        r#"{{"address":"0x{:x}","category":{},"comment":{}}}"#,
                                        b.address,
                                        escape_json(&b.category),
                                        escape_json(&b.comment)
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    format!(r#"{{"bookmarks":[{}]}}"#, bms.join(","))
                }
                "set_bookmark" => {
                    let bm_comment = extract_str_field(trimmed, "comment")
                        .unwrap_or_else(|| "MCP bookmark".into());
                    if let Some(doc) = workspace.active_doc_mut(doc_arg.as_deref()) {
                        doc.program.bookmarks.push(GhidraBookmark {
                            address: addr,
                            bookmark_type: "HopperTag".into(),
                            category: "UserBookmark".into(),
                            comment: bm_comment,
                        });
                    }
                    format!(r#"{{"address":"0x{:x}","bookmarked":true}}"#, addr)
                }
                "unset_bookmark" => {
                    if let Some(doc) = workspace.active_doc_mut(doc_arg.as_deref()) {
                        doc.program.bookmarks.retain(|b| b.address != addr);
                    }
                    format!(r#"{{"address":"0x{:x}","removed":true}}"#, addr)
                }
                "compare_procedures" => {
                    let lhs_addr = extract_u64_field(trimmed, "lhs_address").unwrap_or(addr);
                    let rhs_addr = extract_u64_field(trimmed, "rhs_address").unwrap_or(lhs_addr);
                    if let Some(doc) = workspace.active_doc(doc_arg.as_deref()) {
                        let p1 = doc
                            .procedures
                            .get(&lhs_addr)
                            .or_else(|| doc.procedures.values().next());
                        let p2 = doc
                            .procedures
                            .get(&rhs_addr)
                            .or_else(|| doc.procedures.values().last());
                        if let (Some(lhs), Some(rhs)) = (p1, p2) {
                            let diff = compare_procedures(lhs, rhs);
                            format!(
                                r#"{{"lhs":{},"rhs":{},"overall_similarity":{:.4},"cfg_similarity":{:.4},"pcode_similarity":{:.4},"mnemonic_jaccard":{:.4},"matched_blocks":{}}}"#,
                                escape_json(&diff.lhs_name),
                                escape_json(&diff.rhs_name),
                                diff.overall_similarity,
                                diff.cfg_similarity,
                                diff.pcode_similarity,
                                diff.mnemonic_jaccard,
                                diff.matched_blocks.len()
                            )
                        } else {
                            r#"{"error":"no_lifted_procedures"}"#.into()
                        }
                    } else {
                        r#"{"error":"no_document"}"#.into()
                    }
                }
                "export_cfg_svg" => {
                    let fmt = extract_str_field(trimmed, "format").unwrap_or_else(|| "svg".into());
                    if let Some(doc) = workspace.active_doc(doc_arg.as_deref()) {
                        if let Some(proc) = doc
                            .procedures
                            .get(&addr)
                            .or_else(|| doc.procedures.values().next())
                        {
                            let graph = if fmt == "dot" {
                                proc.render_cfg_dot()
                            } else {
                                proc.render_cfg_svg()
                            };
                            format!(
                                r#"{{"procedure":{},"format":{},"content":{}}}"#,
                                escape_json(&proc.name),
                                escape_json(&fmt),
                                escape_json(&graph)
                            )
                        } else {
                            r#"{"error":"procedure_not_found"}"#.into()
                        }
                    } else {
                        r#"{"error":"no_document"}"#.into()
                    }
                }
                "inspect_elf_dependencies" => {
                    let dep = workspace
                        .active_doc(doc_arg.as_deref())
                        .map(|d| d.dependencies_json.clone())
                        .unwrap_or_else(|| r#"{"needed":[]}"#.into());
                    let ev = workspace.record_evidence("inspect_elf_dependencies", &dep);
                    format!(r#"{{"evidence_id":{},"result":{dep}}}"#, escape_json(&ev))
                }
                "inspect_binary_hardening" => {
                    let hard = workspace
                        .active_doc(doc_arg.as_deref())
                        .map(|d| d.hardening_json.clone())
                        .unwrap_or_else(|| r#"{}"#.into());
                    let ev = workspace.record_evidence("inspect_binary_hardening", &hard);
                    format!(r#"{{"evidence_id":{},"result":{hard}}}"#, escape_json(&ev))
                }
                "inspect_bundle_resources" => {
                    let path = extract_str_field(trimmed, "path").unwrap_or_default();
                    match inspect_apple_bundle(Path::new(&path)) {
                        Ok(b) => {
                            let body = format!(
                                r#"{{"evidence_id":{},"plist_format":{},"bundle_id":{},"bundle_name":{},"audio_units":{},"has_pluginkit":{},"has_assets_car":{}}}"#,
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
                                b.audio_units.len(),
                                b.pluginkit.is_some(),
                                b.assets_car.is_some()
                            );
                            workspace
                                .retained_evidence
                                .insert(b.evidence_id.clone(), body.clone());
                            body
                        }
                        Err(e) => format!(r#"{{"error":{}}}"#, escape_json(&e)),
                    }
                }
                "inspect_analysis_view" => {
                    let parent =
                        extract_str_field(trimmed, "parent_evidence_id").unwrap_or_default();
                    match workspace.retained_evidence.get(&parent) {
                        Some(saved) => format!(
                            r#"{{"parent_evidence_id":{},"retained":true,"view":{saved}}}"#,
                            escape_json(&parent)
                        ),
                        None => format!(
                            r#"{{"parent_evidence_id":{},"retained":false}}"#,
                            escape_json(&parent)
                        ),
                    }
                }
                "inspect_native_instruction" => {
                    match workspace
                        .active_doc(doc_arg.as_deref())
                        .and_then(|d| d.program.inspect_native_instruction(addr))
                    {
                        Some(ctx) => format!(
                            r#"{{"address":"0x{:x}","instruction_start":{},"symbol":{},"objc_selector":{},"eol_comment":{},"outgoing_refs_count":{}}}"#,
                            ctx.address,
                            ctx.instruction_start
                                .map(|a| format!("\"0x{:x}\"", a))
                                .unwrap_or_else(|| "null".into()),
                            ctx.symbol
                                .as_deref()
                                .map(escape_json)
                                .unwrap_or_else(|| "null".into()),
                            ctx.objc_selector
                                .as_deref()
                                .map(escape_json)
                                .unwrap_or_else(|| "null".into()),
                            ctx.eol_comment
                                .as_deref()
                                .map(escape_json)
                                .unwrap_or_else(|| "null".into()),
                            ctx.outgoing_refs.len()
                        ),
                        None => format!(r#"{{"address":"0x{:x}","found":false}}"#, addr),
                    }
                }
                "search_procedures" | "search_name" => {
                    let q = extract_str_field(trimmed, "query").unwrap_or_default();
                    let hits = workspace
                        .active_doc(doc_arg.as_deref())
                        .map(|d| d.program.search_procedures(&q, 32))
                        .unwrap_or_default();
                    let items: Vec<String> = hits
                        .iter()
                        .map(|(a, n)| {
                            format!(r#"{{"address":"0x{:x}","name":{}}}"#, a, escape_json(n))
                        })
                        .collect();
                    format!(
                        r#"{{"query":{},"matches":[{}]}}"#,
                        escape_json(&q),
                        items.join(",")
                    )
                }
                "inspect_native_load_image" => {
                    if let Some(doc) = workspace.active_doc(doc_arg.as_deref()) {
                        let info = doc.program.inspect_native_load_image();
                        let raw = format!(
                            r#"{{"program":{},"format":{},"architecture":{},"segments":{},"symbols":{},"objc_stubs":{},"references":{}}}"#,
                            escape_json(&info.program_name),
                            escape_json(&doc.format),
                            escape_json(&doc.architecture),
                            info.segments.len(),
                            info.symbol_count,
                            info.objc_stub_count,
                            info.reference_count
                        );
                        let ev = workspace.record_evidence("inspect_native_load_image", &raw);
                        format!(
                            r#"{{"evidence_id":{},"program":{},"segments":{},"symbols":{},"objc_stubs":{},"references":{}}}"#,
                            escape_json(&ev),
                            escape_json(&info.program_name),
                            info.segments.len(),
                            info.symbol_count,
                            info.objc_stub_count,
                            info.reference_count
                        )
                    } else {
                        summary_json.to_string()
                    }
                }
                "annotate_native_function" => {
                    let comment = extract_str_field(trimmed, "comment");
                    let label = extract_str_field(trimmed, "label");
                    if let Some(doc) = workspace.active_doc_mut(doc_arg.as_deref()) {
                        match doc.program.annotate_native_function(
                            addr,
                            label.as_deref(),
                            comment.as_deref(),
                        ) {
                            Ok(()) => format!(r#"{{"address":"0x{:x}","annotated":true}}"#, addr),
                            Err(e) => format!(
                                r#"{{"address":"0x{:x}","annotated":false,"error":{}}}"#,
                                addr,
                                escape_json(&e)
                            ),
                        }
                    } else {
                        r#"{"annotated":false}"#.into()
                    }
                }
                _ => summary_json.to_string(),
            };
            Some(wrap_tool_text(&id_raw, &payload))
        }
        _ => Some(wrap_tool_text(&id_raw, summary_json)),
    }
}

/// Backward-compatible single-program wrapper around `handle_mcp_workspace_line`.
pub fn handle_mcp_line(
    line: &str,
    summary_json: &str,
    prog: &mut GhidraProgram,
    pseudo: &str,
) -> Option<String> {
    let mut ws = McpWorkspace::with_default_demo();
    if let Some(doc) = ws.documents.get_mut("HopperHybridDemo") {
        doc.program = prog.clone();
        doc.pseudocode_cache = pseudo.to_string();
    }
    let resp = handle_mcp_workspace_line(line, summary_json, &mut ws);
    if let Some(doc) = ws.documents.remove("HopperHybridDemo") {
        *prog = doc.program;
    }
    resp
}

pub fn run_stdio_mcp_loop(summary_json: &str) -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut workspace = McpWorkspace::with_default_demo();

    for line in stdin.lock().lines() {
        let line = line?;
        if let Some(response) = handle_mcp_workspace_line(&line, summary_json, &mut workspace) {
            writeln!(stdout, "{}", response)?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mcp_dispatch_hopper_6_7_multidoc_and_rea_7_2_retained_evidence() {
        let summary = r#"{"engine":"ghidra-hopper-rs","version":"0.4.0","rea":"7.2.0","ghidra":"12.2 PUBLIC / 12.3_DEV","hopper":"6.7.0"}"#;
        let (mut prog, pseudo) = build_active_program();

        let init = handle_mcp_line(
            r#"{"jsonrpc":"2.0","id":42,"method":"initialize"}"#,
            summary,
            &mut prog,
            &pseudo,
        )
        .unwrap();
        assert!(init.contains("\"id\":42"));
        assert!(init.contains("\"ghidra-hopper-rs-mcp\""));

        let mut ws = McpWorkspace::with_default_demo();
        let list = handle_mcp_workspace_line(
            r#"{"jsonrpc":"2.0","id":"req-2","method":"tools/list"}"#,
            summary,
            &mut ws,
        )
        .unwrap();
        assert!(list.contains("\"id\":\"req-2\""));
        assert!(list.contains("list_documents"));
        assert!(list.contains("compare_procedures"));
        assert!(list.contains("export_cfg_svg"));
        assert!(list.contains("inspect_analysis_view"));

        let load_img = handle_mcp_workspace_line(
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"inspect_native_load_image","arguments":{}}}"#,
            summary,
            &mut ws,
        )
        .unwrap();
        assert!(load_img.contains("\"evidence_id\":\"ev_"));
        let ev_id = ws.retained_evidence.keys().next().cloned().unwrap();

        let recall = handle_mcp_workspace_line(
            &format!(
                r#"{{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{{"name":"inspect_analysis_view","arguments":{{"parent_evidence_id":"{ev_id}"}}}}}}"#
            ),
            summary,
            &mut ws,
        )
        .unwrap();
        assert!(recall.contains("\"retained\":true"));

        let diff = handle_mcp_workspace_line(
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"compare_procedures","arguments":{}}}"#,
            summary,
            &mut ws,
        )
        .unwrap();
        assert!(diff.contains("\"overall_similarity\":1.0000"));

        let svg = handle_mcp_workspace_line(
            r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"export_cfg_svg","arguments":{"format":"svg"}}}"#,
            summary,
            &mut ws,
        )
        .unwrap();
        assert!(svg.contains("<svg"));
    }
}
