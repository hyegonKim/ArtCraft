//! Unit tests for cross-platform C++ `.aex`, `.prm`, and Mach-O `.plugin` binary execution
//! inside `effectcraft-plugin` (zero-JIT, works on all targets including `wasm32`).

use effectcraft_effects::{Buf, EffectCtx, EffectEnv, Image};
use effectcraft_project::build::Ids;

use crate::native_vm::{CompanionLibrary, Limits, PluginFormat, inspect_plugin_binary};
use crate::{
    EffectPlugin, NativeAePrmPlugin, NativeOfxPlugin, PluginFrame, PluginParams, is_native_plugin_binary, is_openfx_binary, load_native_binary, load_plugin,
    load_plugin_bytes, load_plugin_file, preview,
};

fn build_test_pe64(export_name: &str, code: &[u8], pipl_payload: Option<&[u8]>) -> Vec<u8> {
    let mut img = vec![0u8; 0x4000];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    img[pe..pe + 4].copy_from_slice(b"PE\0\0");
    img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    let nsec: u16 = if pipl_payload.is_some() { 3 } else { 2 };
    img[pe + 6..pe + 8].copy_from_slice(&nsec.to_le_bytes());
    img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
    img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());

    let opt = pe + 24;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
    img[opt + 16..opt + 20].copy_from_slice(&0u32.to_le_bytes());
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x5000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());

    let dd = opt + 112;
    img[dd..dd + 4].copy_from_slice(&0x2000u32.to_le_bytes());
    img[dd + 4..dd + 8].copy_from_slice(&0x200u32.to_le_bytes());
    if pipl_payload.is_some() {
        img[dd + 16..dd + 20].copy_from_slice(&0x3000u32.to_le_bytes());
        img[dd + 20..dd + 24].copy_from_slice(&0x800u32.to_le_bytes());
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
    write_sec(&mut img, 0, b".text", 0x1000, 0x1000, 0x0800, 0x0400);
    write_sec(&mut img, 1, b".edata", 0x1000, 0x2000, 0x0400, 0x0C00);
    if pipl_payload.is_some() {
        write_sec(&mut img, 2, b".rsrc", 0x1000, 0x3000, 0x0800, 0x1000);
    }

    img[0x0400..0x0400 + code.len()].copy_from_slice(code);

    let eo = 0x0C00usize;
    img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 20..eo + 24].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 24..eo + 28].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 28..eo + 32].copy_from_slice(&0x2040u32.to_le_bytes());
    img[eo + 32..eo + 36].copy_from_slice(&0x2044u32.to_le_bytes());
    img[eo + 36..eo + 40].copy_from_slice(&0x2048u32.to_le_bytes());
    img[eo + 0x40..eo + 0x44].copy_from_slice(&0x1000u32.to_le_bytes());
    img[eo + 0x44..eo + 0x48].copy_from_slice(&0x2050u32.to_le_bytes());
    img[eo + 0x48..eo + 0x4A].copy_from_slice(&0u16.to_le_bytes());
    let nb = export_name.as_bytes();
    img[eo + 0x50..eo + 0x50 + nb.len()].copy_from_slice(nb);

    if let Some(payload) = pipl_payload {
        let ro = 0x1000usize;
        img[ro + 14..ro + 16].copy_from_slice(&1u16.to_le_bytes());
        img[ro + 16..ro + 20].copy_from_slice(&10u32.to_le_bytes());
        img[ro + 20..ro + 24].copy_from_slice(&(0x8000_0020u32).to_le_bytes());
        img[ro + 0x20 + 14..ro + 0x20 + 16].copy_from_slice(&1u16.to_le_bytes());
        img[ro + 0x20 + 16..ro + 0x20 + 20].copy_from_slice(&16000u32.to_le_bytes());
        img[ro + 0x20 + 20..ro + 0x20 + 24].copy_from_slice(&(0x8000_0040u32).to_le_bytes());
        img[ro + 0x40 + 14..ro + 0x40 + 16].copy_from_slice(&1u16.to_le_bytes());
        img[ro + 0x40 + 16..ro + 0x40 + 20].copy_from_slice(&1033u32.to_le_bytes());
        img[ro + 0x40 + 20..ro + 0x40 + 24].copy_from_slice(&0x60u32.to_le_bytes());
        img[ro + 0x60..ro + 0x64].copy_from_slice(&0x3080u32.to_le_bytes());
        img[ro + 0x64..ro + 0x68].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        img[ro + 0x80..ro + 0x80 + payload.len()].copy_from_slice(payload);
    }
    img
}

fn build_test_macho_arm64(export_name: &str, instructions: &[u32], wrap_universal: bool) -> Vec<u8> {
    let mut mo = vec![0u8; 0x1000];
    mo[0..4].copy_from_slice(&0xFEED_FACFu32.to_le_bytes());
    mo[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes());
    mo[12..16].copy_from_slice(&0x08u32.to_le_bytes());
    mo[16..20].copy_from_slice(&2u32.to_le_bytes());
    mo[20..24].copy_from_slice(&((152 + 24) as u32).to_le_bytes());

    let lc = 32usize;
    mo[lc..lc + 4].copy_from_slice(&0x19u32.to_le_bytes());
    mo[lc + 4..lc + 8].copy_from_slice(&152u32.to_le_bytes());
    mo[lc + 8..lc + 14].copy_from_slice(b"__TEXT");
    mo[lc + 24..lc + 32].copy_from_slice(&0x0000_0001_0000_0000u64.to_le_bytes());
    mo[lc + 32..lc + 40].copy_from_slice(&0x1000u64.to_le_bytes());
    mo[lc + 40..lc + 48].copy_from_slice(&0u64.to_le_bytes());
    mo[lc + 48..lc + 56].copy_from_slice(&0x0800u64.to_le_bytes());
    mo[lc + 64..lc + 68].copy_from_slice(&1u32.to_le_bytes());

    let sec = lc + 72;
    mo[sec..sec + 6].copy_from_slice(b"__text");
    mo[sec + 16..sec + 22].copy_from_slice(b"__TEXT");
    mo[sec + 32..sec + 40].copy_from_slice(&0x0000_0001_0000_0400u64.to_le_bytes());
    mo[sec + 40..sec + 48].copy_from_slice(&((instructions.len() * 4) as u64).to_le_bytes());
    mo[sec + 48..sec + 52].copy_from_slice(&0x0400u32.to_le_bytes());

    let sym_lc = lc + 152;
    mo[sym_lc..sym_lc + 4].copy_from_slice(&0x02u32.to_le_bytes());
    mo[sym_lc + 4..sym_lc + 8].copy_from_slice(&24u32.to_le_bytes());
    mo[sym_lc + 8..sym_lc + 12].copy_from_slice(&0x0800u32.to_le_bytes());
    mo[sym_lc + 12..sym_lc + 16].copy_from_slice(&1u32.to_le_bytes());
    mo[sym_lc + 16..sym_lc + 20].copy_from_slice(&0x0820u32.to_le_bytes());
    mo[sym_lc + 20..sym_lc + 24].copy_from_slice(&0x0100u32.to_le_bytes());

    for (i, &insn) in instructions.iter().enumerate() {
        let o = 0x0400 + i * 4;
        mo[o..o + 4].copy_from_slice(&insn.to_le_bytes());
    }

    let sym_str = format!("_{export_name}");
    mo[0x0820 + 1..0x0820 + 1 + sym_str.len()].copy_from_slice(sym_str.as_bytes());
    mo[0x0800..0x0804].copy_from_slice(&1u32.to_le_bytes());
    mo[0x0804] = 0x0F;
    mo[0x0805] = 1;
    mo[0x0808..0x0810].copy_from_slice(&0x0000_0001_0000_0400u64.to_le_bytes());

    if !wrap_universal {
        return mo;
    }
    let mut fat = vec![0u8; 0x100 + mo.len()];
    fat[0..4].copy_from_slice(&0xCAFE_BABEu32.to_be_bytes());
    fat[4..8].copy_from_slice(&1u32.to_be_bytes());
    fat[8..12].copy_from_slice(&0x0100_000Cu32.to_be_bytes());
    fat[12..16].copy_from_slice(&0u32.to_be_bytes());
    fat[16..20].copy_from_slice(&0x100u32.to_be_bytes());
    fat[20..24].copy_from_slice(&(mo.len() as u32).to_be_bytes());
    fat[24..28].copy_from_slice(&12u32.to_be_bytes());
    fat[0x100..].copy_from_slice(&mo);
    fat
}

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
    let mut pmna = vec![match_name.len() as u8];
    pmna.extend_from_slice(match_name.as_bytes());
    push_prop(&mut out, b"eMNA", &pmna);
    let mut pep = ep_win64.as_bytes().to_vec();
    pep.push(0);
    push_prop(&mut out, b"8664", &pep);
    out
}

