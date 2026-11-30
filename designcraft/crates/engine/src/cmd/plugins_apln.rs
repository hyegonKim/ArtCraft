//! Cross-platform Zero-JIT C/C++ InDesign / InCopy (`.apln` / `.rpln`) binary plugin host commands
//! (`plugin.inspectApln` and `plugin.filterTextApln`).

use designcraft_doc::story::floor_char_boundary;
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, str_param};
use crate::native_vm::{DocCadDllHost, Limits, PluginFormat};
use crate::{EngineError, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "plugin.inspectApln",
            "Inspect InDesign Plug-in",
            [],
            None,
            "{path?: string, hex?: string, name?: string} — inspect an InDesign/InCopy (.apln/.rpln) C++ plugin binary → {pluginFormat, binaryFormat, arch, guestOs, entrypointSymbol, registeredCommands, exportedFunctions}",
            always,
            inspect_apln
        ),
        cmd!(
            "plugin.filterTextApln",
            "Filter Text Through InDesign Plug-in",
            [],
            None,
            "{path?: string, hex?: string, name?: string, text?: string, story?: int, frame?: int} — run an InDesign/InCopy (.apln/.rpln) C++ text filter on text or the selected text frame's story → {text, story?}",
            always,
            filter_text_apln
        ),
    ]
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_bytes(cmd_id: &str, hex: &str) -> Result<Vec<u8>> {
    let clean: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let body = clean.strip_prefix(b"0x").or_else(|| clean.strip_prefix(b"0X")).unwrap_or(&clean);
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return Err(bad(cmd_id, "`hex` must contain an even number of hexadecimal digits"));
    }
    let mut out = Vec::with_capacity(body.len() / 2);
    for &[hi_ch, lo_ch] in body.as_chunks::<2>().0 {
        let hi = hex_nibble(hi_ch).ok_or_else(|| bad(cmd_id, "invalid hexadecimal character in `hex`"))?;
        let lo = hex_nibble(lo_ch).ok_or_else(|| bad(cmd_id, "invalid hexadecimal character in `hex`"))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn load_apln_host(cmd_id: &str, p: &Value) -> Result<DocCadDllHost> {
    let (bytes, hint) = if let Some(hex) = str_param(p, "hex") {
        let raw = decode_hex_bytes(cmd_id, hex)?;
        let hint_str = str_param(p, "name").or_else(|| str_param(p, "path")).unwrap_or("plugin.apln");
        (raw, hint_str.to_string())
    } else if let Some(path) = str_param(p, "path") {
        if cfg!(target_arch = "wasm32") {
            return Err(EngineError::Other("reading .apln files by `path` is unavailable on wasm32; pass `hex`".into()));
        }
        let raw = crate::io::read_file(path).map_err(EngineError::Other)?;
        (raw, path.to_string())
    } else {
        return Err(bad(cmd_id, "pass `path` or `hex`"));
    };

    let host = DocCadDllHost::from_bytes(bytes, Some(&hint), Limits::default()).map_err(|e| bad(cmd_id, e.to_string()))?;
    if host.summary().plugin_format != PluginFormat::InDesignApln {
        return Err(bad(cmd_id, format!("expected an InDesign/InCopy (.apln/.rpln) plugin, got {:?}", host.summary().plugin_format)));
    }
    Ok(host)
}

fn inspect_apln(_s: &mut Session, p: &Value) -> Result<Value> {
    let host = load_apln_host("plugin.inspectApln", p)?;
    serde_json::to_value(host.summary()).map_err(|e| EngineError::Other(e.to_string()))
}

fn filter_text_apln(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "plugin.filterTextApln";
    let host = load_apln_host(CMD_ID, p)?;
    if p.get("text").is_some() {
        let input = super::text_param(p, "text");
        let transformed = host.transform_text(&input).map_err(|e| bad(CMD_ID, e.to_string()))?;
        return Ok(json!({ "text": transformed }));
    }

    let sid = super::text::story_of(s, p).ok_or_else(|| bad(CMD_ID, "pass `text` or select a text frame or story"))?;
    let current = {
        let st = s.doc()?;
        let story = st.doc.story(sid).ok_or(designcraft_doc::DocError::NoStory(sid))?;
        story.text.clone()
    };
    let transformed = host.transform_text(&current).map_err(|e| bad(CMD_ID, e.to_string()))?;
    s.edit(|d, sel| {
        d.set_story_text(sid, &transformed)?;
        if let Some(t) = sel.text.as_mut().filter(|t| t.story == sid) {
            t.anchor = floor_char_boundary(&transformed, t.anchor);
            t.focus = floor_char_boundary(&transformed, t.focus);
        }
        Ok(json!({
            "story": sid.0,
            "text": transformed,
        }))
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use designcraft_doc::StoryId;
    use serde_json::json;

    use crate::Session;

    fn hex_encode(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
        }
        s
    }

    /// Builds a minimal 64-bit PE32+ (`x86_64`) DLL exporting sorted `(name, code)` functions.
    fn build_pe64_exports_dll(exports: &[(&str, &[u8])]) -> Vec<u8> {
        let mut img = vec![0u8; 0x0600];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());

        let pe = 0x80usize;
        img[pe..pe + 4].copy_from_slice(b"PE\0\0");
        img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        img[pe + 6..pe + 8].copy_from_slice(&2u16.to_le_bytes()); // 2 sections
        img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes()); // SizeOfOptionalHeader
        img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes()); // DLL | LARGE_ADDRESS_AWARE

        let opt = pe + 24;
        img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes()); // PE32+
        img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
        img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
        img[opt + 36..opt + 40].copy_from_slice(&0x0200u32.to_le_bytes());
        img[opt + 56..opt + 60].copy_from_slice(&0x3000u32.to_le_bytes());
        img[opt + 60..opt + 64].copy_from_slice(&0x0200u32.to_le_bytes());
        img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        img[opt + 112..opt + 116].copy_from_slice(&0x2000u32.to_le_bytes());
        img[opt + 116..opt + 120].copy_from_slice(&0x0200u32.to_le_bytes());

        let sec = opt + 0xF0;
        img[sec..sec + 6].copy_from_slice(b".text\0");
        img[sec + 8..sec + 12].copy_from_slice(&0x0200u32.to_le_bytes());
        img[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec + 16..sec + 20].copy_from_slice(&0x0200u32.to_le_bytes());
        img[sec + 20..sec + 24].copy_from_slice(&0x0200u32.to_le_bytes());

        let sec1 = sec + 40;
        img[sec1..sec1 + 7].copy_from_slice(b".rdata\0");
        img[sec1 + 8..sec1 + 12].copy_from_slice(&0x0200u32.to_le_bytes());
        img[sec1 + 12..sec1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 16..sec1 + 20].copy_from_slice(&0x0200u32.to_le_bytes());
        img[sec1 + 20..sec1 + 24].copy_from_slice(&0x0400u32.to_le_bytes());

        let n = exports.len() as u32;
        let ed = 0x0400usize;
        img[ed + 12..ed + 16].copy_from_slice(&0x2070u32.to_le_bytes()); // DLL Name RVA
        img[ed + 16..ed + 20].copy_from_slice(&1u32.to_le_bytes());
        img[ed + 20..ed + 24].copy_from_slice(&n.to_le_bytes());
        img[ed + 24..ed + 28].copy_from_slice(&n.to_le_bytes());
        img[ed + 28..ed + 32].copy_from_slice(&0x2028u32.to_le_bytes()); // AddressOfFunctions
        img[ed + 32..ed + 36].copy_from_slice(&0x2040u32.to_le_bytes()); // AddressOfNames
        img[ed + 36..ed + 40].copy_from_slice(&0x2058u32.to_le_bytes()); // AddressOfNameOrdinals
        img[0x0470..0x047A].copy_from_slice(b"apln.apln\0");

        let mut code_cursor = 0usize;
        let mut str_cursor = 0x0480usize;
        for (i, (sym, code)) in exports.iter().enumerate() {
            let fn_rva = 0x1000u32 + (code_cursor as u32);
            img[0x0200 + code_cursor..0x0200 + code_cursor + code.len()].copy_from_slice(code);
            code_cursor = (code_cursor + code.len() + 15) & !15;

            let name_rva = 0x2000u32 + ((str_cursor - 0x0400) as u32);
            img[str_cursor..str_cursor + sym.len()].copy_from_slice(sym.as_bytes());
            img[str_cursor + sym.len()] = 0;
            str_cursor += sym.len() + 1;

            img[0x0428 + i * 4..0x042C + i * 4].copy_from_slice(&fn_rva.to_le_bytes());
            img[0x0440 + i * 4..0x0444 + i * 4].copy_from_slice(&name_rva.to_le_bytes());
            img[0x0458 + i * 2..0x045A + i * 2].copy_from_slice(&(i as u16).to_le_bytes());
        }
        img
    }

    /// Synthetic Win64 `.apln` exporting `CraftFilterText` (ASCII uppercase transform) and `GetPlugIn`.
    fn synthetic_uppercase_apln() -> Vec<u8> {
        let craft_filter_text: &[u8] = &[
            0x31, 0xC0, // 00: xor eax, eax
            // loop (0x02):
            0x48, 0x39, 0xD0, // 02: cmp rax, rdx
            0x73, 0x21, // 05: jae done (0x28)
            0x4C, 0x39, 0xC8, // 07: cmp rax, r9
            0x73, 0x1C, // 0A: jae done (0x28)
            0x44, 0x0F, 0xB6, 0x14, 0x01, // 0C: movzx r10d, byte [rcx + rax]
            0x45, 0x8D, 0x5A, 0x9F, // 11: lea r11d, [r10 - 0x61]
            0x41, 0x80, 0xFB, 0x1A, // 15: cmp r11b, 26
            0x73, 0x04, // 19: jae store (0x1F)
            0x41, 0x80, 0xEA, 0x20, // 1B: sub r10b, 0x20
            // store (0x1F):
            0x45, 0x88, 0x14, 0x00, // 1F: mov [r8 + rax], r10b
            0x48, 0xFF, 0xC0, // 23: inc rax
            0xEB, 0xDA, // 26: jmp loop (0x02)
            // done (0x28):
            0xC3, // 28: ret
        ];
        let get_plugin: &[u8] = &[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]; // mov eax, 1; ret
        build_pe64_exports_dll(&[("CraftFilterText", craft_filter_text), ("GetPlugIn", get_plugin)])
    }

    #[test]
    fn inspect_and_filter_explicit_text_with_synthetic_apln() {
        let mut s = Session::new();
        let hex = hex_encode(&synthetic_uppercase_apln());

        let info = s.execute("plugin.inspectApln", &json!({"hex": hex, "name": "UppercaseStory.apln"})).unwrap();
        assert_eq!(info["pluginFormat"], "in_design_apln");
        assert_eq!(info["arch"], "x86_64");
        assert_eq!(info["guestOs"], "windows");
        assert_eq!(info["entrypointSymbol"], "GetPlugIn");
        let funcs = info["exportedFunctions"].as_array().unwrap();
        assert!(funcs.iter().any(|v| v == "CraftFilterText"));

        let out = s.execute("plugin.filterTextApln", &json!({"hex": hex, "name": "UppercaseStory.apln", "text": "Hello InDesign 2027!"})).unwrap();
        assert_eq!(out["text"], "HELLO INDESIGN 2027!");
    }

    #[test]
    fn filter_text_apln_transforms_selected_story_and_records_undo() {
        let mut s = Session::new();
        let hex = hex_encode(&synthetic_uppercase_apln());
        s.execute("file.new", &json!({})).unwrap();
        let created =
            s.execute("frame.create", &json!({"rect": [36.0, 36.0, 300.0, 140.0], "content": "text", "text": "headline copyfit story"})).unwrap();
        let sid = StoryId(created["story"].as_u64().unwrap());

        let res = s.execute("plugin.filterTextApln", &json!({"hex": hex, "name": "UppercaseStory.apln"})).unwrap();
        assert_eq!(res["story"], sid.0);
        assert_eq!(res["text"], "HEADLINE COPYFIT STORY");
        assert_eq!(s.doc().unwrap().doc.story(sid).unwrap().text, "HEADLINE COPYFIT STORY");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.story(sid).unwrap().text, "headline copyfit story");
    }

    #[test]
    fn inspect_installed_indesign_apln_if_present() {
        let candidates = [
            r"C:\Program Files\Adobe\Adobe InDesign 2027\Plug-Ins\Filters\SimpleTextImportFilter.apln",
            r"C:\Program Files\Adobe\Adobe InDesign 2027\Required\SimpleTextImportFilter.rpln",
            r"C:\Program Files\Adobe\Adobe InDesign 2027\Plug-Ins\Filters\Tagged Text Filters.apln",
        ];
        let Some(found) = candidates.iter().map(std::path::Path::new).find(|p| p.is_file()) else {
            return;
        };
        let mut s = Session::new();
        let info = s.execute("plugin.inspectApln", &json!({"path": found.to_string_lossy()})).unwrap();
        assert_eq!(info["pluginFormat"], "in_design_apln");
        assert_eq!(info["arch"], "x86_64");
        assert_eq!(info["guestOs"], "windows");
    }
}
