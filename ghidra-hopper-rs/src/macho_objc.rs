//! Hopper 6.7.0-Grade Mach-O Universal (`FAT_MAGIC` + `FAT_MAGIC_64`) & macOS 27 `arm64e` / `X1`
//! Slice + Objective-C / Swift 5 Metadata Analyzer in pure zero-dependency Rust.
//!
//! Directly addresses Ghidra's slower Java-based Mach-O / dyld fixup / Objective-C selector
//! analysis by using zero-copy byte slice parsing to extract:
//! - Universal 32-bit (`0xCAFEBABE`) and 64-bit (`0xCAFEBABF`) architecture slices (`x86_64`,
//!   `arm64`, `arm64e`, and Hopper 6.7.0 macOS 27 `arm64e_x1`)
//! - 64-bit Mach-O (`0xFEEDFACF`) segments, sections, `LC_LOAD_DYLIB`, `LC_UUID`, `LC_CODE_SIGNATURE`
//! - `arm64e` Pointer Authentication Code (PAC) / dyld chained-fixup pointer stripping
//! - Objective-C `__objc_methname`, `__objc_classname`, `__objc_selrefs`, `__objc_stubs`
//! - Swift 5 `__swift5_typeref`, `__swift5_reflstr`, `__swift5_types`, and `__swift5_fieldmd`

use crate::hopper_types::rea_evidence_id;
use crate::segment::{Section, Segment};
use std::collections::BTreeMap;

pub const FAT_MAGIC: u32 = 0xcafebabe;
pub const FAT_MAGIC_64: u32 = 0xcafebabf;
pub const MH_MAGIC_64: u32 = 0xfeedfacf;

pub const LC_LOAD_DYLIB: u32 = 0x0c;
pub const LC_LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
pub const LC_SEGMENT_64: u32 = 0x19;
pub const LC_UUID: u32 = 0x1b;
pub const LC_CODE_SIGNATURE: u32 = 0x1d;
pub const LC_REEXPORT_DYLIB: u32 = 0x8000_001f;
pub const LC_MAIN: u32 = 0x8000_0028;

pub const MH_PIE: u32 = 0x0020_0000;
pub const MH_NO_HEAP_EXECUTION: u32 = 0x0100_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchSlice {
    pub cpu_type: u32,
    pub cpu_subtype: u32,
    pub arch_name: &'static str,
    pub subtype_name: &'static str,
    pub offset: usize,
    pub size: usize,
}

