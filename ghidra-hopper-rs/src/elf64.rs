//! Pure-Rust 64-bit ELF (`x86_64` & `AArch64`) Image Loader, `.eh_frame` DWARF FDE Procedure
//! Discovery, Dynamic Dependency / PLT Stub Synthesizer, and Binary Hardening Inspector.
//!
//! Enables `ghidra-hopper-rs` v0.4.0 to analyze Linux ELF64 executables/shared libraries
//! (including Hopper 6.7.0 `libHopperCore.so`, `hopper_mcp`, Android `.so` plug-ins, and ArtCraft
//! binaries) with the exact same O(1) `ByteType` state machine and REA 7.2.0 `ev_<sha256>`
//! evidence schema as Mach-O and PE32+.

use crate::hopper_types::{read_sleb128, read_uleb128, rea_evidence_id};
use crate::segment::{ByteType, Section, Segment};
use std::collections::{BTreeMap, BTreeSet};

pub const ELF_MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];
pub const ELFCLASS64: u8 = 2;
pub const ELFDATA2LSB: u8 = 1;

pub const ET_REL: u16 = 1;
pub const ET_EXEC: u16 = 2;
pub const ET_DYN: u16 = 3;

pub const EM_X86_64: u16 = 0x003e;
pub const EM_AARCH64: u16 = 0x00b7;

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;
const PT_NOTE: u32 = 4;
const PT_GNU_EH_FRAME: u32 = 0x6474_e550;
const PT_GNU_STACK: u32 = 0x6474_e551;
const PT_GNU_RELRO: u32 = 0x6474_e552;

const PF_X: u32 = 1;
const PF_W: u32 = 2;

const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;
const SHT_RELA: u32 = 4;
const SHT_NOTE: u32 = 7;
const SHT_DYNSYM: u32 = 11;

const DT_NULL: i64 = 0;
const DT_NEEDED: i64 = 1;
const DT_SONAME: i64 = 14;
const DT_RPATH: i64 = 15;
const DT_BIND_NOW: i64 = 24;
const DT_RUNPATH: i64 = 29;
const DT_FLAGS: i64 = 30;
const DT_FLAGS_1: i64 = 0x6fff_fffb;

const DF_BIND_NOW: u64 = 0x8;
const DF_1_NOW: u64 = 0x1;
const DF_1_PIE: u64 = 0x0800_0000;

pub const MAX_ELF_SEGMENT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelroMode {
    None,
    Partial,
    Full,
}

impl RelroMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RelroMode::None => "none",
            RelroMode::Partial => "partial",
            RelroMode::Full => "full",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfHardening {
    pub pie: bool,
    pub nx_stack: bool,
    pub relro: RelroMode,
    pub stack_canary: bool,
    pub fortify_source: bool,
    pub rpath_or_runpath_present: bool,
}

#[derive(Debug, Clone)]
pub struct ElfSectionInfo {
    pub name: String,
    pub sh_type: u32,
    pub sh_flags: u64,
    pub addr: u64,
    pub offset: u64,
    pub size: u64,
    pub link: u32,
    pub entsize: u64,
}

#[derive(Debug, Clone)]
pub struct Elf64Image {
    pub elf_type: u16,
    pub machine: u16,
    pub arch_name: &'static str,
    pub entry_point: u64,
    pub interpreter: Option<String>,
    pub soname: Option<String>,
    pub needed_libs: Vec<String>,
    pub rpaths: Vec<String>,
    pub runpaths: Vec<String>,
    pub gnu_build_id: Option<String>,
    pub sections: Vec<ElfSectionInfo>,
    pub segments: Vec<Segment>,
    pub exported_symbols: BTreeMap<u64, String>,
    pub imported_symbols: Vec<String>,
    pub plt_stubs: BTreeMap<u64, String>,
    pub eh_frame_functions: Vec<u64>,
    pub procedures_marked: usize,
    pub hardening: ElfHardening,
    pub notable_strings: Vec<String>,
    pub evidence_id: String,
}

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let s = buf.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let s = buf.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let s = buf.get(off..off.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn read_i32_le(buf: &[u8], off: usize) -> Option<i32> {
    let s = buf.get(off..off.checked_add(4)?)?;
    Some(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_cstr(strtab: &[u8], offset: usize) -> Option<String> {
    let tail = strtab.get(offset..)?;
    let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len()).min(512);
    if end == 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&tail[..end]).into_owned())
}

