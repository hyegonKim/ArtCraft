//! AutoCAD ObjectARX (`.arx` / `.crx` / `.dbx`) C++ binary DLL plug-in inspection and execution
//! (`arx.inspect`, `arx.exec`) backed by [`crate::native_vm::DocCadDllHost`].

use serde_json::{Value, json};

use super::{CommandSpec, always, bad, str_param};
use crate::native_vm::{DocCadDllHost, Limits};
use crate::{EngineError, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("arx.inspect", "Inspect ObjectARX Plug-in", run_inspect)
            .menu(&["Tools", "Inspect ObjectARX Plug-in"])
            .params("{path?: \".arx/.crx file\" | hex?: \"hex bytes\" | data?: \"base64\", name?, instructionBudget?} → {pluginFormat, binaryFormat, arch, guestOs, entrypointSymbol, registeredCommands, exportedFunctions}")
            .enabled(always)
            .noundo(),
        CommandSpec::new("arx.exec", "Execute ObjectARX Command", run_exec)
            .menu(&["Tools", "Run ObjectARX Command"])
            .params("{path?: \".arx/.crx file\" | hex?: \"hex bytes\" | data?: \"base64\", name?, command: \"MYCMD\", instructionBudget?} → {command, status, output, registeredCommands}")
            .enabled(always)
            .noundo(),
    ]
}

fn decode_hex_bytes(cmd: &str, raw: &str) -> Result<Vec<u8>> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")).unwrap_or(trimmed);
    let mut clean = Vec::with_capacity(hex.len());
    for b in hex.bytes() {
        if !b.is_ascii_whitespace() && b != b'_' {
            clean.push(b);
        }
    }
    if !clean.len().is_multiple_of(2) {
        return Err(bad(cmd, "`hex` must have an even number of hexadecimal digits"));
    }
    let max_bytes = Limits::default().max_binary_bytes;
    if clean.len() / 2 > max_bytes {
        return Err(bad(cmd, format!("`hex` binary exceeds the {max_bytes}-byte limit")));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for &[b0, b1] in clean.as_chunks::<2>().0 {
        let nibble = |c: u8| -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            }
        };
        let (Some(hi), Some(lo)) = (nibble(b0), nibble(b1)) else {
            return Err(bad(cmd, "invalid hexadecimal digit in `hex`"));
        };
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn parse_limits(cmd: &str, p: &Value) -> Result<Limits> {
    let mut limits = Limits::default();
    if let Some(v) = p.get("instructionBudget")
        && !v.is_null()
    {
        let budget = v
            .as_u64()
            .filter(|&b| b > 0 && b <= limits.instruction_budget * 4)
            .ok_or_else(|| bad(cmd, "`instructionBudget` must be a positive integer within host bounds"))?;
        limits.instruction_budget = budget;
    }
    Ok(limits)
}

fn load_arx_host(cmd: &str, p: &Value) -> Result<DocCadDllHost> {
    let limits = parse_limits(cmd, p)?;
    if let Some(hex) = str_param(p, "hex") {
        let bytes = decode_hex_bytes(cmd, hex)?;
        let hint = str_param(p, "name").unwrap_or("plugin.arx");
        return DocCadDllHost::from_bytes(bytes, Some(hint), limits).map_err(|e| EngineError::Other(e.to_string()));
    }
    if let Some(data) = str_param(p, "data").or_else(|| str_param(p, "base64")) {
        let bytes = super::file::base64_decode(data).ok_or_else(|| bad(cmd, "invalid base64 in `data`"))?;
        let hint = str_param(p, "name").unwrap_or("plugin.arx");
        return DocCadDllHost::from_bytes(bytes, Some(hint), limits).map_err(|e| EngineError::Other(e.to_string()));
    }
    let path = str_param(p, "path").filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(cmd, "`path` or `hex` (or `data` base64) is required"))?;

    #[cfg(not(target_arch = "wasm32"))]
    {
        let ext_ok = std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "arx" | "crx" | "dbx"));
        if !ext_ok {
            return Err(bad(cmd, format!("{path}: expected an ObjectARX `.arx`, `.crx`, or `.dbx` binary")));
        }
        let bytes =
            crate::capped_read::read_capped(std::path::Path::new(path), limits.max_binary_bytes).map_err(|e| bad(cmd, format!("{path}: {e}")))?;
        DocCadDllHost::from_bytes(bytes, Some(path), limits).map_err(|e| EngineError::Other(e.to_string()))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err(bad(cmd, "filesystem `path` is unavailable on wasm32; pass `hex` or `data` bytes instead"))
    }
}

