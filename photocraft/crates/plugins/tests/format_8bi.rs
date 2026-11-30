//! Integration tests for Photoshop `.8bi` C++ image format reader/writer DLLs, multi-DLL
//! companion `.8bf` execution, and shipped Adobe `BMP.8bi` inspection.

use photocraft_color::PixelFormat;
use photocraft_geom::Rect;
use photocraft_plugins::native_vm::{
    BinaryFormat, CompanionLibrary, Filter8bfHost, Format8biHost, GuestArch, GuestOs, ImageBuffer8bf, Limits as VmLimits, PixelDepth8bf, PluginFormat,
};
use photocraft_plugins::{
    Limits, Plugin, inspect_8bi, read_8bi_rgba_f32, read_8bi_rgba_f32_with_companions, registry, write_8bi_rgba_f32, write_8bi_rgba_f32_with_companions,
};
use photocraft_raster::Surface;
use serde_json::json;

fn build_le_pipl(kind_4cc: &[u8; 4], name: &str, category: &str, match_name: &str, ep_win64: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let push_prop = |buf: &mut Vec<u8>, key: &[u8; 4], data: &[u8]| {
        buf.extend_from_slice(b"MIB8");
        buf.extend_from_slice(&[key[3], key[2], key[1], key[0]]);
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(data);
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    };
    push_prop(&mut out, b"kind", &[kind_4cc[3], kind_4cc[2], kind_4cc[1], kind_4cc[0]]);
    let mut pname = vec![name.len() as u8];
    pname.extend_from_slice(name.as_bytes());
    push_prop(&mut out, b"name", &pname);
    let mut pcat = vec![category.len() as u8];
    pcat.extend_from_slice(category.as_bytes());
    push_prop(&mut out, b"catg", &pcat);
    if !match_name.is_empty() {
        let mut pmn = vec![match_name.len() as u8];
        pmn.extend_from_slice(match_name.as_bytes());
        push_prop(&mut out, b"mnam", &pmn);
    }
    let mut pep = ep_win64.as_bytes().to_vec();
    pep.push(0);
    push_prop(&mut out, b"8664", &pep);
    out
}

