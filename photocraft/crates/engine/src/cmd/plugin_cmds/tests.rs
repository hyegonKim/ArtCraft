use super::*;
use photocraft_geom::Rect;

/// The example Invert plug-in, built from `examples/plugins/invert-rs`.
const INVERT: &[u8] = include_bytes!("../../../../plugins/tests/fixtures/invert.wasm");
const INVERT_ID: &str = "org.photocraft.example.invert";

fn b64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

/// A WAT plug-in with its own `id` whose `pc_filter` body is `filter`.
fn wat_plugin(id: &str, params: &str, filter: &str) -> Vec<u8> {
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"filter","params":{params}}}"#);
    let src = format!(
        r#"(module
  (memory (export "memory") 1)
  (data (i32.const 16) "{data}")
  (func (export "pc_abi_version") (result i32) (i32.const 1))
  (func (export "pc_manifest") (result i64) (i64.or (i64.shl (i64.const {len}) (i64.const 32)) (i64.const 16)))
  (func (export "pc_alloc") (param $n i32) (result i32) (local $old i32)
    (local.set $old (memory.grow (i32.shr_u (i32.add (local.get $n) (i32.const 65535)) (i32.const 16))))
    (if (result i32) (i32.eq (local.get $old) (i32.const -1)) (then (i32.const 0)) (else (i32.mul (local.get $old) (i32.const 65536)))))
  (func (export "pc_filter") (param $buf i32) (param $len i32) (param $w i32) (param $h i32)
    (param $ch i32) (param $fmt i32) (param $pp i32) (param $pl i32) (result i32) {filter}))"#,
        data = manifest.replace('"', "\\\""),
        len = manifest.len()
    );
    wat::parse_str(src).unwrap()
}

/// Sets every sample to 0.5.
const GREY: &str = r#"(local $i i32)
  (block $done (loop $l
    (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
    (f32.store (i32.add (local.get $buf) (local.get $i)) (f32.const 0.5))
    (local.set $i (i32.add (local.get $i) (i32.const 4)))
    (br $l)))
  (i32.const 0)"#;

fn doc(depth: u32) -> Session {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 40, "height": 28, "depth": depth})).unwrap();
    s.execute("layer.new.layer", json!({})).unwrap();
    s.edit("pattern", |doc, active| {
        let surf = doc.layer_mut(active.unwrap()).unwrap().surface_mut().unwrap();
        for y in 0..28 {
            for x in 0..40 {
                let v = ((x * 5 + y * 3) % 17) as f32 / 16.0;
                let a = if (x * y) % 11 == 3 { 0.0 } else { 0.3 + (x % 3) as f32 * 0.35 };
                surf.write_pixel(x, y, &[v, 1.0 - v, (x % 4) as f32 / 3.0, a]);
            }
        }
        Ok(())
    })
    .unwrap();
    s
}

fn pixels(s: &Session) -> Vec<f32> {
    let d = s.active().unwrap();
    d.doc.layer(d.active_layer.unwrap()).unwrap().surface().unwrap().read_region(Rect::new(0, 0, 40, 28))
}

fn select_partial(s: &mut Session) {
    s.edit("sel", |doc, _| {
        let mut sel = Surface::new(photocraft_color::PixelFormat::GRAY8);
        sel.fill_rect(Rect::new(4, 4, 30, 20), &[1.0]);
        sel.fill_rect(Rect::new(4, 4, 30, 9), &[0.4]);
        doc.selection = Some(sel);
        Ok(())
    })
    .unwrap();
}

