//! End-to-end integration tests for 64-bit Frei0r (`.frei0r`) C/C++ binary filter inspection,
//! parameter marshalling, and execution in `photocraft-plugins`.

use std::collections::BTreeMap;

use photocraft_color::PixelFormat;
use photocraft_geom::Rect;
use photocraft_plugins::native_vm::{BinaryFormat, F0R_COLOR_MODEL_RGBA8888, F0R_PARAM_DOUBLE, F0R_PLUGIN_TYPE_FILTER, GuestArch, GuestOs, PluginFormat};
use photocraft_plugins::{Area, Kind, Limits, Plugin, apply_frei0r_filter, inspect_frei0r, registry};
use photocraft_raster::Surface;
use serde_json::json;

/// Builds a clean-room 64-bit PE32+ (`x86_64`) Frei0r 1.x DLL exporting all 8 standard Frei0r
/// filter entrypoints (`f0r_construct`, `f0r_deinit`, `f0r_destruct`, `f0r_get_param_info`,
/// `f0r_get_plugin_info`, `f0r_init`, `f0r_set_param_value`, `f0r_update`).
///
/// Parameter 0 (`amount`, `F0R_PARAM_DOUBLE`):
/// - When `amount >= 0.5` (the default): inverts RGB (`255 - v`), preserves A.
/// - When `amount < 0.5`: swaps R and B channels, preserves G and A.
fn build_synthetic_pe64_frei0r() -> Vec<u8> {
    let mut code = Vec::new();
    let mut fn_rvas: BTreeMap<&'static str, u32> = BTreeMap::new();

    // 1. f0r_construct(width: ecx, height: edx) -> rax (0x1_8000_3100)
    fn_rvas.insert("f0r_construct", 0x1000 + code.len() as u32);
    code.extend_from_slice(&[
        0x0F, 0xAF, 0xCA, // imul ecx, edx (pixel_count)
        0x48, 0xB8, 0x00, 0x31, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, // mov rax, 0x1_8000_3100
        0x89, 0x08, // mov [rax], ecx
        0x48, 0xBA, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0x3F, // mov rdx, 0.5f64 bits
        0x48, 0x89, 0x50, 0x08, // mov [rax + 8], rdx
        0xC3, // ret
    ]);

    // 2. f0r_deinit() -> eax = 1
    fn_rvas.insert("f0r_deinit", 0x1000 + code.len() as u32);
    code.extend_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);

    // 3. f0r_destruct(inst: rcx)
    fn_rvas.insert("f0r_destruct", 0x1000 + code.len() as u32);
    code.push(0xC3);

    // 4. f0r_get_param_info(info: rcx, idx: edx)
    fn_rvas.insert("f0r_get_param_info", 0x1000 + code.len() as u32);
    code.extend_from_slice(&[
        0x48, 0xB8, 0x80, 0x30, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, // mov rax, &"amount"
        0x48, 0x89, 0x01, // mov [rcx], rax
        0xC7, 0x41, 0x08, 0x01, 0x00, 0x00, 0x00, // mov dword ptr [rcx + 8], F0R_PARAM_DOUBLE
        0x48, 0xB8, 0x90, 0x30, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, // mov rax, &"Effect strength"
        0x48, 0x89, 0x41, 0x10, // mov [rcx + 0x10], rax
        0xC3,
    ]);

    // 5. f0r_get_plugin_info(info: rcx)
    fn_rvas.insert("f0r_get_plugin_info", 0x1000 + code.len() as u32);
    code.extend_from_slice(&[
        0x48, 0xB8, 0x00, 0x30, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, // mov rax, &"Movavi Glow Frei0r"
        0x48, 0x89, 0x01, // [rcx + 0x00] = name
        0x48, 0xB8, 0x20, 0x30, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, // mov rax, &"ArtCraft Studio"
        0x48, 0x89, 0x41, 0x08, // [rcx + 0x08] = author
        0xC7, 0x41, 0x10, 0x00, 0x00, 0x00, 0x00, // [rcx + 0x10] = F0R_PLUGIN_TYPE_FILTER (0)
        0xC7, 0x41, 0x14, 0x01, 0x00, 0x00, 0x00, // [rcx + 0x14] = F0R_COLOR_MODEL_RGBA8888 (1)
        0xC7, 0x41, 0x18, 0x01, 0x00, 0x00, 0x00, // [rcx + 0x18] = frei0r_version (1)
        0xC7, 0x41, 0x1C, 0x01, 0x00, 0x00, 0x00, // [rcx + 0x1C] = major_version (1)
        0xC7, 0x41, 0x20, 0x02, 0x00, 0x00, 0x00, // [rcx + 0x20] = minor_version (2)
        0xC7, 0x41, 0x24, 0x01, 0x00, 0x00, 0x00, // [rcx + 0x24] = num_params (1)
        0x48, 0xB8, 0x40, 0x30, 0x00, 0x80, 0x01, 0x00, 0x00, 0x00, // mov rax, &explanation
        0x48, 0x89, 0x41, 0x28, // [rcx + 0x28] = explanation
        0xC3,
    ]);

    // 6. f0r_init() -> eax = 1
    fn_rvas.insert("f0r_init", 0x1000 + code.len() as u32);
    code.extend_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);

    // 7. f0r_set_param_value(inst: rcx, param: rdx, idx: r8d)
    fn_rvas.insert("f0r_set_param_value", 0x1000 + code.len() as u32);
    code.extend_from_slice(&[
        0x48, 0x8B, 0x02, // mov rax, [rdx]
        0x48, 0x89, 0x41, 0x08, // mov [rcx + 8], rax
        0xC3,
    ]);

    // 8. f0r_update(inst: rcx, time_bits: rdx, inframe: r8, outframe: r9)
    fn_rvas.insert("f0r_update", 0x1000 + code.len() as u32);
    code.extend_from_slice(&[
        0x44, 0x8B, 0x11, // mov r10d, [rcx] (pixel_count)
        0x41, 0xC1, 0xE2, 0x02, // shl r10d, 2 (total_bytes)
        0x8B, 0x41, 0x0C, // mov eax, [rcx + 12] (high 32 bits of f64 amount)
        0x31, 0xD2, // xor edx, edx (offset = 0)
        0x3D, 0x00, 0x00, 0xE0, 0x3F, // cmp eax, 0x3FE0_0000 (0.5f64 high word)
    ]);
    let jb_swap_pos = code.len();
    code.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);

    // invert_loop:
    let inv_top = code.len();
    code.extend_from_slice(&[0x44, 0x39, 0xD2]); // cmp edx, r10d
    let jae_done_inv = code.len();
    code.extend_from_slice(&[0x0F, 0x83, 0, 0, 0, 0]);
    code.extend_from_slice(&[
        0x45, 0x8B, 0x1C, 0x10, // mov r11d, [r8 + rdx]
        0x41, 0x81, 0xF3, 0xFF, 0xFF, 0xFF, 0x00, // xor r11d, 0x00FF_FFFF
        0x45, 0x89, 0x1C, 0x11, // mov [r9 + rdx], r11d
        0x83, 0xC2, 0x04, // add edx, 4
    ]);
    let back_inv = (inv_top as isize) - ((code.len() + 2) as isize);
    code.extend_from_slice(&[0xEB, back_inv as i8 as u8]);

    // swap_loop (amount < 0.5):
    let swap_entry = code.len();
    let swap_top = code.len();
    code.extend_from_slice(&[0x44, 0x39, 0xD2]); // cmp edx, r10d
    let jae_done_swap = code.len();
    code.extend_from_slice(&[0x0F, 0x83, 0, 0, 0, 0]);
    code.extend_from_slice(&[
        0x41, 0x0F, 0xB6, 0x04, 0x10, // movzx eax, byte ptr [r8 + rdx] (R)
        0x45, 0x0F, 0xB6, 0x5C, 0x10, 0x01, // movzx r11d, byte ptr [r8 + rdx + 1] (G)
        0x41, 0x0F, 0xB6, 0x4C, 0x10, 0x02, // movzx ecx, byte ptr [r8 + rdx + 2] (B)
        0x41, 0x88, 0x0C, 0x11, // mov [r9 + rdx], cl (out R = B)
        0x45, 0x88, 0x5C, 0x11, 0x01, // mov [r9 + rdx + 1], r11b (out G = G)
        0x41, 0x88, 0x44, 0x11, 0x02, // mov [r9 + rdx + 2], al (out B = R)
        0x41, 0x0F, 0xB6, 0x44, 0x10, 0x03, // movzx eax, byte ptr [r8 + rdx + 3] (A)
        0x41, 0x88, 0x44, 0x11, 0x03, // mov [r9 + rdx + 3], al (out A = A)
        0x83, 0xC2, 0x04, // add edx, 4
    ]);
    let back_swap = (swap_top as isize) - ((code.len() + 2) as isize);
    code.extend_from_slice(&[0xEB, back_swap as i8 as u8]);

    let done_pos = code.len();
    code.push(0xC3);

    let patch_rel32 = |buf: &mut [u8], pos: usize, target: usize| {
        let rel = (target as i32) - ((pos + 6) as i32);
        buf[pos + 2..pos + 6].copy_from_slice(&rel.to_le_bytes());
    };
    patch_rel32(&mut code, jb_swap_pos, swap_entry);
    patch_rel32(&mut code, jae_done_inv, done_pos);
    patch_rel32(&mut code, jae_done_swap, done_pos);

    // Assemble PE32+ image (.text @ 0x1000, .edata @ 0x2000, .data @ 0x3000)
    let mut img = vec![0u8; 0x1800];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    img[pe..pe + 4].copy_from_slice(b"PE\0\0");
    img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    img[pe + 6..pe + 8].copy_from_slice(&3u16.to_le_bytes());
    img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
    img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());

    let opt = pe + 24;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0200u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x4000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());

    let dd = opt + 112;
    img[dd..dd + 4].copy_from_slice(&0x2000u32.to_le_bytes());
    img[dd + 4..dd + 8].copy_from_slice(&0x0400u32.to_le_bytes());

    let sh = opt + 0xF0;
    let write_sec = |buf: &mut [u8], idx: usize, name: &[u8], vsize: u32, rva: u32, raw_sz: u32, raw_off: u32| {
        let o = sh + idx * 40;
        buf[o..o + name.len()].copy_from_slice(name);
        buf[o + 8..o + 12].copy_from_slice(&vsize.to_le_bytes());
        buf[o + 12..o + 16].copy_from_slice(&rva.to_le_bytes());
        buf[o + 16..o + 20].copy_from_slice(&raw_sz.to_le_bytes());
        buf[o + 20..o + 24].copy_from_slice(&raw_off.to_le_bytes());
    };
    write_sec(&mut img, 0, b".text", 0x1000, 0x1000, 0x0800, 0x0400);
    write_sec(&mut img, 1, b".edata", 0x1000, 0x2000, 0x0400, 0x0C00);
    write_sec(&mut img, 2, b".data", 0x1000, 0x3000, 0x0800, 0x1000);

    img[0x0400..0x0400 + code.len()].copy_from_slice(&code);

    // .edata export directory for all sorted symbols
    let eo = 0x0C00usize;
    let n_syms = fn_rvas.len() as u32;
    let addr_table_rva = 0x2040u32;
    let name_ptr_rva = addr_table_rva + n_syms * 4;
    let ord_table_rva = name_ptr_rva + n_syms * 4;
    let mut str_cursor = (ord_table_rva + n_syms * 2 + 15) & !15;

    img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 20..eo + 24].copy_from_slice(&n_syms.to_le_bytes());
    img[eo + 24..eo + 28].copy_from_slice(&n_syms.to_le_bytes());
    img[eo + 28..eo + 32].copy_from_slice(&addr_table_rva.to_le_bytes());
    img[eo + 32..eo + 36].copy_from_slice(&name_ptr_rva.to_le_bytes());
    img[eo + 36..eo + 40].copy_from_slice(&ord_table_rva.to_le_bytes());

    for (idx, (sym_name, &fn_rva)) in fn_rvas.iter().enumerate() {
        let a_off = eo + (addr_table_rva - 0x2000) as usize + idx * 4;
        let n_off = eo + (name_ptr_rva - 0x2000) as usize + idx * 4;
        let o_off = eo + (ord_table_rva - 0x2000) as usize + idx * 2;
        let s_off = eo + (str_cursor - 0x2000) as usize;
        img[a_off..a_off + 4].copy_from_slice(&fn_rva.to_le_bytes());
        img[n_off..n_off + 4].copy_from_slice(&str_cursor.to_le_bytes());
        img[o_off..o_off + 2].copy_from_slice(&(idx as u16).to_le_bytes());
        let bytes = sym_name.as_bytes();
        img[s_off..s_off + bytes.len()].copy_from_slice(bytes);
        img[s_off + bytes.len()] = 0;
        str_cursor += bytes.len() as u32 + 1;
    }

    // .data strings at 0x3000..0x30FF (file offset 0x1000..)
    let d = 0x1000usize;
    let put_str = |buf: &mut [u8], off: usize, s: &[u8]| {
        buf[d + off..d + off + s.len()].copy_from_slice(s);
    };
    put_str(&mut img, 0x00, b"Movavi Glow Frei0r\0");
    put_str(&mut img, 0x20, b"ArtCraft Studio\0");
    put_str(&mut img, 0x40, b"Parameterized RGB gain/invert Frei0r filter\0");
    put_str(&mut img, 0x80, b"amount\0");
    put_str(&mut img, 0x90, b"Effect strength\0");

    img
}