/// Builds a 64-bit PE32+ (`x86_64`) DLL exporting `export_name` at `.text + export_fn_off`
/// with optional `entry_rva`, `.data` section (RVA `0x2000`), `.edata` (RVA `0x3000`),
/// optional single-import `.idata` (RVA `0x4000`, IAT slot at RVA `0x4080`), and optional
/// `.rsrc` `PiPL` payload (RVA `0x5000`).
fn build_pe64_dll(export_name: &str, export_fn_off: u32, entry_rva: u32, code: &[u8], import: Option<(&str, &str)>, pipl_payload: Option<&[u8]>) -> Vec<u8> {
    let mut img = vec![0u8; 0x6000];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    img[pe..pe + 4].copy_from_slice(b"PE\0\0");
    img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    let mut nsec = 3u16; // .text, .data, .edata
    if import.is_some() {
        nsec += 1;
    }
    if pipl_payload.is_some() {
        nsec += 1;
    }
    img[pe + 6..pe + 8].copy_from_slice(&nsec.to_le_bytes());
    img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
    img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());

    let opt = pe + 24;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
    img[opt + 16..opt + 20].copy_from_slice(&entry_rva.to_le_bytes());
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x7000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());

    let dd = opt + 112;
    // Export directory (index 0) -> RVA 0x3000
    img[dd..dd + 4].copy_from_slice(&0x3000u32.to_le_bytes());
    img[dd + 4..dd + 8].copy_from_slice(&0x0200u32.to_le_bytes());
    // Import directory (index 1) -> RVA 0x4000
    if import.is_some() {
        img[dd + 8..dd + 12].copy_from_slice(&0x4000u32.to_le_bytes());
        img[dd + 12..dd + 16].copy_from_slice(&0x0200u32.to_le_bytes());
    }
    // Resource directory (index 2) -> RVA 0x5000
    if pipl_payload.is_some() {
        img[dd + 16..dd + 20].copy_from_slice(&0x5000u32.to_le_bytes());
        img[dd + 20..dd + 24].copy_from_slice(&0x0800u32.to_le_bytes());
    }

    let sh = opt + 0xF0;
    let write_sec = |buf: &mut [u8], idx: usize, name: &[u8], vsize: u32, rva: u32, raw_sz: u32, raw_off: u32| {
        let o = sh + idx * 40;
        buf[o..o + name.len()].copy_from_slice(name);
        buf[o + 8..o + 12].copy_from_slice(&vsize.to_le_bytes());
        buf[o + 12..o + 16].copy_from_slice(&rva.to_le_bytes());
        buf[o + 16..o + 20].copy_from_slice(&raw_sz.to_le_bytes());
        buf[o + 20..o + 24].copy_from_slice(&raw_off.to_le_bytes());
    };
    let mut sidx = 0usize;
    write_sec(&mut img, sidx, b".text", 0x1000, 0x1000, 0x0800, 0x0400);
    sidx += 1;
    write_sec(&mut img, sidx, b".data", 0x1000, 0x2000, 0x0400, 0x0C00);
    sidx += 1;
    write_sec(&mut img, sidx, b".edata", 0x1000, 0x3000, 0x0400, 0x1000);
    sidx += 1;
    if import.is_some() {
        write_sec(&mut img, sidx, b".idata", 0x1000, 0x4000, 0x0400, 0x1400);
        sidx += 1;
    }
    if pipl_payload.is_some() {
        write_sec(&mut img, sidx, b".rsrc", 0x1000, 0x5000, 0x0800, 0x1800);
    }

    img[0x0400..0x0400 + code.len()].copy_from_slice(code);

    // .edata at raw 0x1000 (RVA 0x3000)
    let eo = 0x1000usize;
    img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 20..eo + 24].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 24..eo + 28].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 28..eo + 32].copy_from_slice(&0x3040u32.to_le_bytes());
    img[eo + 32..eo + 36].copy_from_slice(&0x3044u32.to_le_bytes());
    img[eo + 36..eo + 40].copy_from_slice(&0x3048u32.to_le_bytes());
    img[eo + 0x40..eo + 0x44].copy_from_slice(&(0x1000u32 + export_fn_off).to_le_bytes());
    img[eo + 0x44..eo + 0x48].copy_from_slice(&0x3050u32.to_le_bytes());
    img[eo + 0x48..eo + 0x4A].copy_from_slice(&0u16.to_le_bytes());
    let nb = export_name.as_bytes();
    img[eo + 0x50..eo + 0x50 + nb.len()].copy_from_slice(nb);

    // .idata at raw 0x1400 (RVA 0x4000), IAT slot at RVA 0x4080
    if let Some((dll_name, fn_name)) = import {
        let io = 0x1400usize;
        img[io..io + 4].copy_from_slice(&0x4040u32.to_le_bytes()); // ILT RVA
        img[io + 12..io + 16].copy_from_slice(&0x40A0u32.to_le_bytes()); // DLL Name RVA
        img[io + 16..io + 20].copy_from_slice(&0x4080u32.to_le_bytes()); // IAT RVA
        // ILT[0] & IAT[0] -> Hint/Name at RVA 0x40E0
        img[io + 0x40..io + 0x48].copy_from_slice(&0x40E0u64.to_le_bytes());
        img[io + 0x80..io + 0x88].copy_from_slice(&0x40E0u64.to_le_bytes());
        let db = dll_name.as_bytes();
        img[io + 0xA0..io + 0xA0 + db.len()].copy_from_slice(db);
        let fb = fn_name.as_bytes();
        img[io + 0xE2..io + 0xE2 + fb.len()].copy_from_slice(fb);
    }

    // .rsrc at raw 0x1800 (RVA 0x5000)
    if let Some(payload) = pipl_payload {
        let ro = 0x1800usize;
        img[ro + 14..ro + 16].copy_from_slice(&1u16.to_le_bytes());
        img[ro + 16..ro + 20].copy_from_slice(&10u32.to_le_bytes());
        img[ro + 20..ro + 24].copy_from_slice(&0x8000_0020u32.to_le_bytes());
        img[ro + 0x20 + 14..ro + 0x20 + 16].copy_from_slice(&1u16.to_le_bytes());
        img[ro + 0x20 + 16..ro + 0x20 + 20].copy_from_slice(&16000u32.to_le_bytes());
        img[ro + 0x20 + 20..ro + 0x20 + 24].copy_from_slice(&0x8000_0040u32.to_le_bytes());
        img[ro + 0x40 + 14..ro + 0x40 + 16].copy_from_slice(&1u16.to_le_bytes());
        img[ro + 0x40 + 16..ro + 0x40 + 20].copy_from_slice(&1033u32.to_le_bytes());
        img[ro + 0x40 + 20..ro + 0x40 + 24].copy_from_slice(&0x60u32.to_le_bytes());
        img[ro + 0x60..ro + 0x64].copy_from_slice(&0x5080u32.to_le_bytes());
        img[ro + 0x60 + 4..ro + 0x60 + 8].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        img[ro + 0x80..ro + 0x80 + payload.len()].copy_from_slice(payload);
    }

    img
}