/// Clean-room x86_64 PE32+ `EntryPointFunc` that registers a `Boost` slider in `PF_Cmd_PARAMS_SETUP`
/// and adds `(slider_val + current_time_sec * 0.25)` to Red across pixel 0 in `PF_Cmd_RENDER`.
fn animated_red_boost_x64_code() -> Vec<u8> {
    vec![
        0x83, 0xF9, 0x02, // cmp ecx, 2 (PF_Cmd_PARAMS_SETUP)
        0x75, 0x63, // jne check_render (+0x63 = 99 bytes)
        0x48, 0x81, 0xEC, 0xD8, 0x00, 0x00, 0x00, // sub rsp, 0xD8
        0x57, // push rdi
        0x49, 0x89, 0xD2, // mov r10, rdx (in_data*)
        0x48, 0x8D, 0x7C, 0x24, 0x28, // lea rdi, [rsp+0x28]
        0x31, 0xC0, // xor eax, eax
        0xB9, 0xB0, 0x00, 0x00, 0x00, // mov ecx, 0xB0
        0xF3, 0xAA, // rep stosb
        0x5F, // pop rdi
        0xC7, 0x44, 0x24, 0x20, 0x01, 0x00, 0x00, 0x00, // uu_id = 1
        0xC7, 0x44, 0x24, 0x2C, 0x02, 0x00, 0x00, 0x00, // PF_Param_FIX_SLIDER = 2
        // ASCII "Boost\0" at [rsp+0x30] (`def_ptr + 0x10`):
        0xC7, 0x44, 0x24, 0x30, 0x42, 0x6F, 0x6F, 0x73, // "Boos"
        0xC7, 0x44, 0x24, 0x34, 0x74, 0x00, 0x00, 0x00, // "t\0\0\0"
        0xC7, 0x44, 0x24, 0x58, 0x00, 0x40, 0x00, 0x00, // value = 0.25 (0x4000)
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
        0x75, 0x37, // jne ok_ret (+0x37 = 55 bytes)
        0x49, 0x8B, 0x01, // mov rax, [r9] (params[0])
        0x48, 0x8B, 0x40, 0x50, // mov rax, [rax + 0x50] (src data)
        0x49, 0x8B, 0x49, 0x08, // mov rcx, [r9 + 8] (params[1])
        0x8B, 0x49, 0x38, // mov ecx, [rcx + 0x38] (16.16 slider)
        0xC1, 0xF9, 0x08, // sar ecx, 8 (1.0 -> 256)
        0x44, 0x8B, 0x9A, 0xE0, 0x00, 0x00, 0x00, // mov r11d, [rdx + 0xE0] (current_time ms)
        0x41, 0xC1, 0xEB, 0x04, // shr r11d, 4 (~62 per sec)
        0x44, 0x01, 0xD9, // add ecx, r11d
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
    ]
}

fn eval_spec(spec: &effectcraft_effects::EffectSpec, boost: f64, time: f64, rgba: [f32; 4]) -> Image {
    let mut next = 1;
    let g = effectcraft_effects::instantiate(spec, &mut Ids(&mut next), spec.name, [1.0, 1.0]);
    let mut params = effectcraft_effects::flatten_params(&g, &mut |p| p.value.clone());
    params.values.insert("boost".into(), effectcraft_keyframe::Value::Scalar(boost));
    let ctx = EffectCtx { params: &params, time, layer_size: [1.0, 1.0], seed: 1, adjustment: false, env: EffectEnv::default() };
    let buf = Buf { img: Image::filled(1, 1, rgba), offset: [0.0; 2], scale: 1.0 };
    (spec.render)(&ctx, buf).img
}

#[test]
fn pe64_aex_and_prm_discover_params_reuse_global_setup_and_animate_frames() {
    let code = animated_red_boost_x64_code();
    let aex_pipl = build_le_pipl(b"eFKT", "Red Boost Native", "Color", "ADBE RedBoostTest", "EntryPointFunc");
    let aex_bytes = build_test_pe64("EntryPointFunc", &code, Some(&aex_pipl));

    // Direct NativeAePrmPlugin check: GLOBAL_SETUP runs once on load and is reused across frames!
    let direct = NativeAePrmPlugin::new(&aex_bytes, Some("RedBoost.aex")).expect("load NativeAePrmPlugin");
    assert_eq!(direct.manifest().id, "aex.ADBE_RedBoostTest");
    assert_eq!(direct.manifest().params.len(), 1);
    assert_eq!(direct.manifest().params[0].id, "boost");
    assert_eq!(direct.global_setup_count(), 1);

    let (_, preview_frames) = preview(&aex_bytes, 1, 1, &[[0.1, 0.2, 0.3, 1.0]], &[0.0, 1.0]).expect("preview .aex");
    assert_eq!(preview_frames.len(), 2);
    assert!(preview_frames[1][0][0] > preview_frames[0][0][0], "animated time shifts output: {preview_frames:?}");

    // Auto-detected registration via `load_plugin` (.aex) and `load_native_binary` (.prm)
    let aex_spec = load_plugin(&aex_bytes, "RedBoost.aex").expect("register .aex");
    assert_eq!(aex_spec.id, "aex.ADBE_RedBoostTest");
    assert_eq!(aex_spec.params.len(), 1);

    // Semi-transparent premultiplied pixel [0.1, 0.15, 0.2, 0.5] (unpremultiplied R=0.2)
    let f0 = eval_spec(aex_spec, 0.25, 0.0, [0.1, 0.15, 0.2, 0.5]).get(0, 0);
    let f1 = eval_spec(aex_spec, 0.50, 0.0, [0.1, 0.15, 0.2, 0.5]).get(0, 0);
    let f2 = eval_spec(aex_spec, 0.25, 1.0, [0.1, 0.15, 0.2, 0.5]).get(0, 0);
    assert!((f0[3] - 0.5).abs() < 0.02);
    assert!(f1[0] > f0[0] + 0.08, "slider animation increased premultiplied R: f0={f0:?}, f1={f1:?}");
    assert!(f2[0] > f0[0] + 0.08, "timeline time increased premultiplied R: f0={f0:?}, f2={f2:?}");

    let prm_pipl = build_le_pipl(b"PrEf", "Premiere Red Boost", "Video Effects", "PR RedBoostTest", "EntryPointFunc");
    let prm_bytes = build_test_pe64("EntryPointFunc", &code, Some(&prm_pipl));
    let prm_spec = load_native_binary(&prm_bytes, Some("PremiereRedBoost.prm")).expect("register .prm");
    assert_eq!(prm_spec.id, "prm.PR_RedBoostTest");
    let prm_px = eval_spec(prm_spec, 0.4, 0.0, [0.2, 0.3, 0.4, 1.0]).get(0, 0);
    assert!(prm_px[0] > 0.55, "prm rendered: {prm_px:?}");
}

#[test]
fn aarch64_macho_plugin_renders_without_jit() {
    // AAPCS64 `EntryPointFunc(cmd [w0], in_data [x1], out_data [x2], params [x3], output [x4])`:
    // On `PF_Cmd_RENDER` (11), loops over `width * height` pixels and swaps Red and Blue!
    let loop_back = (-11i32 as u32) & 0x7FFFF;
    let arm64_insns: &[u32] = &[
        0x7100_2C1F,                // cmp w0, #11 (PF_Cmd_RENDER)
        0x5400_0001 | (20u32 << 5), // b.ne done (+20 insns)
        0xF940_0069,                // ldr x9, [x3]            (params[0])
        0xF940_2929,                // ldr x9, [x9, #0x50]     (src_world data)
        0xF940_0C8A,                // ldr x10, [x4, #0x18]    (dst_world data)
        0xB940_248B,                // ldr w11, [x4, #0x24]    (width)
        0xB940_288C,                // ldr w12, [x4, #0x28]    (height)
        0x1B0C_7D6B,                // mul w11, w11, w12       (pixel count)
        0x3400_000B | (13u32 << 5), // cbz w11, done (+13 insns)
        // loop_body:
        0x3940_012D,                    // ldrb w13, [x9, #0]      (A)
        0x3940_052E,                    // ldrb w14, [x9, #1]      (R)
        0x3940_092F,                    // ldrb w15, [x9, #2]      (G)
        0x3940_0D30,                    // ldrb w16, [x9, #3]      (B)
        0x3900_014D,                    // strb w13, [x10, #0]     (out A = A)
        0x3900_0550,                    // strb w16, [x10, #1]     (out R = B)
        0x3900_094F,                    // strb w15, [x10, #2]     (out G = G)
        0x3900_0D4E,                    // strb w14, [x10, #3]     (out B = R)
        0x9100_1129,                    // add x9, x9, #4
        0x9100_114A,                    // add x10, x10, #4
        0x7100_056B,                    // subs w11, w11, #1
        0x5400_0001 | (loop_back << 5), // b.ne loop_body
        // done:
        0xD280_0000, // mov x0, #0
        0xD65F_03C0, // ret
    ];

    let macho_universal = build_test_macho_arm64("EntryPointFunc", arm64_insns, true);
    let spec = load_plugin(&macho_universal, "SwapRB_ARM64.plugin").expect("load arm64 Mach-O .plugin");
    assert_eq!(spec.id, "aex.SwapRB_ARM64");

    let mut next = 1;
    let g = effectcraft_effects::instantiate(spec, &mut Ids(&mut next), spec.name, [2.0, 2.0]);
    let params = effectcraft_effects::flatten_params(&g, &mut |p| p.value.clone());
    let ctx = EffectCtx { params: &params, time: 0.0, layer_size: [2.0, 2.0], seed: 1, adjustment: false, env: EffectEnv::default() };
    let buf = Buf { img: Image::filled(2, 2, [0.8, 0.4, 0.1, 1.0]), offset: [0.0; 2], scale: 1.0 };
    let out = (spec.render)(&ctx, buf).img.get(1, 1);
    assert!((out[0] - 0.1).abs() < 0.02, "R swapped with B: {out:?}");
    assert!((out[1] - 0.4).abs() < 0.02, "G preserved: {out:?}");
    assert!((out[2] - 0.8).abs() < 0.02, "B swapped with R: {out:?}");
    assert!((out[3] - 1.0).abs() < 0.02);
}