#[test]
fn synthetic_pe64_frei0r_inspects_and_executes_rgba_buffer() {
    let dll = build_synthetic_pe64_frei0r();

    let summary = inspect_frei0r(&dll, Some("MovaviGlow.frei0r")).expect("inspect_frei0r");
    assert_eq!(summary.binary_format, BinaryFormat::Pe64);
    assert_eq!(summary.arch, GuestArch::X86_64);
    assert_eq!(summary.guest_os, GuestOs::Windows);
    assert_eq!(summary.name, "Movavi Glow Frei0r");
    assert_eq!(summary.author, "ArtCraft Studio");
    assert_eq!(summary.plugin_type, F0R_PLUGIN_TYPE_FILTER);
    assert_eq!(summary.color_model, F0R_COLOR_MODEL_RGBA8888);
    assert_eq!((summary.major_version, summary.minor_version), (1, 2));
    assert_eq!(summary.params.len(), 1);
    assert_eq!(summary.params[0].name, "amount");
    assert_eq!(summary.params[0].param_type, F0R_PARAM_DOUBLE);

    let rgba_in = vec![0.2, 0.4, 0.8, 0.9, 0.6, 0.1, 0.3, 1.0];
    let mut hi_params = BTreeMap::new();
    hi_params.insert("amount".to_string(), 0.9);
    let out_inv = apply_frei0r_filter(&dll, Some("MovaviGlow.frei0r"), 2, 1, &rgba_in, 0.0, &hi_params).expect("apply_frei0r_filter invert");
    assert!((out_inv[0] - 0.8).abs() < 0.02);
    assert!((out_inv[1] - 0.6).abs() < 0.02);
    assert!((out_inv[2] - 0.2).abs() < 0.02);
    assert!((out_inv[3] - 0.9).abs() < 0.02);

    let mut lo_params = BTreeMap::new();
    lo_params.insert("amount".to_string(), 0.2);
    let out_swap = apply_frei0r_filter(&dll, Some("MovaviGlow.frei0r"), 2, 1, &rgba_in, 0.0, &lo_params).expect("apply_frei0r_filter swap");
    assert!((out_swap[0] - 0.8).abs() < 0.02, "R <- B: {out_swap:?}");
    assert!((out_swap[1] - 0.4).abs() < 0.02, "G preserved: {out_swap:?}");
    assert!((out_swap[2] - 0.2).abs() < 0.02, "B <- R: {out_swap:?}");
    assert!((out_swap[3] - 0.9).abs() < 0.02, "A preserved: {out_swap:?}");
}