/// Builds a synthetic 64-bit PE32+ `.8bi` reader & writer DLL supporting the `"AC8I"` binary
/// container (`16`-byte header `[magic="AC8I", width:i32, height:i32, depth:i16, planes:i16]` + raw pixels).
fn build_ac8i_format_pe64() -> Vec<u8> {
    let mut c: Vec<u8> = Vec::new();
    // *result_slot = 0
    c.extend_from_slice(&[0x66, 0x41, 0xC7, 0x01, 0x00, 0x00]);
    // cmp ecx, 1 (FMT_READ_START)
    c.extend_from_slice(&[0x83, 0xF9, 0x01]);
    let je_read_start = c.len();
    c.extend_from_slice(&[0x0F, 0x84, 0, 0, 0, 0]);
    // cmp ecx, 2 (FMT_READ_CONTINUE)
    c.extend_from_slice(&[0x83, 0xF9, 0x02]);
    let je_read_cont = c.len();
    c.extend_from_slice(&[0x0F, 0x84, 0, 0, 0, 0]);
    // cmp ecx, 6 (FMT_WRITE_START)
    c.extend_from_slice(&[0x83, 0xF9, 0x06]);
    let je_write_start = c.len();
    c.extend_from_slice(&[0x0F, 0x84, 0, 0, 0, 0]);
    c.push(0xC3); // ret for Prepare / Finish / WriteContinue

    // --- FMT_READ_START ---
    let read_start_pos = c.len();
    c.extend_from_slice(&[0x48, 0x8B, 0x42, 0x70]); // mov rax, [rdx + 0x70] (fileDataPtr)
    c.extend_from_slice(&[0x4C, 0x8B, 0x52, 0x78]); // mov r10, [rdx + 0x78] (fileDataLen)
    c.extend_from_slice(&[0x49, 0x83, 0xFA, 0x10]); // cmp r10, 16
    let jb_eof_1 = c.len();
    c.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x81, 0x38, b'A', b'C', b'8', b'I']); // cmp dword ptr [rax], "AC8I"
    let jne_eof_2 = c.len();
    c.extend_from_slice(&[0x0F, 0x85, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x8B, 0x48, 0x04]); // mov ecx, [rax + 4] (width)
    c.extend_from_slice(&[0x89, 0x4A, 0x30]); // mov [rdx + 0x30], ecx
    c.extend_from_slice(&[0x8B, 0x48, 0x08]); // mov ecx, [rax + 8] (height)
    c.extend_from_slice(&[0x89, 0x4A, 0x2C]); // mov [rdx + 0x2C], ecx
    c.extend_from_slice(&[0x0F, 0xB7, 0x48, 0x0C]); // movzx ecx, word ptr [rax + 12] (depth)
    c.extend_from_slice(&[0x66, 0x89, 0x4A, 0x34]); // mov [rdx + 0x34], cx
    c.extend_from_slice(&[0x0F, 0xB7, 0x48, 0x0E]); // movzx ecx, word ptr [rax + 14] (planes)
    c.extend_from_slice(&[0x66, 0x89, 0x4A, 0x36]); // mov [rdx + 0x36], cx
    c.push(0xC3);

    // --- FMT_READ_CONTINUE ---
    let read_cont_pos = c.len();
    c.extend_from_slice(&[0x48, 0x8B, 0x42, 0x70]); // mov rax, [rdx + 0x70] (fileDataPtr)
    c.extend_from_slice(&[0x4C, 0x8B, 0x52, 0x78]); // mov r10, [rdx + 0x78] (fileDataLen)
    c.extend_from_slice(&[0x4C, 0x8B, 0x5A, 0x58]); // mov r11, [rdx + 0x58] (data)
    c.extend_from_slice(&[0x48, 0x63, 0x4A, 0x2C]); // movsxd rcx, dword ptr [rdx + 0x2C] (height)
    c.extend_from_slice(&[0x4C, 0x63, 0x42, 0x50]); // movsxd r8, dword ptr [rdx + 0x50] (rowBytes)
    c.extend_from_slice(&[0x4C, 0x0F, 0xAF, 0xC1]); // imul r8, rcx (total_bytes)
    c.extend_from_slice(&[0x49, 0x8D, 0x48, 0x10]); // lea rcx, [r8 + 16]
    c.extend_from_slice(&[0x49, 0x39, 0xCA]); // cmp r10, rcx
    let jb_eof_3 = c.len();
    c.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x31, 0xC9]); // xor ecx, ecx
    let rloop_top = c.len();
    c.extend_from_slice(&[0x4C, 0x39, 0xC1]); // cmp rcx, r8
    let jae_rdone = c.len();
    c.extend_from_slice(&[0x0F, 0x83, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x8A, 0x54, 0x08, 0x10]); // mov dl, [rax + rcx + 16]
    c.extend_from_slice(&[0x41, 0x88, 0x14, 0x0B]); // mov [r11 + rcx], dl
    c.extend_from_slice(&[0x48, 0xFF, 0xC1]); // inc rcx
    let back_r = (rloop_top as isize) - ((c.len() + 2) as isize);
    c.extend_from_slice(&[0xEB, back_r as i8 as u8]);
    let rdone_pos = c.len();
    c.push(0xC3);

    // --- FMT_WRITE_START ---
    let write_start_pos = c.len();
    c.extend_from_slice(&[0x48, 0x8B, 0x42, 0x58]); // mov rax, [rdx + 0x58] (data)
    c.extend_from_slice(&[0x4C, 0x8B, 0x5A, 0x70]); // mov r11, [rdx + 0x70] (out_ptr)
    c.extend_from_slice(&[0x4C, 0x8B, 0x92, 0x80, 0x00, 0x00, 0x00]); // mov r10, [rdx + 0x80] (out_cap)
    c.extend_from_slice(&[0x48, 0x63, 0x4A, 0x2C]); // movsxd rcx, dword ptr [rdx + 0x2C] (height)
    c.extend_from_slice(&[0x4C, 0x63, 0x42, 0x50]); // movsxd r8, dword ptr [rdx + 0x50] (rowBytes)
    c.extend_from_slice(&[0x4C, 0x0F, 0xAF, 0xC1]); // imul r8, rcx (total_bytes)
    c.extend_from_slice(&[0x49, 0x8D, 0x48, 0x10]); // lea rcx, [r8 + 16]
    c.extend_from_slice(&[0x49, 0x39, 0xCA]); // cmp r10, rcx
    let jb_eof_4 = c.len();
    c.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x48, 0x89, 0x4A, 0x78]); // mov [rdx + 0x78], rcx (written len)
    c.extend_from_slice(&[0x41, 0xC7, 0x03, b'A', b'C', b'8', b'I']); // mov dword ptr [r11], "AC8I"
    c.extend_from_slice(&[0x8B, 0x4A, 0x30]); // mov ecx, [rdx + 0x30] (width)
    c.extend_from_slice(&[0x41, 0x89, 0x4B, 0x04]); // mov [r11 + 4], ecx
    c.extend_from_slice(&[0x8B, 0x4A, 0x2C]); // mov ecx, [rdx + 0x2C] (height)
    c.extend_from_slice(&[0x41, 0x89, 0x4B, 0x08]); // mov [r11 + 8], ecx
    c.extend_from_slice(&[0x0F, 0xB7, 0x4A, 0x34]); // movzx ecx, word ptr [rdx + 0x34] (depth)
    c.extend_from_slice(&[0x66, 0x41, 0x89, 0x4B, 0x0C]); // mov [r11 + 12], cx
    c.extend_from_slice(&[0x0F, 0xB7, 0x4A, 0x36]); // movzx ecx, word ptr [rdx + 0x36] (planes)
    c.extend_from_slice(&[0x66, 0x41, 0x89, 0x4B, 0x0E]); // mov [r11 + 14], cx
    c.extend_from_slice(&[0x31, 0xC9]); // xor ecx, ecx
    let wloop_top = c.len();
    c.extend_from_slice(&[0x4C, 0x39, 0xC1]); // cmp rcx, r8
    let jae_wdone = c.len();
    c.extend_from_slice(&[0x0F, 0x83, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x8A, 0x14, 0x08]); // mov dl, [rax + rcx]
    c.extend_from_slice(&[0x41, 0x88, 0x54, 0x0B, 0x10]); // mov [r11 + rcx + 16], dl
    c.extend_from_slice(&[0x48, 0xFF, 0xC1]); // inc rcx
    let back_w = (wloop_top as isize) - ((c.len() + 2) as isize);
    c.extend_from_slice(&[0xEB, back_w as i8 as u8]);
    let wdone_pos = c.len();
    c.push(0xC3);

    // --- bad_eof ---
    let bad_eof_pos = c.len();
    c.extend_from_slice(&[0x66, 0x41, 0xC7, 0x01, 0xD9, 0xFF]); // *result = -39
    c.push(0xC3);

    let patch_rel32 = |buf: &mut [u8], pos: usize, target: usize| {
        let rel = (target as i32) - ((pos + 6) as i32);
        buf[pos + 2..pos + 6].copy_from_slice(&rel.to_le_bytes());
    };
    patch_rel32(&mut c, je_read_start, read_start_pos);
    patch_rel32(&mut c, je_read_cont, read_cont_pos);
    patch_rel32(&mut c, je_write_start, write_start_pos);
    patch_rel32(&mut c, jb_eof_1, bad_eof_pos);
    patch_rel32(&mut c, jne_eof_2, bad_eof_pos);
    patch_rel32(&mut c, jb_eof_3, bad_eof_pos);
    patch_rel32(&mut c, jae_rdone, rdone_pos);
    patch_rel32(&mut c, jb_eof_4, bad_eof_pos);
    patch_rel32(&mut c, jae_wdone, wdone_pos);

    let pipl = build_le_pipl(b"8BIF", "ArtCraft AC8I Format", "ArtCraft Formats", "ac8iFormat", "PluginMain");
    build_pe64_dll("PluginMain", 0, 0, &c, None, Some(&pipl))
}