#[test]
fn inspects_and_loads_real_adobe_threshold_rgb_aex_if_present() {
    let candidates = [
        r"C:\Program Files\Adobe\Adobe After Effects 2026\Support Files\Plug-ins\Effects\CycoreFXHD\ThresholdRGB.aex",
        r"C:\Program Files\Adobe\Adobe After Effects 2027\Support Files\Plug-ins\Effects\CycoreFXHD\ThresholdRGB.aex",
    ];
    for cand in candidates {
        let path = std::path::Path::new(cand);
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(path).expect("read ThresholdRGB.aex");
        let desc = inspect_plugin_binary(&bytes, Some("ThresholdRGB.aex")).expect("inspect ThresholdRGB.aex");
        assert_eq!(desc.plugin_format, PluginFormat::AfterEffectsAex);
        assert!(!desc.entrypoint_symbol.is_empty());

        let plugin = NativeAePrmPlugin::new(&bytes, Some("ThresholdRGB.aex")).expect("load real ThresholdRGB.aex");
        assert!(plugin.manifest().id.starts_with("aex."));
        assert!(!plugin.manifest().name.is_empty());
        let _ = Limits::default();
        break;
    }
}

struct CodeAsm {
    rva_base: u32,
    buf: Vec<u8>,
}

impl CodeAsm {
    fn new(rva_base: u32) -> Self {
        Self { rva_base, buf: Vec::new() }
    }

    fn cur_rva(&self) -> u32 {
        self.rva_base + self.buf.len() as u32
    }

    fn emit(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    fn emit_rip(&mut self, op_bytes: &[u8], target_rva: u32) {
        self.buf.extend_from_slice(op_bytes);
        let next_rva = self.cur_rva() + 4;
        let disp = (target_rva as i64 - next_rva as i64) as i32;
        self.buf.extend_from_slice(&disp.to_le_bytes());
    }

    fn emit_jne_rel32(&mut self) -> usize {
        self.buf.extend_from_slice(&[0x0F, 0x85, 0, 0, 0, 0]);
        self.buf.len() - 4
    }

    fn emit_jmp_rel32(&mut self) -> usize {
        self.buf.extend_from_slice(&[0xE9, 0, 0, 0, 0]);
        self.buf.len() - 4
    }

    fn patch_rel32(&mut self, disp_pos: usize) {
        let next_off = disp_pos + 4;
        let target_off = self.buf.len();
        let rel = (target_off as isize - next_off as isize) as i32;
        self.buf[disp_pos..disp_pos + 4].copy_from_slice(&rel.to_le_bytes());
    }
}

/// Builds a companion PE64 DLL (`GainMath.dll`) whose `DllMain(DLL_PROCESS_ATTACH)` initializes a
/// `.data` calibration constant to `1.0f` and exports `CompanionScale(sample, gain) -> sample * gain`.
fn build_companion_gain_dll() -> Vec<u8> {
    let mut img = vec![0u8; 0x3000];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    let pe = 0x80usize;
    img[pe..pe + 4].copy_from_slice(b"PE\0\0");
    img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    img[pe + 6..pe + 8].copy_from_slice(&2u16.to_le_bytes());
    img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
    img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());

    let opt = pe + 24;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
    img[opt + 16..opt + 20].copy_from_slice(&0x1000u32.to_le_bytes()); // DllMain entry RVA
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_9000_0000u64.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x4000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    img[opt + 112..opt + 116].copy_from_slice(&0x2000u32.to_le_bytes());
    img[opt + 116..opt + 120].copy_from_slice(&0x200u32.to_le_bytes());

    let sh = opt + 0xF0;
    let write_sec = |buf: &mut [u8], idx: usize, name: &[u8], vsize: u32, rva: u32, raw_sz: u32, raw_off: u32| {
        let o = sh + idx * 40;
        buf[o..o + name.len()].copy_from_slice(name);
        buf[o + 8..o + 12].copy_from_slice(&vsize.to_le_bytes());
        buf[o + 12..o + 16].copy_from_slice(&rva.to_le_bytes());
        buf[o + 16..o + 20].copy_from_slice(&raw_sz.to_le_bytes());
        buf[o + 20..o + 24].copy_from_slice(&raw_off.to_le_bytes());
    };
    write_sec(&mut img, 0, b".text", 0x1000, 0x1000, 0x0400, 0x0400);
    write_sec(&mut img, 1, b".edata", 0x1000, 0x2000, 0x0400, 0x0800);

    // DllMain at RVA 0x1000: on DLL_PROCESS_ATTACH (edx == 1), write 1.0f32 into [0x1200].
    let mut dll_main = CodeAsm::new(0x1000);
    dll_main.emit(&[0x83, 0xFA, 0x01]); // cmp edx, 1
    let skip = dll_main.emit_jne_rel32();
    dll_main.emit(&[0xC7, 0x05]); // mov dword ptr [rip + disp], 0x3F800000
    let disp = (0x1200i64 - (dll_main.cur_rva() as i64 + 8)) as i32;
    dll_main.emit(&disp.to_le_bytes());
    dll_main.emit(&1.0f32.to_bits().to_le_bytes());
    dll_main.patch_rel32(skip);
    dll_main.emit(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]); // mov eax, 1; ret
    img[0x0400..0x0400 + dll_main.buf.len()].copy_from_slice(&dll_main.buf);

    // CompanionScale at RVA 0x1040: xmm0 = xmm0 * xmm1 * [0x1200]
    let mut scale_fn = CodeAsm::new(0x1040);
    scale_fn.emit(&[0xF3, 0x0F, 0x59, 0xC1]); // mulss xmm0, xmm1
    scale_fn.emit_rip(&[0xF3, 0x0F, 0x59, 0x05], 0x1200); // mulss xmm0, [rip + disp_to_0x1200]
    scale_fn.emit(&[0xC3]); // ret
    img[0x0440..0x0440 + scale_fn.buf.len()].copy_from_slice(&scale_fn.buf);

    let eo = 0x0800usize;
    img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 20..eo + 24].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 24..eo + 28].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 28..eo + 32].copy_from_slice(&0x2040u32.to_le_bytes());
    img[eo + 32..eo + 36].copy_from_slice(&0x2044u32.to_le_bytes());
    img[eo + 36..eo + 40].copy_from_slice(&0x2048u32.to_le_bytes());
    img[eo + 0x40..eo + 0x44].copy_from_slice(&0x1040u32.to_le_bytes());
    img[eo + 0x44..eo + 0x48].copy_from_slice(&0x2050u32.to_le_bytes());
    img[eo + 0x48..eo + 0x4A].copy_from_slice(&0u16.to_le_bytes());
    let nb = b"CompanionScale";
    img[eo + 0x50..eo + 0x50 + nb.len()].copy_from_slice(nb);
    img
}

