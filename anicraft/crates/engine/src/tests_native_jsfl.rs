//! Unit tests for native C++ `.aip` vector filters, `.8bf` bitmap filters (`plugin.inspect_native`,
//! `plugin.apply_aip`, `plugin.apply_8bf`), and the Adobe Animate JSFL interpreter (`script.run_jsfl`).

use std::path::Path;
use std::sync::Arc;

use anicraft_doc::{Bitmap, BitmapId, ElementKind, Paint, base64_decode, base64_encode};
use anicraft_geom::{Path as GeomPath, PathCmd, Vec2};
use serde_json::{Value, json};

use crate::Session;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    match s.execute(id, &p) {
        Ok(v) => v,
        Err(e) => panic!("{id} {p}: {e}"),
    }
}

fn build_test_pe64(export_name: &str, code: &[u8], kind_4cc: &[u8; 4], name: &str, match_name: &str) -> Vec<u8> {
    let mut pipl = Vec::new();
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
    push_prop(&mut pipl, b"kind", &[kind_4cc[3], kind_4cc[2], kind_4cc[1], kind_4cc[0]]);
    let mut pname = vec![name.len() as u8];
    pname.extend_from_slice(name.as_bytes());
    push_prop(&mut pipl, b"name", &pname);
    let mut pmna = vec![match_name.len() as u8];
    pmna.extend_from_slice(match_name.as_bytes());
    push_prop(&mut pipl, b"eMNA", &pmna);
    let mut pep = export_name.as_bytes().to_vec();
    pep.push(0);
    push_prop(&mut pipl, b"8664", &pep);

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
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x5000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    let dd = opt + 112;
    img[dd..dd + 4].copy_from_slice(&0x2000u32.to_le_bytes());
    img[dd + 4..dd + 8].copy_from_slice(&0x200u32.to_le_bytes());
    img[dd + 16..dd + 20].copy_from_slice(&0x3000u32.to_le_bytes());
    img[dd + 20..dd + 24].copy_from_slice(&0x800u32.to_le_bytes());
    let sh = opt + 0xF0;
    for (idx, (sec_name, vsize, rva, rsz, roff)) in [
        (b".text\0", 0x1000u32, 0x1000u32, 0x0800u32, 0x0400u32),
        (b".edata", 0x1000, 0x2000, 0x0400, 0x0C00),
        (b".rsrc\0", 0x1000, 0x3000, 0x0800, 0x1000),
    ]
    .into_iter()
    .enumerate()
    {
        let o = sh + idx * 40;
        img[o..o + 6].copy_from_slice(sec_name);
        img[o + 8..o + 12].copy_from_slice(&vsize.to_le_bytes());
        img[o + 12..o + 16].copy_from_slice(&rva.to_le_bytes());
        img[o + 16..o + 20].copy_from_slice(&rsz.to_le_bytes());
        img[o + 20..o + 24].copy_from_slice(&roff.to_le_bytes());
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
    img[eo + 0x50..eo + 0x50 + export_name.len()].copy_from_slice(export_name.as_bytes());
    let ro = 0x1000usize;
    img[ro + 14..ro + 16].copy_from_slice(&1u16.to_le_bytes());
    img[ro + 16..ro + 20].copy_from_slice(&10u32.to_le_bytes());
    img[ro + 20..ro + 24].copy_from_slice(&0x8000_0020u32.to_le_bytes());
    img[ro + 0x20 + 14..ro + 0x20 + 16].copy_from_slice(&1u16.to_le_bytes());
    img[ro + 0x20 + 16..ro + 0x20 + 20].copy_from_slice(&16000u32.to_le_bytes());
    img[ro + 0x20 + 20..ro + 0x20 + 24].copy_from_slice(&0x8000_0040u32.to_le_bytes());
    img[ro + 0x40 + 14..ro + 0x40 + 16].copy_from_slice(&1u16.to_le_bytes());
    img[ro + 0x40 + 16..ro + 0x40 + 20].copy_from_slice(&1033u32.to_le_bytes());
    img[ro + 0x40 + 20..ro + 0x40 + 24].copy_from_slice(&0x60u32.to_le_bytes());
    img[ro + 0x60..ro + 0x64].copy_from_slice(&0x3080u32.to_le_bytes());
    img[ro + 0x64..ro + 0x68].copy_from_slice(&(pipl.len() as u32).to_le_bytes());
    img[ro + 0x80..ro + 0x80 + pipl.len()].copy_from_slice(&pipl);
    img
}

fn build_x86_64_bezier_aip(dx: f64, dy: f64) -> Vec<u8> {
    let mut code: Vec<u8> = Vec::new();
    let mut patches_rel32: Vec<(usize, usize)> = Vec::new();
    code.extend_from_slice(&[
        0x53, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x48, 0x81, 0xEC, 0x90, 0x00, 0x00, 0x00, 0x4C, 0x89, 0xC3, 0x48, 0x8B,
        0x43, 0x30, 0x48, 0x85, 0xC0, 0x0F, 0x84,
    ]);
    let jz_done_pos = code.len();
    code.extend_from_slice(&[0; 4]);
    code.extend_from_slice(&[0x48, 0x8B, 0x73, 0x18]);

    code.extend_from_slice(&[0x48, 0x8D, 0x0D]);
    patches_rel32.push((code.len(), 0));
    code.extend_from_slice(&[0; 4]);
    code.extend_from_slice(&[0xBA, 0x01, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x44, 0x24, 0x28, 0xFF, 0x16, 0x4C, 0x8B, 0x64, 0x24, 0x28]);

    code.extend_from_slice(&[0x48, 0x8D, 0x0D]);
    patches_rel32.push((code.len(), 1));
    code.extend_from_slice(&[0; 4]);
    code.extend_from_slice(&[0xBA, 0x01, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x44, 0x24, 0x28, 0xFF, 0x16, 0x4C, 0x8B, 0x6C, 0x24, 0x28]);

    code.extend_from_slice(&[
        0x48, 0x8D, 0x4C, 0x24, 0x30, 0x48, 0x8D, 0x54, 0x24, 0x38, 0x41, 0xFF, 0x14, 0x24, 0x4C, 0x8B, 0x74, 0x24, 0x30, 0x4D, 0x8B, 0x36, 0x8B,
        0x7C, 0x24, 0x38, 0x45, 0x31, 0xFF,
    ]);

    let art_loop = code.len();
    code.extend_from_slice(&[0x41, 0x39, 0xFF, 0x0F, 0x8D]);
    let jge_done_pos = code.len();
    code.extend_from_slice(&[0; 4]);

    code.extend_from_slice(&[0x4B, 0x8B, 0x1C, 0xFE, 0x48, 0x89, 0xD9, 0x48, 0x8D, 0x54, 0x24, 0x3C, 0x41, 0xFF, 0x55, 0x00, 0x31, 0xF6]);

    let seg_loop = code.len();
    code.extend_from_slice(&[0x3B, 0x74, 0x24, 0x3C, 0x0F, 0x8D]);
    let jge_next_art_pos = code.len();
    code.extend_from_slice(&[0; 4]);

    code.extend_from_slice(&[0x48, 0x89, 0xD9, 0x89, 0xF2, 0x41, 0xB8, 0x01, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x4C, 0x24, 0x40, 0x41, 0xFF, 0x55, 0x10]);

    code.extend_from_slice(&[0xF2, 0x0F, 0x10, 0x0D]);
    patches_rel32.push((code.len(), 2));
    code.extend_from_slice(&[0; 4]);
    code.extend_from_slice(&[0xF2, 0x0F, 0x10, 0x15]);
    patches_rel32.push((code.len(), 3));
    code.extend_from_slice(&[0; 4]);

    for (x_off, y_off) in [(0x40u8, 0x48u8), (0x50u8, 0x58u8), (0x60u8, 0x68u8)] {
        code.extend_from_slice(&[0xF2, 0x0F, 0x10, 0x44, 0x24, x_off]);
        code.extend_from_slice(&[0xF2, 0x0F, 0x58, 0xC1]);
        code.extend_from_slice(&[0xF2, 0x0F, 0x11, 0x44, 0x24, x_off]);
        code.extend_from_slice(&[0xF2, 0x0F, 0x10, 0x44, 0x24, y_off]);
        code.extend_from_slice(&[0xF2, 0x0F, 0x58, 0xC2]);
        code.extend_from_slice(&[0xF2, 0x0F, 0x11, 0x44, 0x24, y_off]);
    }

    code.extend_from_slice(&[
        0x48, 0x89, 0xD9, 0x89, 0xF2, 0x41, 0xB8, 0x01, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x4C, 0x24, 0x40, 0x41, 0xFF, 0x55, 0x18, 0xFF, 0xC6,
    ]);
    code.push(0xE9);
    let jmp_seg_pos = code.len();
    code.extend_from_slice(&((seg_loop as isize - (jmp_seg_pos + 4) as isize) as i32).to_le_bytes());

    let next_art = code.len();
    code.extend_from_slice(&[0x41, 0xFF, 0xC7, 0xE9]);
    let jmp_art_pos = code.len();
    code.extend_from_slice(&((art_loop as isize - (jmp_art_pos + 4) as isize) as i32).to_le_bytes());

    let done = code.len();
    code.extend_from_slice(&[
        0x31, 0xC0, 0x48, 0x81, 0xC4, 0x90, 0x00, 0x00, 0x00, 0x41, 0x5F, 0x41, 0x5E, 0x41, 0x5D, 0x41, 0x5C, 0x5F, 0x5E, 0x5B, 0xC3,
    ]);
    while !code.len().is_multiple_of(8) {
        code.push(0x90);
    }
    let dx_pos = code.len();
    code.extend_from_slice(&dx.to_le_bytes());
    let dy_pos = code.len();
    code.extend_from_slice(&dy.to_le_bytes());
    let str_match_pos = code.len();
    code.extend_from_slice(b"AI Matching Art Suite\0");
    let str_path_pos = code.len();
    code.extend_from_slice(b"AI Path Suite\0");

    let write_rel32 = |buf: &mut [u8], pos: usize, target: usize| {
        let rel = (target as isize - (pos + 4) as isize) as i32;
        buf[pos..pos + 4].copy_from_slice(&rel.to_le_bytes());
    };
    write_rel32(&mut code, jz_done_pos, done);
    write_rel32(&mut code, jge_done_pos, done);
    write_rel32(&mut code, jge_next_art_pos, next_art);
    for (pos, kind) in patches_rel32 {
        let target = match kind {
            0 => str_match_pos,
            1 => str_path_pos,
            2 => dx_pos,
            _ => dy_pos,
        };
        write_rel32(&mut code, pos, target);
    }

    build_test_pe64("PluginMain", &code, b"AIFl", "AniCraft Bezier Shift", "com.anicraft.bezier_shift")
}

fn build_x86_64_invert_8bf() -> Vec<u8> {
    let mut patched = vec![
        0x66, 0x41, 0xC7, 0x01, 0x00, 0x00, // mov word ptr [r9], 0
        0x66, 0x83, 0xF9, 0x03, // cmp cx, 3
        0x75, 0x00, // jne done
        0x56, 0x57, // push rsi; push rdi
        0x0F, 0xB7, 0x42, 0x50, // movzx eax, word ptr [rdx + 0x50]
        0x0F, 0xAF, 0x42, 0x6C, // imul eax, dword ptr [rdx + 0x6C]
        0x48, 0x8B, 0x72, 0x58, // mov rsi, [rdx + 0x58]
        0x48, 0x8B, 0x7A, 0x64, // mov rdi, [rdx + 0x64]
        0x45, 0x31, 0xC0, // xor r8d, r8d
        // loop_px (0x21):
        0x44, 0x39, 0xC0, // cmp eax, r8d
        0x7E, 0x00, // jle finish_rects
        0x42, 0x8A, 0x0C, 0x06, 0xF6, 0xD1, 0x42, 0x88, 0x0C, 0x07, // R
        0x42, 0x8A, 0x4C, 0x06, 0x01, 0xF6, 0xD1, 0x42, 0x88, 0x4C, 0x07, 0x01, // G
        0x42, 0x8A, 0x4C, 0x06, 0x02, 0xF6, 0xD1, 0x42, 0x88, 0x4C, 0x07, 0x02, // B
        0x42, 0x8A, 0x4C, 0x06, 0x03, 0x42, 0x88, 0x4C, 0x07, 0x03, // A
        0x41, 0x83, 0xC0, 0x04, // add r8d, 4
        0xEB, 0x00, // jmp loop_px
        // finish_rects:
        0x48, 0xC7, 0x42, 0x40, 0x00, 0x00, 0x00, 0x00, // in_rect = 0
        0x48, 0xC7, 0x42, 0x4C, 0x00, 0x00, 0x00, 0x00, // out_rect = 0
        0x5F, 0x5E, // pop rdi; pop rsi
        // done:
        0x31, 0xC0, 0xC3, // xor eax, eax; ret
    ];
    let done_off = patched.len() - 3;
    patched[11] = (done_off as isize - 12) as i8 as u8;
    let finish_off = done_off - 18;
    patched[0x25] = (finish_off as isize - 0x26) as i8 as u8;
    patched[finish_off - 1] = (0x21isize - finish_off as isize) as i8 as u8;
    build_test_pe64("PluginMain", &patched, b"8BFM", "AniCraft Invert 8BF", "com.anicraft.invert_8bf")
}

#[test]
fn plugin_apply_aip_transforms_selected_cubic_bezier_shapes_with_undo_and_redo() {
    let mut s = Session::default();
    // Draw an oval (4 cubic Bezier segments) and a rectangle
    let oval_id = run(&mut s, "draw.ellipse", json!({"x": 40, "y": 50, "w": 80, "h": 60, "object": true}))["element"].as_u64().unwrap();
    let rect_id = run(&mut s, "draw.rect", json!({"x": 200, "y": 50, "w": 40, "h": 40, "object": true}))["element"].as_u64().unwrap();
    run(&mut s, "element.select", json!({"ids": [oval_id]}));

    let orig_bounds = s.element_bounds(anicraft_doc::ElementId(oval_id));
    let rect_bounds = s.element_bounds(anicraft_doc::ElementId(rect_id));

    let aip_bin = build_x86_64_bezier_aip(30.0, -12.5);
    let aip_b64 = base64_encode(&aip_bin);

    let inspected = run(&mut s, "plugin.inspect_native", json!({"data_base64": aip_b64, "name": "BezierShift.aip"}));
    assert_eq!(inspected["format"], json!("illustrator_aip"));
    assert_eq!(inspected["arch"], json!("x86_64"));
    assert_eq!(inspected["name"], json!("AniCraft Bezier Shift"));

    let steps_before = s.history_len();
    let res = run(&mut s, "plugin.apply_aip", json!({"data_base64": aip_b64, "name": "BezierShift.aip"}));
    assert_eq!(res["shapes"], json!([oval_id]));
    assert_eq!(res["contours_in"], json!(1));
    assert_eq!(res["contours_out"], json!(1));
    assert_eq!(res["plugin"], json!("AniCraft Bezier Shift"));
    assert_eq!(s.history_len(), steps_before + 1);
    assert_eq!(s.undo_label(), Some("AniCraft Bezier Shift"));

    // Oval shifted by (+30, -12.5), unselected rect untouched, cubic segments preserved!
    let moved_bounds = s.element_bounds(anicraft_doc::ElementId(oval_id));
    assert!((moved_bounds.min.x - (orig_bounds.min.x + 30.0)).abs() < 1.5, "moved_bounds={moved_bounds:?}, orig={orig_bounds:?}");
    assert!((moved_bounds.min.y - (orig_bounds.min.y - 12.5)).abs() < 1.5);
    assert_eq!(s.element_bounds(anicraft_doc::ElementId(rect_id)), rect_bounds);

    let oval_el = s.visible_elements().into_iter().find(|e| e.id.0 == oval_id).unwrap();
    let ElementKind::Shape(sh) = &oval_el.kind else { panic!("expected shape") };
    assert!(sh.path.cmds.iter().any(|c| matches!(c, PathCmd::CubicTo(..))), "cubic Bezier curves preserved: {:?}", sh.path.cmds);

    // Undo restores exact original geometry; Redo reapplies .aip filter!
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.element_bounds(anicraft_doc::ElementId(oval_id)), orig_bounds);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.element_bounds(anicraft_doc::ElementId(oval_id)), moved_bounds);

    // Also probe real shipped Adobe Animate 2027 Illustrator .aip plug-ins if installed on host!
    let animate_aips = [
        r"C:\Program Files\Adobe\Adobe Animate 2027\Illustrator\Additional\Plug-ins\Illustrator Filters\AddArrow.aip",
        r"C:\Program Files\Adobe\Adobe Animate 2027\Illustrator\Additional\Plug-ins\Illustrator Filters\Distort.aip",
        r"C:\Program Files\Adobe\Adobe Animate 2027\Illustrator\Additional\Plug-ins\Illustrator Filters\DropShadow.aip",
    ];
    for cand in animate_aips {
        if Path::new(cand).is_file() {
            let info = run(&mut s, "plugin.inspect_native", json!({"path": cand}));
            assert_eq!(info["format"], json!("illustrator_aip"));
            assert!(!info["entrypoint"].as_str().unwrap_or("").is_empty());
        }
    }

    // Verify path <-> AipSubpath round-trip on quadratic + line + cubic path preserves exact curve geometry
    let mut mixed = GeomPath::new();
    mixed.move_to(Vec2::new(0.0, 0.0)).line_to(Vec2::new(20.0, 0.0)).quad_to(Vec2::new(30.0, 15.0), Vec2::new(20.0, 30.0)).close();
    let contours = crate::cmds_native_plugin::path_to_aip_contours(&mixed, &anicraft_geom::Affine::IDENTITY);
    let round = crate::cmds_native_plugin::aip_contours_to_path(&contours, &anicraft_geom::Affine::IDENTITY);
    let max_x = |p: &GeomPath| {
        p.flatten(&anicraft_geom::Affine::IDENTITY, 0.01).into_iter().flat_map(|pl| pl.points).fold(f32::NEG_INFINITY, |acc, v| acc.max(v.x))
    };
    assert!((max_x(&round) - 25.0).abs() < 0.05 && (max_x(&mixed) - max_x(&round)).abs() < 0.05);
}