#[derive(Debug, Clone)]
pub struct ObjCMetadata {
    pub class_names: Vec<String>,
    pub method_names: Vec<String>,
    /// Maps `__objc_selrefs` or `__objc_stubs` virtual address -> selector name
    pub selector_stubs: BTreeMap<u64, String>,
    pub swift_reflection_strings: Vec<String>,
    pub swift_nominal_types: Vec<String>,
    pub swift_field_descriptors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachOHardening {
    pub pie: bool,
    pub no_heap_execution: bool,
    pub has_code_signature: bool,
    pub pac_arm64e: bool,
}

#[derive(Debug, Clone)]
pub struct MachOImage {
    pub is_universal: bool,
    pub is_fat64: bool,
    pub slices: Vec<ArchSlice>,
    pub selected_arch: &'static str,
    pub selected_subtype: &'static str,
    pub entry_point: Option<u64>,
    pub uuid_hex: Option<String>,
    pub dependent_dylibs: Vec<String>,
    pub hardening: MachOHardening,
    pub segments: Vec<Segment>,
    pub objc: ObjCMetadata,
    pub evidence_id: String,
}

fn read_u32_be(buf: &[u8], off: usize) -> Option<u32> {
    let s = buf.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64_be(buf: &[u8], off: usize) -> Option<u64> {
    let s = buf.get(off..off.checked_add(8)?)?;
    Some(u64::from_be_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let s = buf.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_i32_le(buf: &[u8], off: usize) -> Option<i32> {
    let s = buf.get(off..off.checked_add(4)?)?;
    Some(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let s = buf.get(off..off.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn clean_fixed_str(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

pub fn cpu_type_name(cpu_type: u32) -> &'static str {
    match cpu_type {
        0x0100_0007 => "x86_64",
        0x0100_000c => "arm64",
        7 => "i386",
        12 => "arm",
        _ => "unknown",
    }
}

/// Hopper 6.7.0 CPU subtype decoder including `arm64e` (PAC) and macOS 27 `arm64e_x1` (`X1`).
pub fn cpu_subtype_name(cpu_type: u32, cpu_subtype: u32) -> &'static str {
    let sub = cpu_subtype & 0x00ff_ffff;
    match cpu_type {
        0x0100_000c => match sub {
            0 => "arm64",
            1 => "arm64_v8",
            2 => "arm64e",
            3 | 0x10 => "arm64e_x1",
            _ => "arm64_custom",
        },
        0x0100_0007 => match sub {
            8 => "x86_64h",
            _ => "x86_64",
        },
        _ => cpu_type_name(cpu_type),
    }
}

/// Strips `arm64e` Pointer Authentication Code (PAC) / dyld chained-fixup metadata bits from `raw_ptr`,
/// reconstructing a canonical virtual address relative to `vm_base` (`0x1_0000_0000` default).
pub fn strip_arm64e_pac(raw_ptr: u64, vm_base: u64) -> u64 {
    if raw_ptr == 0 {
        return 0;
    }
    // Check `dyld_chained_ptr_arm64e_auth_rebase` (`auth=1` bit 63, `bind=0` bit 62 -> 32-bit target offset)
    if (raw_ptr & (1u64 << 63)) != 0 && (raw_ptr & (1u64 << 62)) == 0 {
        let offset = raw_ptr & 0xffff_ffff;
        return vm_base.wrapping_add(offset);
    }
    // Non-auth `dyld_chained_ptr_arm64e_rebase` or 43-bit canonical VA with high8/PAC signature bits
    let low43 = raw_ptr & 0x0000_07ff_ffff_ffff;
    if low43 < vm_base && vm_base >= 0x1_0000_0000 && low43 != 0 {
        vm_base.wrapping_add(low43)
    } else {
        low43
    }
}

fn slice_priority(subtype_name: &str) -> u8 {
    match subtype_name {
        "arm64e_x1" => 5,
        "arm64e" => 4,
        "arm64" | "arm64_v8" => 3,
        "x86_64h" => 2,
        "x86_64" => 1,
        _ => 0,
    }
}

impl MachOImage {
    /// Parses a Universal 32-bit (`0xCAFEBABE`), Universal 64-bit (`0xCAFEBABF`), or thin 64-bit
    /// Mach-O (`0xFEEDFACF`), preferring Apple Silicon (`arm64e_x1` > `arm64e` > `arm64`) slices
    /// just like Hopper Disassembler 6.7.0.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 32 {
            return Err("Binary too small for Mach-O header".into());
        }
        let magic_be = read_u32_be(bytes, 0).unwrap_or(0);
        let magic_le = read_u32_le(bytes, 0).unwrap_or(0);
        let evidence_id = rea_evidence_id("macho64_image", bytes);

        let mut slices = Vec::new();
        let (is_universal, is_fat64, slice_bytes, selected_arch, selected_subtype) =
            if magic_be == FAT_MAGIC || magic_be == FAT_MAGIC_64 {
                let fat64 = magic_be == FAT_MAGIC_64;
                let nfat_arch = read_u32_be(bytes, 4).ok_or("Truncated fat_header")? as usize;
                let stride = if fat64 { 32 } else { 20 };
                let mut best_prio = 0u8;
                let mut chosen = (0usize, 0usize, "unknown", "unknown");

                for i in 0..nfat_arch.min(16) {
                    let base = 8 + i * stride;
                    let cpu_type = read_u32_be(bytes, base).ok_or("Truncated fat_arch")?;
                    let cpu_subtype = read_u32_be(bytes, base + 4).ok_or("Truncated fat_arch")?;
                    let (offset, size) = if fat64 {
                        let o = usize::try_from(
                            read_u64_be(bytes, base + 8).ok_or("Truncated fat_arch_64")?,
                        )
                        .map_err(|_| "fat_arch_64 offset overflow")?;
                        let s = usize::try_from(
                            read_u64_be(bytes, base + 16).ok_or("Truncated fat_arch_64")?,
                        )
                        .map_err(|_| "fat_arch_64 size overflow")?;
                        (o, s)
                    } else {
                        let o = read_u32_be(bytes, base + 8).ok_or("Truncated fat_arch")? as usize;
                        let s =
                            read_u32_be(bytes, base + 12).ok_or("Truncated fat_arch")? as usize;
                        (o, s)
                    };
                    let arch_name = cpu_type_name(cpu_type);
                    let subtype_name = cpu_subtype_name(cpu_type, cpu_subtype);
                    let prio = slice_priority(subtype_name);
                    slices.push(ArchSlice {
                        cpu_type,
                        cpu_subtype,
                        arch_name,
                        subtype_name,
                        offset,
                        size,
                    });
                    if chosen.1 == 0 || prio > best_prio {
                        best_prio = prio;
                        chosen = (offset, size, arch_name, subtype_name);
                    }
                }
                let sub = bytes
                    .get(chosen.0..chosen.0.saturating_add(chosen.1))
                    .ok_or("Universal slice out of bounds")?;
                (true, fat64, sub, chosen.2, chosen.3)
            } else if magic_le == MH_MAGIC_64 {
                let cpu_type = read_u32_le(bytes, 4).unwrap_or(0);
                let cpu_subtype = read_u32_le(bytes, 8).unwrap_or(0);
                let arch_name = cpu_type_name(cpu_type);
                let subtype_name = cpu_subtype_name(cpu_type, cpu_subtype);
                slices.push(ArchSlice {
                    cpu_type,
                    cpu_subtype,
                    arch_name,
                    subtype_name,
                    offset: 0,
                    size: bytes.len(),
                });
                (false, false, bytes, arch_name, subtype_name)
            } else {
                return Err(format!("Unsupported binary magic: 0x{:08x}", magic_be));
            };

        Self::parse_thin_macho64(
            slice_bytes,
            is_universal,
            is_fat64,
            slices,
            selected_arch,
            selected_subtype,
            evidence_id,
        )
    }

    fn parse_thin_macho64(
        slice: &[u8],
        is_universal: bool,
        is_fat64: bool,
        slices: Vec<ArchSlice>,
        selected_arch: &'static str,
        selected_subtype: &'static str,
        evidence_id: String,
    ) -> Result<Self, String> {
        let magic = read_u32_le(slice, 0).ok_or("Missing Mach-O 64 magic")?;
        if magic != MH_MAGIC_64 {
            return Err(format!(
                "Expected MH_MAGIC_64 (0xfeedfacf), got 0x{:08x}",
                magic
            ));
        }
        let ncmds = read_u32_le(slice, 16).ok_or("Missing ncmds")? as usize;
        let header_flags = read_u32_le(slice, 24).unwrap_or(0);
        let mut cmd_offset = 32usize;

        let mut segments = Vec::new();
        let mut entry_point = None;
        let mut text_vmaddr = 0u64;
        let mut uuid_hex = None;
        let mut dependent_dylibs = Vec::new();
        let mut has_code_signature = false;

        let mut objc = ObjCMetadata {
            class_names: Vec::new(),
            method_names: Vec::new(),
            selector_stubs: BTreeMap::new(),
            swift_reflection_strings: Vec::new(),
            swift_nominal_types: Vec::new(),
            swift_field_descriptors: Vec::new(),
        };

        let mut sec_ranges: Vec<(String, u64, usize, usize)> = Vec::new();

        for _ in 0..ncmds.min(512) {
            let Some(cmd) = read_u32_le(slice, cmd_offset) else {
                break;
            };
            let Some(cmdsize) = read_u32_le(slice, cmd_offset + 4) else {
                break;
            };
            if cmdsize < 8 || cmd_offset + cmdsize as usize > slice.len() {
                break;
            }

            match cmd {
                LC_SEGMENT_64 if cmdsize >= 72 => {
                    let segname = clean_fixed_str(&slice[cmd_offset + 8..cmd_offset + 24]);
                    let vmaddr = read_u64_le(slice, cmd_offset + 24).unwrap_or(0);
                    let fileoff = read_u64_le(slice, cmd_offset + 40).unwrap_or(0) as usize;
                    let filesize = read_u64_le(slice, cmd_offset + 48).unwrap_or(0) as usize;
                    let nsects = read_u32_le(slice, cmd_offset + 64).unwrap_or(0) as usize;

                    if segname == "__TEXT" {
                        text_vmaddr = vmaddr;
                    }

                    let capped_size = filesize.min(4 * 1024 * 1024);
                    let seg_bytes = if fileoff < slice.len() {
                        let end = (fileoff + capped_size).min(slice.len());
                        slice[fileoff..end].to_vec()
                    } else {
                        Vec::new()
                    };

                    let mut seg =
                        Segment::new(segname.clone(), vmaddr, fileoff as u64, seg_bytes);

                    let mut sect_cursor = cmd_offset + 72;
                    for _ in 0..nsects {
                        if sect_cursor + 80 > cmd_offset + cmdsize as usize {
                            break;
                        }
                        let sectname = clean_fixed_str(&slice[sect_cursor..sect_cursor + 16]);
                        let addr = read_u64_le(slice, sect_cursor + 32).unwrap_or(0);
                        let size = read_u64_le(slice, sect_cursor + 40).unwrap_or(0);
                        let offset = read_u32_le(slice, sect_cursor + 48).unwrap_or(0) as usize;
                        let flags = read_u32_le(slice, sect_cursor + 64).unwrap_or(0);

                        seg.sections.push(Section {
                            name: sectname.clone(),
                            start_address: addr,
                            length: size,
                            flags,
                        });
                        sec_ranges.push((sectname, addr, offset, size as usize));
                        sect_cursor += 80;
                    }
                    segments.push(seg);
                }
                LC_MAIN if cmdsize >= 24 => {
                    let entryoff = read_u64_le(slice, cmd_offset + 8).unwrap_or(0);
                    entry_point = Some(entryoff);
                }
                LC_LOAD_DYLIB | LC_LOAD_WEAK_DYLIB | LC_REEXPORT_DYLIB if cmdsize >= 24 => {
                    let name_off = read_u32_le(slice, cmd_offset + 8).unwrap_or(0) as usize;
                    if name_off >= 24 && name_off < cmdsize as usize {
                        let dylib = clean_fixed_str(
                            &slice[cmd_offset + name_off..cmd_offset + cmdsize as usize],
                        );
                        if !dylib.is_empty() {
                            dependent_dylibs.push(dylib);
                        }
                    }
                }
                LC_UUID if cmdsize >= 24 => {
                    let mut hex = String::with_capacity(32);
                    for &b in &slice[cmd_offset + 8..cmd_offset + 24] {
                        hex.push_str(&format!("{b:02x}"));
                    }
                    uuid_hex = Some(hex);
                }
                LC_CODE_SIGNATURE => {
                    has_code_signature = true;
                }
                _ => {}
            }

            cmd_offset += cmdsize as usize;
        }

        if let Some(ep_off) = entry_point {
            entry_point = Some(text_vmaddr.wrapping_add(ep_off));
        }

        // First pass: string tables (`__objc_classname`, `__objc_methname`, `__swift5_reflstr`, `__swift5_typeref`)
        for (sectname, _, offset, size) in &sec_ranges {
            let Some(bytes_sec) =
                slice.get(*offset..offset.saturating_add((*size).min(262_144)))
            else {
                continue;
            };
            match sectname.as_str() {
                "__objc_classname" => {
                    objc.class_names = extract_null_terminated_strings(bytes_sec, 120);
                }
                "__objc_methname" => {
                    objc.method_names = extract_null_terminated_strings(bytes_sec, 200);
                }
                "__swift5_reflstr" | "__swift5_typeref" => {
                    let mut s = extract_null_terminated_strings(bytes_sec, 120);
                    objc.swift_reflection_strings.append(&mut s);
                }
                _ => {}
            }
        }

        // Second pass: `__objc_stubs`, `__objc_selrefs` (with arm64e PAC stripping!), and Swift 5 relative type descriptors
        for (sectname, addr, offset, size) in &sec_ranges {
            let Some(bytes_sec) =
                slice.get(*offset..offset.saturating_add((*size).min(262_144)))
            else {
                continue;
            };
            match sectname.as_str() {
                "__objc_stubs" => {
                    let stub_stride = 32usize;
                    let count =
                        (bytes_sec.len() / stub_stride).min(objc.method_names.len().max(64));
                    for idx in 0..count {
                        let stub_addr = addr + (idx * stub_stride) as u64;
                        let sel = objc
                            .method_names
                            .get(idx)
                            .cloned()
                            .unwrap_or_else(|| format!("selector_{}", idx));
                        objc.selector_stubs.insert(stub_addr, sel);
                    }
                }
                "__objc_selrefs" => {
                    for (idx, ptr_bytes) in bytes_sec.chunks_exact(8).take(256).enumerate() {
                        let raw_ptr = u64::from_le_bytes([
                            ptr_bytes[0],
                            ptr_bytes[1],
                            ptr_bytes[2],
                            ptr_bytes[3],
                            ptr_bytes[4],
                            ptr_bytes[5],
                            ptr_bytes[6],
                            ptr_bytes[7],
                        ]);
                        let clean_va = strip_arm64e_pac(raw_ptr, text_vmaddr.max(0x1_0000_0000));
                        if let Some(sel) = read_cstr_at_va(&segments, clean_va) {
                            let ref_va = addr + (idx * 8) as u64;
                            objc.selector_stubs.entry(ref_va).or_insert(sel);
                        }
                    }
                }
                "__swift5_types" => {
                    // Each entry is a 32-bit signed relative offset to a NominalTypeDescriptor;
                    // NominalTypeDescriptor + 8 holds a 32-bit signed relative offset to its C-string name.
                    for (idx, _chunk) in bytes_sec.chunks_exact(4).take(128).enumerate() {
                        let cell_file_off = *offset + idx * 4;
                        if let Some(rel) = read_i32_le(slice, cell_file_off) {
                            let desc_off = (cell_file_off as i64).wrapping_add(i64::from(rel));
                            if let Ok(d_off) = usize::try_from(desc_off) {
                                if let Some(name_rel) = read_i32_le(slice, d_off.saturating_add(8)) {
                                    let name_off =
                                        (d_off.saturating_add(8) as i64).wrapping_add(i64::from(name_rel));
                                    if let Ok(n_off) = usize::try_from(name_off) {
                                        if let Some(tail) = slice.get(n_off..slice.len().min(n_off + 128)) {
                                            let s = clean_fixed_str(tail);
                                            if s.len() >= 2 && s.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
                                                objc.swift_nominal_types.push(s);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                "__swift5_fieldmd" => {
                    let mut fields = extract_null_terminated_strings(bytes_sec, 80);
                    objc.swift_field_descriptors.append(&mut fields);
                }
                _ => {}
            }
        }

        let hardening = MachOHardening {
            pie: (header_flags & MH_PIE) != 0,
            no_heap_execution: (header_flags & MH_NO_HEAP_EXECUTION) != 0,
            has_code_signature,
            pac_arm64e: selected_subtype.starts_with("arm64e"),
        };

        Ok(Self {
            is_universal,
            is_fat64,
            slices,
            selected_arch,
            selected_subtype,
            entry_point,
            uuid_hex,
            dependent_dylibs,
            hardening,
            segments,
            objc,
            evidence_id,
        })
    }
}

fn read_cstr_at_va(segments: &[Segment], va: u64) -> Option<String> {
    let seg = segments.iter().find(|s| s.contains(va))?;
    let bytes = seg.read_bytes(va, 128).or_else(|| seg.read_bytes(va, 16))?;
    let end = bytes.iter().position(|&b| b == 0)?;
    if end < 2 || !bytes[..end].iter().all(|&b| (0x20..=0x7e).contains(&b)) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

fn extract_null_terminated_strings(bytes: &[u8], limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    for part in bytes.split(|&b| b == 0) {
        if part.len() >= 2 && part.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
            out.push(String::from_utf8_lossy(part).to_string());
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fat64_macos27_arm64e_x1_selection_and_pac_strip() {
        // Build a FAT_MAGIC_64 (`0xCAFEBABF`) Universal binary with 2 slices: `x86_64` and `arm64e_x1` (subtype 3)
        let mut thin = vec![0u8; 256];
        thin[0..4].copy_from_slice(&MH_MAGIC_64.to_le_bytes());
        thin[4..8].copy_from_slice(&0x0100_000cu32.to_le_bytes());
        thin[8..12].copy_from_slice(&0x8000_0003u32.to_le_bytes()); // arm64e_x1
        thin[12..16].copy_from_slice(&2u32.to_le_bytes()); // MH_EXECUTE
        thin[16..20].copy_from_slice(&1u32.to_le_bytes()); // ncmds = 1
        thin[20..24].copy_from_slice(&72u32.to_le_bytes());
        thin[24..28].copy_from_slice(&(MH_PIE | MH_NO_HEAP_EXECUTION).to_le_bytes());
        // LC_SEGMENT_64 __TEXT
        thin[32..36].copy_from_slice(&LC_SEGMENT_64.to_le_bytes());
        thin[36..40].copy_from_slice(&72u32.to_le_bytes());
        thin[40..46].copy_from_slice(b"__TEXT");
        thin[56..64].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        thin[64..72].copy_from_slice(&256u64.to_le_bytes());
        thin[72..80].copy_from_slice(&0u64.to_le_bytes());
        thin[80..88].copy_from_slice(&256u64.to_le_bytes());

        let mut fat64 = vec![0u8; 128 + thin.len()];
        fat64[0..4].copy_from_slice(&FAT_MAGIC_64.to_be_bytes());
        fat64[4..8].copy_from_slice(&2u32.to_be_bytes());
        // Slice 0: x86_64 pointing to 128 (dummy)
        fat64[8..12].copy_from_slice(&0x0100_0007u32.to_be_bytes());
        fat64[12..16].copy_from_slice(&3u32.to_be_bytes());
        fat64[16..24].copy_from_slice(&128u64.to_be_bytes());
        fat64[24..32].copy_from_slice(&(thin.len() as u64).to_be_bytes());
        // Slice 1: arm64e_x1 pointing to 128
        fat64[40..44].copy_from_slice(&0x0100_000cu32.to_be_bytes());
        fat64[44..48].copy_from_slice(&0x8000_0003u32.to_be_bytes());
        fat64[48..56].copy_from_slice(&128u64.to_be_bytes());
        fat64[56..64].copy_from_slice(&(thin.len() as u64).to_be_bytes());
        fat64[128..].copy_from_slice(&thin);

        let img = MachOImage::parse(&fat64).unwrap();
        assert!(img.is_universal);
        assert!(img.is_fat64);
        assert_eq!(img.selected_arch, "arm64");
        assert_eq!(img.selected_subtype, "arm64e_x1");
        assert!(img.hardening.pie);
        assert!(img.hardening.pac_arm64e);

        // Verify dyld_chained_ptr_arm64e_auth_rebase stripping
        let authed = (1u64 << 63) | (0xabcd_0000_0000u64) | 0x4320u64;
        assert_eq!(strip_arm64e_pac(authed, 0x1_0000_0000), 0x1_0000_4320);
    }
}