/// Builds a clean-room 64-bit PE32+ OpenFX 1.4 C++ plug-in (`OfxGetNumberOfPlugins` + `OfxGetPlugin`)
/// that defines a `"gain"` `OfxParamTypeDouble` parameter (default `2.0`) during `DescribeInContext`
/// and scales Red in float RGBA frames during `OfxImageEffectActionRender`.
fn build_ofx_gain_pe64(plugin_id: &str, use_companion_dll: bool) -> Vec<u8> {
    const BASE: u64 = 0x0000_0001_8000_0000;
    let mut img = vec![0u8; 0x5000];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    let pe = 0x80usize;
    img[pe..pe + 4].copy_from_slice(b"PE\0\0");
    img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    let nsec: u16 = if use_companion_dll { 4 } else { 3 };
    img[pe + 6..pe + 8].copy_from_slice(&nsec.to_le_bytes());
    img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
    img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());

    let opt = pe + 24;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
    img[opt + 24..opt + 32].copy_from_slice(&BASE.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x6000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    let dd = opt + 112;
    img[dd..dd + 4].copy_from_slice(&0x2000u32.to_le_bytes());
    img[dd + 4..dd + 8].copy_from_slice(&0x200u32.to_le_bytes());
    if use_companion_dll {
        img[dd + 8..dd + 12].copy_from_slice(&0x4000u32.to_le_bytes());
        img[dd + 12..dd + 16].copy_from_slice(&0x200u32.to_le_bytes());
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
    write_sec(&mut img, 0, b".text", 0x1000, 0x1000, 0x0800, 0x0400);
    write_sec(&mut img, 1, b".edata", 0x1000, 0x2000, 0x0400, 0x0C00);
    write_sec(&mut img, 2, b".data", 0x1000, 0x3000, 0x0800, 0x1000);
    if use_companion_dll {
        write_sec(&mut img, 3, b".idata", 0x1000, 0x4000, 0x0400, 0x1800);
    }

    // .data (RVA 0x3000, file offset 0x1000)
    let d = 0x1000usize;
    let put_str = |buf: &mut [u8], rva: u32, s: &str| {
        let off = d + (rva - 0x3000) as usize;
        buf[off..off + s.len()].copy_from_slice(s.as_bytes());
        buf[off + s.len()] = 0;
    };
    put_str(&mut img, 0x3100, "OfxImageEffectPluginAPI");
    put_str(&mut img, 0x3130, plugin_id);
    put_str(&mut img, 0x3180, "OfxImageEffectSuite");
    put_str(&mut img, 0x31A0, "OfxParameterSuite");
    put_str(&mut img, 0x31C0, "OfxPropertySuite");
    put_str(&mut img, 0x31E0, "OfxParamTypeDouble");
    put_str(&mut img, 0x3200, "gain");
    put_str(&mut img, 0x3210, "OfxParamPropDefault");
    put_str(&mut img, 0x3230, "Source");
    put_str(&mut img, 0x3240, "Output");
    put_str(&mut img, 0x3250, "OfxImagePropData");
    put_str(&mut img, 0x3270, "OfxImagePropBounds");

    // OfxPlugin struct at RVA 0x3000
    img[d..d + 8].copy_from_slice(&(BASE + 0x3100).to_le_bytes());
    img[d + 0x08..d + 0x0C].copy_from_slice(&1i32.to_le_bytes());
    img[d + 0x10..d + 0x18].copy_from_slice(&(BASE + 0x3130).to_le_bytes());
    img[d + 0x18..d + 0x1C].copy_from_slice(&1u32.to_le_bytes());
    img[d + 0x1C..d + 0x20].copy_from_slice(&4u32.to_le_bytes());
    img[d + 0x20..d + 0x28].copy_from_slice(&(BASE + 0x1020).to_le_bytes()); // setHost
    img[d + 0x28..d + 0x30].copy_from_slice(&(BASE + 0x1030).to_le_bytes()); // mainEntry
    img[d + 0x40..d + 0x48].copy_from_slice(&2.0f64.to_bits().to_le_bytes()); // default = 2.0

    // .text (RVA 0x1000, file offset 0x0400)
    // 0x1000: OfxGetNumberOfPlugins -> 1
    img[0x0400..0x0406].copy_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);
    // 0x1010: OfxGetPlugin -> &OfxPlugin (0x3000)
    let mut get_plug = CodeAsm::new(0x1010);
    get_plug.emit_rip(&[0x48, 0x8D, 0x05], 0x3000);
    get_plug.emit(&[0xC3]);
    img[0x0410..0x0410 + get_plug.buf.len()].copy_from_slice(&get_plug.buf);
    // 0x1020: setHost(rcx) -> [0x3300] = rcx
    let mut set_host = CodeAsm::new(0x1020);
    set_host.emit_rip(&[0x48, 0x89, 0x0D], 0x3300);
    set_host.emit(&[0xC3]);
    img[0x0420..0x0420 + set_host.buf.len()].copy_from_slice(&set_host.buf);

    // 0x1030: mainEntry(action [rcx], handle [rdx], inArgs [r8], outArgs [r9])
    let mut m = CodeAsm::new(0x1030);
    m.emit(&[0x80, 0x79, 0x03, b'I']); // cmp byte ptr [rcx + 3], 'I'
    let not_ie = m.emit_jne_rel32();

    m.emit(&[0x53, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57]);
    m.emit(&[0x48, 0x83, 0xEC, 0x60]); // sub rsp, 0x60
    m.emit(&[0x48, 0x89, 0xCB]); // mov rbx, rcx (action)
    m.emit(&[0x48, 0x89, 0xD6]); // mov rsi, rdx (handle)
    m.emit_rip(&[0x4C, 0x8B, 0x25], 0x3300); // mov r12, [g_host]
    m.emit(&[0x49, 0x8B, 0x7C, 0x24, 0x08]); // mov rdi, [r12 + 8] (fetchSuite)

    // r13 = fetchSuite(host, "OfxImageEffectSuite", 1)
    m.emit(&[0x49, 0x8B, 0x0C, 0x24]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x3180);
    m.emit(&[0x41, 0xB8, 0x01, 0x00, 0x00, 0x00, 0xFF, 0xD7, 0x49, 0x89, 0xC5]);
    // r14 = fetchSuite(host, "OfxParameterSuite", 1)
    m.emit(&[0x49, 0x8B, 0x0C, 0x24]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x31A0);
    m.emit(&[0x41, 0xB8, 0x01, 0x00, 0x00, 0x00, 0xFF, 0xD7, 0x49, 0x89, 0xC6]);
    // r15 = fetchSuite(host, "OfxPropertySuite", 1)
    m.emit(&[0x49, 0x8B, 0x0C, 0x24]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x31C0);
    m.emit(&[0x41, 0xB8, 0x01, 0x00, 0x00, 0x00, 0xFF, 0xD7, 0x49, 0x89, 0xC7]);

    m.emit(&[0x80, 0x7B, 20, b'D']); // cmp byte ptr [rbx + 20], 'D' (DescribeInContext)
    let not_desc = m.emit_jne_rel32();

    // getParamSet(rsi, &[rsp+0x20])
    m.emit(&[0x48, 0x89, 0xF1, 0x48, 0x8D, 0x54, 0x24, 0x20, 0x41, 0xFF, 0x55, 0x08]);
    // paramDefine([rsp+0x20], "OfxParamTypeDouble", "gain", &[rsp+0x28])
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x20]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x31E0);
    m.emit_rip(&[0x4C, 0x8D, 0x05], 0x3200);
    m.emit(&[0x4C, 0x8D, 0x4C, 0x24, 0x28, 0x41, 0xFF, 0x56, 0x00]);
    // propSetDouble([rsp+0x28], "OfxParamPropDefault", 0, 2.0)
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x28]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x3210);
    m.emit(&[0x45, 0x31, 0xC0]); // xor r8d, r8d
    m.emit_rip(&[0xF2, 0x0F, 0x10, 0x1D], 0x3040); // movsd xmm3, [2.0]
    m.emit(&[0x41, 0xFF, 0x57, 0x10]);
    let done_from_desc = m.emit_jmp_rel32();

    m.patch_rel32(not_desc);
    m.emit(&[0x80, 0x7B, 20, b'R']); // cmp byte ptr [rbx + 20], 'R' (Render)
    let not_render = m.emit_jne_rel32();

    // getParamSet(rsi, &[rsp+0x20])
    m.emit(&[0x48, 0x89, 0xF1, 0x48, 0x8D, 0x54, 0x24, 0x20, 0x41, 0xFF, 0x55, 0x08]);
    // paramGetHandle([rsp+0x20], "gain", &[rsp+0x28], 0)
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x20]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x3200);
    m.emit(&[0x4C, 0x8D, 0x44, 0x24, 0x28, 0x45, 0x31, 0xC9, 0x41, 0xFF, 0x56, 0x08]);
    // paramGetValue([rsp+0x28], &[rsp+0x30])
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x28, 0x48, 0x8D, 0x54, 0x24, 0x30, 0x41, 0xFF, 0x56, 0x20]);

    // Source clip -> src_data ([rsp+0x48]), width ([rsp+0x50]), height ([rsp+0x54])
    m.emit(&[0x48, 0x89, 0xF1]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x3230); // "Source"
    m.emit(&[0x4C, 0x8D, 0x44, 0x24, 0x38, 0x45, 0x31, 0xC9, 0x41, 0xFF, 0x55, 0x18]);
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x38, 0x31, 0xD2, 0x45, 0x31, 0xC0, 0x4C, 0x8D, 0x4C, 0x24, 0x40, 0x41, 0xFF, 0x55, 0x28]);
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x40]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x3250); // "OfxImagePropData"
    m.emit(&[0x45, 0x31, 0xC0, 0x4C, 0x8D, 0x4C, 0x24, 0x48, 0x41, 0xFF, 0x57, 0x40]);
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x40]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x3270); // "OfxImagePropBounds" [2] = width
    m.emit(&[0x41, 0xB8, 0x02, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x4C, 0x24, 0x50, 0x41, 0xFF, 0x57, 0x58]);
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x40]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x3270); // "OfxImagePropBounds" [3] = height
    m.emit(&[0x41, 0xB8, 0x03, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x4C, 0x24, 0x54, 0x41, 0xFF, 0x57, 0x58]);

    // Output clip -> dst_data ([rsp+0x58])
    m.emit(&[0x48, 0x89, 0xF1]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x3240); // "Output"
    m.emit(&[0x4C, 0x8D, 0x44, 0x24, 0x38, 0x45, 0x31, 0xC9, 0x41, 0xFF, 0x55, 0x18]);
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x38, 0x31, 0xD2, 0x45, 0x31, 0xC0, 0x4C, 0x8D, 0x4C, 0x24, 0x40, 0x41, 0xFF, 0x55, 0x28]);
    m.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x40]);
    m.emit_rip(&[0x48, 0x8D, 0x15], 0x3250); // "OfxImagePropData"
    m.emit(&[0x45, 0x31, 0xC0, 0x4C, 0x8D, 0x4C, 0x24, 0x58, 0x41, 0xFF, 0x57, 0x40]);

    // Pixel loop: ebx = width * height, rsi = src_ptr, rdi = dst_ptr
    m.emit(&[0x8B, 0x5C, 0x24, 0x50]); // mov ebx, [rsp+0x50]
    m.emit(&[0x0F, 0xAF, 0x5C, 0x24, 0x54]); // imul ebx, [rsp+0x54]
    m.emit(&[0x85, 0xDB]); // test ebx, ebx
    let empty_img = m.emit_jne_rel32(); // patched below via jump-around
    let skip_loop = m.emit_jmp_rel32();
    m.patch_rel32(empty_img);

    m.emit(&[0x48, 0x8B, 0x74, 0x24, 0x48]); // mov rsi, [rsp+0x48]
    m.emit(&[0x48, 0x8B, 0x7C, 0x24, 0x58]); // mov rdi, [rsp+0x58]
    let loop_top = m.buf.len();
    m.emit(&[0x0F, 0x10, 0x06]); // movups xmm0, [rsi]
    m.emit(&[0x0F, 0x11, 0x07]); // movups [rdi], xmm0
    m.emit(&[0xF3, 0x0F, 0x10, 0x06]); // movss xmm0, [rsi] (Red)
    m.emit(&[0xF2, 0x0F, 0x5A, 0x4C, 0x24, 0x30]); // cvtsd2ss xmm1, [rsp+0x30] (gain)
    if use_companion_dll {
        m.emit_rip(&[0xFF, 0x15], 0x3310); // call [IAT: GainMath.dll!CompanionScale]
    } else {
        m.emit(&[0xF3, 0x0F, 0x59, 0xC1]); // mulss xmm0, xmm1
    }
    m.emit(&[0xF3, 0x0F, 0x11, 0x07]); // movss [rdi], xmm0
    m.emit(&[0x48, 0x83, 0xC6, 0x10]); // add rsi, 16
    m.emit(&[0x48, 0x83, 0xC7, 0x10]); // add rdi, 16
    m.emit(&[0x83, 0xEB, 0x01]); // sub ebx, 1
    m.emit(&[0x0F, 0x85]); // jnz loop_top
    let back_rel = (loop_top as isize - (m.buf.len() as isize + 4)) as i32;
    m.emit(&back_rel.to_le_bytes());

    m.patch_rel32(skip_loop);
    m.patch_rel32(done_from_desc);
    m.patch_rel32(not_render);
    m.emit(&[0x48, 0x83, 0xC4, 0x60]);
    m.emit(&[0x41, 0x5F, 0x41, 0x5E, 0x41, 0x5D, 0x41, 0x5C, 0x5F, 0x5E, 0x5B]);
    m.patch_rel32(not_ie);
    m.emit(&[0x31, 0xC0, 0xC3]);
    img[0x0430..0x0430 + m.buf.len()].copy_from_slice(&m.buf);

    // .edata (2 exports: OfxGetNumberOfPlugins -> 0x1000, OfxGetPlugin -> 0x1010)
    let eo = 0x0C00usize;
    img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 20..eo + 24].copy_from_slice(&2u32.to_le_bytes());
    img[eo + 24..eo + 28].copy_from_slice(&2u32.to_le_bytes());
    img[eo + 28..eo + 32].copy_from_slice(&0x2040u32.to_le_bytes()); // funcs
    img[eo + 32..eo + 36].copy_from_slice(&0x2048u32.to_le_bytes()); // names
    img[eo + 36..eo + 40].copy_from_slice(&0x2050u32.to_le_bytes()); // ordinals
    img[eo + 0x40..eo + 0x44].copy_from_slice(&0x1000u32.to_le_bytes());
    img[eo + 0x44..eo + 0x48].copy_from_slice(&0x1010u32.to_le_bytes());
    img[eo + 0x48..eo + 0x4C].copy_from_slice(&0x2060u32.to_le_bytes());
    img[eo + 0x4C..eo + 0x50].copy_from_slice(&0x2080u32.to_le_bytes());
    img[eo + 0x50..eo + 0x52].copy_from_slice(&0u16.to_le_bytes());
    img[eo + 0x52..eo + 0x54].copy_from_slice(&1u16.to_le_bytes());
    img[eo + 0x60..eo + 0x60 + 21].copy_from_slice(b"OfxGetNumberOfPlugins");
    img[eo + 0x80..eo + 0x80 + 12].copy_from_slice(b"OfxGetPlugin");

    // .idata (RVA 0x4000, file offset 0x1800): imports GainMath.dll!CompanionScale into IAT 0x3310
    if use_companion_dll {
        let io = 0x1800usize;
        img[io..io + 4].copy_from_slice(&0x4040u32.to_le_bytes()); // ILT RVA
        img[io + 12..io + 16].copy_from_slice(&0x4060u32.to_le_bytes()); // DLL Name RVA
        img[io + 16..io + 20].copy_from_slice(&0x3310u32.to_le_bytes()); // IAT RVA
        img[io + 0x40..io + 0x48].copy_from_slice(&0x4080u64.to_le_bytes()); // Hint/Name RVA
        img[io + 0x60..io + 0x60 + 12].copy_from_slice(b"GainMath.dll");
        img[io + 0x82..io + 0x82 + 14].copy_from_slice(b"CompanionScale");
    }
    img
}