impl Elf64Image {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 64 {
            return Err("Binary too small for ELF64 header".into());
        }
        if bytes[..4] != ELF_MAGIC {
            return Err("Missing 0x7F 'ELF' magic".into());
        }
        if bytes[4] != ELFCLASS64 {
            return Err(format!("Expected ELFCLASS64 (2), got {}", bytes[4]));
        }
        if bytes[5] != ELFDATA2LSB {
            return Err(format!("Expected little-endian ELFDATA2LSB (1), got {}", bytes[5]));
        }

        let elf_type = read_u16_le(bytes, 16).ok_or("Truncated e_type")?;
        let machine = read_u16_le(bytes, 18).ok_or("Truncated e_machine")?;
        let arch_name = match machine {
            EM_X86_64 => "x86_64",
            EM_AARCH64 => "arm64",
            _ => "unknown",
        };
        let entry_point = read_u64_le(bytes, 24).ok_or("Truncated e_entry")?;
        let e_phoff = usize::try_from(read_u64_le(bytes, 32).unwrap_or(0)).unwrap_or(0);
        let e_shoff = usize::try_from(read_u64_le(bytes, 40).unwrap_or(0)).unwrap_or(0);
        let e_phentsize = usize::from(read_u16_le(bytes, 54).unwrap_or(0));
        let e_phnum = usize::from(read_u16_le(bytes, 56).unwrap_or(0));
        let e_shentsize = usize::from(read_u16_le(bytes, 58).unwrap_or(0));
        let e_shnum = usize::from(read_u16_le(bytes, 60).unwrap_or(0));
        let e_shstrndx = usize::from(read_u16_le(bytes, 62).unwrap_or(0));

        // 1. Parse Program Headers (`PT_LOAD`, `PT_INTERP`, `PT_DYNAMIC`, `PT_NOTE`, `PT_GNU_*`)
        let mut segments = Vec::new();
        let mut interpreter = None;
        let mut dyn_range: Option<(usize, usize)> = None;
        let mut note_ranges: Vec<(usize, usize)> = Vec::new();
        let mut has_gnu_relro = false;
        let mut nx_stack = true;
        let mut has_eh_frame_hdr = false;

        if e_phoff > 0 && e_phentsize >= 56 {
            for idx in 0..e_phnum.min(128) {
                let Some(ph) = e_phoff.checked_add(idx.saturating_mul(e_phentsize)) else {
                    break;
                };
                if ph.saturating_add(56) > bytes.len() {
                    break;
                }
                let p_type = read_u32_le(bytes, ph).unwrap_or(0);
                let p_flags = read_u32_le(bytes, ph + 4).unwrap_or(0);
                let p_offset = usize::try_from(read_u64_le(bytes, ph + 8).unwrap_or(0)).unwrap_or(0);
                let p_vaddr = read_u64_le(bytes, ph + 16).unwrap_or(0);
                let p_filesz =
                    usize::try_from(read_u64_le(bytes, ph + 32).unwrap_or(0)).unwrap_or(0);

                match p_type {
                    PT_LOAD => {
                        let capped = p_filesz.min(MAX_ELF_SEGMENT_BYTES);
                        let seg_bytes = if p_offset < bytes.len() {
                            let end = p_offset.saturating_add(capped).min(bytes.len());
                            bytes[p_offset..end].to_vec()
                        } else {
                            Vec::new()
                        };
                        let perm_tag = match (p_flags & PF_X != 0, p_flags & PF_W != 0) {
                            (true, false) => "LOAD_RX",
                            (true, true) => "LOAD_RWX",
                            (false, true) => "LOAD_RW",
                            (false, false) => "LOAD_RO",
                        };
                        segments.push(Segment::new(
                            format!("{perm_tag}_{}", segments.len()),
                            p_vaddr,
                            p_offset as u64,
                            seg_bytes,
                        ));
                    }
                    PT_INTERP => {
                        if let Some(s) =
                            bytes.get(p_offset..p_offset.saturating_add(p_filesz.min(512)))
                        {
                            let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
                            if end > 0 {
                                interpreter = Some(String::from_utf8_lossy(&s[..end]).into_owned());
                            }
                        }
                    }
                    PT_DYNAMIC => {
                        dyn_range = Some((p_offset, p_filesz));
                    }
                    PT_NOTE => {
                        note_ranges.push((p_offset, p_filesz));
                    }
                    PT_GNU_STACK => {
                        nx_stack = (p_flags & PF_X) == 0;
                    }
                    PT_GNU_RELRO => {
                        has_gnu_relro = true;
                    }
                    PT_GNU_EH_FRAME => {
                        has_eh_frame_hdr = true;
                    }
                    _ => {}
                }
            }
        }