#[test]
fn example_invert_matches_builtin_invert_and_round_trips_the_registry() {
    // One test owns the example plug-in's id (the registry is process-wide).
    let r = Session::new().execute("plugin.install", json!({"data": b64(INVERT)})).unwrap();
    assert_eq!(r["id"], INVERT_ID);
    assert_eq!(r["name"], "Invert (WebAssembly)");
    let list = Session::new().execute("plugin.list", json!({})).unwrap();
    assert!(list["plugins"].as_array().unwrap().iter().any(|p| p["id"] == INVERT_ID));

    for depth in [8, 16, 32] {
        for with_selection in [false, true] {
            let mut a = doc(depth);
            let mut b = doc(depth);
            if with_selection {
                select_partial(&mut a);
                select_partial(&mut b);
            }
            let before = pixels(&a);
            a.execute("image.adjustments.invert", json!({})).unwrap();
            let r = b.execute("plugin.run", json!({"id": INVERT_ID})).unwrap();
            assert_eq!(r["plugin"], INVERT_ID);
            assert_eq!(pixels(&a), pixels(&b), "depth {depth}, selection {with_selection}");
            assert_ne!(pixels(&b), before);
            // One undo step.
            b.execute("edit.undo", json!({})).unwrap();
            assert_eq!(pixels(&b), before, "depth {depth} undo");
        }
    }

    // Smart objects record a smart filter.
    let mut s = doc(8);
    s.execute("layer.smartObjects.convertToSmartObject", json!({})).unwrap();
    s.execute("plugin.run", json!({"id": INVERT_ID})).unwrap();
    let d = s.active().unwrap();
    let LayerContent::Smart(sm) = &d.doc.layer(d.active_layer.unwrap()).unwrap().content else { panic!("not a smart object") };
    assert_eq!(sm.smart_filters.len(), 1);
    assert_eq!(sm.smart_filters[0].command, RUN);
    assert_eq!(sm.smart_filters[0].params["id"], INVERT_ID);

    // Install from a path (native), then remove.
    let dir = std::env::temp_dir().join(format!("pc-plugin-cmds-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("invert.wasm");
    std::fs::write(&path, INVERT).unwrap();
    let r = Session::new().execute("plugin.install", json!({"path": path.to_str().unwrap()})).unwrap();
    assert_eq!(r["source"], path.to_str().unwrap());
    assert!(Session::new().execute("plugin.install", json!({"path": path.to_str().unwrap(), "replace": false})).is_err());
    Session::new().execute("plugin.remove", json!({"id": INVERT_ID})).unwrap();
    assert!(doc(8).execute("plugin.run", json!({"id": INVERT_ID})).is_err(), "removed");
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn installing_a_file_that_is_not_wasm_names_what_it_is() {
    // #10362: the Plug-ins > Install Plug-in dialog pointed at an old Photoshop plug-in (.8bt, a
    // native Windows module) failed with a message that said nothing about that file. `path` goes
    // through `registry::load_file`, so this is the exact user path.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Old Plug-in.8bt");
    std::fs::write(&path, b"MZ\x90\x00\x03\0").unwrap();
    let e = Session::new().execute("plugin.install", json!({"path": path.to_str().unwrap()})).unwrap_err();
    let msg = e.to_string();
    assert!(msg.contains("Windows") && msg.contains("8bf"), "{msg}");
    assert!(msg.contains("WebAssembly"), "{msg}");
    // The hint is static text: no path the person did not choose is added to the message.
    assert!(!msg.contains(dir.path().to_str().unwrap()), "{msg}");
}

#[test]
fn params_are_validated_and_passed() {
    let bytes = wat_plugin("test.cmds.grey", r#"{"amount":{"type":"number","min":0,"max":1,"default":1}}"#, GREY);
    Session::new().execute("plugin.install", json!({"data": b64(&bytes)})).unwrap();
    let list = Session::new().execute("plugin.list", json!({})).unwrap();
    let me = list["plugins"].as_array().unwrap().iter().find(|p| p["id"] == "test.cmds.grey").unwrap().clone();
    assert_eq!(me["params"], r#"{"amount":0..1=1}"#);
    let mut s = doc(16);
    let before = pixels(&s);
    let undo_before = s.active().unwrap().history.can_undo();
    // Wrong type: refused before any edit (no undo step).
    assert!(matches!(s.execute("plugin.run", json!({"id": "test.cmds.grey", "amount": "x"})), Err(EngineError::BadParams { .. })));
    assert!(s.execute("plugin.run", json!({"id": "test.cmds.grey", "params": {"amount": true}})).is_err());
    assert_eq!(pixels(&s), before);
    assert_eq!(s.active().unwrap().history.can_undo(), undo_before);
    // Flat and nested params both work.
    s.execute("plugin.run", json!({"id": "test.cmds.grey", "amount": 0.5})).unwrap();
    s.execute("plugin.run", json!({"id": "test.cmds.grey", "params": {"amount": 0.25}})).unwrap();
    assert!((pixels(&s)[0] - 0.5).abs() < 1e-4);
    Session::new().execute("plugin.remove", json!({"id": "test.cmds.grey"})).unwrap();
}

/// #7524: a reduced live preview divides the plug-in's `"unit": "px"` params by the reduction, in
/// both param shapes, and leaves unitless params (even ones named like built-in pixel params) and
/// the command's own keys alone.
#[test]
fn preview_scales_the_plugin_pixel_params() {
    let id = "test.cmds.px";
    let params = concat!(
        r#"{"amount":{"type":"number","min":0,"max":100,"default":12,"unit":"px"},"#,
        r#""radius":{"type":"int","min":2,"max":50,"default":10,"unit":"px"},"#,
        r#""size":{"type":"number","min":0,"max":100,"default":50}}"#
    );
    Session::new().execute("plugin.install", json!({"data": b64(&wat_plugin(id, params, GREY))})).unwrap();
    let list = Session::new().execute("plugin.list", json!({})).unwrap();
    let me = list["plugins"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap().clone();
    assert_eq!(me["paramsSchema"]["amount"]["unit"], "px");

    // Top level (the dialog's shape): px params scaled, `size` and the command's keys untouched.
    let mut p = json!({"id": id, "amount": 12, "radius": 10, "size": 40, "channel": 1, "__preview": true});
    scale_for_preview(&mut p, 4);
    assert_eq!(p, json!({"id": id, "amount": 3.0, "radius": 3, "size": 40, "channel": 1, "__preview": true}));
    // Nested: scaled inside `params`, missing ones from their defaults.
    let mut p = json!({"id": id, "params": {"size": 40}});
    scale_for_preview(&mut p, 2);
    assert_eq!(p, json!({"id": id, "params": {"amount": 6.0, "radius": 5, "size": 40}}));
    let mut p = json!({"id": id, "params": null});
    scale_for_preview(&mut p, 2);
    assert_eq!(p["params"], json!({"amount": 6.0, "radius": 5}));
    // The scaled params still run.
    doc(8).execute("plugin.run", p).unwrap();
    // Full resolution, an unknown plug-in or bad shapes change nothing and never panic.
    for (mut p, k) in [
        (json!({"id": id, "amount": 12}), 1),
        (json!({"id": "test.cmds.none", "amount": 12}), 4),
        (json!({"amount": 12}), 4),
        (json!({"id": id, "params": [1]}), 4),
        (json!([1, 2]), 4),
    ] {
        let before = p.clone();
        scale_for_preview(&mut p, k);
        assert_eq!(p, before);
    }
    // A value of the wrong type is kept for the run to reject.
    let mut p = json!({"id": id, "amount": "lots", "radius": 10});
    scale_for_preview(&mut p, 4);
    assert_eq!(p, json!({"id": id, "amount": "lots", "radius": 3}));
    assert!(doc(8).execute("plugin.run", p).is_err());

    // The factor: radius (min 2) 10 allows 4, 5 allows 2; unitless and missing plug-ins don't limit it.
    assert_eq!(preview_factor(&json!({"id": id, "radius": 10}), 4), 4);
    assert_eq!(preview_factor(&json!({"id": id, "radius": 5, "size": 0.5}), 4), 2);
    assert_eq!(preview_factor(&json!({"id": id, "params": {"radius": 3}}), 4), 1);
    assert_eq!(preview_factor(&json!({"id": id}), 8), 5, "the default radius");
    assert_eq!(preview_factor(&json!({"id": "test.cmds.none", "radius": 3}), 4), 4);
    Session::new().execute("plugin.remove", json!({"id": id})).unwrap();
}

#[test]
fn locked_layers_refuse_plugin_filters() {
    // Like built-in filters: locked pixels (or Lock All) refuse the run with no undo step.
    let id = "test.cmds.locks";
    Session::new().execute("plugin.install", json!({"data": b64(&wat_plugin(id, "{}", GREY))})).unwrap();
    for lock_all in [false, true] {
        let mut s = doc(16);
        let layer = s.active().unwrap().active_layer.unwrap();
        s.edit("lock", |doc, _| {
            let l = doc.layer_mut(layer).unwrap();
            if lock_all {
                l.locks.all = true;
            } else {
                l.locks.pixels = true;
            }
            Ok(())
        })
        .unwrap();
        let before = pixels(&s);
        let r = s.execute("plugin.run", json!({"id": id}));
        assert!(r.as_ref().is_err_and(|e| e.to_string().contains("is locked")), "lock_all {lock_all}: {r:?}");
        assert_eq!(pixels(&s), before, "lock_all {lock_all}");
        s.execute("edit.undo", json!({})).unwrap();
        let l = s.active().unwrap().doc.layer(layer).unwrap();
        assert!(!l.locks.pixels && !l.locks.all, "the refused run left no undo step");
        // Unlocked, the plug-in runs.
        s.execute("plugin.run", json!({"id": id})).unwrap();
        assert_ne!(pixels(&s), before);
    }
    // Lock Transparency: the run changes colour but keeps every pixel's alpha (GREY sets alpha too).
    let mut s = doc(16);
    let layer = s.active().unwrap().active_layer.unwrap();
    s.edit("lock", |doc, _| {
        doc.layer_mut(layer).unwrap().locks.transparency = true;
        Ok(())
    })
    .unwrap();
    let before = pixels(&s);
    s.execute("plugin.run", json!({"id": id})).unwrap();
    let after = pixels(&s);
    assert_ne!(after, before);
    for (a, b) in after.as_chunks::<4>().0.iter().zip(before.as_chunks::<4>().0) {
        assert_eq!(a[3], b[3], "alpha kept");
        if b[3] > 0.0 {
            assert!((a[0] - 0.5).abs() < 1e-3, "colour changed: {a:?}");
        }
    }
    Session::new().execute("plugin.remove", json!({"id": id})).unwrap();
}

#[test]
fn hostile_plugins_fail_without_touching_the_document() {
    for (id, body) in [
        ("test.cmds.trap", "unreachable"),
        ("test.cmds.spin", "(loop $l (br $l)) (i32.const 0)"),
        ("test.cmds.oob", "(i32.store (i32.const -4) (i32.const 1)) (i32.const 0)"),
    ] {
        Session::new().execute("plugin.install", json!({"data": b64(&wat_plugin(id, "{}", body))})).unwrap();
        let mut s = doc(8);
        let before = pixels(&s);
        let undo_before = s.active().unwrap().history.can_undo();
        let t = std::time::Instant::now();
        assert!(s.execute("plugin.run", json!({"id": id})).is_err(), "{id}");
        assert!(t.elapsed() < std::time::Duration::from_secs(10), "{id} took {:?}", t.elapsed());
        assert_eq!(pixels(&s), before, "{id}");
        assert_eq!(s.active().unwrap().history.can_undo(), undo_before, "{id}: no undo step");
        Session::new().execute("plugin.remove", json!({"id": id})).unwrap();
    }
}

#[test]
fn bad_params_are_errors_not_panics() {
    let mut s = doc(8);
    for (cmd, p) in [
        ("plugin.install", json!({})),
        ("plugin.install", json!({"data": 5})),
        ("plugin.install", json!({"data": "!!!not base64"})),
        ("plugin.install", json!({"data": "QUJD"})),
        ("plugin.install", json!({"data": b64(b"\0asm\x01\0\0\0junk")})),
        ("plugin.install", json!({"path": ""})),
        ("plugin.install", json!({"path": 3})),
        ("plugin.install", json!({"path": "/definitely/not/here.wasm"})),
        ("plugin.install", json!({"path": "/"})),
        ("plugin.remove", json!({})),
        ("plugin.remove", json!({"id": "no.such.plugin"})),
        ("plugin.run", json!({})),
        ("plugin.run", json!({"id": 7})),
        ("plugin.run", json!({"id": "no.such.plugin"})),
        ("plugin.reload", json!({"path": 1})),
        ("plugin.reload", json!({"path": ""})),
        ("plugin.reload", json!({"path": "/definitely/not/here"})),
    ] {
        assert!(s.execute(cmd, p.clone()).is_err(), "{cmd} {p}");
    }
    // No document: running is disabled.
    assert!(Session::new().execute("plugin.run", json!({"id": "x"})).is_err());
    assert_eq!(b64_decode("aGk="), Some(b"hi".to_vec()));
    assert_eq!(b64_decode("aGk"), Some(b"hi".to_vec()));
    assert_eq!(b64_decode("a"), None);
}

#[test]
fn preference_folder_is_loaded() {
    let dir = std::env::temp_dir().join(format!("pc-plugin-prefs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("grey.wasm"), wat_plugin("test.cmds.folder", "{}", GREY)).unwrap();
    std::fs::write(dir.join("broken.wasm"), b"nope").unwrap();
    let mut s = Session::new();
    // Off by default: setting the folder alone loads nothing.
    s.execute("prefs.set", json!({"path": "plugIns.additionalPluginsFolder", "value": dir.to_str().unwrap()})).unwrap();
    assert!(registry::get("test.cmds.folder").is_none());
    s.execute("prefs.set", json!({"path": "plugIns.useAdditionalPluginsFolder", "value": true})).unwrap();
    assert!(registry::get("test.cmds.folder").is_some());
    let list = s.execute("plugin.list", json!({})).unwrap();
    assert_eq!(list["folder"]["failed"].as_array().map(Vec::len), Some(1));
    registry::remove("test.cmds.folder");
    let r = s.execute("plugin.reload", json!({})).unwrap();
    assert_eq!(r["loaded"], json!(["test.cmds.folder"]));
    registry::remove("test.cmds.folder");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn bitmap_documents_refuse_plugin_filters_but_keep_plugin_management() {
    // #10484: Photoshop 2025 refuses its filter plug-in modules (Solarize, Clouds, Average) on a
    // Bitmap document and runs them on a Grayscale one. Installing, listing and removing stay.
    let id = "test.cmds.bitmap";
    Session::new().execute("plugin.install", json!({"data": b64(&wat_plugin(id, "{}", GREY))})).unwrap();
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 40, "height": 28, "mode": "grayscale", "background": "white"})).unwrap();
    s.execute("image.mode.bitmap", json!({"method": "threshold"})).unwrap();
    let before = pixels(&s);
    let steps = s.active().unwrap().history.past_len();
    assert!(!s.is_enabled(RUN), "Filter › Plug-ins is greyed out");
    let e = s.execute(RUN, json!({"id": id})).unwrap_err().to_string();
    assert!(e.contains("Bitmap mode"), "{e}");
    assert_eq!(pixels(&s), before);
    assert_eq!(s.active().unwrap().history.past_len(), steps, "no undo step");
    for cmd in ["plugin.list", "plugin.install", "plugin.remove", "plugin.reload"] {
        assert!(s.is_enabled(cmd), "{cmd}");
    }
    let list = s.execute("plugin.list", json!({})).unwrap();
    assert!(list["plugins"].as_array().unwrap().iter().any(|p| p["id"] == id));
    s.execute("plugin.remove", json!({"id": id})).unwrap();
}

#[test]
fn native_8bf_plugin_installs_runs_and_records_as_smart_filter() {
    // Minimal 64-bit PE32+ x86_64 `.8bf` filter inverting RGB in `outData` (`[rdx + 0x64]`) on `selector == 3`.
    let mut img = vec![0u8; 0x2000];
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
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x3000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    let dd = opt + 112;
    img[dd..dd + 4].copy_from_slice(&0x2000u32.to_le_bytes());
    img[dd + 4..dd + 8].copy_from_slice(&0x200u32.to_le_bytes());
    let sh = opt + 0xF0;
    img[sh..sh + 5].copy_from_slice(b".text");
    img[sh + 8..sh + 12].copy_from_slice(&0x1000u32.to_le_bytes());
    img[sh + 12..sh + 16].copy_from_slice(&0x1000u32.to_le_bytes());
    img[sh + 16..sh + 20].copy_from_slice(&0x0400u32.to_le_bytes());
    img[sh + 20..sh + 24].copy_from_slice(&0x0400u32.to_le_bytes());
    let sh2 = sh + 40;
    img[sh2..sh2 + 6].copy_from_slice(b".edata");
    img[sh2 + 8..sh2 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
    img[sh2 + 12..sh2 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
    img[sh2 + 16..sh2 + 20].copy_from_slice(&0x0400u32.to_le_bytes());
    img[sh2 + 20..sh2 + 24].copy_from_slice(&0x0800u32.to_le_bytes());
    let code: &[u8] = &[
        0x66, 0x41, 0xC7, 0x01, 0x00, 0x00, 0x66, 0x83, 0xF9, 0x03, 0x75, 0x37, 0x48, 0x8B, 0x42, 0x58, 0x4C, 0x8B, 0x52, 0x64, 0x44, 0x0F, 0xBF, 0x5A, 0x50,
        0x44, 0x8B, 0x42, 0x6C, 0x45, 0x0F, 0xAF, 0xC3, 0x31, 0xC9, 0x41, 0x39, 0xC8, 0x7E, 0x16, 0x8B, 0x3C, 0x08, 0x81, 0xF7, 0xFF, 0xFF, 0xFF, 0x00, 0x41,
        0x89, 0x3C, 0x0A, 0x83, 0xC1, 0x04, 0xEB, 0xEA, 0x48, 0xC7, 0x42, 0x40, 0x00, 0x00, 0x00, 0x00, 0x48, 0xC7, 0x42, 0x4C, 0x00, 0x00, 0x00, 0x00, 0xC3,
    ];
    img[0x0400..0x0400 + code.len()].copy_from_slice(code);
    let eo = 0x0800usize;
    img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 20..eo + 24].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 24..eo + 28].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 28..eo + 32].copy_from_slice(&0x2040u32.to_le_bytes());
    img[eo + 32..eo + 36].copy_from_slice(&0x2044u32.to_le_bytes());
    img[eo + 36..eo + 40].copy_from_slice(&0x2048u32.to_le_bytes());
    img[eo + 0x40..eo + 0x44].copy_from_slice(&0x1000u32.to_le_bytes());
    img[eo + 0x44..eo + 0x48].copy_from_slice(&0x2050u32.to_le_bytes());
    img[eo + 0x50..eo + 0x5A].copy_from_slice(b"PluginMain");

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("EngineInvert.8bf");
    std::fs::write(&path, &img).unwrap();

    let r = Session::new().execute("plugin.install", json!({"path": path.to_str().unwrap()})).unwrap();
    let id = "adobe.8bf.engineinvert";
    assert_eq!(r["id"], id);
    assert_eq!(r["format"], "8bf");
    assert_eq!(r["arch"], "x86_64");
    assert_eq!(r["source"], path.to_str().unwrap());

    // Run on an 8-bit pixel layer and verify undo:
    let mut s = doc(8);
    let before = pixels(&s);
    s.execute("plugin.run", json!({"id": id})).unwrap();
    let after = pixels(&s);
    assert_ne!(after, before);
    assert!((after[0] - (1.0 - before[0])).abs() < 0.02);
    assert!((after[3] - before[3]).abs() < 0.02);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pixels(&s), before);

    // Smart Object non-destructive Smart Filter execution:
    let mut sm_s = doc(8);
    sm_s.execute("layer.smartObjects.convertToSmartObject", json!({})).unwrap();
    sm_s.execute("plugin.run", json!({"id": id})).unwrap();
    let d = sm_s.active().unwrap();
    let LayerContent::Smart(sm) = &d.doc.layer(d.active_layer.unwrap()).unwrap().content else { panic!("not smart object") };
    assert_eq!(sm.smart_filters.len(), 1);
    assert_eq!(sm.smart_filters[0].params["id"], id);

    Session::new().execute("plugin.remove", json!({"id": id})).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn executes_real_shipped_solarize_8bf_via_session_if_installed() {
    let cand = std::path::Path::new(r"C:\Program Files\Adobe\Adobe Photoshop 2027\Required\Plug-ins\Filters\Solarize.8bf");
    if !cand.is_file() {
        return;
    }
    let inst = Session::new().execute("plugin.install", json!({"path": cand.to_string_lossy()})).expect("plugin.install Solarize.8bf");
    let id = inst["id"].as_str().expect("id").to_string();
    assert_eq!(inst["format"], "8bf");

    let mut s = doc(8);
    let before = pixels(&s);
    s.execute("plugin.run", json!({"id": id})).expect("plugin.run Solarize.8bf");
    let after = pixels(&s);
    assert_ne!(after, before, "real Solarize.8bf modified pixels");
    Session::new().execute("plugin.remove", json!({"id": id})).expect("plugin.remove");
}

fn build_synthetic_pe64_dll(export_name: &str, export_off: u32, entry_rva: u32, code: &[u8], import: Option<(&str, &str)>) -> Vec<u8> {
    let mut img = vec![0u8; 0x5000];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    let pe = 0x80usize;
    img[pe..pe + 4].copy_from_slice(b"PE\0\0");
    img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    let nsec: u16 = if import.is_some() { 4 } else { 3 };
    img[pe + 6..pe + 8].copy_from_slice(&nsec.to_le_bytes());
    img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
    img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());
    let opt = pe + 24;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
    img[opt + 16..opt + 20].copy_from_slice(&entry_rva.to_le_bytes());
    img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
    img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 56..opt + 60].copy_from_slice(&0x6000u32.to_le_bytes());
    img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    let dd = opt + 112;
    img[dd..dd + 4].copy_from_slice(&0x3000u32.to_le_bytes());
    img[dd + 4..dd + 8].copy_from_slice(&0x0200u32.to_le_bytes());
    if import.is_some() {
        img[dd + 8..dd + 12].copy_from_slice(&0x4000u32.to_le_bytes());
        img[dd + 12..dd + 16].copy_from_slice(&0x0200u32.to_le_bytes());
    }
    let sh = opt + 0xF0;
    let write_sec = |buf: &mut [u8], idx: usize, name: &[u8], rva: u32, raw_off: u32| {
        let o = sh + idx * 40;
        buf[o..o + name.len()].copy_from_slice(name);
        buf[o + 8..o + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        buf[o + 12..o + 16].copy_from_slice(&rva.to_le_bytes());
        buf[o + 16..o + 20].copy_from_slice(&0x0800u32.to_le_bytes());
        buf[o + 20..o + 24].copy_from_slice(&raw_off.to_le_bytes());
    };
    write_sec(&mut img, 0, b".text", 0x1000, 0x0400);
    write_sec(&mut img, 1, b".data", 0x2000, 0x0C00);
    write_sec(&mut img, 2, b".edata", 0x3000, 0x1400);
    if import.is_some() {
        write_sec(&mut img, 3, b".idata", 0x4000, 0x1C00);
    }
    img[0x0400..0x0400 + code.len()].copy_from_slice(code);
    let eo = 0x1400usize;
    img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 20..eo + 24].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 24..eo + 28].copy_from_slice(&1u32.to_le_bytes());
    img[eo + 28..eo + 32].copy_from_slice(&0x3040u32.to_le_bytes());
    img[eo + 32..eo + 36].copy_from_slice(&0x3044u32.to_le_bytes());
    img[eo + 36..eo + 40].copy_from_slice(&0x3048u32.to_le_bytes());
    img[eo + 0x40..eo + 0x44].copy_from_slice(&(0x1000u32 + export_off).to_le_bytes());
    img[eo + 0x44..eo + 0x48].copy_from_slice(&0x3050u32.to_le_bytes());
    let nb = export_name.as_bytes();
    img[eo + 0x50..eo + 0x50 + nb.len()].copy_from_slice(nb);
    if let Some((dll_name, fn_name)) = import {
        let io = 0x1C00usize;
        img[io..io + 4].copy_from_slice(&0x4040u32.to_le_bytes());
        img[io + 12..io + 16].copy_from_slice(&0x40A0u32.to_le_bytes());
        img[io + 16..io + 20].copy_from_slice(&0x4080u32.to_le_bytes());
        img[io + 0x40..io + 0x48].copy_from_slice(&0x40E0u64.to_le_bytes());
        img[io + 0x80..io + 0x88].copy_from_slice(&0x40E0u64.to_le_bytes());
        img[io + 0xA0..io + 0xA0 + dll_name.len()].copy_from_slice(dll_name.as_bytes());
        img[io + 0xE2..io + 0xE2 + fn_name.len()].copy_from_slice(fn_name.as_bytes());
    }
    img
}

fn build_synthetic_ac8i_8bi() -> Vec<u8> {
    let mut c: Vec<u8> = Vec::new();
    c.extend_from_slice(&[0x66, 0x41, 0xC7, 0x01, 0x00, 0x00]);
    c.extend_from_slice(&[0x83, 0xF9, 0x01]);
    let je_rs = c.len();
    c.extend_from_slice(&[0x0F, 0x84, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x83, 0xF9, 0x02]);
    let je_rc = c.len();
    c.extend_from_slice(&[0x0F, 0x84, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x83, 0xF9, 0x06]);
    let je_ws = c.len();
    c.extend_from_slice(&[0x0F, 0x84, 0, 0, 0, 0]);
    c.push(0xC3);

    let rs_pos = c.len();
    c.extend_from_slice(&[0x48, 0x8B, 0x42, 0x70, 0x4C, 0x8B, 0x52, 0x78, 0x49, 0x83, 0xFA, 0x10]);
    let jb_e1 = c.len();
    c.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x81, 0x38, b'A', b'C', b'8', b'I']);
    let jne_e2 = c.len();
    c.extend_from_slice(&[0x0F, 0x85, 0, 0, 0, 0]);
    c.extend_from_slice(&[
        0x8B, 0x48, 0x04, 0x89, 0x4A, 0x30, 0x8B, 0x48, 0x08, 0x89, 0x4A, 0x2C, 0x0F, 0xB7, 0x48, 0x0C, 0x66, 0x89, 0x4A, 0x34, 0x0F, 0xB7, 0x48, 0x0E, 0x66,
        0x89, 0x4A, 0x36, 0xC3,
    ]);

    let rc_pos = c.len();
    c.extend_from_slice(&[
        0x48, 0x8B, 0x42, 0x70, 0x4C, 0x8B, 0x52, 0x78, 0x4C, 0x8B, 0x5A, 0x58, 0x48, 0x63, 0x4A, 0x2C, 0x4C, 0x63, 0x42, 0x50, 0x4C, 0x0F, 0xAF, 0xC1, 0x49,
        0x8D, 0x48, 0x10, 0x49, 0x39, 0xCA,
    ]);
    let jb_e3 = c.len();
    c.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x31, 0xC9]);
    let rl_top = c.len();
    c.extend_from_slice(&[0x4C, 0x39, 0xC1]);
    let jae_rd = c.len();
    c.extend_from_slice(&[0x0F, 0x83, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x8A, 0x54, 0x08, 0x10, 0x41, 0x88, 0x14, 0x0B, 0x48, 0xFF, 0xC1]);
    let back_r = (rl_top as isize) - ((c.len() + 2) as isize);
    c.extend_from_slice(&[0xEB, back_r as i8 as u8]);
    let rd_pos = c.len();
    c.push(0xC3);

    let ws_pos = c.len();
    c.extend_from_slice(&[
        0x48, 0x8B, 0x42, 0x58, 0x4C, 0x8B, 0x5A, 0x70, 0x4C, 0x8B, 0x92, 0x80, 0x00, 0x00, 0x00, 0x48, 0x63, 0x4A, 0x2C, 0x4C, 0x63, 0x42, 0x50, 0x4C, 0x0F,
        0xAF, 0xC1, 0x49, 0x8D, 0x48, 0x10, 0x49, 0x39, 0xCA,
    ]);
    let jb_e4 = c.len();
    c.extend_from_slice(&[0x0F, 0x82, 0, 0, 0, 0]);
    c.extend_from_slice(&[
        0x48, 0x89, 0x4A, 0x78, 0x41, 0xC7, 0x03, b'A', b'C', b'8', b'I', 0x8B, 0x4A, 0x30, 0x41, 0x89, 0x4B, 0x04, 0x8B, 0x4A, 0x2C, 0x41, 0x89, 0x4B, 0x08,
        0x0F, 0xB7, 0x4A, 0x34, 0x66, 0x41, 0x89, 0x4B, 0x0C, 0x0F, 0xB7, 0x4A, 0x36, 0x66, 0x41, 0x89, 0x4B, 0x0E, 0x31, 0xC9,
    ]);
    let wl_top = c.len();
    c.extend_from_slice(&[0x4C, 0x39, 0xC1]);
    let jae_wd = c.len();
    c.extend_from_slice(&[0x0F, 0x83, 0, 0, 0, 0]);
    c.extend_from_slice(&[0x8A, 0x14, 0x08, 0x41, 0x88, 0x54, 0x0B, 0x10, 0x48, 0xFF, 0xC1]);
    let back_w = (wl_top as isize) - ((c.len() + 2) as isize);
    c.extend_from_slice(&[0xEB, back_w as i8 as u8]);
    let wd_pos = c.len();
    c.push(0xC3);

    let err_pos = c.len();
    c.extend_from_slice(&[0x66, 0x41, 0xC7, 0x01, 0xD9, 0xFF, 0xC3]);

    let patch = |buf: &mut [u8], pos: usize, target: usize| {
        let rel = (target as i32) - ((pos + 6) as i32);
        buf[pos + 2..pos + 6].copy_from_slice(&rel.to_le_bytes());
    };
    patch(&mut c, je_rs, rs_pos);
    patch(&mut c, je_rc, rc_pos);
    patch(&mut c, je_ws, ws_pos);
    patch(&mut c, jb_e1, err_pos);
    patch(&mut c, jne_e2, err_pos);
    patch(&mut c, jb_e3, err_pos);
    patch(&mut c, jae_rd, rd_pos);
    patch(&mut c, jb_e4, err_pos);
    patch(&mut c, jae_wd, wd_pos);

    build_synthetic_pe64_dll("PluginMain", 0, 0, &c, None)
}