#[test]
fn synthetic_pe64_frei0r_integrates_with_plugin_runtime_and_folder_registry() {
    let dll = build_synthetic_pe64_frei0r();
    let plugin = Plugin::load(&dll, Limits::default()).expect("Plugin::load Frei0r");
    assert!(plugin.is_native_frei0r());
    assert!(!plugin.is_native_8bf());
    assert_eq!(plugin.native_descriptor().expect("descriptor").plugin_format, PluginFormat::Frei0r);
    assert_eq!(plugin.id(), "frei0r.movavi_glow_frei0r");
    assert_eq!(plugin.manifest().name, "Movavi Glow Frei0r");
    assert_eq!(plugin.manifest().version, "1.2.0");
    assert_eq!(plugin.manifest().kind, Kind::Filter);
    assert_eq!(plugin.manifest().area, Area::Canvas);
    assert_eq!(plugin.manifest().params.len(), 1);
    assert_eq!(plugin.manifest().params[0].0, "amount");

    let mut surf = Surface::new(PixelFormat::RGBA8);
    let canvas = Rect::new(0, 0, 8, 6);
    surf.fill_rect(canvas, &[0.1, 0.5, 0.9, 0.8]);

    let inverted = plugin.apply(&surf, canvas, None, &json!({})).expect("apply default invert");
    let px_inv = inverted.pixel(3, 2);
    assert!((px_inv[0] - 0.9).abs() < 0.02 && (px_inv[2] - 0.1).abs() < 0.02);

    let mut sel = Surface::new(PixelFormat::GRAY8);
    sel.fill_rect(Rect::new(0, 0, 4, 6), &[1.0]);
    let swapped = plugin.apply(&surf, canvas, Some(&sel), &json!({"amount": 0.1})).expect("apply swap with selection");
    let px_sel = swapped.pixel(1, 2);
    assert!((px_sel[0] - 0.9).abs() < 0.02 && (px_sel[2] - 0.1).abs() < 0.02);
    assert_eq!(swapped.pixel(6, 2), surf.pixel(6, 2), "unselected right half untouched");

    let dir = std::env::temp_dir().join(format!("pc-frei0r-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(dir.join("MovaviGlow.frei0r"), &dll).expect("write .frei0r");
    let report = registry::load_folder(&dir).expect("load_folder");
    assert_eq!(report.loaded, ["frei0r.movavi_glow_frei0r"]);
    assert!(registry::get("frei0r.movavi_glow_frei0r").is_some_and(|p| p.is_native_frei0r()));
    registry::remove("frei0r.movavi_glow_frei0r");
    let _ = std::fs::remove_dir_all(&dir);
}