        // 2. Parse Section Headers
        let mut raw_sections = Vec::new();
        if e_shoff > 0 && e_shentsize >= 64 {
            for idx in 0..e_shnum.min(256) {
                let Some(sh) = e_shoff.checked_add(idx.saturating_mul(e_shentsize)) else {
                    break;
                };
                if sh.saturating_add(64) > bytes.len() {
                    break;
                }
                let name_off = read_u32_le(bytes, sh).unwrap_or(0) as usize;
                let sh_type = read_u32_le(bytes, sh + 4).unwrap_or(0);
                let sh_flags = read_u64_le(bytes, sh + 8).unwrap_or(0);
                let addr = read_u64_le(bytes, sh + 16).unwrap_or(0);
                let offset = read_u64_le(bytes, sh + 24).unwrap_or(0);
                let size = read_u64_le(bytes, sh + 32).unwrap_or(0);
                let link = read_u32_le(bytes, sh + 40).unwrap_or(0);
                let entsize = read_u64_le(bytes, sh + 56).unwrap_or(0);
                raw_sections.push((name_off, sh_type, sh_flags, addr, offset, size, link, entsize));
            }
        }

        let shstrtab: &[u8] = raw_sections
            .get(e_shstrndx)
            .and_then(|s| {
                let off = usize::try_from(s.4).ok()?;
                let sz = usize::try_from(s.5).ok()?;
                bytes.get(off..off.saturating_add(sz))
            })
            .unwrap_or(&[]);

        let mut sections = Vec::with_capacity(raw_sections.len());
        for (name_off, sh_type, sh_flags, addr, offset, size, link, entsize) in raw_sections {
            let name = read_cstr(shstrtab, name_off).unwrap_or_default();
            if addr != 0 && size > 0 {
                if let Some(seg) = segments.iter_mut().find(|seg| seg.contains(addr)) {
                    seg.sections.push(Section {
                        name: name.clone(),
                        start_address: addr,
                        length: size,
                        flags: sh_flags as u32,
                    });
                }
            }
            if sh_type == SHT_NOTE {
                if let (Ok(off), Ok(sz)) = (usize::try_from(offset), usize::try_from(size)) {
                    note_ranges.push((off, sz));
                }
            }
            sections.push(ElfSectionInfo {
                name,
                sh_type,
                sh_flags,
                addr,
                offset,
                size,
                link,
                entsize,
            });
        }

        // Fallback segment if stripped of program headers (`ET_REL` `.o` files)
        if segments.is_empty() {
            let capped = bytes.len().min(MAX_ELF_SEGMENT_BYTES);
            segments.push(Segment::new("ELF_RAW", 0, 0, bytes[..capped].to_vec()));
        }

        // 3. Extract `.note.gnu.build-id`
        let gnu_build_id = parse_gnu_build_id(bytes, &note_ranges);