#[test]
fn openfx_ofx_plugin_discovers_params_and_renders_float_rgba_frames() {
    let ofx_bytes = build_ofx_gain_pe64("com.artcraft.ColorGain", false);
    assert!(is_native_plugin_binary(&ofx_bytes, Some("ColorGain.ofx")));
    assert!(is_openfx_binary(&ofx_bytes, Some("ColorGain.ofx")));
    assert!(is_openfx_binary(&ofx_bytes, Some("ColorGain.so")));

    let direct = NativeOfxPlugin::new(&ofx_bytes, Some("ColorGain.ofx")).expect("load NativeOfxPlugin");
    assert_eq!(direct.manifest().id, "ofx.com.artcraft.ColorGain");
    assert_eq!(direct.manifest().category, "OpenFX C++ Plug-ins");
    assert_eq!(direct.manifest().version, "1.4");
    assert_eq!(direct.manifest().params.len(), 1);
    assert_eq!(direct.manifest().params[0].id, "gain");

    // Evaluate EffectPlugin::render directly on premultiplied RGBA pixels
    let mut pixels = vec![[0.15, 0.25, 0.35, 1.0], [0.10, 0.20, 0.30, 0.5]];
    let mut frame = PluginFrame { width: 2, height: 1, pixels: &mut pixels, scale: 1.0, origin: [0.0; 2], layer_size: [2.0, 1.0] };
    let flat_params = [3.0];
    let pparams = PluginParams { manifest: direct.manifest(), flat: &flat_params, texts: &[] };
    direct.render(&mut frame, &pparams, 0.5).expect("EffectPlugin::render");
    assert!((pixels[0][0] - 0.45).abs() < 1e-4, "pixel 0 R = 0.15 * 3.0: {pixels:?}");
    assert!((pixels[0][1] - 0.25).abs() < 1e-4);
    assert!((pixels[1][0] - 0.30).abs() < 1e-4, "semi-transparent premul R = (0.10/0.5)*3.0*0.5 = 0.30: {pixels:?}");
    assert!((pixels[1][3] - 0.50).abs() < 1e-4);

    // Preview without registration uses default gain = 2.0
    let (_, prev) = preview(&ofx_bytes, 1, 1, &[[0.2, 0.4, 0.6, 1.0]], &[0.0]).expect("preview .ofx");
    assert!((prev[0][0][0] - 0.4).abs() < 1e-4, "default gain=2.0 in preview: {prev:?}");

    // Register via `load_plugin_bytes` and evaluate through EffectSpec
    let reg_bytes = build_ofx_gain_pe64("com.artcraft.RegisteredGain", false);
    let spec = load_plugin_bytes(&reg_bytes, "RegisteredGain.ofx").expect("register .ofx");
    assert_eq!(spec.id, "ofx.com.artcraft.RegisteredGain");
    let mut next = 1;
    let g = effectcraft_effects::instantiate(spec, &mut Ids(&mut next), spec.name, [1.0, 1.0]);
    let mut params = effectcraft_effects::flatten_params(&g, &mut |p| p.value.clone());
    params.values.insert("gain".into(), effectcraft_keyframe::Value::Scalar(2.5));
    let ctx = EffectCtx { params: &params, time: 0.0, layer_size: [1.0, 1.0], seed: 1, adjustment: false, env: EffectEnv::default() };
    let out = (spec.render)(&ctx, Buf { img: Image::filled(1, 1, [0.2, 0.3, 0.4, 1.0]), offset: [0.0; 2], scale: 1.0 }).img.get(0, 0);
    assert!((out[0] - 0.5).abs() < 1e-4, "registered .ofx rendered: {out:?}");
}