/// Builds a companion shared library (`ColorCore.dll`) + primary `.8bf` (`MultiDllInvert.8bf`) pair:
/// - `ColorCore.dll`'s `DllMain(DLL_PROCESS_ATTACH)` initializes `.data[0] = 0x00FF_FFFF` and exports
///   `InvertCoreRgba(in_ptr, out_ptr, total_bytes)`.
/// - `MultiDllInvert.8bf` imports `ColorCore.dll!InvertCoreRgba` via PE IAT (`0x4080`) and invokes it!
fn build_multi_dll_8bf_pair() -> (Vec<u8>, Vec<u8>) {
    // Companion DLL: DllMain @ RVA 0x1000 (off 0), InvertCoreRgba @ RVA 0x1020 (off 0x20)
    let mut comp_code = vec![0x90u8; 0x20];
    let mut dm: Vec<u8> = Vec::new();
    dm.extend_from_slice(&[0x83, 0xFA, 0x01]); // cmp edx, 1 (DLL_PROCESS_ATTACH)
    dm.extend_from_slice(&[0x75, 0x0A]); // jne +10 -> mov eax, 1
    // mov dword ptr [rip + disp32], 0x00FF_FFFF (target RVA = 0x2000; next RIP = 0x1000 + dm.len() + 10)
    let disp_data_init = 0x2000i32 - (0x1000 + dm.len() as i32 + 10);
    dm.extend_from_slice(&[0xC7, 0x05]);
    dm.extend_from_slice(&disp_data_init.to_le_bytes());
    dm.extend_from_slice(&0x00FF_FFFFu32.to_le_bytes());
    dm.extend_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00]); // mov eax, 1
    dm.push(0xC3); // ret
    comp_code[..dm.len()].copy_from_slice(&dm);

    // InvertCoreRgba @ off 0x20 (RVA 0x1020): rcx=in_ptr, rdx=out_ptr, r8d=total_bytes
    let disp_data_read = 0x2000i32 - (0x1020 + 7);
    comp_code.extend_from_slice(&[0x44, 0x8B, 0x0D]); // mov r9d, [rip + disp32]
    comp_code.extend_from_slice(&disp_data_read.to_le_bytes());
    comp_code.extend_from_slice(&[0x31, 0xC0]); // xor eax, eax
    let loop_top = comp_code.len();
    comp_code.extend_from_slice(&[0x44, 0x39, 0xC0]); // cmp eax, r8d
    comp_code.extend_from_slice(&[0x73, 0x10]); // jae +16 -> ret
    comp_code.extend_from_slice(&[0x44, 0x8B, 0x14, 0x01]); // mov r10d, [rcx + rax]
    comp_code.extend_from_slice(&[0x45, 0x31, 0xCA]); // xor r10d, r9d
    comp_code.extend_from_slice(&[0x44, 0x89, 0x14, 0x02]); // mov [rdx + rax], r10d
    comp_code.extend_from_slice(&[0x83, 0xC0, 0x04]); // add eax, 4
    let back = (loop_top as isize) - ((comp_code.len() + 2) as isize);
    comp_code.extend_from_slice(&[0xEB, back as i8 as u8]);
    comp_code.push(0xC3);

    let companion_dll = build_pe64_dll("InvertCoreRgba", 0x20, 0x1000, &comp_code, None, None);

    // Primary .8bf: PluginMain @ RVA 0x1000 calling IAT slot @ RVA 0x4080
    let mut main_code: Vec<u8> = Vec::new();
    main_code.extend_from_slice(&[0x66, 0x41, 0xC7, 0x01, 0x00, 0x00]); // *result = 0
    main_code.extend_from_slice(&[0x66, 0x83, 0xF9, 0x03]); // cmp cx, 3 (Start)
    let jne_done = main_code.len();
    main_code.extend_from_slice(&[0x0F, 0x85, 0, 0, 0, 0]);
    main_code.push(0x53); // push rbx
    main_code.extend_from_slice(&[0x48, 0x83, 0xEC, 0x20]); // sub rsp, 0x20
    main_code.extend_from_slice(&[0x48, 0x89, 0xD3]); // mov rbx, rdx
    main_code.extend_from_slice(&[0x48, 0x8B, 0x4B, 0x58]); // mov rcx, [rbx + 0x58] (inData)
    main_code.extend_from_slice(&[0x48, 0x8B, 0x53, 0x64]); // mov rdx, [rbx + 0x64] (outData)
    main_code.extend_from_slice(&[0x0F, 0xBF, 0x43, 0x50]); // movsx eax, word ptr [rbx + 0x50] (height)
    main_code.extend_from_slice(&[0x44, 0x8B, 0x43, 0x6C]); // mov r8d, [rbx + 0x6C] (outRowBytes)
    main_code.extend_from_slice(&[0x44, 0x0F, 0xAF, 0xC0]); // imul r8d, eax
    let disp_iat = 0x4080i32 - (0x1000 + main_code.len() as i32 + 6);
    main_code.extend_from_slice(&[0xFF, 0x15]); // call qword ptr [rip + disp_iat]
    main_code.extend_from_slice(&disp_iat.to_le_bytes());
    main_code.extend_from_slice(&[0x48, 0xC7, 0x43, 0x40, 0, 0, 0, 0]); // inRect = 0
    main_code.extend_from_slice(&[0x48, 0xC7, 0x43, 0x4C, 0, 0, 0, 0]); // outRect = 0
    main_code.extend_from_slice(&[0x48, 0x83, 0xC4, 0x20]); // add rsp, 0x20
    main_code.push(0x5B); // pop rbx
    let done_pos = main_code.len();
    main_code.push(0xC3);

    let rel_done = (done_pos as i32) - ((jne_done + 6) as i32);
    main_code[jne_done + 2..jne_done + 6].copy_from_slice(&rel_done.to_le_bytes());

    let pipl = build_le_pipl(b"8BFM", "MultiDLL Invert", "ArtCraft Native", "multiDllInvert", "PluginMain");
    let primary_8bf = build_pe64_dll("PluginMain", 0, 0, &main_code, Some(("ColorCore.dll", "InvertCoreRgba")), Some(&pipl));
    (primary_8bf, companion_dll)
}