#[test]
fn inspect8bi_export8bi_and_import8bi_round_trip_document_and_layer() {
    let dll = build_synthetic_ac8i_8bi();
    let dll_hex: String = dll.iter().map(|b| format!("{b:02x}")).collect();

    let mut s = Session::new();
    let desc = s.execute("plugin.inspect8bi", json!({"hex": dll_hex, "name": "AC8I.8bi"})).expect("plugin.inspect8bi");
    assert_eq!(desc["pluginFormat"], "photoshop8bi");
    assert_eq!(desc["entrypointSymbol"], "PluginMain");

    // Export active composite via .8bi in memory, then import into a fresh session:
    let mut src_s = doc(16);
    let src_comp = photocraft_compose::render(&src_s.active().unwrap().doc, Rect::new(0, 0, 40, 28));
    let exp = src_s.execute("plugin.export8bi", json!({"pluginHex": dll_hex})).expect("plugin.export8bi");
    assert_eq!(exp["width"], 40);
    assert_eq!(exp["height"], 28);
    assert_eq!(exp["depth"], 16);
    let img_hex = exp["hex"].as_str().expect("encoded hex");

    let mut dst_s = Session::new();
    let imp = dst_s.execute("plugin.import8bi", json!({"pluginHex": dll_hex, "imageHex": img_hex, "name": "RoundTrip"})).expect("plugin.import8bi doc");
    assert_eq!(imp["width"], 40);
    assert_eq!(imp["height"], 28);
    assert_eq!(imp["depth"], 16);
    let dst_comp = photocraft_compose::render(&dst_s.active().unwrap().doc, Rect::new(0, 0, 40, 28));
    for (a, b) in dst_comp.px.iter().zip(src_comp.px.iter()) {
        for ch in 0..4 {
            assert!((a[ch] - b[ch]).abs() < 2.0 / 32768.0, "ch{ch}: {a:?} vs {b:?}");
        }
    }

    // Import as an undoable raster layer on an existing document:
    let layers_before = dst_s.active().unwrap().doc.layers.len();
    dst_s
        .execute("plugin.import8bi", json!({"pluginHex": dll_hex, "imageHex": img_hex, "target": "layer", "name": "Overlay8bi"}))
        .expect("plugin.import8bi layer");
    assert_eq!(dst_s.active().unwrap().doc.layers.len(), layers_before + 1);
    dst_s.execute("edit.undo", json!({})).expect("undo layer import");
    assert_eq!(dst_s.active().unwrap().doc.layers.len(), layers_before);

    // Native file-path round trip:
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin_path = dir.path().join("AC8I.8bi");
        let out_file = dir.path().join("exported.ac8i");
        std::fs::write(&plugin_path, &dll).expect("write .8bi");

        let exp_disk = src_s
            .execute("plugin.export8bi", json!({"pluginPath": plugin_path.to_str().unwrap(), "outputPath": out_file.to_str().unwrap()}))
            .expect("export8bi to disk");
        assert_eq!(exp_disk["path"], out_file.to_str().unwrap());
        assert!(out_file.is_file());

        let mut disk_s = Session::new();
        let imp_disk = disk_s
            .execute("plugin.import8bi", json!({"pluginPath": plugin_path.to_str().unwrap(), "imagePath": out_file.to_str().unwrap()}))
            .expect("import8bi from disk");
        assert_eq!(imp_disk["width"], 40);
        assert_eq!(imp_disk["height"], 28);
    }

    // Bad params return clean errors without panicking:
    assert!(Session::new().execute("plugin.inspect8bi", json!({})).is_err());
    assert!(Session::new().execute("plugin.inspect8bi", json!({"hex": "abc"})).is_err());
    assert!(Session::new().execute("plugin.export8bi", json!({"pluginHex": dll_hex})).is_err());
    assert!(Session::new().execute("plugin.import8bi", json!({"pluginHex": dll_hex, "imageHex": "00112233", "asLayer": true})).is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn multi_dll_8bf_and_shipped_bmp_8bi_work_via_engine_commands() {
    // 1. Multi-DLL .8bf via Filter8bfHost::from_bytes_with_companions + engine plugin.install / plugin.run:
    let mut comp_code = vec![0x90u8; 0x20];
    let mut dm: Vec<u8> = Vec::new();
    dm.extend_from_slice(&[0x83, 0xFA, 0x01, 0x75, 0x0A]);
    let disp_init = 0x2000i32 - (0x1000 + dm.len() as i32 + 10);
    dm.extend_from_slice(&[0xC7, 0x05]);
    dm.extend_from_slice(&disp_init.to_le_bytes());
    dm.extend_from_slice(&0x00FF_FFFFu32.to_le_bytes());
    dm.extend_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);
    comp_code[..dm.len()].copy_from_slice(&dm);

    let disp_read = 0x2000i32 - (0x1020 + 7);
    comp_code.extend_from_slice(&[0x44, 0x8B, 0x0D]);
    comp_code.extend_from_slice(&disp_read.to_le_bytes());
    comp_code.extend_from_slice(&[0x31, 0xC0]);
    let ltop = comp_code.len();
    comp_code.extend_from_slice(&[0x44, 0x39, 0xC0, 0x73, 0x10, 0x44, 0x8B, 0x14, 0x01, 0x45, 0x31, 0xCA, 0x44, 0x89, 0x14, 0x02, 0x83, 0xC0, 0x04]);
    let back = (ltop as isize) - ((comp_code.len() + 2) as isize);
    comp_code.extend_from_slice(&[0xEB, back as i8 as u8, 0xC3]);
    let comp_dll = build_synthetic_pe64_dll("InvertCoreRgba", 0x20, 0x1000, &comp_code, None);

    let mut mcode: Vec<u8> = Vec::new();
    mcode.extend_from_slice(&[0x66, 0x41, 0xC7, 0x01, 0x00, 0x00, 0x66, 0x83, 0xF9, 0x03]);
    let jne_d = mcode.len();
    mcode.extend_from_slice(&[0x0F, 0x85, 0, 0, 0, 0, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xD3, 0x48, 0x8B, 0x4B, 0x58, 0x48, 0x8B, 0x53, 0x64]);
    mcode.extend_from_slice(&[0x0F, 0xBF, 0x43, 0x50, 0x44, 0x8B, 0x43, 0x6C, 0x44, 0x0F, 0xAF, 0xC0]);
    let disp_iat = 0x4080i32 - (0x1000 + mcode.len() as i32 + 6);
    mcode.extend_from_slice(&[0xFF, 0x15]);
    mcode.extend_from_slice(&disp_iat.to_le_bytes());
    mcode.extend_from_slice(&[0x48, 0xC7, 0x43, 0x40, 0, 0, 0, 0, 0x48, 0xC7, 0x43, 0x4C, 0, 0, 0, 0, 0x48, 0x83, 0xC4, 0x20, 0x5B]);
    let dpos = mcode.len();
    mcode.push(0xC3);
    let rel = (dpos as i32) - ((jne_d + 6) as i32);
    mcode[jne_d + 2..jne_d + 6].copy_from_slice(&rel.to_le_bytes());
    let main_8bf = build_synthetic_pe64_dll("PluginMain", 0, 0, &mcode, Some(("EngineComp.dll", "InvertCoreRgba")));

    let host = photocraft_plugins::native_vm::Filter8bfHost::from_bytes_with_companions(
        main_8bf.clone(),
        vec![photocraft_plugins::native_vm::CompanionLibrary { name: "EngineComp.dll".into(), bytes: comp_dll.clone() }],
        Some("EngineMulti.8bf"),
        photocraft_plugins::native_vm::Limits::default(),
    )
    .expect("Filter8bfHost::from_bytes_with_companions");
    assert_eq!(host.companions().len(), 1);

    let dir = tempfile::tempdir().expect("tempdir");
    let p_path = dir.path().join("EngineMulti.8bf");
    std::fs::write(&p_path, &main_8bf).expect("write .8bf");
    std::fs::write(dir.path().join("EngineComp.dll"), &comp_dll).expect("write companion");

    let inst = Session::new().execute("plugin.install", json!({"path": p_path.to_str().unwrap()})).expect("install multi-DLL .8bf");
    let id = inst["id"].as_str().unwrap().to_string();
    let mut s = doc(8);
    let before = pixels(&s);
    s.execute("plugin.run", json!({"id": id})).expect("run multi-DLL .8bf");
    let after = pixels(&s);
    assert!((after[0] - (1.0 - before[0])).abs() < 0.02);
    Session::new().execute("plugin.remove", json!({"id": id})).expect("remove multi-DLL .8bf");

    // 2. Inspect shipped Adobe BMP.8bi if present on disk:
    let bmp = std::path::Path::new(r"C:\Program Files\Adobe\Adobe Photoshop 2027\Required\Plug-ins\File Formats\BMP.8bi");
    if bmp.is_file() {
        let info = Session::new().execute("plugin.inspect8bi", json!({"path": bmp.to_str().unwrap()})).expect("plugin.inspect8bi BMP.8bi");
        assert_eq!(info["pluginFormat"], "photoshop8bi");
        assert_eq!(info["binaryFormat"], "pe64");
    }
}