#[test]
fn openfx_multi_dll_companion_linking_in_memory_and_from_disk() {
    let companion_bytes = build_companion_gain_dll();
    let ofx_in_mem = build_ofx_gain_pe64("com.artcraft.CompanionMemGain", true);

    // 1. In-memory companion module linking + DllMain(DLL_PROCESS_ATTACH) initialization
    let mem_plugin = NativeOfxPlugin::new_with_companions(
        &ofx_in_mem,
        vec![CompanionLibrary { name: "GainMath.dll".into(), bytes: companion_bytes.clone() }],
        Some("CompanionMemGain.ofx"),
    )
    .expect("load OpenFX with in-memory companion DLL");
    let mut px = vec![[0.25, 0.5, 0.75, 1.0]];
    let mut frame = PluginFrame { width: 1, height: 1, pixels: &mut px, scale: 1.0, origin: [0.0; 2], layer_size: [1.0, 1.0] };
    let flat = [2.0];
    let pparams = PluginParams { manifest: mem_plugin.manifest(), flat: &flat, texts: &[] };
    mem_plugin.render(&mut frame, &pparams, 0.0).expect("render with companion DLL");
    assert!((px[0][0] - 0.50).abs() < 1e-4, "GainMath.dll!CompanionScale scaled R: {px:?}");

    // 2. Disk-based auto-discovery via `load_plugin_file` (`CompanionDiskGain.ofx` + `GainMath.dll` side-by-side)
    let tmp_dir = std::env::temp_dir().join(format!("effectcraft_ofx_companion_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
    let ofx_disk = build_ofx_gain_pe64("com.artcraft.CompanionDiskGain", true);
    let ofx_path = tmp_dir.join("CompanionDiskGain.ofx");
    let dll_path = tmp_dir.join("GainMath.dll");
    std::fs::write(&ofx_path, &ofx_disk).expect("write .ofx");
    std::fs::write(&dll_path, &companion_bytes).expect("write companion .dll");

    let spec = load_plugin_file(&ofx_path).expect("load_plugin_file with auto-discovered companion DLL");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    assert_eq!(spec.id, "ofx.com.artcraft.CompanionDiskGain");
    let mut next = 1;
    let g = effectcraft_effects::instantiate(spec, &mut Ids(&mut next), spec.name, [1.0, 1.0]);
    let mut params = effectcraft_effects::flatten_params(&g, &mut |p| p.value.clone());
    params.values.insert("gain".into(), effectcraft_keyframe::Value::Scalar(3.0));
    let ctx = EffectCtx { params: &params, time: 0.0, layer_size: [1.0, 1.0], seed: 1, adjustment: false, env: EffectEnv::default() };
    let out = (spec.render)(&ctx, Buf { img: Image::filled(1, 1, [0.2, 0.1, 0.4, 1.0]), offset: [0.0; 2], scale: 1.0 }).img.get(0, 0);
    assert!((out[0] - 0.6).abs() < 1e-4, "disk companion DLL linked & initialized: {out:?}");
}

fn build_multi_export_pe64(exports: &[(&str, u32)], text: &[u8], data: &[u8]) -> Vec<u8> {
    const BASE: u64 = 0x0000_0001_8000_0000;
    let mut img = vec![0u8; 0x4000];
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
    img[opt + 24..opt + 32].copy_from_slice(&BASE.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x5000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    img[opt + 112..opt + 116].copy_from_slice(&0x2000u32.to_le_bytes());
    img[opt + 116..opt + 120].copy_from_slice(&0x0400u32.to_le_bytes());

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

    img[0x0400..0x0400 + text.len()].copy_from_slice(text);
    img[0x1000..0x1000 + data.len()].copy_from_slice(data);

    let mut sorted: Vec<(&str, u32)> = exports.to_vec();
    sorted.sort_by_key(|(n, _)| *n);
    let n = sorted.len() as u32;
    let eo = 0x0C00usize;
    img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 20..eo + 24].copy_from_slice(&n.to_le_bytes());
    img[eo + 24..eo + 28].copy_from_slice(&n.to_le_bytes());
    let funcs_rva = 0x2040u32;
    let names_rva = funcs_rva + n * 4;
    let ords_rva = names_rva + n * 4;
    let mut str_rva = (ords_rva + n * 2 + 3) & !3;
    img[eo + 28..eo + 32].copy_from_slice(&funcs_rva.to_le_bytes());
    img[eo + 32..eo + 36].copy_from_slice(&names_rva.to_le_bytes());
    img[eo + 36..eo + 40].copy_from_slice(&ords_rva.to_le_bytes());
    for (i, &(name, rva)) in sorted.iter().enumerate() {
        let fo = eo + (funcs_rva - 0x2000) as usize + i * 4;
        let no = eo + (names_rva - 0x2000) as usize + i * 4;
        let oo = eo + (ords_rva - 0x2000) as usize + i * 2;
        let so = eo + (str_rva - 0x2000) as usize;
        img[fo..fo + 4].copy_from_slice(&rva.to_le_bytes());
        img[no..no + 4].copy_from_slice(&str_rva.to_le_bytes());
        img[oo..oo + 2].copy_from_slice(&(i as u16).to_le_bytes());
        img[so..so + name.len()].copy_from_slice(name.as_bytes());
        img[so + name.len()] = 0;
        str_rva += name.len() as u32 + 1;
    }
    img
}

fn build_frei0r_pe64(is_mixer2: bool) -> Vec<u8> {
    let mut data = vec![0u8; 0x0800];
    let put_str = |buf: &mut [u8], rva: u32, s: &str| {
        let off = (rva - 0x3000) as usize;
        buf[off..off + s.len()].copy_from_slice(s.as_bytes());
        buf[off + s.len()] = 0;
    };
    data[0x00..0x08].copy_from_slice(&255.0_f64.to_bits().to_le_bytes());
    data[0x08..0x10].copy_from_slice(&256.0_f64.to_bits().to_le_bytes());
    put_str(&mut data, 0x3100, if is_mixer2 { "EcBlendMixer" } else { "EcGreenBoost" });
    put_str(&mut data, 0x3120, "ArtCraft");
    put_str(&mut data, 0x3140, "Clean-room Frei0r effect for EffectCraft");
    put_str(&mut data, 0x3170, "amount");
    put_str(&mut data, 0x3190, "Amount [0..1]");

    let mut text = vec![0u8; 0x0600];
    text[0x00..0x06].copy_from_slice(&[0xB8, 1, 0, 0, 0, 0xC3]);
    text[0x08] = 0xC3;

    let mut gi = CodeAsm::new(0x1010);
    gi.emit_rip(&[0x48, 0x8D, 0x05], 0x3100);
    gi.emit(&[0x48, 0x89, 0x01]);
    gi.emit_rip(&[0x48, 0x8D, 0x05], 0x3120);
    gi.emit(&[0x48, 0x89, 0x41, 0x08]);
    let ptype = if is_mixer2 { 2u32 } else { 0u32 };
    gi.emit(&[0xC7, 0x41, 0x10]);
    gi.emit(&ptype.to_le_bytes());
    gi.emit(&[0xC7, 0x41, 0x14, 1, 0, 0, 0]);
    gi.emit(&[0xC7, 0x41, 0x18, 1, 0, 0, 0]);
    gi.emit(&[0xC7, 0x41, 0x1C, 1, 0, 0, 0]);
    gi.emit(&[0xC7, 0x41, 0x20, 4, 0, 0, 0]);
    gi.emit(&[0xC7, 0x41, 0x24, 1, 0, 0, 0]);
    gi.emit_rip(&[0x48, 0x8D, 0x05], 0x3140);
    gi.emit(&[0x48, 0x89, 0x41, 0x28, 0xC3]);
    text[0x10..0x10 + gi.buf.len()].copy_from_slice(&gi.buf);

    let mut gp = CodeAsm::new(0x1080);
    gp.emit_rip(&[0x48, 0x8D, 0x05], 0x3170);
    gp.emit(&[0x48, 0x89, 0x01]);
    gp.emit(&[0xC7, 0x41, 0x08, 1, 0, 0, 0]);
    gp.emit_rip(&[0x48, 0x8D, 0x05], 0x3190);
    gp.emit(&[0x48, 0x89, 0x41, 0x10, 0xC3]);
    text[0x80..0x80 + gp.buf.len()].copy_from_slice(&gp.buf);

    let mut co = CodeAsm::new(0x10C0);
    co.emit(&[0x0F, 0xAF, 0xCA]);
    co.emit_rip(&[0x48, 0x8D, 0x05], 0x3300);
    co.emit(&[0x89, 0x08]);
    co.emit(&[0x48, 0xBA]);
    co.emit(&0.5_f64.to_bits().to_le_bytes());
    co.emit(&[0x48, 0x89, 0x50, 0x08, 0xC3]);
    text[0xC0..0xC0 + co.buf.len()].copy_from_slice(&co.buf);

    text[0x100..0x108].copy_from_slice(&[0x48, 0x8B, 0x02, 0x48, 0x89, 0x41, 0x08, 0xC3]);

    let mut up = CodeAsm::new(0x1120);
    up.emit(&[0x8B, 0x01]);
    up.emit(&[0xF2, 0x0F, 0x10, 0x41, 0x08]);
    up.emit_rip(&[0xF2, 0x0F, 0x59, 0x05], 0x3000);
    up.emit(&[0xF2, 0x0F, 0x2C, 0xD0]);
    let lp = up.buf.len();
    up.emit(&[0x45, 0x8B, 0x10]);
    up.emit(&[0x45, 0x0F, 0xB6, 0x58, 0x01]);
    up.emit(&[0x41, 0x01, 0xD3]);
    up.emit(&[0x41, 0x81, 0xFB, 0xFF, 0, 0, 0, 0x7E, 0x06, 0x41, 0xBB, 0xFF, 0, 0, 0]);
    up.emit(&[0x45, 0x89, 0x11]);
    up.emit(&[0x45, 0x88, 0x59, 0x01]);
    up.emit(&[0x49, 0x83, 0xC0, 0x04, 0x49, 0x83, 0xC1, 0x04, 0x83, 0xE8, 0x01, 0x0F, 0x85]);
    let rel = (lp as isize - (up.buf.len() as isize + 4)) as i32;
    up.emit(&rel.to_le_bytes());
    up.emit(&[0xC3]);
    text[0x120..0x120 + up.buf.len()].copy_from_slice(&up.buf);

    let mut u2 = CodeAsm::new(0x11A0);
    u2.emit(&[0x8B, 0x01, 0xC1, 0xE0, 0x02]);
    u2.emit(&[0xF2, 0x0F, 0x10, 0x41, 0x08]);
    u2.emit_rip(&[0xF2, 0x0F, 0x59, 0x05], 0x3008);
    u2.emit(&[0xF2, 0x0F, 0x2C, 0xC8]);
    u2.emit(&[0x4C, 0x8B, 0x54, 0x24, 0x30]);
    let lp2 = u2.buf.len();
    u2.emit(&[0x41, 0x0F, 0xB6, 0x10]);
    u2.emit(&[0x45, 0x0F, 0xB6, 0x19]);
    u2.emit(&[0x41, 0x29, 0xD3]);
    u2.emit(&[0x44, 0x0F, 0xAF, 0xD9]);
    u2.emit(&[0x41, 0xC1, 0xFB, 0x08]);
    u2.emit(&[0x44, 0x01, 0xDA]);
    u2.emit(&[0x41, 0x88, 0x12]);
    u2.emit(&[0x49, 0x83, 0xC0, 0x01, 0x49, 0x83, 0xC1, 0x01, 0x49, 0x83, 0xC2, 0x01, 0x83, 0xE8, 0x01, 0x0F, 0x85]);
    let rel2 = (lp2 as isize - (u2.buf.len() as isize + 4)) as i32;
    u2.emit(&rel2.to_le_bytes());
    u2.emit(&[0xC3]);
    text[0x1A0..0x1A0 + u2.buf.len()].copy_from_slice(&u2.buf);

    let mut exports = vec![
        ("f0r_construct", 0x10C0),
        ("f0r_deinit", 0x1008),
        ("f0r_destruct", 0x1008),
        ("f0r_get_param_info", 0x1080),
        ("f0r_get_plugin_info", 0x1010),
        ("f0r_init", 0x1000),
        ("f0r_set_param_value", 0x1100),
        ("f0r_update", 0x1120),
    ];
    if is_mixer2 {
        exports.push(("f0r_update2", 0x11A0));
    }
    build_multi_export_pe64(&exports, &text, &data)
}

#[test]
fn frei0r_filter_and_mixer2_register_preview_and_render_in_effectcraft() {
    let filter_bin = build_frei0r_pe64(false);
    assert!(crate::is_frei0r_binary(&filter_bin, Some("EcGreenBoost.frei0r")));

    let (_, preview_frames) = preview(&filter_bin, 1, 1, &[[0.1, 0.1, 0.2, 1.0]], &[0.0]).expect("preview Frei0r");
    assert!(preview_frames[0][0][1] > 0.5, "Frei0r preview boosted green: {preview_frames:?}");

    let spec = load_plugin_bytes(&filter_bin, "EcGreenBoost.frei0r").expect("register Frei0r in EffectCraft");
    assert_eq!(spec.id, "frei0r.ecgreenboost");
    assert_eq!(spec.params.len(), 1);
    let mut next = 1;
    let g = effectcraft_effects::instantiate(spec, &mut Ids(&mut next), spec.name, [1.0, 1.0]);
    let mut params = effectcraft_effects::flatten_params(&g, &mut |p| p.value.clone());
    params.values.insert("amount".into(), effectcraft_keyframe::Value::Scalar(0.5));
    let ctx = EffectCtx { params: &params, time: 0.0, layer_size: [1.0, 1.0], seed: 1, adjustment: false, env: EffectEnv::default() };
    let out = (spec.render)(&ctx, Buf { img: Image::filled(1, 1, [0.1, 0.1, 0.2, 1.0]), offset: [0.0; 2], scale: 1.0 }).img.get(0, 0);
    assert!(out[1] > 0.55, "registered Frei0r rendered green boost: {out:?}");

    // Two-input MIXER2 transition
    let mixer_bin = build_frei0r_pe64(true);
    let mixer = crate::NativeFrei0rPlugin::new(&mixer_bin, Some("EcBlendMixer.frei0r")).expect("load Frei0r mixer2");
    assert_eq!(mixer.manifest().category, "Frei0r Transitions");
    let mut pmap = std::collections::BTreeMap::new();
    pmap.insert("amount".to_string(), 0.5);
    let trans_out = mixer.render_transition(1, 1, &[[1.0, 0.0, 0.0, 1.0]], &[[0.0, 0.0, 1.0, 1.0]], 0.5, &pmap).expect("render Frei0r transition");
    assert!((trans_out[0][0] - 0.5).abs() < 0.03 && (trans_out[0][2] - 0.5).abs() < 0.03, "50% blend: {trans_out:?}");
}

#[test]
fn vapoursynth_movavi_and_ladspa_inspect_and_process_in_effectcraft() {
    // 1. VapourSynth R4 `VapourSynthPluginInit2` + `NativeVapourSynthPlugin` planar pixel execution
    let mut vs_data = vec![0u8; 0x0400];
    let put_str = |buf: &mut [u8], rva: u32, s: &str| {
        let off = (rva - 0x3000) as usize;
        buf[off..off + s.len()].copy_from_slice(s.as_bytes());
        buf[off + s.len()] = 0;
    };
    put_str(&mut vs_data, 0x3000, "com.artcraft.ec.vs");
    put_str(&mut vs_data, 0x3030, "ecvs");
    put_str(&mut vs_data, 0x3050, "EffectCraft VapourSynth Bridge");
    put_str(&mut vs_data, 0x3090, "Degrain");
    put_str(&mut vs_data, 0x30B0, "clip:vnode;radius:int:opt;");
    put_str(&mut vs_data, 0x30F0, "clip:vnode;");

    let mut vs_text = vec![0u8; 0x0200];
    let mut vs = CodeAsm::new(0x1000);
    vs.emit(&[0x48, 0x83, 0xEC, 0x48, 0x48, 0x89, 0x4C, 0x24, 0x30, 0x48, 0x89, 0x54, 0x24, 0x38]);
    vs.emit(&[0x48, 0x89, 0x4C, 0x24, 0x28, 0xC7, 0x44, 0x24, 0x20, 0, 0, 4, 0]);
    vs.emit_rip(&[0x48, 0x8D, 0x0D], 0x3000);
    vs.emit_rip(&[0x48, 0x8D, 0x15], 0x3030);
    vs.emit_rip(&[0x4C, 0x8D, 0x05], 0x3050);
    vs.emit(&[0x41, 0xB9, 1, 0, 0, 0]);
    vs.emit(&[0x48, 0x8B, 0x44, 0x24, 0x38, 0xFF, 0x50, 0x08]);
    vs.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]);
    vs.emit(&[0x48, 0x8B, 0x44, 0x24, 0x30, 0x48, 0x89, 0x44, 0x24, 0x28]);
    vs.emit_rip(&[0x48, 0x8D, 0x0D], 0x3090);
    vs.emit_rip(&[0x48, 0x8D, 0x15], 0x30B0);
    vs.emit_rip(&[0x4C, 0x8D, 0x05], 0x30F0);
    vs.emit_rip(&[0x4C, 0x8D, 0x0D], 0x1080);
    vs.emit(&[0x48, 0x8B, 0x44, 0x24, 0x38, 0xFF, 0x50, 0x10, 0x48, 0x83, 0xC4, 0x48, 0xC3]);
    vs_text[..vs.buf.len()].copy_from_slice(&vs.buf);

    let mut af = CodeAsm::new(0x1080);
    af.emit(&[0x48, 0x83, 0xEC, 0x58, 0x4C, 0x8B, 0x94, 0x24, 0x80, 0, 0, 0]);
    af.emit(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0, 0x48, 0xC7, 0x44, 0x24, 0x28, 0, 0, 0, 0]);
    af.emit(&[0x48, 0xC7, 0x44, 0x24, 0x30, 0, 0, 0, 0, 0x48, 0xC7, 0x44, 0x24, 0x38, 0xFE, 0xCA, 0, 0]);
    af.emit(&[0x4C, 0x89, 0x4C, 0x24, 0x40, 0x31, 0xC9, 0x31, 0xD2]);
    af.emit_rip(&[0x4C, 0x8D, 0x05], 0x10E0);
    af.emit(&[0x45, 0x31, 0xC9, 0x41, 0xFF, 0x52, 0x08, 0x48, 0x83, 0xC4, 0x58, 0xC3]);
    vs_text[0x80..0x80 + af.buf.len()].copy_from_slice(&af.buf);

    let mut gf = CodeAsm::new(0x10E0);
    gf.emit(&[0x53, 0x41, 0x54, 0x41, 0x55, 0x48, 0x83, 0xEC, 0x20]);
    gf.emit(&[0x4C, 0x8B, 0x64, 0x24, 0x70, 0xBA, 0x01, 0x00, 0x00, 0x70]);
    gf.emit(&[0x4C, 0x8B, 0x44, 0x24, 0x60, 0x41, 0xFF, 0x94, 0x24, 0x30, 0x01, 0x00, 0x00]);
    gf.emit(&[0x48, 0x89, 0xC1, 0x48, 0x8B, 0x54, 0x24, 0x68, 0x41, 0xFF, 0x94, 0x24, 0x90, 0x00, 0x00, 0x00]);
    gf.emit(&[0x49, 0x89, 0xC5, 0x31, 0xDB]);
    let pl = gf.buf.len();
    gf.emit(&[0x4C, 0x89, 0xE9, 0x89, 0xDA, 0x41, 0xFF, 0x94, 0x24, 0xB8, 0x00, 0x00, 0x00, 0x80, 0x30, 0xFF, 0xFF, 0xC3, 0x83, 0xFB, 0x03, 0x72]);
    let back = (pl as isize - (gf.buf.len() as isize + 1)) as i8;
    gf.emit(&[back as u8, 0x4C, 0x89, 0xE8, 0x48, 0x83, 0xC4, 0x20, 0x41, 0x5D, 0x41, 0x5C, 0x5B, 0xC3]);
    vs_text[0xE0..0xE0 + gf.buf.len()].copy_from_slice(&gf.buf);

    let vs_bin = build_multi_export_pe64(&[("VapourSynthPluginInit2", 0x1000)], &vs_text, &vs_data);
    let vs_sum = crate::inspect_video_ext_dll(&vs_bin, Some("ecvs.dll")).expect("inspect VapourSynth");
    assert_eq!(vs_sum.plugin_format, PluginFormat::VapourSynth);
    assert_eq!(vs_sum.identifier, "com.artcraft.ec.vs");
    assert_eq!(vs_sum.registered_filters.len(), 1);
    assert_eq!(vs_sum.registered_filters[0].name, "Degrain");

    let vs_spec = load_native_binary(&vs_bin, Some("ecvs.dll")).expect("register VapourSynth EffectPlugin");
    let mut next_id = 1;
    let vs_group = effectcraft_effects::instantiate(vs_spec, &mut Ids(&mut next_id), vs_spec.name, [1.0, 1.0]);
    let vs_params = effectcraft_effects::flatten_params(&vs_group, &mut |p| p.value.clone());
    let vs_ctx = EffectCtx { params: &vs_params, time: 0.0, layer_size: [1.0, 1.0], seed: 1, adjustment: false, env: EffectEnv::default() };
    let vs_px = (vs_spec.render)(&vs_ctx, Buf { img: Image::filled(1, 1, [0.2, 0.4, 0.8, 1.0]), offset: [0.0; 2], scale: 1.0 }).img.get(0, 0);
    assert!((vs_px[0] - 0.8).abs() < 0.02 && (vs_px[2] - 0.2).abs() < 0.02, "VapourSynth R4 inverted RGB in EffectCraft: {vs_px:?}");

    // 2. Movavi C++ RTTI Module
    let movavi_bin = build_multi_export_pe64(&[("CreatePlugin", 0x1000)], &[0x31, 0xC0, 0xC3], b"Movavi@@\0.?AVEffectCensored@@\0.?AVEffectCameraShake@@\0");
    let mv_sum = crate::inspect_video_ext_dll(&movavi_bin, Some("EffectsOgl.dll")).expect("inspect Movavi module");
    assert_eq!(mv_sum.plugin_format, PluginFormat::MovaviModule);
    assert!(mv_sum.rtti_classes.iter().any(|c| c == "EffectCensored"));

    // 3. LADSPA `ladspa_descriptor` audio processing (0.5x gain)
    const BASE: u64 = 0x0000_0001_8000_0000;
    let mut l_data = vec![0u8; 0x0500];
    put_str(&mut l_data, 0x3120, "ec_ladspa_half");
    put_str(&mut l_data, 0x3140, "EffectCraft LADSPA Half");
    put_str(&mut l_data, 0x3170, "ArtCraft");
    l_data[0x200..0x204].copy_from_slice(&0x09i32.to_le_bytes());
    l_data[0x204..0x208].copy_from_slice(&0x0Ai32.to_le_bytes());
    l_data[0x208..0x20C].copy_from_slice(&0x05i32.to_le_bytes());
    let p2 = 0x220 + 24;
    l_data[p2..p2 + 4].copy_from_slice(&0x143i32.to_le_bytes());
    l_data[p2 + 4..p2 + 8].copy_from_slice(&0.0_f32.to_bits().to_le_bytes());
    l_data[p2 + 8..p2 + 12].copy_from_slice(&0.5_f32.to_bits().to_le_bytes());
    l_data[0x00..0x04].copy_from_slice(&4202u32.to_le_bytes());
    l_data[0x08..0x10].copy_from_slice(&(BASE + 0x3120).to_le_bytes());
    l_data[0x18..0x20].copy_from_slice(&(BASE + 0x3140).to_le_bytes());
    l_data[0x20..0x28].copy_from_slice(&(BASE + 0x3170).to_le_bytes());
    l_data[0x30..0x34].copy_from_slice(&3u32.to_le_bytes());
    l_data[0x38..0x40].copy_from_slice(&(BASE + 0x3200).to_le_bytes());
    l_data[0x48..0x50].copy_from_slice(&(BASE + 0x3220).to_le_bytes());
    l_data[0x58..0x60].copy_from_slice(&(BASE + 0x1020).to_le_bytes());
    l_data[0x60..0x68].copy_from_slice(&(BASE + 0x1030).to_le_bytes());
    l_data[0x70..0x78].copy_from_slice(&(BASE + 0x1050).to_le_bytes());
    l_data[0x90..0x98].copy_from_slice(&(BASE + 0x1018).to_le_bytes());

    let mut l_text = vec![0u8; 0x0200];
    let mut ld = CodeAsm::new(0x1000);
    ld.emit(&[0x48, 0x85, 0xC9]);
    let nz = ld.emit_jne_rel32();
    ld.emit_rip(&[0x48, 0x8D, 0x05], 0x3000);
    ld.emit(&[0xC3]);
    ld.patch_rel32(nz);
    ld.emit(&[0x31, 0xC0, 0xC3]);
    l_text[0x00..ld.buf.len()].copy_from_slice(&ld.buf);
    l_text[0x18] = 0xC3;
    let mut ins = CodeAsm::new(0x1020);
    ins.emit_rip(&[0x48, 0x8D, 0x05], 0x3300);
    ins.emit(&[0xC3]);
    l_text[0x20..0x20 + ins.buf.len()].copy_from_slice(&ins.buf);
    l_text[0x30..0x35].copy_from_slice(&[0x4C, 0x89, 0x04, 0xD1, 0xC3]);
    let mut rn = CodeAsm::new(0x1050);
    rn.emit(&[0x4C, 0x8B, 0x01, 0x4C, 0x8B, 0x49, 0x08, 0x48, 0x8B, 0x41, 0x10, 0xF3, 0x0F, 0x10, 0x08]);
    let lp = rn.buf.len();
    rn.emit(&[0xF3, 0x41, 0x0F, 0x10, 0x00, 0xF3, 0x0F, 0x59, 0xC1, 0xF3, 0x41, 0x0F, 0x11, 0x01]);
    rn.emit(&[0x49, 0x83, 0xC0, 0x04, 0x49, 0x83, 0xC1, 0x04, 0x83, 0xEA, 0x01, 0x0F, 0x85]);
    let rel = (lp as isize - (rn.buf.len() as isize + 4)) as i32;
    rn.emit(&rel.to_le_bytes());
    rn.emit(&[0xC3]);
    l_text[0x50..0x50 + rn.buf.len()].copy_from_slice(&rn.buf);

    let ladspa_bin = build_multi_export_pe64(&[("ladspa_descriptor", 0x1000)], &l_text, &l_data);
    let a_sum = crate::inspect_audio_dll(&ladspa_bin, Some("half.ladspa")).expect("inspect LADSPA in EffectCraft");
    assert_eq!(a_sum.plugin_format, PluginFormat::LadspaAudio);
    assert_eq!(a_sum.plugin_id, "ladspa:4202:ec_ladspa_half");
    let out = crate::process_audio_dll(&ladspa_bin, Some("half.ladspa"), &[vec![0.8_f32, -0.4], vec![-0.6_f32, 0.2]], 48_000.0)
        .expect("process LADSPA in EffectCraft");
    assert!((out[0][0] - 0.4).abs() < 1e-5 && (out[1][0] - (-0.3)).abs() < 1e-5);
}
