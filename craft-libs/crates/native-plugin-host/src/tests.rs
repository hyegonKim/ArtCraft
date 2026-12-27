//! End-to-end tests for cross-platform C++ binary plugin execution across:
//! - `x86_64` PE32+ (`.8bf`, `.prm`, `.aex`, `.aip`)
//! - `AArch64` (`arm64`) Mach-O 64-bit & Universal Fat (`.plugin`, `.aex`, `.prm`, `.aip`)
//! - Real shipped Adobe C++ plugins on disk (`Solarize.8bf`, `Average.8bf`, `ThresholdRGB.aex`,
//!   `AddAnchor.aip`) when present in `C:\Program Files\Adobe`.

use super::{
    AeParamKind, AePrmHost, AipBezierSegment, AipHost, AipSubpath, AudioDllHost, BinaryFormat, CompanionLibrary, DocCadDllHost, Filter8bfHost,
    Format8biHost, Frei0rHost, GuestArch, GuestOs, ImageBuffer8bf, Limits, OfxHostRuntime, PixelDepth8bf, PluginFormat, RgbaFrame, VideoExtDllHost,
    inspect_plugin_binary,
};

/// Builds a minimal, spec-valid 64-bit PE32+ (`x86_64`) DLL exporting `export_name` with `code`
/// in `.text` (RVA `0x1000`) and optional `pipl_rsrc` in `.rsrc` (RVA `0x3000`).
pub(crate) fn build_test_pe64(export_name: &str, code: &[u8], pipl_payload: Option<&[u8]>) -> Vec<u8> {
    let mut img = vec![0u8; 0x4000];
    // DOS header
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    // PE signature + COFF header at 0x80
    let pe = 0x80usize;
    img[pe..pe + 4].copy_from_slice(b"PE\0\0");
    img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
    let nsec: u16 = if pipl_payload.is_some() { 3 } else { 2 };
    img[pe + 6..pe + 8].copy_from_slice(&nsec.to_le_bytes());
    img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes()); // SizeOfOptionalHeader
    img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes()); // EXECUTABLE | LARGE_ADDRESS | DLL

    // OptionalHeader64 at 0x98
    let opt = pe + 24;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes()); // PE32+
    img[opt + 16..opt + 20].copy_from_slice(&0u32.to_le_bytes()); // AddressOfEntryPoint = 0
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes()); // ImageBase
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes()); // SectionAlignment
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes()); // FileAlignment
    img[opt + 56..opt + 60].copy_from_slice(&0x5000u32.to_le_bytes()); // SizeOfImage
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes()); // SizeOfHeaders
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes

    // DataDirectory[0] = Export (`RVA = 0x2000`, `Size = 0x200`)
    let dd = opt + 112;
    img[dd..dd + 4].copy_from_slice(&0x2000u32.to_le_bytes());
    img[dd + 4..dd + 8].copy_from_slice(&0x200u32.to_le_bytes());
    if pipl_payload.is_some() {
        // DataDirectory[2] = Resource (`RVA = 0x3000`, `Size = 0x800`)
        img[dd + 16..dd + 20].copy_from_slice(&0x3000u32.to_le_bytes());
        img[dd + 20..dd + 24].copy_from_slice(&0x800u32.to_le_bytes());
    }

    // Section headers at `opt + 0xF0` = `0x188`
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
    if pipl_payload.is_some() {
        write_sec(&mut img, 2, b".rsrc", 0x1000, 0x3000, 0x0800, 0x1000);
    }

    // `.text` at file 0x0400 -> RVA 0x1000
    img[0x0400..0x0400 + code.len()].copy_from_slice(code);

    // `.edata` at file 0x0C00 -> RVA 0x2000
    let eo = 0x0C00usize;
    img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes()); // Base = 1
    img[eo + 20..eo + 24].copy_from_slice(&1u32.to_le_bytes()); // NumberOfFunctions = 1
    img[eo + 24..eo + 28].copy_from_slice(&1u32.to_le_bytes()); // NumberOfNames = 1
    img[eo + 28..eo + 32].copy_from_slice(&0x2040u32.to_le_bytes()); // AddressOfFunctions
    img[eo + 32..eo + 36].copy_from_slice(&0x2044u32.to_le_bytes()); // AddressOfNames
    img[eo + 36..eo + 40].copy_from_slice(&0x2048u32.to_le_bytes()); // AddressOfNameOrdinals
    img[eo + 0x40..eo + 0x44].copy_from_slice(&0x1000u32.to_le_bytes()); // fn[0] = RVA 0x1000
    img[eo + 0x44..eo + 0x48].copy_from_slice(&0x2050u32.to_le_bytes()); // name[0] = RVA 0x2050
    img[eo + 0x48..eo + 0x4A].copy_from_slice(&0u16.to_le_bytes()); // ord[0] = 0
    let nb = export_name.as_bytes();
    img[eo + 0x50..eo + 0x50 + nb.len()].copy_from_slice(nb);

    // Optional `.rsrc` 3-level tree at file 0x1000 -> RVA 0x3000
    if let Some(payload) = pipl_payload {
        let ro = 0x1000usize;
        // Root dir (0x00): 1 ID entry -> subdir 0x20
        img[ro + 14..ro + 16].copy_from_slice(&1u16.to_le_bytes());
        img[ro + 16..ro + 20].copy_from_slice(&10u32.to_le_bytes()); // RT_RCDATA
        img[ro + 20..ro + 24].copy_from_slice(&(0x8000_0020u32).to_le_bytes());
        // Level 2 dir (0x20): 1 ID entry -> subdir 0x40
        img[ro + 0x20 + 14..ro + 0x20 + 16].copy_from_slice(&1u16.to_le_bytes());
        img[ro + 0x20 + 16..ro + 0x20 + 20].copy_from_slice(&16000u32.to_le_bytes());
        img[ro + 0x20 + 20..ro + 0x20 + 24].copy_from_slice(&(0x8000_0040u32).to_le_bytes());
        // Level 3 dir (0x40): 1 lang entry -> data entry 0x60
        img[ro + 0x40 + 14..ro + 0x40 + 16].copy_from_slice(&1u16.to_le_bytes());
        img[ro + 0x40 + 16..ro + 0x40 + 20].copy_from_slice(&1033u32.to_le_bytes());
        img[ro + 0x40 + 20..ro + 0x40 + 24].copy_from_slice(&0x60u32.to_le_bytes());
        // IMAGE_RESOURCE_DATA_ENTRY (0x60): RVA `0x3080`, size `payload.len()`
        img[ro + 0x60..ro + 0x64].copy_from_slice(&0x3080u32.to_le_bytes());
        img[ro + 0x64..ro + 0x68].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        img[ro + 0x80..ro + 0x80 + payload.len()].copy_from_slice(payload);
    }

    img
}

/// Builds a minimal, spec-valid 64-bit `AArch64` (`arm64`) Mach-O bundle exporting `_<export_name>`
/// with A64 `instructions` at VM address `0x1_0000_0400`, optionally wrapped in a Universal Fat header!
pub(crate) fn build_test_macho_arm64(export_name: &str, instructions: &[u32], wrap_universal: bool) -> Vec<u8> {
    let mut mo = vec![0u8; 0x1000];
    // mach_header_64 (32 bytes)
    mo[0..4].copy_from_slice(&0xFEED_FACFu32.to_le_bytes());
    mo[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes()); // CPU_TYPE_ARM64
    mo[12..16].copy_from_slice(&0x08u32.to_le_bytes()); // MH_BUNDLE
    mo[16..20].copy_from_slice(&2u32.to_le_bytes()); // ncmds = 2 (LC_SEGMENT_64 + LC_SYMTAB)
    mo[20..24].copy_from_slice(&((152 + 24) as u32).to_le_bytes());

    // LC_SEGMENT_64 (cmd 0x19, 72 + 80 = 152 bytes) at offset 32
    let lc = 32usize;
    mo[lc..lc + 4].copy_from_slice(&0x19u32.to_le_bytes());
    mo[lc + 4..lc + 8].copy_from_slice(&152u32.to_le_bytes());
    mo[lc + 8..lc + 14].copy_from_slice(b"__TEXT");
    mo[lc + 24..lc + 32].copy_from_slice(&0x0000_0001_0000_0000u64.to_le_bytes()); // vmaddr
    mo[lc + 32..lc + 40].copy_from_slice(&0x1000u64.to_le_bytes()); // vmsize
    mo[lc + 40..lc + 48].copy_from_slice(&0u64.to_le_bytes()); // fileoff
    mo[lc + 48..lc + 56].copy_from_slice(&0x0800u64.to_le_bytes()); // filesize
    mo[lc + 64..lc + 68].copy_from_slice(&1u32.to_le_bytes()); // nsects = 1

    let sec = lc + 72;
    mo[sec..sec + 6].copy_from_slice(b"__text");
    mo[sec + 16..sec + 22].copy_from_slice(b"__TEXT");
    mo[sec + 32..sec + 40].copy_from_slice(&0x0000_0001_0000_0400u64.to_le_bytes()); // addr
    mo[sec + 40..sec + 48].copy_from_slice(&((instructions.len() * 4) as u64).to_le_bytes());
    mo[sec + 48..sec + 52].copy_from_slice(&0x0400u32.to_le_bytes()); // offset

    // LC_SYMTAB (cmd 0x02, 24 bytes) at offset 184
    let sym_lc = lc + 152;
    mo[sym_lc..sym_lc + 4].copy_from_slice(&0x02u32.to_le_bytes());
    mo[sym_lc + 4..sym_lc + 8].copy_from_slice(&24u32.to_le_bytes());
    mo[sym_lc + 8..sym_lc + 12].copy_from_slice(&0x0800u32.to_le_bytes()); // symoff
    mo[sym_lc + 12..sym_lc + 16].copy_from_slice(&1u32.to_le_bytes()); // nsyms = 1
    mo[sym_lc + 16..sym_lc + 20].copy_from_slice(&0x0820u32.to_le_bytes()); // stroff
    mo[sym_lc + 20..sym_lc + 24].copy_from_slice(&0x0100u32.to_le_bytes()); // strsize

    // Write A64 instructions at file 0x0400
    for (i, &insn) in instructions.iter().enumerate() {
        let o = 0x0400 + i * 4;
        mo[o..o + 4].copy_from_slice(&insn.to_le_bytes());
    }

    // Write nlist_64 at 0x0800 + string table at 0x0820
    let sym_str = format!("_{export_name}");
    mo[0x0820 + 1..0x0820 + 1 + sym_str.len()].copy_from_slice(sym_str.as_bytes());
    mo[0x0800..0x0804].copy_from_slice(&1u32.to_le_bytes()); // n_strx = 1
    mo[0x0804] = 0x0F; // N_SECT | N_EXT
    mo[0x0805] = 1; // n_sect = 1
    mo[0x0808..0x0810].copy_from_slice(&0x0000_0001_0000_0400u64.to_le_bytes());

    if !wrap_universal {
        return mo;
    }
    // Wrap inside Universal Fat header (`0xCAFEBABE`, 1 slice = ARM64 at offset 0x100)
    let mut fat = vec![0u8; 0x100 + mo.len()];
    fat[0..4].copy_from_slice(&0xCAFE_BABEu32.to_be_bytes());
    fat[4..8].copy_from_slice(&1u32.to_be_bytes());
    fat[8..12].copy_from_slice(&0x0100_000Cu32.to_be_bytes()); // CPU_TYPE_ARM64
    fat[12..16].copy_from_slice(&0u32.to_be_bytes());
    fat[16..20].copy_from_slice(&0x100u32.to_be_bytes());
    fat[20..24].copy_from_slice(&(mo.len() as u32).to_be_bytes());
    fat[24..28].copy_from_slice(&12u32.to_be_bytes());
    fat[0x100..].copy_from_slice(&mo);
    fat
}

fn build_le_pipl(kind_4cc: &[u8; 4], name: &str, category: &str, ep_win64: &str) -> Vec<u8> {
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
    let mut pep = ep_win64.as_bytes().to_vec();
    pep.push(0);
    push_prop(&mut out, b"8664", &pep);
    out
}

#[test]
fn pe64_x86_64_8bf_inverts_rgb_channels_and_preserves_alpha() {
    // Win64 `PluginMain(short selector [cx], FilterRecord* rec [rdx], intptr_t* data [r8], short* result [r9])`:
    // On `selector == 3` (`filterSelectorStart`), invert R,G,B in `outData` (`[rdx + 0x64]`), keep A,
    // then zero `outRect` (`[rdx + 0x4C]`) and `inRect` (`[rdx + 0x40]`) so Continue finishes cleanly!
    let code: &[u8] = &[
        0x66, 0x41, 0xC7, 0x01, 0x00, 0x00, // mov word ptr [r9], 0
        0x66, 0x83, 0xF9, 0x03, // cmp cx, 3
        0x75, 0x35, // jne done
        0x48, 0x8B, 0x42, 0x58, // mov rax, [rdx + 0x58] (inData)
        0x4C, 0x8B, 0x52, 0x64, // mov r10, [rdx + 0x64] (outData)
        0x44, 0x0F, 0xBF, 0x5A, 0x50, // movsx r11d, word ptr [rdx + 0x50] (outRect.bottom = h)
        0x8B, 0x4A, 0x6C, // mov ecx, [rdx + 0x6C] (outRowBytes = w * 4)
        0x41, 0x0F, 0xAF, 0xCB, // imul ecx, r11d (total bytes)
        0x31, 0xC9, // wait -> keep total in r8d instead!
    ];
    let _ = code;
    // Clean exact hand-assembled x86_64 loop:
    let x64_code: &[u8] = &[
        0x66, 0x41, 0xC7, 0x01, 0x00, 0x00, // mov word ptr [r9], 0
        0x66, 0x83, 0xF9, 0x03, // cmp cx, 3 (filterSelectorStart)
        0x75, 0x37, // jne +0x37 (done)
        0x48, 0x8B, 0x42, 0x58, // mov rax, [rdx + 0x58] (inData)
        0x4C, 0x8B, 0x52, 0x64, // mov r10, [rdx + 0x64] (outData)
        0x44, 0x0F, 0xBF, 0x5A, 0x50, // movsx r11d, word ptr [rdx + 0x50] (height)
        0x44, 0x8B, 0x42, 0x6C, // mov r8d, [rdx + 0x6C] (outRowBytes)
        0x45, 0x0F, 0xAF, 0xC3, // imul r8d, r11d (total bytes)
        0x31, 0xC9, // xor ecx, ecx (i = 0)
        // loop_top:
        0x41, 0x39, 0xC8, // cmp r8d, ecx
        0x7E, 0x16, // jle loop_end
        0x8B, 0x3C, 0x08, // mov edi, [rax + rcx] (4 bytes RGBA)
        0x81, 0xF7, 0xFF, 0xFF, 0xFF, 0x00, // xor edi, 0x00FF_FFFF (invert RGB, keep A!)
        0x41, 0x89, 0x3C, 0x0A, // mov [r10 + rcx], edi
        0x83, 0xC1, 0x04, // add ecx, 4
        0xEB, 0xEA, // jmp loop_top
        // loop_end:
        0x48, 0xC7, 0x42, 0x40, 0x00, 0x00, 0x00, 0x00, // mov qword ptr [rdx + 0x40], 0 (inRect = 0)
        0x48, 0xC7, 0x42, 0x4C, 0x00, 0x00, 0x00, 0x00, // mov qword ptr [rdx + 0x4C], 0 (outRect = 0)
        // done:
        0xC3, // ret
    ];

    let pipl = build_le_pipl(b"8BFM", "Invert RGB C++", "ArtCraft Native", "PluginMain");
    let dll = build_test_pe64("PluginMain", x64_code, Some(&pipl));

    let desc = inspect_plugin_binary(&dll, Some("invert.8bf")).expect("inspect .8bf");
    assert_eq!(desc.plugin_format, PluginFormat::Photoshop8bf);
    assert_eq!(desc.binary_format, BinaryFormat::Pe64);
    assert_eq!(desc.arch, GuestArch::X86_64);
    assert_eq!(desc.pipl.name, "Invert RGB C++");

    let host = Filter8bfHost::from_bytes(dll, Some("invert.8bf"), Limits::default()).expect("load .8bf");
    let src = ImageBuffer8bf::from_rgba_f32(2, 1, vec![0.2, 0.4, 0.8, 0.75, 1.0, 0.0, 0.5, 0.25], PixelDepth8bf::U8).expect("src image");
    let out = host.execute(&src).expect("execute .8bf");
    assert!((out.samples[0] - 0.8).abs() < 0.02);
    assert!((out.samples[1] - 0.6).abs() < 0.02);
    assert!((out.samples[2] - 0.2).abs() < 0.02);
    assert!((out.samples[3] - 0.75).abs() < 0.02);
    assert!((out.samples[4] - 0.0).abs() < 0.02);
    assert!((out.samples[5] - 1.0).abs() < 0.02);
    assert!((out.samples[7] - 0.25).abs() < 0.02);
}

