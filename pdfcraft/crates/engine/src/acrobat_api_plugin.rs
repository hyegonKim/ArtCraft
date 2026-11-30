//! Cross-platform Zero-JIT C/C++ Adobe Acrobat (`.api`) binary plugin host (`PlugInMain` HFT
//! handshake inspection and `CraftFilterText` text transformation across native and WebAssembly).

use std::path::Path;

use serde_json::{Value, json};

use crate::native_vm::{DocCadDllHost, DocCadDllSummary, Limits, PluginFormat, PluginHostError, Result};

/// Inspects a compiled C/C++ Adobe Acrobat `.api` plugin binary (`PE32+`, `Mach-O`, or `ELF64`)
/// inside an isolated Zero-JIT VM and returns its static + HFT registration summary.
pub fn inspect_acrobat_api_plugin(bytes: &[u8], file_hint: Option<&str>) -> Result<DocCadDllSummary> {
    let host = load_api_host_from_slice(bytes, file_hint)?;
    Ok(host.summary().clone())
}

/// Reads a regular `.api` binary file from disk on native platforms and inspects it in the sandboxed VM.
pub fn inspect_acrobat_api_plugin_path(path: &Path) -> std::result::Result<DocCadDllSummary, String> {
    let bytes = read_bounded_plugin_file(path)?;
    let hint = path.to_str().unwrap_or("plugin.api");
    inspect_acrobat_api_plugin(&bytes, Some(hint)).map_err(|e| e.to_string())
}

/// Runs an Adobe Acrobat `.api` C++ text transformation function (`CraftFilterText` / `FilterText`
/// / `AcroTransformText`) on `input_text` inside the sandboxed Zero-JIT VM.
pub fn run_acrobat_api_text_filter(bytes: &[u8], file_hint: Option<&str>, input_text: &str) -> Result<String> {
    let host = load_api_host_from_slice(bytes, file_hint)?;
    host.transform_text(input_text)
}

/// Dispatches JSON-parameterized Acrobat `.api` plugin commands (`plugin.inspect_api` and
/// `plugin.filter_text_api`) from either `hex` bytes or a native `path`.
pub fn execute_plugin_command(id: &str, params: &Value) -> std::result::Result<Value, String> {
    match id {
        "plugin.inspect_api" => {
            let host = load_api_host_from_params(id, params)?;
            serde_json::to_value(host.summary()).map_err(|e| e.to_string())
        }
        "plugin.filter_text_api" => {
            let host = load_api_host_from_params(id, params)?;
            let text = params
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "bad parameters for `plugin.filter_text_api`: `text` string required".to_string())?;
            let transformed = host.transform_text(text).map_err(|e| e.to_string())?;
            Ok(json!({ "text": transformed }))
        }
        other => Err(format!("unknown plugin command `{other}`")),
    }
}

fn load_api_host_from_slice(bytes: &[u8], file_hint: Option<&str>) -> Result<DocCadDllHost> {
    let hint = file_hint.unwrap_or("plugin.api");
    let host = DocCadDllHost::from_bytes(bytes.to_vec(), Some(hint), Limits::default())?;
    if host.summary().plugin_format != PluginFormat::AcrobatApi {
        return Err(PluginHostError::Abi(format!("expected an Adobe Acrobat (.api) plugin, got {:?}", host.summary().plugin_format)));
    }
    Ok(host)
}