#[test]
fn format_8bi_round_trips_write_and_read_across_u8_u16_f32() {
    let dll = build_ac8i_format_pe64();
    let desc = inspect_8bi(&dll, Some("AC8I.8bi")).expect("inspect .8bi");
    assert_eq!(desc.plugin_format, PluginFormat::Photoshop8bi);
    assert_eq!(desc.binary_format, BinaryFormat::Pe64);
    assert_eq!(desc.arch, GuestArch::X86_64);
    assert_eq!(desc.guest_os, GuestOs::Windows);
    assert_eq!(desc.entrypoint_symbol, "PluginMain");
    assert_eq!(desc.pipl.name, "ArtCraft AC8I Format");

    let width = 3u32;
    let height = 2u32;
    let rgba: Vec<f32> = vec![
        0.10, 0.25, 0.75, 1.00, // (0,0)
        0.90, 0.50, 0.20, 0.80, // (1,0)
        0.00, 1.00, 0.40, 0.50, // (2,0)
        0.33, 0.66, 0.99, 1.00, // (0,1)
        0.15, 0.85, 0.35, 0.25, // (1,1)
        0.70, 0.30, 0.10, 1.00, // (2,1)
    ];

    for depth in [PixelDepth8bf::U8, PixelDepth8bf::U16, PixelDepth8bf::F32] {
        let encoded = write_8bi_rgba_f32(&dll, Some("AC8I.8bi"), width, height, &rgba, depth).expect("encode .8bi");
        assert_eq!(&encoded[0..4], b"AC8I");
        let decoded = read_8bi_rgba_f32(&dll, Some("AC8I.8bi"), &encoded).expect("decode .8bi");
        assert_eq!(decoded.width, width);
        assert_eq!(decoded.height, height);
        assert_eq!(decoded.depth, depth);
        let tol = match depth {
            PixelDepth8bf::U8 => 1.5 / 255.0,
            PixelDepth8bf::U16 => 2.0 / 32768.0,
            PixelDepth8bf::F32 => 1e-6,
        };
        for (a, b) in decoded.rgba.iter().zip(rgba.iter()) {
            assert!((a - b).abs() <= tol, "{depth:?} mismatch: got {a}, expected {b}");
        }
    }

    // Also verify Format8biHost + companion-aware helpers and malformed file error reporting:
    let img_buf = ImageBuffer8bf::from_rgba_f32(width, height, rgba.clone(), PixelDepth8bf::U8).expect("img_buf");
    let encoded2 = write_8bi_rgba_f32_with_companions(&dll, Vec::new(), Some("AC8I.8bi"), &img_buf, VmLimits::default()).expect("encode with companions");
    let decoded2 = read_8bi_rgba_f32_with_companions(&dll, Vec::new(), Some("AC8I.8bi"), &encoded2, VmLimits::default()).expect("decode with companions");
    assert_eq!(decoded2.width, width);
    assert!(read_8bi_rgba_f32(&dll, Some("AC8I.8bi"), b"NOT_AC8I_HEADER_BYTES").is_err(), "corrupt magic rejected");
    let host = Format8biHost::from_bytes(dll, Some("AC8I.8bi"), VmLimits::default()).expect("Format8biHost");
    assert_eq!(host.descriptor().plugin_format, PluginFormat::Photoshop8bi);
}