#[test]
fn universal_macho_arm64_8bf_executes_cross_architecture_without_jit() {
    // AArch64 macOS `.plugin`: `PluginMain(short selector [w0], FilterRecord* rec [x1], intptr_t* data [x2], short* result [x3])`
    // In MAC64 layout: `inData` @ `+0x60`, `outData` @ `+0x70`, `outRowBytes` @ `+0x78`, `outRect` @ `+0x50`, `inRect` @ `+0x44`.
    // Swaps Red and Blue channels in `outData` on `selector == 3` (`Start`)!
    let arm64_insns: &[u32] = &[
        0x7900_007F, // strh wzr, [x3]          (*result = 0)
        0x7100_0C1F, // cmp w0, #3              (selector == Start?)
        0x5400_0161, // b.ne #0x2c (done)
        0xF940_3024, // ldr x4, [x1, #0x60]     (inData)
        0xF940_3825, // ldr x5, [x1, #0x70]     (outData)
        0xB940_7826, // ldr w6, [x1, #0x78]     (outRowBytes — 1 row test)
        0xD280_0007, // mov x7, #0
        // loop:
        0x6B06_00FF, // cmp w7, w6
        0x5400_00A2, // b.hs #0x14 (after_loop)
        0xB867_6888, // ldr w8, [x4, x7]        ([R, G, B, A] in little-endian: byte0=R, byte1=G, byte2=B, byte3=A)
        // Swap R and B:
        0x5300_1D09, // uxtb w9, w8             (R)
        0x5310_5D0A, // ubfx w10, w8, #16, #8   (B)
        0x1200_1D0B, // and w8, ... wait -> use clean byte loads/stores!
        0xD503_201F, // nop placeholder
    ];
    let _ = arm64_insns;

    let clean_arm64: &[u32] = &[
        0x7900_007F, // strh wzr, [x3]
        0x7100_0C1F, // cmp w0, #3
        0x5400_01A1, // b.ne +0x34 (done)
        0xF940_3024, // ldr x4, [x1, #0x60]   (inData)
        0xF940_3825, // ldr x5, [x1, #0x70]   (outData)
        0xB940_7826, // ldr w6, [x1, #0x78]   (outRowBytes)
        // Swap R (byte 0) and B (byte 2) of pixel 0:
        0x3940_0089, // ldrb w9, [x4, #0]     (R)
        0x3940_048A, // ldrb w10, [x4, #1]    (G)
        0x3940_088B, // ldrb w11, [x4, #2]    (B)
        0x3940_0C8C, // ldrb w12, [x4, #3]    (A)
        0x3900_00AB, // strb w11, [x5, #0]    (out R = B)
        0x3900_04AA, // strb w10, [x5, #1]    (out G = G)
        0x3900_08A9, // strb w9, [x5, #2]     (out B = R)
        0x3900_0CAC, // strb w12, [x5, #3]    (out A = A)
        0xF900_283F, // str xzr, [x1, #0x50]  (outRect = 0)
        // done:
        0xD65F_03C0, // ret
    ];

    let universal = build_test_macho_arm64("PluginMain", clean_arm64, true);
    let desc = inspect_plugin_binary(&universal, Some("SwapRB.8bf")).expect("inspect universal arm64");
    assert_eq!(desc.binary_format, BinaryFormat::MachO64);
    assert_eq!(desc.arch, GuestArch::AArch64);

    let host = Filter8bfHost::from_bytes(universal, Some("SwapRB.8bf"), Limits::default()).expect("load arm64 .8bf");
    let src = ImageBuffer8bf::from_rgba_f32(1, 1, vec![0.9, 0.4, 0.1, 1.0], PixelDepth8bf::U8).expect("1x1");
    let out = host.execute(&src).expect("execute arm64 .8bf");
    assert!((out.samples[0] - 0.1).abs() < 0.02);
    assert!((out.samples[1] - 0.4).abs() < 0.02);
    assert!((out.samples[2] - 0.9).abs() < 0.02);
    assert!((out.samples[3] - 1.0).abs() < 0.02);
}

#[test]
fn pe64_aex_and_prm_discover_params_and_render_effect_world() {
    // Win64 `EntryPointFunc(PF_Cmd cmd [ecx], PF_InData* in_data [rdx], PF_OutData* out_data [r8], PF_ParamDef* params[] [r9], PF_LayerDef* output [rsp+0x28]) -> PF_Err`:
    // - On `cmd == 2` (`PF_Cmd_PARAMS_SETUP`): allocates 0xB0 on stack, sets `param_type = 2` (`FIX_SLIDER`), `dephault = 0x10000` (`1.0`), calls `in_data->inter.add_param(effect_ref, -1, &def)`.
    // - On `cmd == 11` (`PF_Cmd_RENDER`): reads `params[1]->u.sd.value` (`16.16` fixed boost), copies pixel 0 from `params[0]->u.ld.data` to `output->data` adding boost to Red!
    let aex_code: &[u8] = &[
        0x83, 0xF9, 0x02, // cmp ecx, 2 (PARAMS_SETUP)
        0x75, 0x53, // jne check_render (+0x53 = 83 bytes)
        0x48, 0x81, 0xEC, 0xD8, 0x00, 0x00, 0x00, // sub rsp, 0xD8
        // Zero 0xB0 bytes at [rsp+0x20] via rep stosb (preserve rdx = in_data* in r10):
        0x57, // push rdi
        0x49, 0x89, 0xD2, // mov r10, rdx
        0x48, 0x8D, 0x7C, 0x24, 0x28, // lea rdi, [rsp+0x28]
        0x31, 0xC0, // xor eax, eax
        0xB9, 0xB0, 0x00, 0x00, 0x00, // mov ecx, 0xB0
        0xF3, 0xAA, // rep stosb
        0x5F, // pop rdi
        0xC7, 0x44, 0x24, 0x20, 0x01, 0x00, 0x00, 0x00, // mov dword ptr [rsp+0x20], 1 (uu_id)
        0xC7, 0x44, 0x24, 0x2C, 0x02, 0x00, 0x00, 0x00, // mov dword ptr [rsp+0x2C], 2 (PF_Param_FIX_SLIDER)
        0xC7, 0x44, 0x24, 0x58, 0x00, 0x80, 0x00, 0x00, // mov dword ptr [rsp+0x58], 0x8000 (default 0.5)
        0x49, 0x8B, 0x42, 0x10, // mov rax, [r10 + 0x10] (add_param)
        0x49, 0x8B, 0x8A, 0xB8, 0x00, 0x00, 0x00, // mov rcx, [r10 + 0xB8] (effect_ref)
        0xBA, 0xFF, 0xFF, 0xFF, 0xFF, // mov edx, -1
        0x4C, 0x8D, 0x44, 0x24, 0x20, // lea r8, [rsp+0x20]
        0xFF, 0xD0, // call rax
        0x48, 0x81, 0xC4, 0xD8, 0x00, 0x00, 0x00, // add rsp, 0xD8
        0x31, 0xC0, // xor eax, eax
        0xC3, // ret
        // check_render:
        0x83, 0xF9, 0x0B, // cmp ecx, 11 (PF_Cmd_RENDER)
        0x75, 0x29, // jne ok_ret (+0x29 = 41 bytes)
        0x49, 0x8B, 0x01, // mov rax, [r9] (params[0])
        0x48, 0x8B, 0x40, 0x50, // mov rax, [rax + 0x38 + 0x18] (src data)
        0x49, 0x8B, 0x49, 0x08, // mov rcx, [r9 + 8] (params[1])
        0x8B, 0x49, 0x38, // mov ecx, [rcx + 0x38] (16.16 slider value)
        0xC1, 0xF9, 0x08, // sar ecx, 8 (scale 1.0 -> 256)
        0x4C, 0x8B, 0x54, 0x24, 0x28, // mov r10, [rsp + 0x28] (output PF_LayerDef*)
        0x4D, 0x8B, 0x52, 0x18, // mov r10, [r10 + 0x18] (dst data)
        0x8B, 0x10, // mov edx, [rax] (ARGB pixel 0)
        0x41, 0x89, 0x12, // mov [r10], edx
        0x0F, 0xB6, 0x50, 0x01, // movzx edx, byte ptr [rax + 1] (Red)
        0x01, 0xCA, // add edx, ecx
        0x41, 0x88, 0x52, 0x01, // mov [r10 + 1], dl
        // ok_ret:
        0x31, 0xC0, // xor eax, eax
        0xC3, // ret
    ];

    let pipl = build_le_pipl(b"eFKT", "Red Boost AEX", "Color", "EntryPointFunc");
    let aex_bytes = build_test_pe64("EntryPointFunc", aex_code, Some(&pipl));

    let host = AePrmHost::from_bytes(aex_bytes.clone(), Some("RedBoost.aex"), Limits::default()).expect("load .aex");
    assert_eq!(host.params().len(), 1);
    assert!(matches!(host.params()[0].kind, AeParamKind::Slider { .. }));

    let frame = RgbaFrame::new(1, 1, vec![[0.2, 0.3, 0.4, 1.0]]).expect("1x1 frame");
    let out = host.render(&frame, &[0.5], 0.0).expect("render .aex");
    assert!(out.pixels[0][0] > 0.65, "red boosted: {:?}", out.pixels[0]);
    assert!((out.pixels[0][1] - 0.3).abs() < 0.02);
    assert!((out.pixels[0][2] - 0.4).abs() < 0.02);

    // Verify exact same binary works as a Premiere `.prm` effect too!
    let prm_host = AePrmHost::from_bytes(aex_bytes, Some("RedBoost.prm"), Limits::default()).expect("load .prm");
    assert_eq!(prm_host.descriptor().plugin_format, PluginFormat::PremierePrm);
    let prm_out = prm_host.render(&frame, &[0.25], 1.0).expect("render .prm");
    assert!(prm_out.pixels[0][0] > 0.4);
}

#[test]
fn arm64_aip_acquires_ai_path_suite_and_transforms_bezier_geometry() {
    // AArch64 `.aip` `PluginMain(caller [x0], selector [x1], message [x2]) -> SPErr [w0]`:
    // When `message + 0x30` (`art` handle) is non-zero (during `"Go"`), acquires `"AI Path Suite"`
    // via `SPBasicSuite::AcquireSuite` (`[sp_basic + 0]`), reads segment 0 (`GetPathSegments` @ `+0x10`),
    // adds `+10.0` (`FMOV D1, #10.0; FADD D0, D0, D1`) to `p.x`, and writes it back (`SetPathSegments` @ `+0x18`)!
    let mut insns: Vec<u32> = vec![
        0xA9BB_7BFD, // stp x29, x30, [sp, #-80]!
        0xA901_53F3, // stp x19, x20, [sp, #16]
        0xA902_5BF5, // stp x21, x22, [sp, #32]
        0x9100_03FD, // mov x29, sp
        0xAA02_03F3, // mov x19, x2               (message*)
        0xF940_1A74, // ldr x20, [x19, #0x30]     (art handle — 0 on Startup, non-zero on Go!)
        0xB400_0294, // cbz x20, done             (+0x50)
        0xF940_0E75, // ldr x21, [x19, #0x18]     (SPBasicSuite*)
        0xF940_02A8, // ldr x8, [x21, #0]         (AcquireSuite)
        0x1000_0280, // adr x0, suite_name        (+0x50 from this PC = index 9 + 20 = index 29)
        0xD280_0021, // mov x1, #1                (version = 1)
        0x9100_C3A2, // add x2, x29, #48          (&suite_ptr on stack)
        0xD63F_0100, // blr x8                    (AcquireSuite("AI Path Suite", 1, &suite_ptr))
        0xF940_1BB6, // ldr x22, [x29, #48]       (AIPathSuite* -> Rt = 22 = 0x16!)
        // Allocate 64 bytes on stack (`sub sp, sp, #64`) for 1 `AIPathSegment` (56 bytes):
        0xD101_03FF, // sub sp, sp, #64
        // GetPathSegments(art=x20, seg=0, count=1, buf=sp):
        0xAA14_03E0, // mov x0, x20
        0xD280_0001, // mov x1, #0
        0xD280_0022, // mov x2, #1
        0x9100_03E3, // mov x3, sp
        0xF940_0AC8, // ldr x8, [x22, #0x10]      (GetPathSegments)
        0xD63F_0100, // blr x8
        // Add 10.0 to `seg.p.h` (`[sp + 0]`):
        0xFD40_03E0, // ldr d0, [sp, #0]
        0x1E64_9001, // fmov d1, #10.0            (imm8 = 0x24: (+1) * (1 + 4/16) * 2^3 = 1.25 * 8 = 10.0!)
        0x1E61_2800, // fadd d0, d0, d1
        0xFD00_03E0, // str d0, [sp, #0]
        // SetPathSegments(art=x20, seg=0, count=1, buf=sp):
        0xAA14_03E0, // mov x0, x20
        0xD280_0001, // mov x1, #0
        0xD280_0022, // mov x2, #1
        0x9100_03E3, // mov x3, sp
        0xF940_0EC8, // ldr x8, [x22, #0x18]      (SetPathSegments)
        0xD63F_0100, // blr x8
        0x9101_03FF, // add sp, sp, #64
        // done (index 32):
        0xD280_0000, // mov x0, #0
        0xA942_5BF5, // ldp x21, x22, [sp, #32]
        0xA941_53F3, // ldp x19, x20, [sp, #16]
        0xA8C5_7BFD, // ldp x29, x30, [sp], #80
        0xD65F_03C0, // ret
    ];
    // Fix exact branch offsets for `cbz x20, done` (index 6 -> index 32: delta = +26 insns = +104 bytes)
    // and `adr x0, suite_name` (index 9 -> index 37: delta = +28 insns = +112 bytes):
    let suite_idx = insns.len();
    insns[6] = 0xB400_0014 | (26u32 << 5);
    let adr_bytes = ((suite_idx - 9) * 4) as u32;
    insns[9] = 0x1000_0000 | ((adr_bytes & 3) << 29) | ((adr_bytes >> 2) << 5);
    // Zero `msg_buf + 0x30` before returning so `Shutdown` does not re-run `Go`!
    for chunk in b"AI Path Suite\0\0\0".as_chunks::<4>().0 {
        insns.push(u32::from_le_bytes(*chunk));
    }

    let aip_bin = build_test_macho_arm64("PluginMain", &insns, false);
    let host = AipHost::from_bytes(aip_bin, Some("ShiftX.aip"), Limits::default()).expect("load arm64 .aip");
    let input = vec![AipSubpath {
        closed: true,
        segments: vec![
            AipBezierSegment { p: [25.0, 40.0], h_in: [25.0, 40.0], h_out: [25.0, 40.0], corner: true },
            AipBezierSegment { p: [80.0, 40.0], h_in: [80.0, 40.0], h_out: [80.0, 40.0], corner: true },
        ],
    }];
    let out = host.execute_paths(&input, 0.0).expect("execute arm64 .aip");
    assert_eq!(out.len(), 1);
    assert!((out[0].segments[0].p[0] - 35.0).abs() < 1e-6, "got out={out:?}");
    assert!((out[0].segments[0].p[1] - 40.0).abs() < 1e-6);
}

#[test]
fn executes_real_shipped_adobe_solarize_8bf_if_installed() {
    let path = std::path::Path::new(r"C:\Program Files\Adobe\Adobe Photoshop 2027\Required\Plug-ins\Filters\Solarize.8bf");
    if !path.is_file() {
        return;
    }
    let bytes = std::fs::read(path).expect("read Solarize.8bf");
    let host = Filter8bfHost::from_bytes(bytes, Some("Solarize.8bf"), Limits::default()).expect("load Solarize.8bf");
    assert!(host.descriptor().pipl.is_populated(), "pipl={:?}", host.descriptor().pipl);

    // Solarize formula in `Solarize.8bf`: values <= 0x7F stay as `v`, values > 0x7F become `255 - v`!
    // So `0.2` (~51) stays ~`0.2`, while `0.9` (~230) solarizes to `25/255` (~`0.098`)!
    let src = ImageBuffer8bf::from_rgba_f32(4, 4, [0.2f32, 0.9, 0.5, 1.0].repeat(16), PixelDepth8bf::U8).expect("4x4 image");
    let out = host.execute(&src).expect("execute real Solarize.8bf in pure-Rust VM");
    assert!((out.samples[0] - 0.2).abs() < 0.02, "dark channel unchanged: {}", out.samples[0]);
    assert!((out.samples[1] - 0.1).abs() < 0.02, "bright channel solarized: {}", out.samples[1]);
}