fn run_inspect(_s: &mut Session, p: &Value) -> Result<Value> {
    let host = load_arx_host("arx.inspect", p)?;
    serde_json::to_value(host.summary()).map_err(|e| EngineError::Other(e.to_string()))
}

fn run_exec(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd_name = str_param(p, "command")
        .or_else(|| str_param(p, "cmd"))
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| bad("arx.exec", "`command` is required"))?;
    let host = load_arx_host("arx.exec", p)?;
    let (status, output) = host.exec_arx_command(cmd_name).map_err(|e| EngineError::Other(e.to_string()))?;
    if !output.is_empty() {
        s.echo(output.clone());
    }
    Ok(json!({
        "command": cmd_name,
        "status": status,
        "output": output,
        "registeredCommands": host.summary().registered_commands,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_hex(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
        }
        s
    }

    /// Builds a minimal valid 64-bit x86_64 PE32+ `.arx` DLL exporting `acrxEntryPoint` that:
    /// 1. On `kInitAppMsg` (`rcx == 1`), calls the host command-stack callback at `[rdx + 8]` to
    ///    register command `"ARXBOX"` pointing to `cmd_rva`.
    /// 2. When `"ARXBOX"` executes (`rcx = out_buf`, `rdx = cap`), writes `"ARXBOX:OK\0"` to
    ///    `out_buf` and returns status `0`.
    fn build_synthetic_arx_pe64() -> Vec<u8> {
        let mut pe = vec![0u8; 0x1200];
        let image_base: u64 = 0x0000_0001_8000_0000;

        // DOS header
        pe[0..2].copy_from_slice(b"MZ");
        pe[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());

        // PE signature + COFF header at 0x40
        let pe_off = 0x40usize;
        pe[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
        pe[pe_off + 4..pe_off + 6].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        pe[pe_off + 6..pe_off + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        pe[pe_off + 20..pe_off + 22].copy_from_slice(&240u16.to_le_bytes()); // SizeOfOptionalHeader
        pe[pe_off + 22..pe_off + 24].copy_from_slice(&0x2022u16.to_le_bytes()); // EXECUTABLE | LARGE_ADDRESS | DLL

        // Optional header PE32+ at 0x58
        let opt = pe_off + 24;
        pe[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes()); // PE32+
        pe[opt + 24..opt + 32].copy_from_slice(&image_base.to_le_bytes());
        pe[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes()); // SectionAlignment
        pe[opt + 36..opt + 40].copy_from_slice(&0x200u32.to_le_bytes()); // FileAlignment
        pe[opt + 56..opt + 60].copy_from_slice(&0x2000u32.to_le_bytes()); // SizeOfImage
        pe[opt + 60..opt + 64].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfHeaders
        pe[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes

        // Export directory at RVA 0x1800, size 0x100
        let dd = opt + 112;
        pe[dd..dd + 4].copy_from_slice(&0x1800u32.to_le_bytes());
        pe[dd + 4..dd + 8].copy_from_slice(&0x100u32.to_le_bytes());

        // Section header `.text` at opt + 240 = 0x148: RVA 0x1000, raw_off 0x200, size 0x1000
        let sec = opt + 240;
        pe[sec..sec + 5].copy_from_slice(b".text");
        pe[sec + 8..sec + 12].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualSize
        pe[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualAddress
        pe[sec + 16..sec + 20].copy_from_slice(&0x1000u32.to_le_bytes()); // SizeOfRawData
        pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes()); // PointerToRawData

        let rva_off = |rva: usize| -> usize { 0x200 + (rva - 0x1000) };

        // String `"ARXBOX\0"` at RVA 0x1200
        let cmd_str_va = image_base + 0x1200;
        pe[rva_off(0x1200)..rva_off(0x1200) + 7].copy_from_slice(b"ARXBOX\0");

        // Command implementation at RVA 0x1100:
        // Writes "ARXBOX:OK\0" to [rcx] and returns eax = 0.
        let cmd_fn_va = image_base + 0x1100;
        let msg8 = u64::from_le_bytes(*b"ARXBOX:O");
        let mut cmd_code = Vec::new();
        // mov rax, imm64 ("ARXBOX:O"); mov [rcx], rax
        cmd_code.extend_from_slice(&[0x48, 0xB8]);
        cmd_code.extend_from_slice(&msg8.to_le_bytes());
        cmd_code.extend_from_slice(&[0x48, 0x89, 0x01]);
        // mov word ptr [rcx + 8], 0x004B ('K', '\0')
        cmd_code.extend_from_slice(&[0x66, 0xC7, 0x41, 0x08, b'K', 0x00]);
        // xor eax, eax; ret
        cmd_code.extend_from_slice(&[0x31, 0xC0, 0xC3]);
        pe[rva_off(0x1100)..rva_off(0x1100) + cmd_code.len()].copy_from_slice(&cmd_code);

        // `acrxEntryPoint(msg = rcx, pkt = rdx)` at RVA 0x1000:
        // Calls C++ vtable `AcEdCommandStack::addCommand(this=pkt, group=0, global="ARXBOX", local="ARXBOX", flags=0, fnPtr=cmd_fn_va)`:
        //   sub rsp, 0x38
        //   mov rcx, rdx                  ; this = pkt
        //   xor edx, edx                  ; group = 0
        //   mov r8, cmd_str_va            ; globalName = "ARXBOX"
        //   mov r9, cmd_str_va            ; localName = "ARXBOX"
        //   mov qword ptr [rsp+0x20], 0   ; flags = 0 (arg 4)
        //   mov rax, cmd_fn_va
        //   mov [rsp+0x28], rax           ; fnPtr (arg 5)
        //   mov rax, [rcx]                ; vtbl = *this
        //   mov rax, [rax]                ; vtbl[0] = addCommand
        //   call rax
        //   add rsp, 0x38
        let mut body = Vec::new();
        body.extend_from_slice(&[0x48, 0x83, 0xEC, 0x38]); // sub rsp, 0x38
        body.extend_from_slice(&[0x48, 0x89, 0xD1]); // mov rcx, rdx
        body.extend_from_slice(&[0x31, 0xD2]); // xor edx, edx
        body.extend_from_slice(&[0x49, 0xB8]); // mov r8, imm64
        body.extend_from_slice(&cmd_str_va.to_le_bytes());
        body.extend_from_slice(&[0x49, 0xB9]); // mov r9, imm64
        body.extend_from_slice(&cmd_str_va.to_le_bytes());
        body.extend_from_slice(&[0x48, 0xC7, 0x44, 0x24, 0x20, 0, 0, 0, 0]); // mov qword ptr [rsp+0x20], 0
        body.extend_from_slice(&[0x48, 0xB8]); // mov rax, cmd_fn_va
        body.extend_from_slice(&cmd_fn_va.to_le_bytes());
        body.extend_from_slice(&[0x48, 0x89, 0x44, 0x24, 0x28]); // mov [rsp+0x28], rax
        body.extend_from_slice(&[0x48, 0x8B, 0x01]); // mov rax, [rcx]
        body.extend_from_slice(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
        body.extend_from_slice(&[0xFF, 0xD0]); // call rax
        body.extend_from_slice(&[0x48, 0x83, 0xC4, 0x38]); // add rsp, 0x38

        let mut ep = Vec::new();
        ep.extend_from_slice(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
        ep.extend_from_slice(&[0x75, body.len() as u8]); // jne -> done
        ep.extend_from_slice(&body);
        // done:
        ep.extend_from_slice(&[0x31, 0xC0, 0xC3]); // xor eax, eax; ret
        pe[rva_off(0x1000)..rva_off(0x1000) + ep.len()].copy_from_slice(&ep);

        // Export directory at RVA 0x1800 exporting `acrxEntryPoint` -> RVA 0x1000
        let eo = rva_off(0x1800);
        pe[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes()); // Base = 1
        pe[eo + 20..eo + 24].copy_from_slice(&1u32.to_le_bytes()); // NumberOfFunctions = 1
        pe[eo + 24..eo + 28].copy_from_slice(&1u32.to_le_bytes()); // NumberOfNames = 1
        pe[eo + 28..eo + 32].copy_from_slice(&0x1830u32.to_le_bytes()); // AddressOfFunctions
        pe[eo + 32..eo + 36].copy_from_slice(&0x1834u32.to_le_bytes()); // AddressOfNames
        pe[eo + 36..eo + 40].copy_from_slice(&0x1838u32.to_le_bytes()); // AddressOfNameOrdinals

        pe[rva_off(0x1830)..rva_off(0x1830) + 4].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[rva_off(0x1834)..rva_off(0x1834) + 4].copy_from_slice(&0x1840u32.to_le_bytes());
        pe[rva_off(0x1838)..rva_off(0x1838) + 2].copy_from_slice(&0u16.to_le_bytes());
        pe[rva_off(0x1840)..rva_off(0x1840) + 15].copy_from_slice(b"acrxEntryPoint\0");

        pe
    }

    #[test]
    fn arx_inspect_and_exec_work_from_hex_and_native_path() {
        let arx_bytes = build_synthetic_arx_pe64();
        let hex = to_hex(&arx_bytes);
        let mut s = Session::new();

        let info = s.execute("arx.inspect", &json!({ "hex": hex })).expect("arx.inspect hex");
        assert_eq!(info["pluginFormat"], "auto_cad_arx");
        assert_eq!(info["binaryFormat"], "pe64");
        assert_eq!(info["arch"], "x86_64");
        assert_eq!(info["entrypointSymbol"], "acrxEntryPoint");
        assert_eq!(info["registeredCommands"], json!(["ARXBOX"]));

        let ran = s.execute("arx.exec", &json!({ "hex": hex, "command": "arxbox" })).expect("arx.exec hex");
        assert_eq!(ran["status"], 0);
        assert_eq!(ran["output"], "ARXBOX:OK");
        assert_eq!(ran["registeredCommands"], json!(["ARXBOX"]));
        assert!(s.log.iter().any(|l| l == "ARXBOX:OK"));

        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = crate::temp_dir::TempDir::new("arx_host_test");
            let path_str = dir.path_str("sample_tool.crx");
            std::fs::write(&path_str, &arx_bytes).expect("write .crx");

            let file_info = s.execute("arx.inspect", &json!({ "path": path_str })).expect("arx.inspect path");
            assert_eq!(file_info["registeredCommands"], json!(["ARXBOX"]));

            let file_ran = s.execute("arx.exec", &json!({ "path": path_str, "command": "ARXBOX" })).expect("arx.exec path");
            assert_eq!(file_ran["status"], 0);
            assert_eq!(file_ran["output"], "ARXBOX:OK");
        }

        // Unknown command and malformed inputs return clean errors without panicking
        assert!(s.execute("arx.exec", &json!({ "hex": hex, "command": "NO_SUCH_CMD" })).is_err());
        assert!(s.execute("arx.inspect", &json!({ "hex": "zz" })).is_err());
        assert!(s.execute("arx.inspect", &json!({ "hex": "deadbeef" })).is_err());
    }
}