#[test]
fn multi_dll_8bf_executes_with_explicit_and_autodiscovered_companions() {
    let (primary_8bf, companion_dll) = build_multi_dll_8bf_pair();
    let companions = vec![CompanionLibrary { name: "ColorCore.dll".into(), bytes: companion_dll.clone() }];

    // 1. Direct Filter8bfHost::from_bytes_with_companions execution:
    let host = Filter8bfHost::from_bytes_with_companions(primary_8bf.clone(), companions.clone(), Some("MultiDllInvert.8bf"), VmLimits::default())
        .expect("Filter8bfHost::from_bytes_with_companions");
    assert_eq!(host.companions().len(), 1);
    let src_buf = ImageBuffer8bf::from_rgba_f32(2, 1, vec![0.2, 0.4, 0.8, 0.75, 0.0, 1.0, 0.5, 1.0], PixelDepth8bf::U8).expect("src_buf");
    let out_buf = host.execute(&src_buf).expect("execute multi-DLL .8bf");
    assert!((out_buf.samples[0] - 0.8).abs() < 0.02);
    assert!((out_buf.samples[1] - 0.6).abs() < 0.02);
    assert!((out_buf.samples[2] - 0.2).abs() < 0.02);
    assert!((out_buf.samples[3] - 0.75).abs() < 0.02);

    // 2. Plugin::load_with_companions over Surface:
    let plugin = Plugin::load_with_companions(&primary_8bf, companions, Some("MultiDllInvert.8bf"), Limits::default()).expect("load_with_companions");
    let mut s = Surface::new(PixelFormat::RGBA8);
    s.fill_rect(Rect::new(0, 0, 4, 4), &[0.1, 0.3, 0.9, 0.6]);
    let out_surf = plugin.apply(&s, Rect::new(0, 0, 4, 4), None, &json!({})).expect("apply multi-DLL plugin");
    let px = out_surf.pixel(2, 2);
    assert!((px[0] - 0.9).abs() < 0.02);
    assert!((px[1] - 0.7).abs() < 0.02);
    assert!((px[2] - 0.1).abs() < 0.02);
    assert!((px[3] - 0.6).abs() < 0.02);

    // 3. Automatic companion discovery from disk via registry::load_file:
    let dir = std::env::temp_dir().join(format!("pc-multi-dll-8bf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let p_path = dir.join("MultiDllInvert.8bf");
    std::fs::write(&p_path, &primary_8bf).expect("write .8bf");
    std::fs::write(dir.join("ColorCore.dll"), &companion_dll).expect("write companion .dll");

    let disk_plugin = registry::load_file(&p_path, Limits::default()).expect("load_file with auto-discovered companion");
    let out_disk = disk_plugin.apply(&s, Rect::new(0, 0, 4, 4), None, &json!({})).expect("apply disk multi-DLL plugin");
    assert!((out_disk.pixel(1, 1)[0] - 0.9).abs() < 0.02);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inspects_shipped_adobe_bmp_8bi_if_present_on_disk() {
    let bmp_path = std::path::Path::new(r"C:\Program Files\Adobe\Adobe Photoshop 2027\Required\Plug-ins\File Formats\BMP.8bi");
    if !bmp_path.is_file() {
        return;
    }
    let bytes = std::fs::read(bmp_path).expect("read BMP.8bi");
    let desc = inspect_8bi(&bytes, bmp_path.to_str()).expect("inspect shipped BMP.8bi");
    assert_eq!(desc.plugin_format, PluginFormat::Photoshop8bi);
    assert_eq!(desc.binary_format, BinaryFormat::Pe64);
    assert_eq!(desc.arch, GuestArch::X86_64);
    assert!(!desc.entrypoint_symbol.is_empty());
}