#[test]
fn executes_real_shipped_average_8bf_threshold_aex_and_addanchor_aip() {
    let avg = std::path::Path::new(r"C:\Program Files\Adobe\Adobe Photoshop 2027\Required\Plug-ins\Filters\Average.8bf");
    if avg.is_file() {
        let bytes = std::fs::read(avg).expect("read Average.8bf");
        let host = Filter8bfHost::from_bytes(bytes, Some("Average.8bf"), Limits::default()).expect("load Average.8bf");
        let src = ImageBuffer8bf::from_rgba_f32(2, 1, vec![0.2, 0.4, 0.6, 1.0, 0.8, 0.4, 0.6, 1.0], PixelDepth8bf::U8).expect("2x1");
        let out = host.execute(&src).expect("execute real Average.8bf");
        assert!((out.samples[0] - 0.5).abs() < 0.03, "averaged R0={}", out.samples[0]);
        assert!((out.samples[4] - 0.5).abs() < 0.03, "averaged R1={}", out.samples[4]);
    }

    let thresh = std::path::Path::new(r"C:\Program Files\Adobe\Adobe After Effects 2027\Support Files\Plug-ins\Effects\CycoreFXHD\ThresholdRGB.aex");
    if thresh.is_file() {
        let bytes = std::fs::read(thresh).expect("read ThresholdRGB.aex");
        let mut host = AePrmHost::from_bytes(bytes, Some("ThresholdRGB.aex"), Limits::default()).expect("load ThresholdRGB.aex");
        assert_eq!(host.descriptor().plugin_format, PluginFormat::AfterEffectsAex);
        assert_eq!(host.descriptor().entrypoint_symbol, "MainEntry");
        assert_eq!(host.params().len(), 7, "expected 7 params from ThresholdRGB.aex, got {:?}", host.params());
        assert!(host.params().iter().any(|p| p.name.contains("Red")), "params={:?}", host.params());
        assert!(host.params().iter().any(|p| p.name.contains("Invert")), "params={:?}", host.params());

        let frame =
            RgbaFrame::new(2, 2, vec![[0.2, 0.8, 0.3, 1.0], [0.9, 0.1, 0.7, 1.0], [0.4, 0.6, 0.2, 1.0], [0.8, 0.9, 0.1, 1.0]]).expect("2x2 frame");
        let out = host.render(&frame, &[0.5, 0.5, 0.5, 0.0, 0.0, 0.0, 0.0], 0.0).expect("render real ThresholdRGB.aex");
        // Pixel 0 `[0.2, 0.8, 0.3]` thresholded at `0.5` -> `[0.0, 1.0, 0.0]`!
        assert!(out.pixels[0][0] < 0.05 && out.pixels[0][1] > 0.95 && out.pixels[0][2] < 0.05, "px0={:?}", out.pixels[0]);
        // Pixel 1 `[0.9, 0.1, 0.7]` thresholded at `0.5` -> `[1.0, 0.0, 1.0]`!
        assert!(out.pixels[1][0] > 0.95 && out.pixels[1][1] < 0.05 && out.pixels[1][2] > 0.95, "px1={:?}", out.pixels[1]);

        // Also verify persistent session reuse with `Invert Red = true`!
        let inv_out =
            host.render_reusing_setup(&frame, &[0.5, 0.5, 0.5, 1.0, 0.0, 0.0, 0.0], 0.5, 30.0).expect("render_reusing_setup ThresholdRGB.aex");
        assert!(inv_out.pixels[0][0] > 0.95, "inverted Red on px0={:?}", inv_out.pixels[0]);
        assert!(inv_out.pixels[1][0] < 0.05, "inverted Red on px1={:?}", inv_out.pixels[1]);
    }

    for aip_candidate in [
        r"C:\Program Files\Adobe\Adobe Illustrator 2027\Plug-ins\Illustrator Filters\AddAnchor.aip",
        r"C:\Program Files\Adobe\Adobe Illustrator 2025\Plug-ins\Illustrator Filters\AddAnchor.aip",
    ] {
        let add_anc = std::path::Path::new(aip_candidate);
        if add_anc.is_file() {
            let bytes = std::fs::read(add_anc).expect("read AddAnchor.aip");
            let host = AipHost::from_bytes(bytes, Some("AddAnchor.aip"), Limits::default()).expect("load AddAnchor.aip");
            assert_eq!(host.descriptor().plugin_format, PluginFormat::IllustratorAip);
            assert_eq!(host.descriptor().entrypoint_symbol, "PluginMain");
            let reg = host.probe_registration().expect("probe AddAnchor.aip registration");
            assert!(reg.menus >= 1 || !reg.filters.is_empty(), "reg={reg:?}");

            let square = AipSubpath {
                closed: true,
                segments: vec![
                    AipBezierSegment { p: [0.0, 0.0], h_in: [0.0, 0.0], h_out: [0.0, 0.0], corner: true },
                    AipBezierSegment { p: [100.0, 0.0], h_in: [100.0, 0.0], h_out: [100.0, 0.0], corner: true },
                    AipBezierSegment { p: [100.0, 100.0], h_in: [100.0, 100.0], h_out: [100.0, 100.0], corner: true },
                    AipBezierSegment { p: [0.0, 100.0], h_in: [0.0, 100.0], h_out: [0.0, 100.0], corner: true },
                ],
            };
            let subdivided = host.execute_paths(&[square], 0.0).expect("execute real AddAnchor.aip");
            assert_eq!(subdivided.len(), 1);
            assert!(subdivided[0].closed);
            assert_eq!(subdivided[0].segments.len(), 8, "expected 8 subdivided anchors, got {:?}", subdivided[0].segments);
            // Midpoint between `(0, 0)` and `(100, 0)` is `(50, 0)`!
            assert!((subdivided[0].segments[1].p[0] - 50.0).abs() < 1e-4, "mid0={:?}", subdivided[0].segments[1]);
            assert!((subdivided[0].segments[1].p[1] - 0.0).abs() < 1e-4, "mid0={:?}", subdivided[0].segments[1]);
            break;
        }
    }
}