        // 4. Parse Dynamic Table (`DT_NEEDED`, `DT_SONAME`, `DT_RPATH`, `DT_RUNPATH`, `BIND_NOW`, `PIE`)
        let dynstr_slice = sections
            .iter()
            .find(|s| s.name == ".dynstr" && s.sh_type == SHT_STRTAB)
            .and_then(|s| slice_section(bytes, s))
            .unwrap_or(&[]);

        let mut needed_libs = Vec::new();
        let mut soname = None;
        let mut rpaths = Vec::new();
        let mut runpaths = Vec::new();
        let mut bind_now = false;
        let mut df1_pie = false;

        if let Some((d_off, d_sz)) = dyn_range {
            if let Some(dyn_bytes) = bytes.get(d_off..d_off.saturating_add(d_sz.min(262_144))) {
                for entry in dyn_bytes.chunks_exact(16) {
                    let d_tag = i64::from_le_bytes([
                        entry[0], entry[1], entry[2], entry[3], entry[4], entry[5], entry[6],
                        entry[7],
                    ]);
                    let d_val = u64::from_le_bytes([
                        entry[8], entry[9], entry[10], entry[11], entry[12], entry[13], entry[14],
                        entry[15],
                    ]);
                    if d_tag == DT_NULL {
                        break;
                    }
                    match d_tag {
                        DT_NEEDED => {
                            if let Some(s) = read_cstr(dynstr_slice, d_val as usize) {
                                needed_libs.push(s);
                            }
                        }
                        DT_SONAME => {
                            soname = read_cstr(dynstr_slice, d_val as usize);
                        }
                        DT_RPATH => {
                            if let Some(s) = read_cstr(dynstr_slice, d_val as usize) {
                                rpaths.extend(s.split(':').filter(|p| !p.is_empty()).map(str::to_string));
                            }
                        }
                        DT_RUNPATH => {
                            if let Some(s) = read_cstr(dynstr_slice, d_val as usize) {
                                runpaths.extend(
                                    s.split(':').filter(|p| !p.is_empty()).map(str::to_string),
                                );
                            }
                        }
                        DT_BIND_NOW => bind_now = true,
                        DT_FLAGS if (d_val & DF_BIND_NOW) != 0 => bind_now = true,
                        DT_FLAGS_1 => {
                            if (d_val & DF_1_NOW) != 0 {
                                bind_now = true;
                            }
                            if (d_val & DF_1_PIE) != 0 {
                                df1_pie = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // 5. Parse `.dynsym` and `.symtab` symbols
        let mut exported_symbols = BTreeMap::new();
        let mut imported_set = BTreeSet::new();
        let mut dynsym_names: Vec<Option<String>> = Vec::new();
        let mut stack_canary = false;
        let mut fortify_source = false;

        for sec in &sections {
            if sec.sh_type != SHT_DYNSYM && sec.sh_type != SHT_SYMTAB {
                continue;
            }
            let Some(sym_bytes) = slice_section(bytes, sec) else {
                continue;
            };
            let str_sec = sections
                .get(sec.link as usize)
                .and_then(|s| slice_section(bytes, s))
                .unwrap_or(dynstr_slice);
            let is_dynsym = sec.sh_type == SHT_DYNSYM;

            for (sym_idx, entry) in sym_bytes.chunks_exact(24).take(65_536).enumerate() {
                let st_name = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]) as usize;
                let st_info = entry[4];
                let st_shndx = u16::from_le_bytes([entry[6], entry[7]]);
                let st_value = u64::from_le_bytes([
                    entry[8], entry[9], entry[10], entry[11], entry[12], entry[13], entry[14],
                    entry[15],
                ]);
                let name = read_cstr(str_sec, st_name);
                if is_dynsym && sym_idx == dynsym_names.len() {
                    dynsym_names.push(name.clone());
                }
                let Some(sym_name) = name else {
                    continue;
                };
                if sym_name.contains("__stack_chk_fail") || sym_name.contains("__stack_chk_guard") {
                    stack_canary = true;
                }
                if sym_name.starts_with("__") && sym_name.ends_with("_chk") {
                    fortify_source = true;
                }
                let st_type = st_info & 0x0f;
                if st_shndx == 0 {
                    imported_set.insert(sym_name);
                } else if st_value != 0 && (st_type == 2 || st_type == 10 || st_type == 0) {
                    exported_symbols.entry(st_value).or_insert(sym_name);
                }
            }
        }

        // 6. Synthesize `.plt` / `.plt.sec` stubs from `.rela.plt`
        let plt_sec = sections
            .iter()
            .find(|s| s.name == ".plt.sec")
            .or_else(|| sections.iter().find(|s| s.name == ".plt"));
        let plt_base = plt_sec.map(|s| (s.name.as_str(), s.addr));
        let mut plt_stubs = BTreeMap::new();
        if let Some(rela_plt) = sections
            .iter()
            .find(|s| s.name == ".rela.plt" && s.sh_type == SHT_RELA)
            .and_then(|s| slice_section(bytes, s))
        {
            for (slot_idx, entry) in rela_plt.chunks_exact(24).take(16_384).enumerate() {
                let r_offset = u64::from_le_bytes([
                    entry[0], entry[1], entry[2], entry[3], entry[4], entry[5], entry[6], entry[7],
                ]);
                let r_info = u64::from_le_bytes([
                    entry[8], entry[9], entry[10], entry[11], entry[12], entry[13], entry[14],
                    entry[15],
                ]);
                let sym_idx = (r_info >> 32) as usize;
                if let Some(Some(sym_name)) = dynsym_names.get(sym_idx) {
                    let stub_addr = match plt_base {
                        Some((".plt.sec", base)) if base != 0 => base + (slot_idx as u64) * 16,
                        Some((".plt", base)) if base != 0 => base + ((slot_idx as u64) + 1) * 16,
                        _ => r_offset,
                    };
                    plt_stubs.insert(stub_addr, sym_name.clone());
                }
            }
        }

        // 7. Parse `.eh_frame` DWARF CIE/FDE records to recover stripped function entry points
        let eh_frame_functions = sections
            .iter()
            .find(|s| s.name == ".eh_frame")
            .and_then(|s| slice_section(bytes, s).map(|b| parse_eh_frame_functions(b, s.addr)))
            .unwrap_or_else(|| {
                if has_eh_frame_hdr && entry_point != 0 {
                    vec![entry_point]
                } else {
                    Vec::new()
                }
            });

        // 8. Mark procedure heads (`ByteType::Procedure`) in loaded segments
        let mut proc_addrs: BTreeSet<u64> = exported_symbols.keys().copied().collect();
        for &addr in &eh_frame_functions {
            proc_addrs.insert(addr);
        }
        if entry_point != 0 {
            proc_addrs.insert(entry_point);
        }
        let head_len = if machine == EM_AARCH64 { 4 } else { 1 };
        let mut procedures_marked = 0usize;
        for addr in proc_addrs {
            for seg in &mut segments {
                if seg.mark_as_procedure(addr, head_len) {
                    if let Some(sym) = exported_symbols.get(&addr) {
                        seg.set_name_at_address(addr, sym.clone());
                    }
                    procedures_marked += 1;
                    break;
                }
            }
        }
        for (&plt_addr, sym) in &plt_stubs {
            for seg in &mut segments {
                if seg.set_type_at_address(plt_addr, head_len, ByteType::ExternFunction) {
                    seg.set_name_at_address(plt_addr, format!("plt::{sym}"));
                    break;
                }
            }
        }

        // 9. Hardening summary + notable strings + REA 7.2.0 `ev_<sha256>` Evidence ID
        let relro = match (has_gnu_relro, bind_now) {
            (true, true) => RelroMode::Full,
            (true, false) => RelroMode::Partial,
            (false, _) => RelroMode::None,
        };
        let pie = elf_type == ET_DYN && (df1_pie || interpreter.is_some() || soname.is_some());
        let hardening = ElfHardening {
            pie,
            nx_stack,
            relro,
            stack_canary,
            fortify_source,
            rpath_or_runpath_present: !rpaths.is_empty() || !runpaths.is_empty(),
        };

        let notable_strings = scan_elf_strings(bytes, &sections, 48);
        let evidence_id = rea_evidence_id("elf64_image", bytes);

        Ok(Self {
            elf_type,
            machine,
            arch_name,
            entry_point,
            interpreter,
            soname,
            needed_libs,
            rpaths,
            runpaths,
            gnu_build_id,
            sections,
            segments,
            exported_symbols,
            imported_symbols: imported_set.into_iter().collect(),
            plt_stubs,
            eh_frame_functions,
            procedures_marked,
            hardening,
            notable_strings,
            evidence_id,
        })
    }
}

fn slice_section<'a>(bytes: &'a [u8], sec: &ElfSectionInfo) -> Option<&'a [u8]> {
    let off = usize::try_from(sec.offset).ok()?;
    let sz = usize::try_from(sec.size).ok()?.min(8 * 1024 * 1024);
    bytes.get(off..off.saturating_add(sz))
}

fn parse_gnu_build_id(bytes: &[u8], note_ranges: &[(usize, usize)]) -> Option<String> {
    for &(off, sz) in note_ranges {
        let Some(mut cur) = bytes.get(off..off.saturating_add(sz.min(65_536))) else {
            continue;
        };
        while cur.len() >= 12 {
            let namesz = u32::from_le_bytes([cur[0], cur[1], cur[2], cur[3]]) as usize;
            let descsz = u32::from_le_bytes([cur[4], cur[5], cur[6], cur[7]]) as usize;
            let ntype = u32::from_le_bytes([cur[8], cur[9], cur[10], cur[11]]);
            let name_aligned = (namesz.saturating_add(3)) & !3;
            let desc_aligned = (descsz.saturating_add(3)) & !3;
            let total = 12usize.saturating_add(name_aligned).saturating_add(desc_aligned);
            if total > cur.len() {
                break;
            }
            let name = &cur[12..12 + namesz.min(name_aligned)];
            let desc = &cur[12 + name_aligned..12 + name_aligned + descsz.min(desc_aligned)];
            if ntype == 3 && (name == b"GNU\0" || name == b"GNU") && !desc.is_empty() {
                let mut hex = String::with_capacity(desc.len() * 2);
                for b in desc {
                    hex.push_str(&format!("{b:02x}"));
                }
                return Some(hex);
            }
            cur = &cur[total..];
        }
    }
    None
}

/// Parses DWARF `.eh_frame` CIE (`cie_id == 0`) and FDE records to extract `initial_location` VAs.
fn parse_eh_frame_functions(eh_bytes: &[u8], section_va: u64) -> Vec<u64> {
    let mut cie_encodings: BTreeMap<usize, u8> = BTreeMap::new();
    let mut functions = BTreeSet::new();
    let mut pos = 0usize;

    while pos.saturating_add(4) <= eh_bytes.len() {
        let Some(len32) = read_u32_le(eh_bytes, pos) else {
            break;
        };
        if len32 == 0 {
            break;
        }
        let (record_len, header_len) = if len32 == 0xffff_ffff {
            let Some(len64) = read_u64_le(eh_bytes, pos + 4) else {
                break;
            };
            (usize::try_from(len64).unwrap_or(0), 12usize)
        } else {
            (len32 as usize, 4usize)
        };
        let body_start = pos + header_len;
        let Some(next_pos) = body_start.checked_add(record_len) else {
            break;
        };
        if next_pos > eh_bytes.len() || record_len < 4 {
            break;
        }
        let cie_ptr = read_u32_le(eh_bytes, body_start).unwrap_or(0);
        if cie_ptr == 0 {
            // CIE record: extract `R` pointer encoding from `"zR"` augmentation string
            let enc = parse_cie_fde_encoding(&eh_bytes[body_start..next_pos]).unwrap_or(0x00);
            cie_encodings.insert(pos, enc);
        } else {
            // FDE record: `cie_offset = body_start - cie_ptr`
            let cie_pos = body_start.wrapping_sub(cie_ptr as usize);
            let fde_enc = cie_encodings.get(&cie_pos).copied().unwrap_or(0x1b);
            let pc_field_off = body_start + 4;
            let pc_va = section_va.wrapping_add(pc_field_off as u64);
            if let Some(fn_start) = decode_eh_ptr(eh_bytes, pc_field_off, pc_va, fde_enc) {
                if fn_start != 0 {
                    functions.insert(fn_start);
                }
            }
        }
        pos = next_pos;
    }

    functions.into_iter().collect()
}

fn parse_cie_fde_encoding(cie_body: &[u8]) -> Option<u8> {
    // cie_body: [0..4]=0, [4]=version, [5..]=aug_str\0, code_align(uleb), data_align(sleb), ret_reg(uleb), [aug_len(uleb), aug_data...]
    if cie_body.len() < 8 {
        return None;
    }
    let version = cie_body[4];
    let aug_tail = &cie_body[5..];
    let nul = aug_tail.iter().position(|&b| b == 0)?;
    let aug_str = &aug_tail[..nul];
    let mut cur = 5 + nul + 1;
    let (_, n1) = read_uleb128(cie_body.get(cur..)?)?;
    cur += n1;
    let (_, n2) = read_sleb128(cie_body.get(cur..)?)?;
    cur += n2;
    if version == 1 {
        cur += 1;
    } else {
        let (_, n3) = read_uleb128(cie_body.get(cur..)?)?;
        cur += n3;
    }
    if aug_str.first() != Some(&b'z') {
        return Some(0x00);
    }
    let (_, n_aug) = read_uleb128(cie_body.get(cur..)?)?;
    cur += n_aug;
    for &ch in &aug_str[1..] {
        match ch {
            b'R' => return cie_body.get(cur).copied(),
            b'L' => cur += 1,
            b'P' => {
                let p_enc = *cie_body.get(cur)?;
                cur += 1;
                cur += eh_ptr_size(p_enc, cie_body.get(cur..)?)?;
            }
            b'S' | b'B' => {}
            _ => return None,
        }
    }
    Some(0x00)
}

fn eh_ptr_size(enc: u8, rem: &[u8]) -> Option<usize> {
    match enc & 0x0f {
        0x00 | 0x04 | 0x0c => Some(8),
        0x01 => read_uleb128(rem).map(|(_, n)| n),
        0x02 | 0x0a => Some(2),
        0x03 | 0x0b => Some(4),
        0x09 => read_sleb128(rem).map(|(_, n)| n),
        _ => None,
    }
}

fn decode_eh_ptr(buf: &[u8], off: usize, field_va: u64, enc: u8) -> Option<u64> {
    if enc == 0xff {
        return None;
    }
    let raw: i64 = match enc & 0x0f {
        0x00 | 0x04 => read_u64_le(buf, off)? as i64,
        0x0b => i64::from(read_i32_le(buf, off)?),
        0x03 => i64::from(read_u32_le(buf, off)?),
        0x0c => read_u64_le(buf, off)? as i64,
        0x01 => read_uleb128(buf.get(off..)?)?.0 as i64,
        0x09 => read_sleb128(buf.get(off..)?)?.0,
        _ => return None,
    };
    let val = match enc & 0x70 {
        0x00 => raw as u64,
        0x10 => (field_va as i64).wrapping_add(raw) as u64,
        _ => return None,
    };
    Some(val)
}

fn scan_elf_strings(bytes: &[u8], sections: &[ElfSectionInfo], max_items: usize) -> Vec<String> {
    let ro = sections
        .iter()
        .find(|s| s.name == ".rodata")
        .and_then(|s| slice_section(bytes, s))
        .unwrap_or(&bytes[..bytes.len().min(512 * 1024)]);
    let mut out = Vec::new();
    for part in ro.split(|&b| b == 0) {
        if (6..=120).contains(&part.len()) && part.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
            out.push(String::from_utf8_lossy(part).into_owned());
            if out.len() >= max_items {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_elf64_aarch64() -> Vec<u8> {
        let mut buf = vec![0u8; 0x300];
        // ELF64 Header (64 bytes)
        buf[0..4].copy_from_slice(&ELF_MAGIC);
        buf[4] = ELFCLASS64;
        buf[5] = ELFDATA2LSB;
        buf[6] = 1; // EV_CURRENT
        buf[16..18].copy_from_slice(&ET_DYN.to_le_bytes());
        buf[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes());
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());
        buf[24..32].copy_from_slice(&0x400100u64.to_le_bytes()); // e_entry
        buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        buf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
        buf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        buf[56..58].copy_from_slice(&3u16.to_le_bytes()); // e_phnum

        // PHDR 0: PT_LOAD @ file 0..0x300 -> VA 0x400000
        let ph0 = 64usize;
        buf[ph0..ph0 + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
        buf[ph0 + 4..ph0 + 8].copy_from_slice(&5u32.to_le_bytes()); // R+X
        buf[ph0 + 8..ph0 + 16].copy_from_slice(&0u64.to_le_bytes());
        buf[ph0 + 16..ph0 + 24].copy_from_slice(&0x400000u64.to_le_bytes());
        buf[ph0 + 32..ph0 + 40].copy_from_slice(&0x300u64.to_le_bytes());
        buf[ph0 + 40..ph0 + 48].copy_from_slice(&0x300u64.to_le_bytes());

        // PHDR 1: PT_GNU_RELRO
        let ph1 = 120usize;
        buf[ph1..ph1 + 4].copy_from_slice(&PT_GNU_RELRO.to_le_bytes());

        // PHDR 2: PT_NOTE @ 0x200 (GNU build-id)
        let ph2 = 176usize;
        buf[ph2..ph2 + 4].copy_from_slice(&PT_NOTE.to_le_bytes());
        buf[ph2 + 8..ph2 + 16].copy_from_slice(&0x200u64.to_le_bytes());
        buf[ph2 + 32..ph2 + 40].copy_from_slice(&32u64.to_le_bytes());

        // Code at 0x100 (VA 0x400100): mov w0, #42; ret
        buf[0x100..0x104].copy_from_slice(&0x52800540u32.to_le_bytes());
        buf[0x104..0x108].copy_from_slice(&0xd65f03c0u32.to_le_bytes());

        // Note at 0x200: namesz=4 ("GNU\0"), descsz=16, type=3
        buf[0x200..0x204].copy_from_slice(&4u32.to_le_bytes());
        buf[0x204..0x208].copy_from_slice(&16u32.to_le_bytes());
        buf[0x208..0x20c].copy_from_slice(&3u32.to_le_bytes());
        buf[0x20c..0x210].copy_from_slice(b"GNU\0");
        for i in 0..16u8 {
            buf[0x210 + i as usize] = 0xa0 + i;
        }
        buf
    }

    #[test]
    fn test_elf64_loader_marks_entry_and_extracts_build_id() {
        let raw = build_synthetic_elf64_aarch64();
        let elf = Elf64Image::parse(&raw).unwrap();
        assert_eq!(elf.arch_name, "arm64");
        assert_eq!(elf.entry_point, 0x400100);
        assert_eq!(
            elf.gnu_build_id.as_deref(),
            Some("a0a1a2a3a4a5a6a7a8a9aaabacadaeaf")
        );
        assert_eq!(elf.procedures_marked, 1);
        assert_eq!(elf.hardening.relro, RelroMode::Partial);
        assert!(elf.hardening.nx_stack);
        assert!(elf.evidence_id.starts_with("ev_"));
        assert_eq!(
            elf.segments[0].get_type_at_address(0x400100),
            ByteType::Procedure
        );
        assert_eq!(
            elf.segments[0].get_type_at_address(0x400101),
            ByteType::Next
        );
    }
}