fn load_api_host_from_params(cmd_id: &str, params: &Value) -> std::result::Result<DocCadDllHost, String> {
    if let Some(hex) = params.get("hex").and_then(Value::as_str) {
        let bytes = decode_hex_bytes(cmd_id, hex)?;
        let hint = params.get("name").and_then(Value::as_str).or_else(|| params.get("path").and_then(Value::as_str)).unwrap_or("plugin.api");
        return load_api_host_from_slice(&bytes, Some(hint)).map_err(|e| e.to_string());
    }
    let Some(path_str) = params.get("path").and_then(Value::as_str) else {
        return Err(format!("bad parameters for `{cmd_id}`: pass `path` or `hex`"));
    };
    let bytes = read_bounded_plugin_file(Path::new(path_str))?;
    load_api_host_from_slice(&bytes, Some(path_str)).map_err(|e| e.to_string())
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_bytes(cmd_id: &str, hex: &str) -> std::result::Result<Vec<u8>, String> {
    let clean: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let body = clean.strip_prefix(b"0x").or_else(|| clean.strip_prefix(b"0X")).unwrap_or(&clean);
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return Err(format!("bad parameters for `{cmd_id}`: `hex` must contain an even number of hexadecimal digits"));
    }
    let mut out = Vec::with_capacity(body.len() / 2);
    for &[hi_ch, lo_ch] in body.as_chunks::<2>().0 {
        let hi = hex_nibble(hi_ch).ok_or_else(|| format!("bad parameters for `{cmd_id}`: invalid hex digit"))?;
        let lo = hex_nibble(lo_ch).ok_or_else(|| format!("bad parameters for `{cmd_id}`: invalid hex digit"))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_bounded_plugin_file(path: &Path) -> std::result::Result<Vec<u8>, String> {
    use std::io::Read as _;
    let max_bytes = Limits::default().max_binary_bytes;
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    if meta.len() == 0 || meta.len() > max_bytes as u64 {
        return Err(format!("{}: plugin size {} out of bounds", path.display(), meta.len()));
    }
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take((max_bytes as u64).saturating_add(1)).read_to_end(&mut bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.is_empty() || bytes.len() > max_bytes {
        return Err(format!("{}: plugin size {} out of bounds", path.display(), bytes.len()));
    }
    Ok(bytes)
}

#[cfg(target_arch = "wasm32")]
fn read_bounded_plugin_file(_path: &Path) -> std::result::Result<Vec<u8>, String> {
    Err("reading .api files by `path` is unavailable on wasm32; pass `hex`".into())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use serde_json::json;

    use super::{execute_plugin_command, inspect_acrobat_api_plugin, inspect_acrobat_api_plugin_path, run_acrobat_api_text_filter};
    use crate::commands;
    use crate::native_vm::{GuestArch, GuestOs, PluginFormat};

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
        img[pe + 6..pe + 8].copy_from_slice(&2u16.to_le_bytes());
        img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
        img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());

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
        img[ed + 12..ed + 16].copy_from_slice(&0x2070u32.to_le_bytes());
        img[ed + 16..ed + 20].copy_from_slice(&1u32.to_le_bytes());
        img[ed + 20..ed + 24].copy_from_slice(&n.to_le_bytes());
        img[ed + 24..ed + 28].copy_from_slice(&n.to_le_bytes());
        img[ed + 28..ed + 32].copy_from_slice(&0x2028u32.to_le_bytes());
        img[ed + 32..ed + 36].copy_from_slice(&0x2040u32.to_le_bytes());
        img[ed + 36..ed + 40].copy_from_slice(&0x2058u32.to_le_bytes());
        img[0x0470..0x0479].copy_from_slice(b"test.api\0");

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

    /// Synthetic Win64 `.api` plugin exporting `CraftFilterText` and `PlugInMain` (which invokes
    /// Acrobat's HFT `AVMenuItemNew` callback at `hft[0]` to register `"AcroStampText"`).
    fn synthetic_acrobat_api_dll() -> Vec<u8> {
        let craft_filter_text: &[u8] = &[
            0x31, 0xC0, // 00: xor eax, eax
            0x48, 0x39, 0xD0, // 02: cmp rax, rdx
            0x73, 0x21, // 05: jae done (0x28)
            0x4C, 0x39, 0xC8, // 07: cmp rax, r9
            0x73, 0x1C, // 0A: jae done (0x28)
            0x44, 0x0F, 0xB6, 0x14, 0x01, // 0C: movzx r10d, byte [rcx + rax]
            0x45, 0x8D, 0x5A, 0x9F, // 11: lea r11d, [r10 - 0x61]
            0x41, 0x80, 0xFB, 0x1A, // 15: cmp r11b, 26
            0x73, 0x04, // 19: jae store (0x1F)
            0x41, 0x80, 0xEA, 0x20, // 1B: sub r10b, 0x20
            0x45, 0x88, 0x14, 0x00, // 1F: mov [r8 + rax], r10b
            0x48, 0xFF, 0xC0, // 23: inc rax
            0xEB, 0xDA, // 26: jmp loop (0x02)
            0xC3, // 28: ret
        ];
        let mut plugin_main = vec![
            0x48, 0x83, 0xEC, 0x28, // 00: sub rsp, 0x28
            0x48, 0x8B, 0x02, // 04: mov rax, [rdx] (hft[0] = CB_ACRO_REG_CMD)
            0x48, 0x8D, 0x0D, 0x0E, 0x00, 0x00, 0x00, // 07..0E: lea rcx, [rip + 0x0E] -> offset 0x1C
            0x31, 0xD2, // 0E: xor edx, edx
            0xFF, 0xD0, // 10: call rax
            0x48, 0x83, 0xC4, 0x28, // 12: add rsp, 0x28
            0xB8, 0x01, 0x00, 0x00, 0x00, // 16: mov eax, 1
            0xC3, // 1B: ret
        ];
        plugin_main.extend_from_slice(b"AcroStampText\0"); // 0x1C
        build_pe64_exports_dll(&[("CraftFilterText", craft_filter_text), ("PlugInMain", &plugin_main)])
    }

    #[test]
    fn inspect_and_execute_synthetic_acrobat_api_plugin() {
        assert!(commands::command("plugin.inspect_api").is_some());
        assert!(commands::command("plugin.filter_text_api").is_some());

        let bytes = synthetic_acrobat_api_dll();
        let summary = inspect_acrobat_api_plugin(&bytes, Some("StampFilter.api")).unwrap();
        assert_eq!(summary.plugin_format, PluginFormat::AcrobatApi);
        assert_eq!(summary.arch, GuestArch::X86_64);
        assert_eq!(summary.guest_os, GuestOs::Windows);
        assert_eq!(summary.entrypoint_symbol, "PlugInMain");
        assert_eq!(summary.registered_commands, vec!["AcroStampText".to_string()]);
        assert!(summary.exported_functions.iter().any(|s| s == "CraftFilterText"));

        let out = run_acrobat_api_text_filter(&bytes, Some("StampFilter.api"), "Confidential Draft 2027").unwrap();
        assert_eq!(out, "CONFIDENTIAL DRAFT 2027");

        let hex = hex_encode(&bytes);
        let json_meta = execute_plugin_command("plugin.inspect_api", &json!({"hex": hex, "name": "StampFilter.api"})).unwrap();
        assert_eq!(json_meta["pluginFormat"], "acrobat_api");
        assert_eq!(json_meta["registeredCommands"], json!(["AcroStampText"]));

        let json_filtered =
            execute_plugin_command("plugin.filter_text_api", &json!({"hex": hex, "name": "StampFilter.api", "text": "approved by pdfcraft"}))
                .unwrap();
        assert_eq!(json_filtered["text"], "APPROVED BY PDFCRAFT");
    }

    #[test]
    fn inspect_installed_acrobat_dc_api_plugin_if_present() {
        let candidates =
            [r"C:\Program Files\Adobe\Acrobat DC\Acrobat\plug_ins\Stamp.api", r"C:\Program Files\Adobe\Acrobat DC\Acrobat\plug_ins\Annots.api"];
        let Some(found) = candidates.iter().map(std::path::Path::new).find(|p| p.is_file()) else {
            return;
        };
        let summary = inspect_acrobat_api_plugin_path(found).unwrap();
        assert_eq!(summary.plugin_format, PluginFormat::AcrobatApi);
        assert_eq!(summary.arch, GuestArch::X86_64);
        assert_eq!(summary.guest_os, GuestOs::Windows);
        assert!(!summary.entrypoint_symbol.is_empty());
    }
}