#[test]
fn plugin_apply_8bf_filters_library_bitmap_with_undo_and_inline_rgba_payload() {
    let mut s = Session::default();
    let orig_rgba: Vec<u8> = vec![
        240, 20, 40, 255, // px 0
        10, 200, 220, 180, // px 1
        100, 50, 150, 255, // px 2
        0, 128, 255, 64, // px 3
    ];
    let bmp_id = BitmapId(s.doc.alloc_id());
    let bmp = Bitmap::from_rgba(bmp_id, "SpriteTex", 2, 2, orig_rgba.clone()).unwrap();
    s.doc.bitmaps.push(Arc::new(bmp));

    // Place a shape filled with `Paint::Bitmap` so stage rendering uses the Library bitmap too
    let rect_id = run(&mut s, "draw.rect", json!({"x": 0, "y": 0, "w": 32, "h": 32, "object": true}))["element"].as_u64().unwrap();
    {
        let kf = s.editable_keyframe().unwrap();
        for el in kf.elements_mut_where(|id| id.0 == rect_id) {
            if let ElementKind::Shape(sh) = &mut el.kind {
                sh.fill = Some(Paint::Bitmap { bitmap: bmp_id, repeat: true, matrix: anicraft_geom::Affine::IDENTITY });
            }
        }
    }

    let bin_8bf = build_x86_64_invert_8bf();
    let b64_8bf = base64_encode(&bin_8bf);

    // 1. Filter the Library bitmap item with full Undo/Redo
    let steps_before = s.history_len();
    let out = run(&mut s, "plugin.apply_8bf", json!({"data_base64": b64_8bf, "bitmap": bmp_id.0}));
    assert_eq!(out["bitmap"], json!(bmp_id.0));
    assert_eq!(out["changed"], json!(true));
    assert_eq!(out["plugin"], json!("AniCraft Invert 8BF"));
    assert_eq!(s.history_len(), steps_before + 1);
    assert_eq!(s.undo_label(), Some("AniCraft Invert 8BF"));

    let expected_inv: Vec<u8> = vec![
        15, 235, 215, 255, // inverted RGB, preserved A
        245, 55, 35, 180, // inverted RGB, preserved A
        155, 205, 105, 255, // inverted RGB, preserved A
        255, 127, 0, 64, // inverted RGB, preserved A
    ];
    assert_eq!(s.doc.bitmaps[0].pixels().unwrap().rgba, expected_inv);

    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.bitmaps[0].pixels().unwrap().rgba, orig_rgba);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.doc.bitmaps[0].pixels().unwrap().rgba, expected_inv);

    // 2. Filter an inline RGBA8 payload without mutating the document (and optionally adding to Library)
    let steps_mid = s.history_len();
    let inline_res = run(
        &mut s,
        "plugin.apply_8bf",
        json!({
            "data_base64": b64_8bf,
            "width": 2,
            "height": 2,
            "rgba_base64": base64_encode(&orig_rgba),
        }),
    );
    assert_eq!(inline_res["changed"], json!(true));
    assert_eq!(base64_decode(inline_res["rgba_base64"].as_str().unwrap()).unwrap(), expected_inv);
    assert_eq!(s.history_len(), steps_mid, "pure inline RGBA payload does not record an undo step");
}