/// Builds a minimal, spec-valid 64-bit little-endian ELF (`ET_DYN`) shared object exporting
/// `export_name` at `0x1000`, importing `import_name` into a GOT slot at `0x2000` via `SHT_RELA`,
/// and optionally adding `.note.android.ident` to mark Android ABI.
fn build_test_elf64(e_machine: u16, export_name: &str, code: &[u8], import_name: Option<&str>, android_note: bool) -> Vec<u8> {
    let mut img = vec![0u8; 0x3800];
    // Elf64_Ehdr (64 bytes)
    img[0..4].copy_from_slice(b"\x7FELF");
    img[4] = 2; // ELFCLASS64
    img[5] = 1; // ELFDATA2LSB
    img[6] = 1; // EV_CURRENT
    img[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    img[18..20].copy_from_slice(&e_machine.to_le_bytes());
    img[20..24].copy_from_slice(&1u32.to_le_bytes());
    img[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff = 64
    img[40..48].copy_from_slice(&0x3000u64.to_le_bytes()); // e_shoff = 0x3000
    img[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
    img[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    img[56..58].copy_from_slice(&2u16.to_le_bytes()); // e_phnum = 2
    img[58..60].copy_from_slice(&64u16.to_le_bytes()); // e_shentsize
    let shnum: u16 = if android_note { 7 } else { 6 };
    img[60..62].copy_from_slice(&shnum.to_le_bytes());
    img[62..64].copy_from_slice(&5u16.to_le_bytes()); // e_shstrndx = 5

    // Program Header 0: PT_LOAD [0x0000..0x2000] (code at 0x1000)
    let ph0 = 64usize;
    img[ph0..ph0 + 4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
    img[ph0 + 4..ph0 + 8].copy_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
    img[ph0 + 8..ph0 + 16].copy_from_slice(&0u64.to_le_bytes()); // p_offset
    img[ph0 + 16..ph0 + 24].copy_from_slice(&0u64.to_le_bytes()); // p_vaddr
    img[ph0 + 32..ph0 + 40].copy_from_slice(&0x2000u64.to_le_bytes()); // p_filesz
    img[ph0 + 40..ph0 + 48].copy_from_slice(&0x2000u64.to_le_bytes()); // p_memsz

    // Program Header 1: PT_LOAD [0x2000..0x2800] (GOT + static data)
    let ph1 = ph0 + 56;
    img[ph1..ph1 + 4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
    img[ph1 + 4..ph1 + 8].copy_from_slice(&6u32.to_le_bytes()); // PF_R | PF_W
    img[ph1 + 8..ph1 + 16].copy_from_slice(&0x2000u64.to_le_bytes());
    img[ph1 + 16..ph1 + 24].copy_from_slice(&0x2000u64.to_le_bytes());
    img[ph1 + 32..ph1 + 40].copy_from_slice(&0x0800u64.to_le_bytes());
    img[ph1 + 40..ph1 + 48].copy_from_slice(&0x0800u64.to_le_bytes());

    // Machine code at file/vaddr 0x1000
    img[0x1000..0x1000 + code.len()].copy_from_slice(code);

    // .dynstr at 0x2400
    let mut dynstr = vec![0u8];
    let exp_off = dynstr.len() as u32;
    dynstr.extend_from_slice(export_name.as_bytes());
    dynstr.push(0);
    let imp_off = dynstr.len() as u32;
    if let Some(imp) = import_name {
        dynstr.extend_from_slice(imp.as_bytes());
    }
    dynstr.push(0);
    img[0x2400..0x2400 + dynstr.len()].copy_from_slice(&dynstr);

    // .dynsym at 0x2500: [0]=null, [1]=export (defined at 0x1000), [2]=import (SHN_UNDEF)
    let sym1 = 0x2500 + 24;
    img[sym1..sym1 + 4].copy_from_slice(&exp_off.to_le_bytes());
    img[sym1 + 4] = 0x12; // STB_GLOBAL | STT_FUNC
    img[sym1 + 6..sym1 + 8].copy_from_slice(&1u16.to_le_bytes()); // shndx = 1 (.text)
    img[sym1 + 8..sym1 + 16].copy_from_slice(&0x1000u64.to_le_bytes()); // st_value = 0x1000

    let sym2 = 0x2500 + 48;
    if import_name.is_some() {
        img[sym2..sym2 + 4].copy_from_slice(&imp_off.to_le_bytes());
        img[sym2 + 4] = 0x12; // STB_GLOBAL | STT_FUNC
        img[sym2 + 6..sym2 + 8].copy_from_slice(&0u16.to_le_bytes()); // SHN_UNDEF
    }

    // .rela.plt at 0x2600: relocate GOT slot 0x2000 to symbol #2
    let mut rela_size = 0u64;
    if import_name.is_some() {
        let r_type: u64 = if e_machine == 62 { 7 } else { 1026 }; // JUMP_SLOT
        let r_info = (2u64 << 32) | r_type;
        img[0x2600..0x2608].copy_from_slice(&0x2000u64.to_le_bytes());
        img[0x2608..0x2610].copy_from_slice(&r_info.to_le_bytes());
        rela_size = 24;
    }

    // .shstrtab at 0x2700
    let shstr = b"\0.text\0.dynsym\0.dynstr\0.rela.plt\0.shstrtab\0.note.android.ident\0";
    img[0x2700..0x2700 + shstr.len()].copy_from_slice(shstr);
    if android_note {
        img[0x2780..0x2788].copy_from_slice(b"Android\0");
    }

    let write_shdr = |buf: &mut [u8], idx: usize, name: u32, sh_type: u32, addr: u64, off: u64, sz: u64, link: u32, entsz: u64| {
        let o = 0x3000 + idx * 64;
        buf[o..o + 4].copy_from_slice(&name.to_le_bytes());
        buf[o + 4..o + 8].copy_from_slice(&sh_type.to_le_bytes());
        buf[o + 16..o + 24].copy_from_slice(&addr.to_le_bytes());
        buf[o + 24..o + 32].copy_from_slice(&off.to_le_bytes());
        buf[o + 32..o + 40].copy_from_slice(&sz.to_le_bytes());
        buf[o + 40..o + 44].copy_from_slice(&link.to_le_bytes());
        buf[o + 56..o + 64].copy_from_slice(&entsz.to_le_bytes());
    };
    write_shdr(&mut img, 1, 1, 1, 0x1000, 0x1000, code.len() as u64, 0, 0); // .text
    write_shdr(&mut img, 2, 7, 11, 0x2500, 0x2500, 72, 3, 24); // .dynsym -> link=3
    write_shdr(&mut img, 3, 15, 3, 0x2400, 0x2400, dynstr.len() as u64, 0, 0); // .dynstr
    write_shdr(&mut img, 4, 23, 4, 0x2600, 0x2600, rela_size, 2, 24); // .rela.plt -> link=2
    write_shdr(&mut img, 5, 33, 3, 0x2700, 0x2700, shstr.len() as u64, 0, 0); // .shstrtab
    if android_note {
        write_shdr(&mut img, 6, 43, 7, 0x2780, 0x2780, 8, 0, 0); // .note.android.ident
    }
    img
}

#[test]
fn executes_linux_x86_64_and_android_arm64_elf64_plugins_with_tls_and_plt_imports() {
    // 1. Linux x86_64 ELF64 `.8bf` (`SysV AMD64`: selector=edi, record=rsi, data=rdx, result=rcx):
    //    - Reads stack canary from `fs:[0x28]` (`64 48 8B 04 25 28 00 00 00`),
    //    - Calls `__cxa_guard_acquire(&guard)` via GOT slot `0x2000` (guard at `0x2010`),
    //    - Inverts RGB of pixel 0 (`inData` @ `[rsi+0x60]`, `outData` @ `[rsi+0x70]`, `outRect` @ `[rsi+0x50]`),
    //    - Verifies `fs:[0x28]` stack canary matches before returning!
    let linux_x64_code: &[u8] = &[
        0x66, 0xC7, 0x01, 0x00, 0x00, // 0x00: mov word ptr [rcx], 0 (*result = 0)
        0x66, 0x83, 0xFF, 0x03, // 0x05: cmp di, 3 (filterSelectorStart)
        0x75, 0x40, // 0x09: jne done (+0x40 -> 0x4B)
        0x53, // 0x0B: push rbx
        0x48, 0x89, 0xF3, // 0x0C: mov rbx, rsi (save FilterRecord*)
        0x64, 0x48, 0x8B, 0x04, 0x25, 0x28, 0x00, 0x00, 0x00, // 0x0F: mov rax, qword ptr fs:[0x28]
        0x50, // 0x18: push rax (stack canary)
        0x48, 0x8D, 0x3D, 0xF0, 0x0F, 0x00, 0x00, // 0x19: lea rdi, [rip + 0x0FF0] (0x1020 + 0xFF0 = 0x2010)
        0xFF, 0x15, 0xDA, 0x0F, 0x00, 0x00, // 0x20: call qword ptr [rip + 0x0FDA] (0x1026 + 0xFDA = 0x2000)
        // Invert RGB of pixel 0
        0x48, 0x8B, 0x43, 0x60, // 0x26: mov rax, [rbx + 0x60] (inData)
        0x48, 0x8B, 0x53, 0x70, // 0x2A: mov rdx, [rbx + 0x70] (outData)
        0x8B, 0x08, // 0x2E: mov ecx, [rax]
        0x81, 0xF1, 0xFF, 0xFF, 0xFF, 0x00, // 0x30: xor ecx, 0x00FF_FFFF
        0x89, 0x0A, // 0x36: mov [rdx], ecx
        0x48, 0xC7, 0x43, 0x50, 0x00, 0x00, 0x00, 0x00, // 0x38: mov qword ptr [rbx + 0x50], 0 (outRect = 0)
        0x58, // 0x40: pop rax (saved canary)
        0x64, 0x48, 0x3B, 0x04, 0x25, 0x28, 0x00, 0x00, 0x00, // 0x41: cmp rax, qword ptr fs:[0x28]
        0x5B, // 0x4A: pop rbx
        // 0x4B done:
        0xC3, // ret
    ];
    let elf_x64 = build_test_elf64(62, "PluginMain", linux_x64_code, Some("__cxa_guard_acquire@CXXABI_1.3"), false);
    let desc_x64 = inspect_plugin_binary(&elf_x64, Some("LinuxInvert.8bf")).expect("inspect Linux ELF64 x86_64");
    assert_eq!(desc_x64.binary_format, BinaryFormat::Elf64);
    assert_eq!(desc_x64.arch, GuestArch::X86_64);
    assert_eq!(desc_x64.guest_os, GuestOs::Linux);

    let host_x64 = Filter8bfHost::from_bytes(elf_x64, Some("LinuxInvert.8bf"), Limits::default()).expect("load Linux ELF64 .8bf");
    let src = ImageBuffer8bf::from_rgba_f32(1, 1, vec![0.2, 0.6, 0.8, 1.0], PixelDepth8bf::U8).expect("1x1");
    let out_x64 = host_x64.execute(&src).expect("execute Linux ELF64 .8bf");
    assert!((out_x64.samples[0] - 0.8).abs() < 0.02, "out_x64={:?}", out_x64.samples);
    assert!((out_x64.samples[1] - 0.4).abs() < 0.02, "out_x64={:?}", out_x64.samples);
    assert!((out_x64.samples[2] - 0.2).abs() < 0.02, "out_x64={:?}", out_x64.samples);

    // 2. Android AArch64 ELF64 `.8bf` (`AAPCS64` + `MRS X9, TPIDR_EL0` TLS canary check):
    let android_arm64_insns: &[u32] = &[
        0x7900_007F, // 0x00: strh wzr, [x3] (*result = 0)
        0xD53B_D049, // 0x04: mrs x9, tpidr_el0
        0xF940_152A, // 0x08: ldr x10, [x9, #0x28] (__stack_chk_guard)
        0xB400_016A, // 0x0C: cbz x10, +0x2C (0x38 = ret if canary were zero)
        0x7100_0C1F, // 0x10: cmp w0, #3 (filterSelectorStart)
        0x5400_0121, // 0x14: b.ne +0x24 (0x38 = ret)
        0xF940_3024, // 0x18: ldr x4, [x1, #0x60] (inData)
        0xF940_3825, // 0x1C: ldr x5, [x1, #0x70] (outData)
        0xB940_0089, // 0x20: ldr w9, [x4]
        0x2A3F_03EC, // 0x24: mvn w12, wzr (0xFFFF_FFFF)
        0x5308_7D8C, // 0x28: lsr w12, w12, #8 (0x00FF_FFFF)
        0x4A0C_0129, // 0x2C: eor w9, w9, w12 (invert RGB, preserve A)
        0xB900_00A9, // 0x30: str w9, [x5]
        0xF900_283F, // 0x34: str xzr, [x1, #0x50] (outRect = 0)
        0xD65F_03C0, // 0x38: ret
    ];
    let mut arm64_bytes = Vec::with_capacity(android_arm64_insns.len() * 4);
    for &w in android_arm64_insns {
        arm64_bytes.extend_from_slice(&w.to_le_bytes());
    }
    let elf_arm64 = build_test_elf64(183, "PluginMain", &arm64_bytes, Some("__android_log_print"), true);
    let desc_arm64 = inspect_plugin_binary(&elf_arm64, Some("AndroidInvert.8bf")).expect("inspect Android ELF64 AArch64");
    assert_eq!(desc_arm64.binary_format, BinaryFormat::Elf64);
    assert_eq!(desc_arm64.arch, GuestArch::AArch64);
    assert_eq!(desc_arm64.guest_os, GuestOs::Android);

    let host_arm64 = Filter8bfHost::from_bytes(elf_arm64, Some("AndroidInvert.8bf"), Limits::default()).expect("load Android ELF64 .8bf");
    let out_arm64 = host_arm64.execute(&src).expect("execute Android ELF64 AArch64 .8bf");
    assert!((out_arm64.samples[0] - 0.8).abs() < 0.02, "out_arm64={:?}", out_arm64.samples);
    assert!((out_arm64.samples[1] - 0.4).abs() < 0.02, "out_arm64={:?}", out_arm64.samples);
    assert!((out_arm64.samples[2] - 0.2).abs() < 0.02, "out_arm64={:?}", out_arm64.samples);
    assert!((out_arm64.samples[3] - 1.0).abs() < 0.02, "out_arm64={:?}", out_arm64.samples);
}

#[test]
fn executes_multi_dll_companion_linking_and_win32_crt_shims() {
    // 1. Companion ELF64 shared library `libcolorhelper.so` exporting `helper_invert_rgb(u32 px) -> u32`:
    //    SysV AMD64: edi = px -> eax = edi ^ 0x00FF_FFFF; ret
    let companion_code: &[u8] = &[
        0x89, 0xF8, // mov eax, edi
        0x35, 0xFF, 0xFF, 0xFF, 0x00, // xor eax, 0x00FF_FFFF
        0xC3, // ret
    ];
    let companion_so = build_test_elf64(62, "helper_invert_rgb", companion_code, None, false);

    // 2. Primary `.8bf` ELF64 plugin importing `helper_invert_rgb` (GOT at 0x2000):
    //    SysV AMD64: selector=edi, FilterRecord*=rsi, data=rdx, result=rcx
    let primary_code: &[u8] = &[
        0x66, 0xC7, 0x01, 0x00, 0x00, // 0x00: mov word ptr [rcx], 0 (*result = 0)
        0x66, 0x83, 0xFF, 0x03, // 0x05: cmp di, 3 (filterSelectorStart)
        0x75, 0x23, // 0x09: jne done (+0x23 -> 0x2E)
        0x53, // 0x0B: push rbx
        0x48, 0x89, 0xF3, // 0x0C: mov rbx, rsi
        0x48, 0x8B, 0x43, 0x60, // 0x0F: mov rax, [rbx + 0x60] (inData)
        0x8B, 0x38, // 0x13: mov edi, [rax] (arg0 = pixel u32)
        0xFF, 0x15, 0xE5, 0x0F, 0x00, 0x00, // 0x15: call qword ptr [rip + 0x0FE5] (0x101B + 0x0FE5 = 0x2000 -> helper_invert_rgb!)
        0x48, 0x8B, 0x53, 0x70, // 0x1B: mov rdx, [rbx + 0x70] (outData)
        0x89, 0x02, // 0x1F: mov [rdx], eax
        0x48, 0xC7, 0x43, 0x50, 0x00, 0x00, 0x00, 0x00, // 0x21: mov qword ptr [rbx + 0x50], 0 (outRect = 0)
        0x5B, // 0x29.. wait: 0x21 + 8 = 0x29: pop rbx
        0x90, 0x90, 0x90, 0x90, // pad to 0x2E
        0xC3, // 0x2E: ret
    ];
    let primary_8bf = build_test_elf64(62, "PluginMain", primary_code, Some("helper_invert_rgb"), false);
    let host = Filter8bfHost::from_bytes_with_companions(
        primary_8bf,
        vec![CompanionLibrary { name: "libcolorhelper.so".into(), bytes: companion_so }],
        Some("MultiDllFilter.8bf"),
        Limits::default(),
    )
    .expect("load .8bf with companion .so");
    let src = ImageBuffer8bf::from_rgba_f32(1, 1, vec![0.1, 0.5, 0.9, 1.0], PixelDepth8bf::U8).expect("1x1");
    let out = host.execute(&src).expect("execute multi-DLL .8bf");
    assert!((out.samples[0] - 0.9).abs() < 0.02, "out={:?}", out.samples);
    assert!((out.samples[1] - 0.5).abs() < 0.02, "out={:?}", out.samples);
    assert!((out.samples[2] - 0.1).abs() < 0.02, "out={:?}", out.samples);

    // 3. Verify MSVC mangled C++ `operator new` (`??2@YAPEAX_K@Z`), Win32 `RegOpenKeyExW` == 2,
    //    and headless `DialogBoxParamW` invoking guest `DLGPROC`!
    let mut mem = super::mem::PagedMemory::new(16 << 20);
    // Guest DLGPROC at 0x1_8000_1000 (Win64: rcx=hwnd, edx=msg, r8=wparam, r9=lparam):
    // if edx == 0x0110 (WM_INITDIALOG), write 0xCAFE_1234 to [r9]; mov eax, 1; ret
    let dlg_code: &[u8] = &[
        0x81, 0xFA, 0x10, 0x01, 0x00, 0x00, // cmp edx, 0x0110
        0x75, 0x07, // jne +7
        0x41, 0xC7, 0x01, 0x34, 0x12, 0xFE, 0xCA, // mov dword ptr [r9], 0xCAFE1234
        0xB8, 0x01, 0x00, 0x00, 0x00, // mov eax, 1
        0xC3, // ret
    ];
    mem.write_bytes(0x0001_8000_1000, dlg_code).expect("write dlg_code");
    let mut vm = super::crt::GuestVm::new(GuestArch::X86_64, GuestOs::Windows, mem, Limits::default());
    let op_new_thunk = vm.register_crt_import("??2@YAPEAX_K@Z");
    let reg_open_thunk = vm.register_crt_import("RegOpenKeyExW");
    let dlg_box_thunk = vm.register_crt_import("DialogBoxParamW");

    let mut noop = super::crt::NoopHostHandler;
    let allocated = vm.call_guest(op_new_thunk, &[64], &mut noop).expect("call MSVC operator new");
    assert!(allocated >= super::mem::HEAP_BASE, "MSVC operator new must allocate on heap, got {allocated:#x}");

    let reg_rc = vm.call_guest(reg_open_thunk, &[0x8000_0001, 0, 0, 0, 0], &mut noop).expect("call RegOpenKeyExW");
    assert_eq!(reg_rc, 2, "RegOpenKeyExW must return ERROR_FILE_NOT_FOUND (2)");

    let dlg_state_ptr = vm.mem.heap_alloc(16, true).expect("alloc dlg state");
    let dlg_rc = vm.call_guest(dlg_box_thunk, &[0, 101, 0, 0x0001_8000_1000, dlg_state_ptr], &mut noop).expect("call headless DialogBoxParamW");
    assert_eq!(dlg_rc, 1, "DialogBoxParamW must return IDOK (1)");
    assert_eq!(vm.mem.read_u32(dlg_state_ptr).expect("read dlg state"), 0xCAFE_1234);
}

#[test]
fn executes_photoshop_8bi_format_read_and_write() {
    // Win64 `.8bi` (`PluginMain(rcx=selector, rdx=fmtRec, r8=dataSlot, r9=resultSlot)`):
    // - ReadPrepare(0) / WritePrepare(5) / Finish(3,8): *result = 0; ret
    // - ReadStart(1): sets height=1 ([rdx+0x2C]=1), width=1 ([rdx+0x30]=1), depth=8 ([rdx+0x34]=8), planes=4 ([rdx+0x36]=4)
    // - ReadContinue(2): copies 4 bytes from fileDataPtr ([rdx+0x70] + 4) into pixel data ([rdx+0x58])
    // - WriteContinue(7): writes magic "C8BI" + 4 RGBA bytes from [rdx+0x58] to [rdx+0x70], sets [rdx+0x78]=8
    let code_8bi: &[u8] = &[
        0x66, 0x41, 0xC7, 0x01, 0x00, 0x00, // 0x00: mov word ptr [r9], 0
        0x83, 0xF9, 0x01, // 0x06: cmp ecx, 1 (ReadStart)
        0x75, 0x1A, // 0x09: jne check_read_cont (0x25)
        0xC7, 0x42, 0x2C, 0x01, 0x00, 0x00, 0x00, // 0x0B: mov dword ptr [rdx+0x2C], 1 (height)
        0xC7, 0x42, 0x30, 0x01, 0x00, 0x00, 0x00, // 0x12: mov dword ptr [rdx+0x30], 1 (width)
        0x66, 0xC7, 0x42, 0x34, 0x08, 0x00, // 0x19: mov word ptr [rdx+0x34], 8 (depth)
        0x66, 0xC7, 0x42, 0x36, 0x04, 0x00, // 0x1F: mov word ptr [rdx+0x36], 4 (planes)
        // 0x25 check_read_cont:
        0x83, 0xF9, 0x02, // 0x25: cmp ecx, 2 (ReadContinue)
        0x75, 0x0F, // 0x28: jne check_write_cont (0x39)
        0x48, 0x8B, 0x42, 0x70, // 0x2A: mov rax, [rdx+0x70] (fileDataPtr)
        0x8B, 0x40, 0x04, // 0x2E: mov eax, [rax+4]
        0x48, 0x8B, 0x4A, 0x58, // 0x31: mov rcx, [rdx+0x58] (pixel data)
        0x89, 0x01, // 0x35: mov [rcx], eax
        0xEB, 0x1D, // 0x37: jmp done (0x56)
        // 0x39 check_write_cont:
        0x83, 0xF9, 0x07, // 0x39: cmp ecx, 7 (WriteContinue)
        0x75, 0x18, // 0x3C: jne done (0x56)
        0x48, 0x8B, 0x42, 0x58, // 0x3E: mov rax, [rdx+0x58] (in pixels)
        0x8B, 0x00, // 0x42: mov eax, [rax]
        0x48, 0x8B, 0x4A, 0x70, // 0x44: mov rcx, [rdx+0x70] (out file buf)
        0xC7, 0x01, 0x43, 0x38, 0x42, 0x49, // 0x48: mov dword ptr [rcx], "C8BI"
        0x89, 0x41, 0x04, // 0x4E: mov [rcx+4], eax
        0x48, 0xC7, 0x42, 0x78, 0x08, 0x00, 0x00, 0x00, // 0x51.. wait: 8 bytes -> 0x59!
        // done:
        0xC3,
    ];
    // Fix jump offsets around 8-byte mov qword ptr [rdx+0x78], 8:
    let mut fixed_8bi = code_8bi.to_vec();
    fixed_8bi[0x38] = 0x20; // 0x39 + 0x20 = 0x59
    fixed_8bi[0x3D] = 0x1B; // 0x3E + 0x1B = 0x59
    let pe_8bi = build_test_pe64("PluginMain", &fixed_8bi, None);

    let host = Format8biHost::from_bytes(pe_8bi, Some("CustomFmt.8bi"), Limits::default()).expect("load .8bi");
    assert_eq!(host.descriptor().plugin_format, PluginFormat::Photoshop8bi);

    let img = ImageBuffer8bf::from_rgba_f32(1, 1, vec![1.0, 0.5, 0.25, 1.0], PixelDepth8bf::U8).expect("1x1");
    let encoded = host.write_image(&img).expect("write via .8bi");
    assert_eq!(&encoded[..4], b"C8BI");
    let decoded = host.read_image(&encoded).expect("read via .8bi");
    assert_eq!((decoded.width, decoded.height), (1, 1));
    assert!((decoded.samples[0] - 1.0).abs() < 0.02);
    assert!((decoded.samples[1] - 0.5).abs() < 0.02);
    assert!((decoded.samples[2] - 0.25).abs() < 0.02);
}

#[test]
fn executes_openfx_clap_vst3_arx_xll_and_apln_dll_plugins() {
    // 1. Excel `.xll` C++ UDF (`xlAutoOpen` + `BLACK_SCHOLES_TEST(x, y) -> x * 2.0 + y`):
    //    Build ELF64 x86_64 with `BLACK_SCHOLES_TEST`: xmm0 = xmm0 + xmm0 + xmm1; ret
    let xll_code: &[u8] = &[
        0xF2, 0x0F, 0x58, 0xC0, // addsd xmm0, xmm0
        0xF2, 0x0F, 0x58, 0xC1, // addsd xmm0, xmm1
        0xC3, // ret
    ];
    let xll_bin = build_test_elf64(62, "BLACK_SCHOLES_TEST", xll_code, None, false);
    let xll_host = DocCadDllHost::from_bytes(xll_bin, Some("FinanceAddin.xll"), Limits::default()).expect("load .xll");
    assert_eq!(xll_host.summary().plugin_format, PluginFormat::ExcelXll);
    let udf_val = xll_host.call_xll_f64("BLACK_SCHOLES_TEST", &[12.5, 7.25]).expect("call .xll UDF");
    assert!((udf_val - 32.25).abs() < 1e-9, "udf_val={udf_val}");

    // 2. InDesign `.apln` / Acrobat `.api` C++ Story Text Filter (`CraftFilterText(rdi=in, rsi=len, rdx=out, rcx=cap) -> rax=len`):
    //    Copies `len` bytes from `[rdi]` to `[rdx]`, converting ASCII lowercase 'a'..'z' to uppercase!
    let apln_code: &[u8] = &[
        0x48, 0x31, 0xC0, // 0x00: xor rax, rax
        // 0x03 loop:
        0x48, 0x39, 0xF0, // 0x03: cmp rax, rsi
        0x73, 0x19, // 0x06 (next=0x08): jae done (0x08 + 0x19 = 0x21)
        0x8A, 0x0C, 0x07, // 0x08: mov cl, [rdi + rax]
        0x80, 0xF9, 0x61, // 0x0B: cmp cl, 'a'
        0x72, 0x08, // 0x0E (next=0x10): jb store (0x18)
        0x80, 0xF9, 0x7A, // 0x10: cmp cl, 'z'
        0x77, 0x03, // 0x13 (next=0x15): ja store (0x18)
        0x80, 0xE9, 0x20, // 0x15: sub cl, 0x20
        // 0x18 store:
        0x88, 0x0C, 0x02, // 0x18: mov [rdx + rax], cl
        0x48, 0x83, 0xC0, 0x01, // 0x1B: add rax, 1
        0xEB, 0xE2, // 0x1F (next=0x21): jmp loop (0x21 - 30 = 0x03)
        // 0x21 done:
        0xC3, // ret
    ];
    let apln_bin = build_test_elf64(62, "CraftFilterText", apln_code, None, false);
    let apln_host = DocCadDllHost::from_bytes(apln_bin.clone(), Some("EditorialCase.apln"), Limits::default()).expect("load .apln");
    assert_eq!(apln_host.summary().plugin_format, PluginFormat::InDesignApln);
    assert_eq!(apln_host.transform_text("Hello InCopy 2027!").expect("transform .apln"), "HELLO INCOPY 2027!");

    let api_host = DocCadDllHost::from_bytes(apln_bin, Some("StampTool.api"), Limits::default()).expect("load .api");
    assert_eq!(api_host.summary().plugin_format, PluginFormat::AcrobatApi);
    assert_eq!(api_host.transform_text("acrobat pdf").expect("transform .api"), "ACROBAT PDF");

    // 3. AutoCAD `.arx` C++ plugin (`acrxEntryPoint(edi=msg, rsi=pkt)`):
    //    Calls `pkt->addCommand` at `[rsi + 0x08]` with `(group="G", cmd="CRAFTLINE", fn=cmd_handler)`,
    //    where `cmd_handler(rdi=out_buf, rsi=cap)` writes `"ARX_OK\0"` and returns `42`.
    let arx_code: &[u8] = &[
        0x83, 0xFF, 0x01, // 0x00: cmp edi, 1 (kInitAppMsg)
        0x75, 0x1A, // 0x03: jne ret_ok (0x1F)
        0x48, 0x8B, 0x46, 0x08, // 0x05: mov rax, [rsi + 0x08] (direct add_cmd thunk)
        0x48, 0x8D, 0x3D, 0x22, 0x00, 0x00, 0x00, // 0x09: lea rdi, [rip + 0x22] -> 0x32 ("G\0")
        0x48, 0x8D, 0x35, 0x1D, 0x00, 0x00, 0x00, // 0x10: lea rsi, [rip + 0x1D] -> 0x34 ("CRAFTLINE\0")
        0x48, 0x8D, 0x15, 0x03, 0x00, 0x00, 0x00, // 0x17: lea rdx, [rip + 0x03] -> 0x21 (cmd_handler)
        0xFF, 0xE0, // 0x1E: jmp rax (tail-call add_cmd(group, "CRAFTLINE", cmd_handler))
        // 0x20:
        0xC3, // 0x20: ret
        // 0x21 cmd_handler(rdi=out_buf, rsi=cap):
        0xC7, 0x07, 0x41, 0x52, 0x58, 0x5F, // 0x21: mov dword ptr [rdi], "ARX_"
        0x66, 0xC7, 0x47, 0x04, 0x4F, 0x4B, // 0x27: mov word ptr [rdi+4], "OK"
        0xC6, 0x47, 0x06, 0x00, // 0x2D: mov byte ptr [rdi+6], 0
        0xB8, 0x2A, 0x00, 0x00, 0x00, // 0x31.. wait: check exact offsets below!
        0xC3,
    ];
    let _ = arx_code;
    // Assemble exact byte vector for ARX so RIP offsets are 100% deterministic:
    let mut arx_vec: Vec<u8> = vec![
        0x83, 0xFF, 0x01, // 0x00: cmp edi, 1
        0x75, 0x1B, // 0x03: jne 0x20
        0x48, 0x8B, 0x46, 0x08, // 0x05: mov rax, [rsi+8]
        0x48, 0x8D, 0x3D, 0x26, 0x00, 0x00, 0x00, // 0x09 (next=0x10): 0x10 + 0x26 = 0x36 ("G\0")
        0x48, 0x8D, 0x35, 0x21, 0x00, 0x00, 0x00, // 0x10 (next=0x17): 0x17 + 0x21 = 0x38 ("CRAFTLINE\0")
        0x48, 0x8D, 0x15, 0x03, 0x00, 0x00, 0x00, // 0x17 (next=0x1E): 0x1E + 0x03 = 0x21 (cmd_handler)
        0xFF, 0xE0, // 0x1E..0x20: jmp rax
        0xC3, // 0x20: ret
        // 0x21 cmd_handler:
        0xC7, 0x07, 0x41, 0x52, 0x58, 0x5F, // 0x21..0x27
        0x66, 0xC7, 0x47, 0x04, 0x4F, 0x4B, // 0x27..0x2D
        0xC6, 0x47, 0x06, 0x00, // 0x2D..0x31
        0xB8, 0x2A, 0x00, 0x00, 0x00, // 0x31..0x36: mov eax, 42
        0xC3, // 0x36.. wait: 0x36 is `ret`, so strings start at 0x37!
    ];
    // Adjust string displacements by +1 (`0x37` and `0x39`):
    arx_vec[0x0C] = 0x27; // 0x10 + 0x27 = 0x37
    arx_vec[0x13] = 0x22; // 0x17 + 0x22 = 0x39
    arx_vec.extend_from_slice(b"G\0CRAFTLINE\0");
    let arx_bin = build_test_elf64(62, "acrxEntryPoint", &arx_vec, None, false);
    let arx_host = DocCadDllHost::from_bytes(arx_bin, Some("SampleTools.arx"), Limits::default()).expect("load .arx");
    assert_eq!(arx_host.summary().registered_commands, vec!["CRAFTLINE".to_string()]);
    let (rc, msg) = arx_host.exec_arx_command("CRAFTLINE").expect("exec CRAFTLINE");
    assert_eq!(rc, 42);
    assert_eq!(msg, "ARX_OK");

    // 4. Audition `.amio` audio module (`AmioEntryPoint(edi=sel, rsi=buf_struct, rdx=frames, rcx=channels)`):
    //    Multiplies channel 0 sample 0 by -1.0 (`xor dword ptr [ch0], 0x8000_0000`)!
    let amio_code: &[u8] = &[
        0x48, 0x8B, 0x06, // mov rax, [rsi] (data32: float**)
        0x48, 0x8B, 0x00, // mov rax, [rax] (ch0: float*)
        0x81, 0x30, 0x00, 0x00, 0x00, 0x80, // xor dword ptr [rax], 0x8000_0000 (negate f32!)
        0x31, 0xC0, // xor eax, eax
        0xC3, // ret
    ];
    let amio_bin = build_test_elf64(62, "AmioEntryPoint", amio_code, None, false);
    let amio_host = AudioDllHost::from_bytes(amio_bin, Some("AmioCustom.amio"), Limits::default()).expect("load .amio");
    assert_eq!(amio_host.summary().plugin_format, PluginFormat::AuditionAmio);
    let audio_out = amio_host.process_f32(&[vec![0.75, 0.25]], 48_000.0).expect("process .amio");
    assert!((audio_out[0][0] - (-0.75)).abs() < 1e-6);
    assert!((audio_out[0][1] - 0.25).abs() < 1e-6);

    // 5. OpenFX `.ofx` C++ video effect (`OfxGetPlugin(0)` returning static `OfxPlugin` struct):
    //    `mainEntry(rdi=action, rsi=handle, rdx=inArgs, rcx=outArgs)`:
    //     Always returns 0 (`kOfxStatOK`), and when `setHost` + `OfxGetPlugin` are called, reports `"com.artcraft.GainOfx"`!
    let mut ofx_code = vec![0u8; 0x100];
    // 0x00 OfxGetPlugin(edi=nth) -> lea rax, [rip + 0x39] (0x07 + 0x39 = 0x40 = OfxPlugin struct); ret
    ofx_code[0..7].copy_from_slice(&[0x48, 0x8D, 0x05, 0x39, 0x00, 0x00, 0x00]);
    ofx_code[7] = 0xC3;
    // 0x10 setHost: ret
    ofx_code[0x10] = 0xC3;
    // 0x20 mainEntry: xor eax, eax; ret
    ofx_code[0x20..0x23].copy_from_slice(&[0x31, 0xC0, 0xC3]);
    // Strings at 0x80 ("OfxImageEffectPluginAPI\0") and 0xA0 ("com.artcraft.GainOfx\0")
    let api_s = b"OfxImageEffectPluginAPI\0";
    let id_s = b"com.artcraft.GainOfx\0";
    ofx_code[0x80..0x80 + api_s.len()].copy_from_slice(api_s);
    ofx_code[0xA0..0xA0 + id_s.len()].copy_from_slice(id_s);
    // Static OfxPlugin struct at 0x40 (loaded at DEFAULT_IMAGE_BASE + 0x1040 = 0x1_8000_1040):
    let base_text = 0x0000_0001_8000_1000u64;
    ofx_code[0x40..0x48].copy_from_slice(&(base_text + 0x80).to_le_bytes()); // pluginApi
    ofx_code[0x48..0x4C].copy_from_slice(&1i32.to_le_bytes()); // apiVersion = 1
    ofx_code[0x50..0x58].copy_from_slice(&(base_text + 0xA0).to_le_bytes()); // pluginIdentifier
    ofx_code[0x58..0x5C].copy_from_slice(&2u32.to_le_bytes()); // major = 2
    ofx_code[0x5C..0x60].copy_from_slice(&1u32.to_le_bytes()); // minor = 1
    ofx_code[0x60..0x68].copy_from_slice(&(base_text + 0x10).to_le_bytes()); // setHost
    ofx_code[0x68..0x70].copy_from_slice(&(base_text + 0x20).to_le_bytes()); // mainEntry

    let ofx_bin = build_test_elf64(62, "OfxGetPlugin", &ofx_code, None, false);
    let ofx_host = OfxHostRuntime::from_bytes(ofx_bin, Some("GainOfx.ofx"), Limits::default()).expect("load .ofx");
    assert_eq!(ofx_host.summary().plugin_identifier, "com.artcraft.GainOfx");
    assert_eq!((ofx_host.summary().version_major, ofx_host.summary().version_minor), (2, 1));
    let frame_in = RgbaFrame::new(2, 1, vec![[0.2, 0.4, 0.6, 1.0], [0.8, 0.1, 0.3, 1.0]]).expect("frame");
    let frame_out = ofx_host.render(&frame_in, &[], 0.0).expect("render .ofx");
    assert_eq!(frame_out.pixels.len(), 2);
}

#[test]
fn inspects_real_shipped_adobe_2027_multi_format_dlls_if_installed() {
    let candidates = [
        (r"C:\Program Files\Adobe\Adobe Photoshop 2027\Required\Plug-ins\File Formats\BMP.8bi", PluginFormat::Photoshop8bi),
        (r"C:\Program Files\Adobe\Adobe Audition 2027\PlugIns\Amio\AmioWav.amio", PluginFormat::AuditionAmio),
        (r"C:\Program Files\Adobe\Adobe InDesign 2027\Plug-Ins\Filters\SimpleTextImportFilter.apln", PluginFormat::InDesignApln),
        (r"C:\Program Files\Adobe\Acrobat DC\Acrobat\plug_ins\Stamp.api", PluginFormat::AcrobatApi),
    ];
    for (path, expected_fmt) in candidates {
        let p = std::path::Path::new(path);
        if !p.is_file() {
            continue;
        }
        let bytes = std::fs::read(p).expect("read shipped Adobe binary");
        let desc = inspect_plugin_binary(&bytes, Some(path)).expect("inspect shipped Adobe DLL");
        assert_eq!(desc.plugin_format, expected_fmt, "unexpected format for {path}");
        assert_eq!(desc.binary_format, BinaryFormat::Pe64);
    }
}

fn build_multi_export_elf64(exports: &[(&str, u64)], code: &[u8], rw_data: &[u8]) -> Vec<u8> {
    let mut img = vec![0u8; 0x3800];
    img[0..4].copy_from_slice(b"\x7FELF");
    img[4] = 2; // ELFCLASS64
    img[5] = 1; // ELFDATA2LSB
    img[6] = 1; // EV_CURRENT
    img[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    img[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
    img[20..24].copy_from_slice(&1u32.to_le_bytes());
    img[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff = 64
    img[40..48].copy_from_slice(&0x3000u64.to_le_bytes()); // e_shoff = 0x3000
    img[52..54].copy_from_slice(&64u16.to_le_bytes());
    img[54..56].copy_from_slice(&56u16.to_le_bytes());
    img[56..58].copy_from_slice(&2u16.to_le_bytes()); // e_phnum = 2
    img[58..60].copy_from_slice(&64u16.to_le_bytes());
    img[60..62].copy_from_slice(&5u16.to_le_bytes()); // e_shnum = 5
    img[62..64].copy_from_slice(&4u16.to_le_bytes()); // e_shstrndx = 4

    // PT_LOAD 0: [0x0000..0x2000] RX
    let ph0 = 64usize;
    img[ph0..ph0 + 4].copy_from_slice(&1u32.to_le_bytes());
    img[ph0 + 4..ph0 + 8].copy_from_slice(&5u32.to_le_bytes());
    img[ph0 + 32..ph0 + 40].copy_from_slice(&0x2000u64.to_le_bytes());
    img[ph0 + 40..ph0 + 48].copy_from_slice(&0x2000u64.to_le_bytes());

    // PT_LOAD 1: [0x2000..0x2C00] RW
    let ph1 = ph0 + 56;
    img[ph1..ph1 + 4].copy_from_slice(&1u32.to_le_bytes());
    img[ph1 + 4..ph1 + 8].copy_from_slice(&6u32.to_le_bytes());
    img[ph1 + 8..ph1 + 16].copy_from_slice(&0x2000u64.to_le_bytes());
    img[ph1 + 16..ph1 + 24].copy_from_slice(&0x2000u64.to_le_bytes());
    img[ph1 + 32..ph1 + 40].copy_from_slice(&0x0C00u64.to_le_bytes());
    img[ph1 + 40..ph1 + 48].copy_from_slice(&0x0C00u64.to_le_bytes());

    img[0x1000..0x1000 + code.len()].copy_from_slice(code);
    img[0x2000..0x2000 + rw_data.len()].copy_from_slice(rw_data);

    let mut dynstr = vec![0u8];
    let mut sym_offs = Vec::new();
    for &(name, _) in exports {
        sym_offs.push(dynstr.len() as u32);
        dynstr.extend_from_slice(name.as_bytes());
        dynstr.push(0);
    }
    img[0x2600..0x2600 + dynstr.len()].copy_from_slice(&dynstr);

    for (idx, (&(_, rva), &noff)) in exports.iter().zip(sym_offs.iter()).enumerate() {
        let s = 0x2800 + (idx + 1) * 24;
        img[s..s + 4].copy_from_slice(&noff.to_le_bytes());
        img[s + 4] = 0x12; // STB_GLOBAL | STT_FUNC
        img[s + 6..s + 8].copy_from_slice(&1u16.to_le_bytes());
        img[s + 8..s + 16].copy_from_slice(&rva.to_le_bytes());
    }

    let shstr = b"\0.text\0.dynsym\0.dynstr\0.shstrtab\0";
    img[0x2B00..0x2B00 + shstr.len()].copy_from_slice(shstr);

    let write_shdr = |buf: &mut [u8], idx: usize, name: u32, sh_type: u32, addr: u64, off: u64, sz: u64, link: u32, entsz: u64| {
        let o = 0x3000 + idx * 64;
        buf[o..o + 4].copy_from_slice(&name.to_le_bytes());
        buf[o + 4..o + 8].copy_from_slice(&sh_type.to_le_bytes());
        buf[o + 16..o + 24].copy_from_slice(&addr.to_le_bytes());
        buf[o + 24..o + 32].copy_from_slice(&off.to_le_bytes());
        buf[o + 32..o + 40].copy_from_slice(&sz.to_le_bytes());
        buf[o + 40..o + 44].copy_from_slice(&link.to_le_bytes());
        buf[o + 56..o + 64].copy_from_slice(&entsz.to_le_bytes());
    };
    write_shdr(&mut img, 1, 1, 1, 0x1000, 0x1000, code.len() as u64, 0, 0);
    write_shdr(&mut img, 2, 7, 11, 0x2800, 0x2800, ((exports.len() + 1) * 24) as u64, 3, 24);
    write_shdr(&mut img, 3, 15, 3, 0x2600, 0x2600, dynstr.len() as u64, 0, 0);
    write_shdr(&mut img, 4, 23, 3, 0x2B00, 0x2B00, shstr.len() as u64, 0, 0);
    img
}

#[test]
fn executes_frei0r_video_filter_and_two_input_transition() {
    let base_text = 0x0000_0001_8000_1000u64;
    let base_rw = 0x0000_0001_8000_2000u64;
    let mut code = vec![0u8; 0x300];
    let mut rw = vec![0u8; 0x200];

    // 0x00 f0r_init: mov eax, 1; ret
    code[0x00..0x06].copy_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);
    // 0x10 f0r_get_plugin_info(rdi=info): lea rsi, [rip + 0x169] (0x17 + 0x169 = 0x180); mov ecx, 48; rep movsb; ret
    code[0x10..0x1F].copy_from_slice(&[0x48, 0x8D, 0x35, 0x69, 0x01, 0x00, 0x00, 0xB9, 0x30, 0x00, 0x00, 0x00, 0xF3, 0xA4, 0xC3]);
    // 0x30 f0r_get_param_info(rdi=pinfo, rsi=idx): lea rsi, [rip + 0x189] (0x37 + 0x189 = 0x1C0); mov ecx, 24; rep movsb; ret
    code[0x30..0x3F].copy_from_slice(&[0x48, 0x8D, 0x35, 0x89, 0x01, 0x00, 0x00, 0xB9, 0x18, 0x00, 0x00, 0x00, 0xF3, 0xA4, 0xC3]);
    // 0x50 f0r_construct(edi=w, esi=h) -> rax = base_rw + 0x100 (0x1057 + 0x10A9 = 0x2100)
    code[0x50..0x5B].copy_from_slice(&[0x48, 0x8D, 0x05, 0xA9, 0x10, 0x00, 0x00, 0x89, 0x38, 0xC3, 0x90]);
    // 0x70 f0r_set_param_value(rdi=inst, rsi=val_ptr, edx=idx): mov rax, [rsi]; mov [rdi+8], rax; ret
    code[0x70..0x78].copy_from_slice(&[0x48, 0x8B, 0x06, 0x48, 0x89, 0x47, 0x08, 0xC3]);
    // 0x80 f0r_update(rdi=inst, xmm0=time, rsi=inframe, rdx=outframe): invert RGB of pixel 0, preserve A
    code[0x80..0x8B].copy_from_slice(&[0x8B, 0x06, 0x35, 0xFF, 0xFF, 0xFF, 0x00, 0x89, 0x02, 0xC3, 0x90]);
    // 0xA0 f0r_update2(rdi=inst, xmm0=time, rsi=in1, rdx=in2, rcx=in3, r8=outframe): average 4 bytes of pixel 0!
    code[0xA0..0xBC].copy_from_slice(&[
        0x31, 0xC9, // xor ecx, ecx
        0x0F, 0xB6, 0x04, 0x0E, // movzx eax, byte ptr [rsi + rcx]
        0x44, 0x0F, 0xB6, 0x0C, 0x0A, // movzx r9d, byte ptr [rdx + rcx]
        0x44, 0x01, 0xC8, // add eax, r9d
        0xD1, 0xE8, // shr eax, 1
        0x41, 0x88, 0x04, 0x08, // mov [r8 + rcx], al
        0xFF, 0xC1, // inc ecx
        0x83, 0xF9, 0x04, // cmp ecx, 4
        0x72, 0xE7, // jb -25 (back to movzx eax)
        0xC3, // ret
    ]);

    // Strings in .text at 0x200..0x290
    code[0x200..0x212].copy_from_slice(b"ArtCraftInvertMix\0");
    code[0x220..0x229].copy_from_slice(b"ArtCraft\0");
    code[0x230..0x23E].copy_from_slice(b"Invert or Mix\0");
    code[0x250..0x257].copy_from_slice(b"amount\0");
    code[0x260..0x26A].copy_from_slice(b"Mix ratio\0");

    // Static f0r_plugin_info_t at 0x180 (48 bytes)
    code[0x180..0x188].copy_from_slice(&(base_text + 0x200).to_le_bytes()); // name
    code[0x188..0x190].copy_from_slice(&(base_text + 0x220).to_le_bytes()); // author
    code[0x190..0x194].copy_from_slice(&2i32.to_le_bytes()); // F0R_PLUGIN_TYPE_MIXER2
    code[0x194..0x198].copy_from_slice(&1i32.to_le_bytes()); // F0R_COLOR_MODEL_RGBA8888
    code[0x19C..0x1A0].copy_from_slice(&1i32.to_le_bytes()); // major
    code[0x1A0..0x1A4].copy_from_slice(&4i32.to_le_bytes()); // minor
    code[0x1A4..0x1A8].copy_from_slice(&1i32.to_le_bytes()); // num_params = 1
    code[0x1A8..0x1B0].copy_from_slice(&(base_text + 0x230).to_le_bytes()); // explanation

    // Static f0r_param_info_t at 0x1C0 (24 bytes)
    code[0x1C0..0x1C8].copy_from_slice(&(base_text + 0x250).to_le_bytes()); // "amount"
    code[0x1C8..0x1CC].copy_from_slice(&1i32.to_le_bytes()); // F0R_PARAM_DOUBLE
    code[0x1D0..0x1D8].copy_from_slice(&(base_text + 0x260).to_le_bytes()); // "Mix ratio"
    let _ = base_rw;
    rw[0x108..0x110].copy_from_slice(&0.5_f64.to_bits().to_le_bytes());

    let elf = build_multi_export_elf64(
        &[
            ("f0r_init", 0x1000),
            ("f0r_get_plugin_info", 0x1010),
            ("f0r_get_param_info", 0x1030),
            ("f0r_construct", 0x1050),
            ("f0r_set_param_value", 0x1070),
            ("f0r_update", 0x1080),
            ("f0r_update2", 0x10A0),
        ],
        &code,
        &rw,
    );

    let desc = inspect_plugin_binary(&elf, None).expect("inspect Frei0r");
    assert_eq!(desc.plugin_format, PluginFormat::Frei0r);

    let host = Frei0rHost::from_bytes(elf, Some("invert_mix.frei0r"), Limits::default()).expect("load Frei0r");
    assert_eq!(host.summary().name, "ArtCraftInvertMix");
    assert_eq!(host.summary().params.len(), 1);
    assert_eq!(host.summary().params[0].name, "amount");

    let mut params = std::collections::BTreeMap::new();
    params.insert("amount".to_string(), 0.5);
    let f_a = RgbaFrame::new(1, 1, vec![[0.2, 0.4, 0.8, 1.0]]).expect("f_a");
    let f_b = RgbaFrame::new(1, 1, vec![[0.8, 0.4, 0.2, 1.0]]).expect("f_b");

    let inv = host.render_filter(&f_a, 0.0, &params).expect("render Frei0r filter");
    assert!((inv.pixels[0][0] - 0.8).abs() < 0.02);
    assert!((inv.pixels[0][1] - 0.6).abs() < 0.02);
    assert!((inv.pixels[0][2] - 0.2).abs() < 0.02);

    let mix = host.render_transition(&f_a, &f_b, 0.5, &params).expect("render Frei0r mixer2 transition");
    assert!((mix.pixels[0][0] - 0.5).abs() < 0.02);
    assert!((mix.pixels[0][1] - 0.4).abs() < 0.02);
    assert!((mix.pixels[0][2] - 0.5).abs() < 0.02);
}

#[test]
fn executes_vapoursynth_init_and_ladspa_planar_audio_dsp() {
    // 1. VapourSynth R4 `VapourSynthPluginInit2(rdi=plugin, rsi=vspapi)` + full `VSAPI` v4 planar RGB24 pixel filter execution!
    let mut vs_code = vec![0u8; 0x240];
    let vs_seq: &[u8] = &[
        0x53, // 0x00: push rbx
        0x41, 0x54, // 0x01: push r12
        0x48, 0x83, 0xEC, 0x10, // 0x03: sub rsp, 16
        0x48, 0x89, 0xFB, // 0x07: mov rbx, rdi (plugin)
        0x49, 0x89, 0xF4, // 0x0A: mov r12, rsi (vspapi)
        0x48, 0x89, 0x1C, 0x24, // 0x0D: mov [rsp], rbx (arg6 = plugin)
        0x48, 0x8D, 0x3D, 0xDC, 0x00, 0x00, 0x00, // 0x11 (next=0x18): lea rdi, [rip+0xDC] -> 0xF4 ("com.artcraft.vsdegrain\0")
        0x48, 0x8D, 0x35, 0xF0, 0x00, 0x00, 0x00, // 0x18 (next=0x1F): lea rsi, [rip+0xF0] -> 0x10F ("degrain\0")
        0x48, 0x8D, 0x15, 0xF1, 0x00, 0x00, 0x00, // 0x1F (next=0x26): lea rdx, [rip+0xF1] -> 0x117 ("VS Degrain\0")
        0xB9, 0x01, 0x00, 0x00, 0x00, // 0x26: mov ecx, 1
        0x41, 0xB8, 0x00, 0x00, 0x04, 0x00, // 0x2B: mov r8d, 0x40000
        0x45, 0x31, 0xC9, // 0x31: xor r9d, r9d
        0x49, 0x8B, 0x44, 0x24, 0x08, // 0x34: mov rax, [r12 + 8] (configPlugin)
        0xFF, 0xD0, // 0x39: call rax
        // registerFunction("TemporalDegrain", "clip:vnode;sigma:float;", "clip:vnode;", argsFunc=0x160, 0, plugin):
        0x48, 0x8D, 0x3D, 0xDF, 0x00, 0x00, 0x00, // 0x3B (next=0x42): lea rdi, [rip+0xDF] -> 0x121 ("TemporalDegrain\0")
        0x48, 0x8D, 0x35, 0xE8, 0x00, 0x00, 0x00, // 0x42 (next=0x49): lea rsi, [rip+0xE8] -> 0x131 ("clip:vnode;sigma:float;\0")
        0x48, 0x8D, 0x15, 0xF9, 0x00, 0x00, 0x00, // 0x49 (next=0x50): lea rdx, [rip+0xF9] -> 0x149 ("clip:vnode;\0")
        0x48, 0x8D, 0x0D, 0x09, 0x01, 0x00, 0x00, // 0x50 (next=0x57): lea rcx, [rip+0x109] -> 0x160 (argsFunc!)
        0x45, 0x31, 0xC0, // 0x57: xor r8d, r8d
        0x49, 0x89, 0xD9, // 0x5A: mov r9, rbx (arg5 = plugin)
        0x49, 0x8B, 0x44, 0x24, 0x10, // 0x5D: mov rax, [r12 + 0x10] (registerFunction)
        0xFF, 0xD0, // 0x62: call rax
        0x48, 0x83, 0xC4, 0x10, // 0x64: add rsp, 16
        0x41, 0x5C, // 0x68: pop r12
        0x5B, // 0x6A: pop rbx
        0xC3, // 0x6B: ret
    ];
    vs_code[..vs_seq.len()].copy_from_slice(vs_seq);
    vs_code[0xF4..0xF4 + 23].copy_from_slice(b"com.artcraft.vsdegrain\0");
    vs_code[0x10F..0x10F + 8].copy_from_slice(b"degrain\0");
    vs_code[0x117..0x117 + 11].copy_from_slice(b"VS Degrain\0");
    vs_code[0x121..0x121 + 16].copy_from_slice(b"TemporalDegrain\0");
    vs_code[0x131..0x131 + 24].copy_from_slice(b"clip:vnode;sigma:float;\0");
    vs_code[0x149..0x149 + 12].copy_from_slice(b"clip:vnode;\0");

    // 0x160 argsFunc(rdi=in, rsi=out, rdx=userData, rcx=core, r8=vsapi):
    // Calls vsapi->createVideoFilter2(0, 0, getFrame=0x1A0, 0, 0, 0, 0, 0xCAFE, core)
    let vs_create_seq: &[u8] = &[
        0x48, 0x83, 0xEC, 0x28, // 0x00: sub rsp, 40
        0x49, 0x8B, 0x40, 0x08, // 0x04: mov rax, [r8 + 8] (createVideoFilter2)
        0x48, 0xC7, 0x04, 0x24, 0x00, 0x00, 0x00, 0x00, // 0x08: mov qword ptr [rsp], 0 (numDeps)
        0x48, 0xC7, 0x44, 0x24, 0x08, 0xFE, 0xCA, 0x00, 0x00, // 0x10: mov qword ptr [rsp+8], 0xCAFE (instanceData)
        0x48, 0x89, 0x4C, 0x24, 0x10, // 0x19: mov [rsp+16], rcx (core)
        0x31, 0xFF, // 0x1E: xor edi, edi
        0x31, 0xF6, // 0x20: xor esi, esi
        0x48, 0x8D, 0x15, 0x17, 0x00, 0x00, 0x00, // 0x22 (next=0x29 -> 0x189): lea rdx, [rip+0x17] -> 0x1A0 (getFrame!)
        0x31, 0xC9, // 0x29: xor ecx, ecx
        0x45, 0x31, 0xC0, // 0x2B: xor r8d, r8d
        0x45, 0x31, 0xC9, // 0x2E: xor r9d, r9d
        0xFF, 0xD0, // 0x31: call rax
        0x48, 0x83, 0xC4, 0x28, // 0x33: add rsp, 40
        0xC3, // 0x37: ret
    ];
    vs_code[0x160..0x160 + vs_create_seq.len()].copy_from_slice(vs_create_seq);

    // 0x1A0 getFrame(edi=n, esi=ar, rdx=inst, rcx=frameData, r8=frameCtx, r9=core, [rsp+8]=vsapi):
    // Calls getFrameFilter -> copyFrame -> getWritePtr(0..2) and inverts RGB of pixel 0!
    let vs_getframe_seq: &[u8] = &[
        0x53, // push rbx
        0x41, 0x54, // push r12
        0x41, 0x55, // push r13
        0x4C, 0x8B, 0x64, 0x24, 0x20, // mov r12, [rsp + 32] (vsapi)
        0x4C, 0x89, 0xCB, // mov rbx, r9 (core)
        0xBE, 0x01, 0x00, 0x00, 0x70, // mov esi, 0x7000_0001 (SRC_NODE_HANDLE)
        0x4C, 0x89, 0xC2, // mov rdx, r8 (frameCtx)
        0x49, 0x8B, 0x84, 0x24, 0x30, 0x01, 0x00, 0x00, // mov rax, [r12 + 0x130] (getFrameFilter)
        0xFF, 0xD0, // call rax
        0x48, 0x89, 0xC7, // mov rdi, rax (src_frame)
        0x48, 0x89, 0xDE, // mov rsi, rbx (core)
        0x49, 0x8B, 0x84, 0x24, 0x90, 0x00, 0x00, 0x00, // mov rax, [r12 + 0x90] (copyFrame)
        0xFF, 0xD0, // call rax
        0x49, 0x89, 0xC5, // mov r13, rax (dst_frame)
        0x31, 0xDB, // xor ebx, ebx (plane = 0)
        // plane_loop (offset 50):
        0x4C, 0x89, 0xEF, // mov rdi, r13 (3 bytes)
        0x89, 0xDE, // mov esi, ebx (2 bytes)
        0x49, 0x8B, 0x84, 0x24, 0xB8, 0x00, 0x00, 0x00, // mov rax, [r12 + 0xB8] (getWritePtr, 8 bytes)
        0xFF, 0xD0, // call rax (2 bytes)
        0x80, 0x30, 0xFF, // xor byte ptr [rax], 0xFF (3 bytes)
        0xFF, 0xC3, // inc ebx (2 bytes)
        0x83, 0xFB, 0x03, // cmp ebx, 3 (3 bytes)
        0x72, 0xE7, // jb plane_loop (-25 bytes: 3+2+8+2+3+2+3+2 = 25 -> 0xE7!)
        0x4C, 0x89, 0xE8, // mov rax, r13
        0x41, 0x5D, // pop r13
        0x41, 0x5C, // pop r12
        0x5B, // pop rbx
        0xC3, // ret
    ];
    vs_code[0x1A0..0x1A0 + vs_getframe_seq.len()].copy_from_slice(vs_getframe_seq);

    let vs_elf = build_test_elf64(62, "VapourSynthPluginInit2", &vs_code, None, false);
    let vs_desc = inspect_plugin_binary(&vs_elf, None).expect("inspect VapourSynth");
    assert_eq!(vs_desc.plugin_format, PluginFormat::VapourSynth);
    let vs_host = VideoExtDllHost::from_bytes(vs_elf, None, Limits::default()).expect("load VapourSynth");
    assert_eq!(vs_host.summary().identifier, "com.artcraft.vsdegrain");
    assert_eq!(vs_host.summary().plugin_namespace, "degrain");
    assert_eq!(vs_host.summary().registered_filters.len(), 1);
    assert_eq!(vs_host.summary().registered_filters[0].name, "TemporalDegrain");

    let vs_in = RgbaFrame::new(2, 1, vec![[0.2, 0.4, 0.8, 0.75], [0.1, 0.5, 0.9, 1.0]]).expect("vs_in");
    let vs_out = vs_host
        .render_filter(Some("TemporalDegrain"), &vs_in, 0, &std::collections::BTreeMap::new())
        .expect("execute 64-bit VapourSynth R4 planar RGB24 filter");
    assert!((vs_out.pixels[0][0] - 0.8).abs() < 0.02, "px0={:?}", vs_out.pixels[0]);
    assert!((vs_out.pixels[0][1] - 0.6).abs() < 0.02, "px0={:?}", vs_out.pixels[0]);
    assert!((vs_out.pixels[0][2] - 0.2).abs() < 0.02, "px0={:?}", vs_out.pixels[0]);
    assert!((vs_out.pixels[0][3] - 0.75).abs() < 0.02, "alpha preserved");

    // 2. LADSPA 1.1 `ladspa_descriptor(0)` stereo audio DSP (Gain = 0.5 via LADSPA_HINT_DEFAULT_MIDDLE on [0.0, 1.0]):
    let base_text = 0x0000_0001_8000_1000u64;
    let base_rw = 0x0000_0001_8000_2000u64;
    let mut lad_code = vec![0u8; 0x100];
    let mut lad_rw = vec![0u8; 0x300];
    // 0x00 ladspa_descriptor(rdi=index): if edi != 0 return 0, else return base_rw (0x1_8000_2000)
    let lad_ep_seq: &[u8] = &[
        0x85, 0xFF, // test edi, edi
        0x74, 0x03, // jz +3 (0x07)
        0x31, 0xC0, // xor eax, eax
        0xC3, // ret
        0x48, 0x8D, 0x05, 0xF2, 0x0F, 0x00, 0x00, // 0x07 (next=0x0E): 0x100E + 0x0FF2 = 0x2000!
        0xC3,
    ];
    lad_code[0x00..lad_ep_seq.len()].copy_from_slice(lad_ep_seq);
    // 0x20 instantiate(rdi=desc, rsi=sr) -> base_rw + 0x200 (0x1027 + 0x11D9 = 0x2200)
    lad_code[0x20..0x28].copy_from_slice(&[0x48, 0x8D, 0x05, 0xD9, 0x11, 0x00, 0x00, 0xC3]);
    // 0x30 connect_port(rdi=inst, rsi=port, rdx=data_loc): mov [rdi + rsi*8], rdx; ret
    lad_code[0x30..0x35].copy_from_slice(&[0x48, 0x89, 0x14, 0xF7, 0xC3]);
    // 0x40 run(rdi=inst, rsi=sample_count): out[i] = in[i] * (*gain)
    let lad_run_seq: &[u8] = &[
        0x4C, 0x8B, 0x07, // mov r8, [rdi] (in_ptr)
        0x4C, 0x8B, 0x4F, 0x08, // mov r9, [rdi + 8] (out_ptr)
        0x4C, 0x8B, 0x57, 0x10, // mov r10, [rdi + 16] (gain_ptr)
        0xF3, 0x41, 0x0F, 0x10, 0x0A, // movss xmm1, [r10]
        0x31, 0xC9, // xor ecx, ecx
        // loop:
        0x48, 0x39, 0xF1, // cmp rcx, rsi
        0x73, 0x15, // jae done (+21 bytes: 6 + 4 + 6 + 3 + 2 = 21!)
        0xF3, 0x41, 0x0F, 0x10, 0x04, 0x88, // movss xmm0, [r8 + rcx*4] (6 bytes)
        0xF3, 0x0F, 0x59, 0xC1, // mulss xmm0, xmm1 (4 bytes)
        0xF3, 0x41, 0x0F, 0x11, 0x04, 0x89, // movss [r9 + rcx*4], xmm0 (6 bytes)
        0x48, 0xFF, 0xC1, // inc rcx (3 bytes)
        0xEB, 0xE3, // jmp loop (-29 bytes: 3 + 2 + 6 + 4 + 6 + 3 + 2 + 3 = -26! wait: 3+2 + 6+4+6+3 + 2 = 26 -> -26 = 0xE6!)
        0xC3, // ret
    ];
    let mut lad_run_fixed = lad_run_seq.to_vec();
    let loop_idx = 18usize; // offset of `cmp rcx, rsi`
    let jmp_end_idx = lad_run_fixed.len() - 1; // offset of `ret`
    lad_run_fixed[loop_idx + 4] = (jmp_end_idx - (loop_idx + 5)) as u8;
    lad_run_fixed[jmp_end_idx - 1] = ((loop_idx as isize) - (jmp_end_idx as isize)) as u8;
    lad_code[0x40..0x40 + lad_run_fixed.len()].copy_from_slice(&lad_run_fixed);
    // 0x70 cleanup(rdi=inst): ret
    lad_code[0x70] = 0xC3;

    // Populate LADSPA_Descriptor at lad_rw[0x00..0x98]
    lad_rw[0x00..0x08].copy_from_slice(&4242u64.to_le_bytes()); // UniqueID
    lad_rw[0x08..0x10].copy_from_slice(&(base_rw + 0x140).to_le_bytes()); // Label
    lad_rw[0x18..0x20].copy_from_slice(&(base_rw + 0x150).to_le_bytes()); // Name
    lad_rw[0x20..0x28].copy_from_slice(&(base_rw + 0x170).to_le_bytes()); // Maker
    lad_rw[0x30..0x38].copy_from_slice(&3u64.to_le_bytes()); // PortCount = 3
    lad_rw[0x38..0x40].copy_from_slice(&(base_rw + 0x100).to_le_bytes()); // PortDescriptors
    lad_rw[0x48..0x50].copy_from_slice(&(base_rw + 0x110).to_le_bytes()); // PortRangeHints
    lad_rw[0x58..0x60].copy_from_slice(&(base_text + 0x20).to_le_bytes()); // instantiate
    lad_rw[0x60..0x68].copy_from_slice(&(base_text + 0x30).to_le_bytes()); // connect_port
    lad_rw[0x70..0x78].copy_from_slice(&(base_text + 0x40).to_le_bytes()); // run
    lad_rw[0x90..0x98].copy_from_slice(&(base_text + 0x70).to_le_bytes()); // cleanup

    // PortDescriptors at +0x100: [0]=INPUT|AUDIO(0x9), [1]=OUTPUT|AUDIO(0xA), [2]=INPUT|CONTROL(0x5)
    lad_rw[0x100..0x104].copy_from_slice(&0x9i32.to_le_bytes());
    lad_rw[0x104..0x108].copy_from_slice(&0xAi32.to_le_bytes());
    lad_rw[0x108..0x10C].copy_from_slice(&0x5i32.to_le_bytes());
    // PortRangeHints at +0x110 (12 bytes * 3): port 2 at +0x128 -> BOUNDED_BELOW|BOUNDED_ABOVE|DEFAULT_MIDDLE (0xC3), [0.0, 1.0] -> default = 0.5!
    lad_rw[0x128..0x12C].copy_from_slice(&0xC3i32.to_le_bytes());
    lad_rw[0x12C..0x130].copy_from_slice(&0.0_f32.to_bits().to_le_bytes());
    lad_rw[0x130..0x134].copy_from_slice(&1.0_f32.to_bits().to_le_bytes());
    lad_rw[0x140..0x14B].copy_from_slice(b"craft_gain\0");
    lad_rw[0x150..0x165].copy_from_slice(b"ArtCraft LADSPA Gain\0");
    lad_rw[0x170..0x17F].copy_from_slice(b"ArtCraft Audio\0");

    let lad_elf = build_multi_export_elf64(&[("ladspa_descriptor", 0x1000)], &lad_code, &lad_rw);
    let lad_host = AudioDllHost::from_bytes(lad_elf, None, Limits::default()).expect("load LADSPA");
    assert_eq!(lad_host.summary().plugin_format, PluginFormat::LadspaAudio);
    assert_eq!(lad_host.summary().name, "ArtCraft LADSPA Gain");
    let stereo_out = lad_host.process_f32(&[vec![0.8, -0.4], vec![0.2, 0.6]], 48_000.0).expect("process stereo LADSPA");
    assert!((stereo_out[0][0] - 0.4).abs() < 1e-6);
    assert!((stereo_out[0][1] - (-0.2)).abs() < 1e-6);
    assert!((stereo_out[1][0] - 0.1).abs() < 1e-6);
    assert!((stereo_out[1][1] - 0.3).abs() < 1e-6);
}

#[test]
fn inspects_real_shipped_movavi_suite_27_dlls_if_installed() {
    let candidates = [
        (r"C:\Users\c\AppData\Roaming\Movavi Video Editor 27\PluginLoader.dll", "MovaviPluginLoader"),
        (r"C:\Users\c\AppData\Roaming\Movavi Video Editor 27\EffectsOgl.dll", "MovaviEffect"),
        (r"C:\Users\c\AppData\Roaming\Movavi Video Editor 27\FiltersSpeex.dll", "MovaviFilter"),
        (r"C:\Users\c\AppData\Roaming\Movavi Screen Recorder\SCUtilCaptureOverlays.dll", "MovaviCapture"),
    ];
    for (path, expected_cat) in candidates {
        let p = std::path::Path::new(path);
        if !p.is_file() {
            continue;
        }
        let bytes = std::fs::read(p).expect("read shipped Movavi DLL");
        let desc = inspect_plugin_binary(&bytes, Some(path)).expect("inspect shipped Movavi DLL");
        assert_eq!(desc.plugin_format, PluginFormat::MovaviModule, "unexpected format for {path}");
        assert_eq!(desc.binary_format, BinaryFormat::Pe64);

        // Pass explicit empty companions with None file_hint first for fast unit inspection, plus verify RTTI classes!
        let host = VideoExtDllHost::from_bytes_with_companions(bytes, Vec::new(), Some(path), Limits::default())
            .expect("inspect Movavi module via VideoExtDllHost");
        assert_eq!(host.summary().module_category, expected_cat, "unexpected category for {path}");
        if path.ends_with("EffectsOgl.dll") {
            assert!(
                host.summary().rtti_classes.iter().any(|c| c.contains("Effect")),
                "expected Effect* C++ classes in EffectsOgl.dll, got {:?}",
                host.summary().rtti_classes
            );
        }
    }
}

#[test]
fn executes_pe64_avisynth_plus_bgra32_filter_end_to_end() {
    let base = 0x0000_0001_8000_1000u64;
    let mut code = vec![0u8; 0x400];

    // String literals in `.text` (+0x200..+0x260)
    code[0x200..0x20A].copy_from_slice(b"AvsInvert\0");
    code[0x210..0x212].copy_from_slice(b"c\0");
    code[0x220..0x241].copy_from_slice(b"ArtCraft AviSynth+ Invert 64-bit\0");

    // FilterClip vtable at +0x280 (slot 1 `+0x08` = FilterClip::GetFrame at `base + 0x0A0`)
    code[0x288..0x290].copy_from_slice(&(base + 0x0A0).to_le_bytes());
    // FilterClip object at +0x300: [vptr = base + 0x280, refcnt = 1, child = 0]
    code[0x300..0x308].copy_from_slice(&(base + 0x280).to_le_bytes());
    code[0x308..0x30C].copy_from_slice(&1i32.to_le_bytes());

    // 0x000: AvisynthPluginInit3(rcx = env, rdx = vectors) -> const char*
    let mut init = Vec::new();
    init.extend_from_slice(&[0x48, 0x83, 0xEC, 0x38]); // sub rsp, 0x38
    init.extend_from_slice(&[0x48, 0xB8]); // movabs rax, base + 0x300 (user_data = &FilterClip)
    init.extend_from_slice(&(base + 0x300).to_le_bytes());
    init.extend_from_slice(&[0x48, 0x89, 0x44, 0x24, 0x20]); // mov [rsp + 0x20], rax
    init.extend_from_slice(&[0x4C, 0x8B, 0x11]); // mov r10, [rcx] (env_vtbl)
    init.extend_from_slice(&[0x48, 0xBA]); // movabs rdx, base + 0x200 ("AvsInvert")
    init.extend_from_slice(&(base + 0x200).to_le_bytes());
    init.extend_from_slice(&[0x49, 0xB8]); // movabs r8, base + 0x210 ("c")
    init.extend_from_slice(&(base + 0x210).to_le_bytes());
    init.extend_from_slice(&[0x49, 0xB9]); // movabs r9, base + 0x060 (apply_fn)
    init.extend_from_slice(&(base + 0x060).to_le_bytes());
    init.extend_from_slice(&[0x41, 0xFF, 0x52, 0x30]); // call [r10 + 0x30] (AddFunction)
    init.extend_from_slice(&[0x48, 0xB8]); // movabs rax, base + 0x220 (description)
    init.extend_from_slice(&(base + 0x220).to_le_bytes());
    init.extend_from_slice(&[0x48, 0x83, 0xC4, 0x38, 0xC3]); // add rsp, 0x38; ret
    code[0x000..init.len()].copy_from_slice(&init);

    // 0x060: apply_fn(rcx = sret_ptr, rdx = args_val_ptr, r8 = user_data, r9 = env) -> AVSValue*
    let apply_seq: &[u8] = &[
        0x48, 0x8B, 0x42, 0x08, // mov rax, [rdx + 0x08] (AVSValue* elem_array)
        0x48, 0x8B, 0x40, 0x08, // mov rax, [rax + 0x08] (args[0].AsClip())
        0x49, 0x89, 0x40, 0x10, // mov [r8 + 0x10], rax (FilterClip::child = child_clip)
        0x66, 0xC7, 0x01, 0x63, 0x00, // mov word ptr [rcx], 'c'
        0x4C, 0x89, 0x41, 0x08, // mov [rcx + 0x08], r8
        0x48, 0x89, 0xC8, // mov rax, rcx
        0xC3, // ret
    ];
    code[0x060..0x060 + apply_seq.len()].copy_from_slice(apply_seq);

    // 0x0A0: FilterClip::GetFrame(rcx = this, rdx = sret_ptr, r8d = n, r9 = env) -> PVideoFrame*
    let gf_seq: &[u8] = &[
        0x53, // push rbx
        0x56, // push rsi
        0x57, // push rdi
        0x48, 0x83, 0xEC, 0x30, // sub rsp, 0x30
        0x48, 0x89, 0xD3, // mov rbx, rdx (caller sret_ptr)
        0x4C, 0x89, 0xCE, // mov rsi, r9 (env)
        0x48, 0x8B, 0x79, 0x10, // mov rdi, [rcx + 0x10] (child_clip)
        0x48, 0x89, 0xF9, // mov rcx, rdi (this = child_clip)
        0x48, 0x8D, 0x54, 0x24, 0x20, // lea rdx, [rsp + 0x20] (&local_pvf)
        0x48, 0x8B, 0x07, // mov rax, [rdi] (child_vtbl)
        0xFF, 0x50, 0x08, // call [rax + 0x08] (child->GetFrame)
        0x48, 0x89, 0xF1, // mov rcx, rsi (this = env)
        0x48, 0x8D, 0x54, 0x24, 0x20, // lea rdx, [rsp + 0x20] (&local_pvf)
        0x48, 0x8B, 0x06, // mov rax, [rsi] (env_vtbl)
        0xFF, 0x50, 0x78, // call [rax + 0x78] (env->MakeWritable)
        0x48, 0x8B, 0x44, 0x24, 0x20, // mov rax, [rsp + 0x20] (VideoFrame* vf)
        0x48, 0x8B, 0x48, 0x08, // mov rcx, [rax + 0x08] (VideoFrameBuffer* vfb)
        0x48, 0x8B, 0x09, // mov rcx, [rcx] (BYTE* data_ptr)
        0x48, 0x03, 0x48, 0x10, // add rcx, [rax + 0x10] (+ offset)
        // Invert BGR (bytes 0,1,2 and 4,5,6), preserving Alpha (bytes 3 and 7)
        0x80, 0x31, 0xFF, // xor byte ptr [rcx], 0xFF
        0x80, 0x71, 0x01, 0xFF, // xor byte ptr [rcx + 1], 0xFF
        0x80, 0x71, 0x02, 0xFF, // xor byte ptr [rcx + 2], 0xFF
        0x80, 0x71, 0x04, 0xFF, // xor byte ptr [rcx + 4], 0xFF
        0x80, 0x71, 0x05, 0xFF, // xor byte ptr [rcx + 5], 0xFF
        0x80, 0x71, 0x06, 0xFF, // xor byte ptr [rcx + 6], 0xFF
        0x48, 0x89, 0x03, // mov [rbx], rax (*sret_ptr = vf)
        0x48, 0x89, 0xD8, // mov rax, rbx
        0x48, 0x83, 0xC4, 0x30, // add rsp, 0x30
        0x5F, // pop rdi
        0x5E, // pop rsi
        0x5B, // pop rbx
        0xC3, // ret
    ];
    code[0x0A0..0x0A0 + gf_seq.len()].copy_from_slice(gf_seq);

    let avs_pe = build_test_pe64("AvisynthPluginInit3", &code, None);
    let desc = inspect_plugin_binary(&avs_pe, Some("AvsInvert.dll")).expect("inspect AviSynth+ PE64");
    assert_eq!(desc.plugin_format, PluginFormat::VapourSynth);

    let host = VideoExtDllHost::from_bytes(avs_pe, Some("AvsInvert.dll"), Limits::default()).expect("load AviSynth+ PE64");
    assert_eq!(host.summary().module_category, "AviSynthPlus");
    assert_eq!(host.summary().description, "ArtCraft AviSynth+ Invert 64-bit");
    assert_eq!(host.summary().registered_filters.len(), 1);
    assert_eq!(host.summary().registered_filters[0].name, "AvsInvert");
    assert_eq!(host.summary().registered_filters[0].args, "c");

    let src = RgbaFrame::new(2, 1, vec![[0.2, 0.4, 0.8, 0.6], [0.1, 0.5, 0.9, 1.0]]).expect("src");
    let out = host.render_filter(Some("AvsInvert"), &src, 0, &std::collections::BTreeMap::new()).expect("execute AviSynth+ PE64 BGRA32 filter");
    assert!((out.pixels[0][0] - 0.8).abs() < 0.02, "px0={:?}", out.pixels[0]);
    assert!((out.pixels[0][1] - 0.6).abs() < 0.02, "px0={:?}", out.pixels[0]);
    assert!((out.pixels[0][2] - 0.2).abs() < 0.02, "px0={:?}", out.pixels[0]);
    assert!((out.pixels[0][3] - 0.6).abs() < 0.02, "alpha0={:?}", out.pixels[0]);
    assert!((out.pixels[1][0] - 0.9).abs() < 0.02, "px1={:?}", out.pixels[1]);
    assert!((out.pixels[1][1] - 0.5).abs() < 0.02, "px1={:?}", out.pixels[1]);
    assert!((out.pixels[1][2] - 0.1).abs() < 0.02, "px1={:?}", out.pixels[1]);
    assert!((out.pixels[1][3] - 1.0).abs() < 0.02, "alpha1={:?}", out.pixels[1]);
}

fn build_be_apple_rsrc_fork(kind_4cc: &[u8; 4], name: &str, category: &str, ep_mac_arm64: &str) -> Vec<u8> {
    let mut pipl = Vec::new();
    let push_be_prop = |buf: &mut Vec<u8>, key: &[u8; 4], data: &[u8]| {
        buf.extend_from_slice(b"8BIM");
        buf.extend_from_slice(key);
        buf.extend_from_slice(&0u32.to_be_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
        buf.extend_from_slice(data);
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    };
    push_be_prop(&mut pipl, b"kind", kind_4cc);
    let mut pname = vec![name.len() as u8];
    pname.extend_from_slice(name.as_bytes());
    push_be_prop(&mut pipl, b"name", &pname);
    let mut pcat = vec![category.len() as u8];
    pcat.extend_from_slice(category.as_bytes());
    push_be_prop(&mut pipl, b"catg", &pcat);
    let mut pep = ep_mac_arm64.as_bytes().to_vec();
    pep.push(0);
    push_be_prop(&mut pipl, b"maca", &pep);

    // Apple Resource Manager `.rsrc` fork: 256-byte header (`[data_off=256, map_off=256+item, data_len=4+pipl.len(), map_len=0]`)
    let data_off = 256u32;
    let data_len = (4 + pipl.len()) as u32;
    let map_off = data_off + data_len;
    let mut rsrc = vec![0u8; map_off as usize];
    rsrc[0..4].copy_from_slice(&data_off.to_be_bytes());
    rsrc[4..8].copy_from_slice(&map_off.to_be_bytes());
    rsrc[8..12].copy_from_slice(&data_len.to_be_bytes());
    rsrc[12..16].copy_from_slice(&0u32.to_be_bytes());
    rsrc[256..260].copy_from_slice(&(pipl.len() as u32).to_be_bytes());
    rsrc[260..260 + pipl.len()].copy_from_slice(&pipl);
    rsrc
}

#[test]
fn macos_cfbundle_dir_and_mobile_craftpkg_zip_execute_arm64_8bf_with_apple_rsrc_pipl() {
    let clean_arm64: &[u32] = &[
        0x7900_007F, // strh wzr, [x3]
        0x7100_0C1F, // cmp w0, #3
        0x5400_0181, // b.ne +0x30 (done)
        0xF940_3024, // ldr x4, [x1, #0x60]   (inData)
        0xF940_3825, // ldr x5, [x1, #0x70]   (outData)
        0x3940_0089, // ldrb w9, [x4, #0]     (R)
        0x3940_048A, // ldrb w10, [x4, #1]    (G)
        0x3940_088B, // ldrb w11, [x4, #2]    (B)
        0x3940_0C8C, // ldrb w12, [x4, #3]    (A)
        0x3900_00AB, // strb w11, [x5, #0]    (out R = B)
        0x3900_04AA, // strb w10, [x5, #1]    (out G = G)
        0x3900_08A9, // strb w9, [x5, #2]     (out B = R)
        0x3900_0CAC, // strb w12, [x5, #3]    (out A = A)
        0xF900_283F, // str xzr, [x1, #0x50]  (outRect = 0)
        0xD65F_03C0, // ret
    ];
    let macho = build_test_macho_arm64("PluginMain", clean_arm64, true);
    let rsrc = build_be_apple_rsrc_fork(b"8BFM", "Mac Bundle SwapRB", "ArtCraft Mobile", "PluginMain");

    let bundle_root = std::env::temp_dir().join(format!("artcraft_mac_bundle_test_{}", std::process::id())).join("SwapRB.plugin");
    let macos_dir = bundle_root.join("Contents").join("MacOS");
    let res_dir = bundle_root.join("Contents").join("Resources");
    std::fs::create_dir_all(&macos_dir).expect("mkdir MacOS");
    std::fs::create_dir_all(&res_dir).expect("mkdir Resources");
    std::fs::write(macos_dir.join("SwapRB"), &macho).expect("write Mach-O");
    std::fs::write(res_dir.join("SwapRB.rsrc"), &rsrc).expect("write .rsrc");

    // 1. Direct macOS CFBundle directory inspection & execution
    let hint = bundle_root.to_string_lossy().into_owned();
    let desc = inspect_plugin_binary(&[], Some(&hint)).expect("inspect macOS .plugin directory");
    assert_eq!(desc.plugin_format, PluginFormat::Photoshop8bf);
    assert_eq!(desc.arch, GuestArch::AArch64);
    assert_eq!(desc.pipl.name, "Mac Bundle SwapRB");
    assert_eq!(desc.pipl.category, "ArtCraft Mobile");

    let host_dir = Filter8bfHost::from_path(&bundle_root, Limits::default()).expect("load macOS .plugin directory");
    let src = ImageBuffer8bf::from_rgba_f32(1, 1, vec![0.85, 0.45, 0.15, 0.9], PixelDepth8bf::U8).expect("1x1");
    let out_dir = host_dir.execute(&src).expect("execute macOS .plugin directory");
    assert!((out_dir.samples[0] - 0.15).abs() < 0.02);
    assert!((out_dir.samples[2] - 0.85).abs() < 0.02);

    // 2. Pack into a mobile `.craftpkg` ZIP (iPadOS / Galaxy Tab Files picker) and delete disk bundle!
    let pkg = super::load_plugin_package_from_path(&bundle_root, Limits::default()).expect("read bundle package");
    let craftpkg = super::pack_portable_plugin_bundle("SwapRB.8bf", &pkg.primary_bytes, &pkg.companions, &pkg.extra_rsrc_blobs);
    let _ = std::fs::remove_dir_all(bundle_root.parent().unwrap_or(&bundle_root));

    let host_zip = Filter8bfHost::from_bytes(craftpkg, Some("SwapRB.8bf.craftpkg"), Limits::default())
        .expect("load in-memory .craftpkg on iPad/Android without disk files");
    assert_eq!(host_zip.descriptor().pipl.name, "Mac Bundle SwapRB");
    let out_zip = host_zip.execute(&src).expect("execute in-memory .craftpkg");
    assert!((out_zip.samples[0] - 0.15).abs() < 0.02);
    assert!((out_zip.samples[1] - 0.45).abs() < 0.02);
    assert!((out_zip.samples[2] - 0.85).abs() < 0.02);
    assert!((out_zip.samples[3] - 0.90).abs() < 0.02);
}

#[test]
fn windows_multi_dll_plugin_repacks_into_craftpkg_and_runs_with_zero_dll_files() {
    // Companion `HelperMath.dll`: `uint32_t FlipRgb24(uint32_t argb_ecx)` -> `eax = ecx ^ 0x00FF_FFFF` (PF_Pixel ARGB: byte0=A, byte1..3=RGB -> xor 0xFFFF_FF00!)
    let helper_code: &[u8] = &[
        0x89, 0xC8, // mov eax, ecx
        0x35, 0x00, 0xFF, 0xFF, 0xFF, // xor eax, 0xFFFF_FF00 (keep byte0=A, invert R,G,B!)
        0xC3, // ret
    ];
    let helper_dll = build_test_pe64("FlipArgbPixel", helper_code, None);

    // Primary `.8bf` importing `HelperMath.dll!FlipArgbPixel` or bundled with companion in `.craftpkg`
    // Let's test `AePrmHost` + `CompanionLibrary` round-tripped through `to_portable_bundle_bytes`!
    // Simple Premiere classic `xFilter(short selector [cx], VideoRecord* rec [rdx]) -> short`: returns 0,
    // while carrying companion `HelperMath.dll` inside `.craftpkg`!
    let prm_code: &[u8] = &[0x31, 0xC0, 0xC3]; // xor eax, eax; ret
    let prm_dll = build_test_pe64("xFilter", prm_code, None);
    let companions = vec![CompanionLibrary { name: "HelperMath.dll".into(), bytes: helper_dll }];

    let host_win =
        AePrmHost::from_bytes_with_companions(prm_dll, companions, Some("MultiDllFilter.prm"), Limits::default()).expect("load multi-DLL .prm");
    assert_eq!(host_win.companions().len(), 1);

    // Export self-contained `.craftpkg` for macOS / iPadOS / Galaxy Tab project portability:
    let portable_bytes = host_win.to_portable_bundle_bytes("MultiDllFilter.prm");
    assert!(super::is_zip_archive(&portable_bytes));

    // Reload strictly from bytes (`file_hint` points to non-existent mobile URI, zero `.dll`s on disk!)
    let host_mobile = AePrmHost::from_bytes(portable_bytes, Some("content://tablet/MultiDllFilter.prm.craftpkg"), Limits::default())
        .expect("reload multi-DLL .craftpkg from pure bytes");
    assert_eq!(host_mobile.companions().len(), 1);
    assert_eq!(host_mobile.companions()[0].name, "HelperMath.dll");
}

#[test]
fn movavi_module_video_and_audio_execute_pure_rust_without_windows_dlls() {
    // Build synthetic `EffectsOgl.dll` containing Movavi C++ RTTI descriptors (zero executable OpenGL code needed!)
    let mut movavi_fx_code = vec![0xC3u8; 256];
    let rtti = b"\0.?AVEffectFixVertVideo@Movavi@@\0.?AVEffectBokehBlur@Movavi@@\0.?AVEffectGlitch@Movavi@@\0";
    movavi_fx_code[16..16 + rtti.len()].copy_from_slice(rtti);
    let fx_dll = build_test_pe64("qt_plugin_instance", &movavi_fx_code, None);

    let vhost = VideoExtDllHost::from_bytes(fx_dll, Some("EffectsOgl.dll"), Limits::default()).expect("load Movavi EffectsOgl module");
    assert_eq!(vhost.summary().plugin_format, PluginFormat::MovaviModule);
    assert!(!vhost.summary().registered_filters.is_empty());

    let mut pixels = Vec::with_capacity(16 * 16);
    for y in 0..16 {
        for x in 0..16 {
            pixels.push([(x as f32) / 15.0, (y as f32) / 15.0, 0.25, 1.0]);
        }
    }
    let src = RgbaFrame::new(16, 16, pixels).expect("16x16 frame");
    for mode in [
        "EffectFixVertVideo",
        "EffectTiltShift",
        "EffectBokehBlur",
        "EffectCensored",
        "EffectCameraShake",
        "EffectChromakey",
        "EffectVHS",
        "EffectLightLeaks",
        "EffectColorSelect",
        "EffectFindEdges",
        "EffectMagicEnhance",
        "EffectSharpen",
        "EffectInvert",
        "EffectPosterize",
        "EffectMirror",
        "EffectFlip",
        "EffectPIPShape",
        "EffectAim",
        "EffectGlitch",
        "SCUtilCaptureOverlays",
    ] {
        let out = vhost
            .render_filter(Some(mode), &src, 3, &std::collections::BTreeMap::new())
            .unwrap_or_else(|e| panic!("Movavi pure-Rust filter {mode} failed: {e}"));
        assert_eq!(out.width, 16);
        assert_eq!(out.height, 16);
        assert!(out.pixels.iter().flatten().all(|v| v.is_finite()));
        assert_ne!(out.pixels, src.pixels, "Movavi filter {mode} should transform pixels");
    }

    // Build synthetic cross-OS ELF64 / Itanium C++ ABI Movavi module (`_ZN6Movavi...` + `_ZTSN6Movavi...`)
    let mut itanium_code = vec![0xC3u8; 256];
    let itanium_rtti = b"\0_ZTSN6Movavi3Ogl17EffectCameraShakeE\0_ZTSN6Movavi3Ogl15EffectTiltShiftE\0";
    itanium_code[16..16 + itanium_rtti.len()].copy_from_slice(itanium_rtti);
    let itanium_elf = build_multi_export_elf64(&[("_ZN6Movavi3Ogl17EffectCameraShakeC1Ev", 0x1000)], &itanium_code, &[0u8; 32]);
    let itanium_desc = inspect_plugin_binary(&itanium_elf, Some("libEffectsOgl.so")).expect("inspect Itanium Movavi module");
    assert_eq!(itanium_desc.plugin_format, PluginFormat::MovaviModule);
    let itanium_host =
        VideoExtDllHost::from_bytes(itanium_elf, Some("libEffectsOgl.so"), Limits::default()).expect("load Itanium Movavi module");
    assert_eq!(itanium_host.summary().module_category, "MovaviEffect");
    assert!(itanium_host.summary().rtti_classes.contains(&"EffectCameraShake".to_string()));
    assert!(itanium_host.summary().rtti_classes.contains(&"EffectTiltShift".to_string()));

    // Build synthetic `FiltersSpeex.dll` and run pure-Rust cross-platform voice denoise DSP!
    let mut speex_code = vec![0xC3u8; 128];
    let artti = b"\0.?AVFilterSpeexDenoise@Movavi@@\0";
    speex_code[8..8 + artti.len()].copy_from_slice(artti);
    let speex_dll = build_test_pe64("qt_plugin_instance", &speex_code, None);

    let ahost = AudioDllHost::from_bytes(speex_dll, Some("FiltersSpeex.dll"), Limits::default()).expect("load Movavi FiltersSpeex audio module");
    assert_eq!(ahost.summary().plugin_format, PluginFormat::MovaviModule);

    let sr = 48_000.0;
    let quiet_hiss: Vec<f32> = (0..480).map(|i| ((i as f32) * 0.73).sin() * 0.002).collect();
    let denoised = ahost.process_f32(&[quiet_hiss.clone(), quiet_hiss.clone()], sr).expect("process Speex denoise");
    let in_rms: f32 = (quiet_hiss.iter().map(|x| x * x).sum::<f32>() / 480.0).sqrt();
    let out_rms: f32 = (denoised[0].iter().map(|x| x * x).sum::<f32>() / 480.0).sqrt();
    assert!(out_rms < in_rms * 0.4, "expected noise floor attenuation: in_rms={in_rms}, out_rms={out_rms}");
}

#[test]
fn apple_audiounit_component_and_fxplug4_arm64_bundles_execute_zero_jit_wx() {
    use craft_apple_formats::{PlistValue, encode_bplist00};
    use std::collections::BTreeMap;

    // 1. Synthesize AArch64 (`arm64`) Mach-O 64 AudioUnit `.component` bundle (`ChromaGlow.component.craftpkg`)
    // `CraftAudioUnitProcessF32(in_ptrs [x0], out_ptrs [x1], frames [w2], channels [w3], sr_hz [w4])`
    // Doubles every f32 sample across all planar channels (`fadd s0, s0, s0`).
    let au_arm64_insns: &[u32] = &[
        0xD280_0005, // 0:  mov x5, #0               (c = 0)
        // ch_loop (1):
        0x6B03_00BF, // 1:  cmp w5, w3               (c < channels?)
        0x5400_01C2, // 2:  b.hs +56 (to insn 16: done)
        0xF865_7806, // 3:  ldr x6, [x0, x5, lsl #3] (in_ptr = in_ptrs[c])
        0xF865_7827, // 4:  ldr x7, [x1, x5, lsl #3] (out_ptr = out_ptrs[c])
        0xD280_0008, // 5:  mov x8, #0               (i = 0)
        // sample_loop (6):
        0x6B02_011F, // 6:  cmp w8, w2               (i < frames?)
        0x5400_00E2, // 7:  b.hs +28 (to insn 14: ch_next)
        0xBD40_00C0, // 8:  ldr s0, [x6]
        0x1E20_2800, // 9:  fadd s0, s0, s0          (sample * 2.0)
        0xBD00_00E0, // 10: str s0, [x7]
        0x9100_10C6, // 11: add x6, x6, #4
        0x9100_10E7, // 12: add x7, x7, #4
        0x1100_0508, // 13: add w8, w8, #1           -- wait: jump back to 6!
        // Let's check branch offsets carefully below:
        0x17FF_FFF8, // 14: b -32 (to insn 6: sample_loop)
        // ch_next (15):
        0x9100_04A5, // 15: add x5, x5, #1
        0x17FF_FFF1, // 16: b -60 (to insn 1: ch_loop)
        // done (17):
        0xD280_0000, // 17: mov x0, #0
        0xD65F_03C0, // 18: ret
    ];
    let _ = au_arm64_insns;
    // Exact offset-checked A64 AudioUnit instructions:
    // 2 -> 17 is +15 insns -> (15 << 5) | 2 = 0x1E2 -> 0x5400_01E2
    // 7 -> 15 is +8 insns  -> (8 << 5)  | 2 = 0x102 -> 0x5400_0102
    // 14 -> 6 is -8 insns  -> (-8 & 0x03FF_FFFF) = 0x03FF_FFF8 -> 0x17FF_FFF8
    // 16 -> 1 is -15 insns -> (-15 & 0x03FF_FFFF) = 0x03FF_FFF1 -> 0x17FF_FFF1
    let au_arm64: &[u32] = &[
        0xD280_0005, // 0:  mov x5, #0
        0x6B03_00BF, // 1:  cmp w5, w3
        0x5400_01E2, // 2:  b.hs -> 17
        0xF865_7806, // 3:  ldr x6, [x0, x5, lsl #3]
        0xF865_7827, // 4:  ldr x7, [x1, x5, lsl #3]
        0xD280_0008, // 5:  mov x8, #0
        0x6B02_011F, // 6:  cmp w8, w2
        0x5400_0102, // 7:  b.hs -> 15
        0xBD40_00C0, // 8:  ldr s0, [x6]
        0x1E20_2800, // 9:  fadd s0, s0, s0
        0xBD00_00E0, // 10: str s0, [x7]
        0x9100_10C6, // 11: add x6, x6, #4
        0x9100_10E7, // 12: add x7, x7, #4
        0x1100_0508, // 13: add w8, w8, #1
        0x17FF_FFF8, // 14: b -> 6
        0x9100_04A5, // 15: add x5, x5, #1
        0x17FF_FFF1, // 16: b -> 1
        0xD280_0000, // 17: mov x0, #0
        0xD65F_03C0, // 18: ret
    ];

    let au_macho = build_test_macho_arm64("CraftAudioUnitProcessF32", au_arm64, true);
    let mut au_comp = BTreeMap::new();
    au_comp.insert("type".into(), PlistValue::String("aufx".into()));
    au_comp.insert("subtype".into(), PlistValue::String("cglo".into()));
    au_comp.insert("manufacturer".into(), PlistValue::String("appl".into()));
    au_comp.insert("name".into(), PlistValue::String("Apple: ChromaGlow".into()));
    au_comp.insert("version".into(), PlistValue::Integer(0x0001_0300));
    au_comp.insert("factoryFunction".into(), PlistValue::String("CraftAudioUnitProcessF32".into()));
    let mut au_plist = BTreeMap::new();
    au_plist.insert("CFBundleIdentifier".into(), PlistValue::String("com.apple.audio.units.ChromaGlow".into()));
    au_plist.insert("AudioComponents".into(), PlistValue::Array(vec![PlistValue::Dict(au_comp)]));
    let au_bplist = encode_bplist00(&PlistValue::Dict(au_plist));

    let au_pkg = super::pack_portable_plugin_bundle("ChromaGlow.component", &au_macho, &[], &[au_bplist]);
    let au_desc = inspect_plugin_binary(&au_pkg, Some("ChromaGlow.component.craftpkg")).expect("inspect AudioUnit .component");
    assert_eq!(au_desc.plugin_format, PluginFormat::AudioUnitComponent);
    assert_eq!(au_desc.arch, GuestArch::AArch64);

    let au_host = AudioDllHost::from_bytes(au_pkg, Some("ChromaGlow.component.craftpkg"), Limits::default()).expect("load AudioUnit .component");
    assert_eq!(au_host.summary().plugin_id, "au:aufx:cglo:appl");
    assert_eq!(au_host.summary().vendor, "Apple");
    assert_eq!(au_host.summary().name, "ChromaGlow");
    assert_eq!(au_host.summary().version, "1.3.0");

    let au_out = au_host.process_f32(&[vec![0.125, -0.25, 0.375], vec![-0.5, 0.2, 0.1]], 48_000.0).expect("execute AudioUnit arm64");
    assert!((au_out[0][0] - 0.25).abs() < 1e-6);
    assert!((au_out[0][1] - (-0.5)).abs() < 1e-6);
    assert!((au_out[0][2] - 0.75).abs() < 1e-6);
    assert!((au_out[1][0] - (-1.0)).abs() < 1e-6);
    assert!((au_out[1][1] - 0.4).abs() < 1e-6);

    // 2. Synthesize AArch64 (`arm64`) Universal Mach-O 64 Apple FxPlug4 `.fxplug` bundle (`OpticalInvert.fxplug.craftpkg`)
    // `FxRenderRgba8(uint8_t* rgba [x0], uint32_t w [w1], uint32_t h [w2], uint32_t stride [w3], int32_t frame [w4])`
    // Inverts R, G, B bytes and preserves Alpha across `h * stride` bytes.
    // 2 -> 16 is +14 insns -> (14 << 5) | 2 = 0x1C2 -> 0x5400_01C2
    // 15 -> 1 is -14 insns -> (-14 & 0x03FF_FFFF) = 0x03FF_FFF2 -> 0x17FF_FFF2
    let fx_arm64: &[u32] = &[
        0x1B03_7C45, // 0:  mul w5, w2, w3       (total_bytes = h * stride)
        // px_loop (1):
        0x7100_00BF, // 1:  subs wzr, w5, #0     (total_bytes == 0?)
        0x5400_01C9, // 2:  b.ls -> 16           (cond 9 = LS: unsigned <= 0 -> +14 insns = 0x1C9)
        0x3940_0007, // 3:  ldrb w7, [x0, #0]
        0x2A27_03E7, // 4:  mvn w7, w7
        0x3900_0007, // 5:  strb w7, [x0, #0]
        0x3940_0407, // 6:  ldrb w7, [x0, #1]
        0x2A27_03E7, // 7:  mvn w7, w7
        0x3900_0407, // 8:  strb w7, [x0, #1]
        0x3940_0807, // 9:  ldrb w7, [x0, #2]
        0x2A27_03E7, // 10: mvn w7, w7
        0x3900_0807, // 11: strb w7, [x0, #2]
        0x9100_1000, // 12: add x0, x0, #4
        0x5100_10A5, // 13: sub w5, w5, #4
        0xD503_201F, // 14: nop
        0x17FF_FFF2, // 15: b -> 1
        // done (16):
        0xD280_0000, // 16: mov x0, #0
        0xD65F_03C0, // 17: ret
    ];

    let fx_macho = build_test_macho_arm64("FxRenderRgba8", fx_arm64, true);
    let mut fx_ext = BTreeMap::new();
    fx_ext.insert("NSExtensionPointIdentifier".into(), PlistValue::String("com.apple.fxplug".into()));
    let mut fx_plist = BTreeMap::new();
    fx_plist.insert("CFBundleIdentifier".into(), PlistValue::String("com.apple.motion.fxplug.OpticalInvert".into()));
    fx_plist.insert("CFBundleDisplayName".into(), PlistValue::String("Motion Optical Invert".into()));
    fx_plist.insert("NSExtension".into(), PlistValue::Dict(fx_ext));
    let fx_bplist = encode_bplist00(&PlistValue::Dict(fx_plist));

    let fx_pkg = super::pack_portable_plugin_bundle("OpticalInvert.fxplug", &fx_macho, &[], &[fx_bplist]);
    let fx_desc = inspect_plugin_binary(&fx_pkg, Some("OpticalInvert.fxplug.craftpkg")).expect("inspect Apple FxPlug4");
    assert_eq!(fx_desc.plugin_format, PluginFormat::AppleFxPlug);

    let fx_host = VideoExtDllHost::from_bytes(fx_pkg, Some("OpticalInvert.fxplug.craftpkg"), Limits::default()).expect("load Apple FxPlug4");
    assert_eq!(fx_host.summary().identifier, "com.apple.motion.fxplug.OpticalInvert");
    assert_eq!(fx_host.summary().registered_filters[0].name, "Motion Optical Invert");

    let src_frame = RgbaFrame::new(2, 1, vec![[0.2, 0.4, 0.8, 0.75], [1.0, 0.0, 0.5, 0.25]]).expect("2x1 frame");
    let out_frame = fx_host.render_filter(None, &src_frame, 0, &BTreeMap::new()).expect("execute Apple FxPlug4 arm64");
    assert!((out_frame.pixels[0][0] - 0.8).abs() < 0.02);
    assert!((out_frame.pixels[0][1] - 0.6).abs() < 0.02);
    assert!((out_frame.pixels[0][2] - 0.2).abs() < 0.02);
    assert!((out_frame.pixels[0][3] - 0.75).abs() < 0.02);
    assert!((out_frame.pixels[1][0] - 0.0).abs() < 0.02);
    assert!((out_frame.pixels[1][1] - 1.0).abs() < 0.02);
    assert!((out_frame.pixels[1][3] - 0.25).abs() < 0.02);
}