#[test]
fn script_run_jsfl_executes_animate_dom_workflows_and_rolls_back_on_error() {
    let mut s = Session::default();
    let initial_doc = s.doc.clone();

    let jsfl_script = r#"
        // Configure stage document properties
        var doc = fl.getDocumentDOM();
        doc.setDocumentProperty('width', 1280);
        doc.setDocumentProperty('height', 720);
        doc.setDocumentProperty('frameRate', 30);
        doc.setDocumentProperty('backgroundColor', '#1a2b3c');

        // Scene management: add two scenes, delete one, rename the active scene
        doc.addNewScene('Temp Cut');
        doc.deleteScene();
        doc.addNewScene('Intro');
        doc.renameScene('Opening Shot');

        // Timeline, layers, frames, keyframes & blank keyframes
        var tl = doc.getTimeline();
        tl.addNewLayer('FX Overlay', 'normal', true);
        tl.insertFrames(9, true, 0); // 10 frames across all layers (0..9)
        tl.insertKeyframe(4);
        tl.insertBlankKeyframe(7);
        tl.insertKeyframe(8);
        tl.clearKeyframes(8, 8);

        // Stage drawing + selectAll + deleteSelection
        doc.addNewRectangle({left: 20, top: 30, right: 120, bottom: 90}, 0);
        fl.trace('drawn=' + doc.selection.length);
        doc.selectAll();
        doc.deleteSelection();
        fl.trace('after_delete=' + doc.selection.length);
        fl.trace('scene=' + tl.name + ' layers=' + tl.layerCount + ' frames=' + tl.frameCount);
    "#;

    // Write to a real .jsfl file on disk and execute via `path`
    let dir = std::env::temp_dir().join(format!("anicraft-jsfl-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let jsfl_path = dir.join("setup_shot.jsfl");
    std::fs::write(&jsfl_path, jsfl_script).unwrap();

    let steps_before = s.history_len();
    let res = run(&mut s, "script.run_jsfl", json!({"path": jsfl_path.to_string_lossy()}));
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(res["stage"], json!({"width": 1280, "height": 720, "fps": 30.0, "background": "#1a2b3c"}));
    assert_eq!(res["scenes"], json!(2));
    assert_eq!(res["layers"], json!(2));
    assert_eq!(res["frames"], json!(10));
    assert_eq!(res["trace"], json!(["drawn=1", "after_delete=0", "scene=Opening Shot layers=2 frames=10"]));
    assert_eq!(s.doc.scenes[s.scene].name, "Opening Shot");
    assert_eq!(s.timeline().layers[0].name, "FX Overlay");
    // Keyframes on FX Overlay: 0 (initial), 4 (keyframe), 7 (blank keyframe); 8 was cleared!
    let starts: Vec<u32> = s.timeline().layers[0].keyframes.iter().map(|k| k.start).collect();
    assert_eq!(starts, vec![0, 4, 7]);

    // Entire multi-command .jsfl script recorded as ONE atomic undo step!
    assert_eq!(s.history_len(), steps_before + 1);
    assert_eq!(s.undo_label(), Some("JSFL: setup_shot"));

    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc == initial_doc, "single undo restores the entire document before script.run_jsfl");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.doc.stage.width, 1280);
    assert_eq!(s.doc.scenes.len(), 2);

    // A failing inline JSFL script (e.g. infinite loop hitting step budget or bad call) rolls back atomically!
    let snapshot_doc = s.doc.clone();
    let steps_after = s.history_len();
    let err = s
        .execute(
            "script.run_jsfl",
            &json!({
                "source": "var doc = an.getDocumentDOM(); doc.width = 640; while (true) {}"
            }),
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("budget"), "expected budget error, got: {err}");
    assert!(s.doc == snapshot_doc, "failed JSFL script rolled back partial mutations");
    assert_eq!(s.history_len(), steps_after);
}
