//! Microsoft Excel `.xll` C/C++ Add-in DLL inspection and worksheet UDF host (`xll.inspect`,
//! `xll.call`) backed by [`crate::native_vm::DocCadDllHost`].

use gridcraft_core::{CellRef, Value};
use gridcraft_model::Cell;
use serde_json::{Value as Json, json};

use super::{CommandSpec, always, bad, cell_param_on, cmd, edit, split_sheet, str_param, target_sheet};
use crate::native_vm::{DocCadDllHost, Limits};
use crate::{EngineError, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "xll.inspect",
            "Inspect Excel XLL Add-in",
            ["Formulas", "Add-ins"],
            None,
            "{path?: \".xll file\" | hex?: \"hex bytes\" | base64?: \"base64\", name?, instructionBudget?} → {pluginFormat, binaryFormat, arch, guestOs, entrypointSymbol, registeredCommands, exportedFunctions}",
            always,
            inspect
        ),
        cmd!(
            "xll.call",
            "Call Excel XLL Function",
            ["Formulas", "Add-ins"],
            None,
            "{path?: \".xll file\" | hex?: \"hex bytes\" | base64?: \"base64\", name?, function: \"UDF_NAME\", args?: [number | cellRef], cell?: \"B2\", sheet?, instructionBudget?} → {function, args, result, cell?}",
            always,
            call
        ),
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

fn parse_limits(cmd: &str, p: &Json) -> Result<Limits> {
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

fn load_xll_host(cmd: &str, p: &Json) -> Result<DocCadDllHost> {
    let limits = parse_limits(cmd, p)?;
    if let Some(hex) = str_param(p, "hex") {
        let bytes = decode_hex_bytes(cmd, hex)?;
        let hint = str_param(p, "name").unwrap_or("addin.xll");
        return DocCadDllHost::from_bytes(bytes, Some(hint), limits).map_err(|e| EngineError::Other(e.to_string()));
    }
    if let Some(b64) = str_param(p, "base64").or_else(|| str_param(p, "data")) {
        let bytes = crate::io::base64_decode(b64).ok_or_else(|| bad(cmd, "invalid base64 in `base64`"))?;
        if bytes.len() > limits.max_binary_bytes {
            return Err(bad(cmd, format!("binary exceeds the {}-byte limit", limits.max_binary_bytes)));
        }
        let hint = str_param(p, "name").unwrap_or("addin.xll");
        return DocCadDllHost::from_bytes(bytes, Some(hint), limits).map_err(|e| EngineError::Other(e.to_string()));
    }
    let path = str_param(p, "path").filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(cmd, "`path` or `hex` (or `base64`) is required"))?;
    let ext_ok = std::path::Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("xll"));
    if !ext_ok {
        return Err(bad(cmd, format!("{path}: expected an Excel `.xll` add-in binary")));
    }
    let bytes = crate::io::read_file(path)?;
    if bytes.len() > limits.max_binary_bytes {
        return Err(bad(cmd, format!("{path}: exceeds the {}-byte limit", limits.max_binary_bytes)));
    }
    DocCadDllHost::from_bytes(bytes, Some(path), limits).map_err(|e| EngineError::Other(e.to_string()))
}

fn resolve_f64_args(s: &Session, p: &Json) -> Result<Vec<f64>> {
    let Some(raw_args) = p.get("args") else {
        return Ok(Vec::new());
    };
    if raw_args.is_null() {
        return Ok(Vec::new());
    }
    let arr = raw_args.as_array().ok_or_else(|| bad("xll.call", "`args` must be an array of numbers"))?;
    if arr.len() > 16 {
        return Err(bad("xll.call", "`args` supports at most 16 arguments"));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(n) = item.as_f64().filter(|x| x.is_finite()) {
            out.push(n);
            continue;
        }
        if let Some(text) = item.as_str() {
            let trimmed = text.trim();
            if let Ok(n) = trimmed.parse::<f64>()
                && n.is_finite()
            {
                out.push(n);
                continue;
            }
            let d = s.doc()?;
            let (sh_prefix, body) = split_sheet(trimmed);
            let sheet_idx = match sh_prefix {
                Some(sh_name) => d.wb.sheet_index(&sh_name).ok_or_else(|| bad("xll.call", format!("no sheet named `{sh_name}`")))?,
                None => target_sheet(s, p)?,
            };
            let cell_ref =
                CellRef::parse(body).ok_or_else(|| bad("xll.call", format!("argument `{text}` is neither a finite number nor a cell reference")))?;
            let cell_val = d.wb.sheet(sheet_idx).map(|sh| sh.value(cell_ref)).unwrap_or_default();
            match cell_val {
                Value::Number(n) if n.is_finite() => out.push(n),
                Value::Empty => out.push(0.0),
                other => {
                    return Err(bad("xll.call", format!("cell `{}` does not hold a number ({})", cell_ref.a1(), other.display())));
                }
            }
            continue;
        }
        return Err(bad("xll.call", format!("argument `{item}` must be a finite number")));
    }
    Ok(out)
}

fn inspect(_s: &mut Session, p: &Json) -> Result<Json> {
    let host = load_xll_host("xll.inspect", p)?;
    serde_json::to_value(host.summary()).map_err(|e| EngineError::Other(e.to_string()))
}

fn call(s: &mut Session, p: &Json) -> Result<Json> {
    let func_name = str_param(p, "function")
        .or_else(|| str_param(p, "fn"))
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or_else(|| bad("xll.call", "`function` is required"))?;
    let args = resolve_f64_args(s, p)?;
    let host = load_xll_host("xll.call", p)?;
    let result = host.call_xll_f64(func_name, &args).map_err(|e| EngineError::Other(e.to_string()))?;
    if !result.is_finite() {
        return Err(EngineError::Other(format!("XLL function `{func_name}` returned a non-finite value")));
    }

    if p.get("cell").is_some_and(|v| !v.is_null()) {
        let sheet = target_sheet(s, p)?;
        let Some(at) = cell_param_on(s, p, "cell", sheet)? else {
            return Err(bad("xll.call", "missing target `cell`"));
        };
        let is_table_header =
            s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.tables.iter().any(|t| t.header_row && t.range.start.row == at.row && t.range.contains(at)));
        if is_table_header {
            return Err(EngineError::Other(format!("{} is a table header; numeric XLL output cannot overwrite a table header", at.a1())));
        }
        edit(s, |cx| {
            let style = cx.wb.sheet(sheet).map(|sh| sh.style_id(at)).unwrap_or_default();
            let sh = cx.sheet_mut(sheet)?;
            sh.set_cell(at, Cell { value: Value::number(result), formula: None, style, py: None });
            crate::cmd::data::grow_autofilter(sh, at);
            cx.touch(sheet, at);
            Ok(())
        })?;
        return Ok(json!({
            "function": func_name,
            "args": args,
            "result": result,
            "cell": at.a1(),
        }));
    }

    Ok(json!({
        "function": func_name,
        "args": args,
        "result": result,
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

    /// Builds a minimal valid 64-bit x86_64 PE32+ `.xll` DLL exporting:
    /// - `WEIGHTED_SUM(double a, double b, double w) -> a * w + b`
    /// - `xlAutoOpen` (registers `"WEIGHTED_SUM"` via host callback `[rcx]` or returns 1)
    fn build_synthetic_xll_pe64() -> Vec<u8> {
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
        pe[pe_off + 22..pe_off + 24].copy_from_slice(&0x2022u16.to_le_bytes());

        // Optional header PE32+ at 0x58
        let opt = pe_off + 24;
        pe[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
        pe[opt + 24..opt + 32].copy_from_slice(&image_base.to_le_bytes());
        pe[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[opt + 36..opt + 40].copy_from_slice(&0x200u32.to_le_bytes());
        pe[opt + 56..opt + 60].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[opt + 60..opt + 64].copy_from_slice(&0x200u32.to_le_bytes());
        pe[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());

        // Export directory at RVA 0x1800, size 0x100
        let dd = opt + 112;
        pe[dd..dd + 4].copy_from_slice(&0x1800u32.to_le_bytes());
        pe[dd + 4..dd + 8].copy_from_slice(&0x100u32.to_le_bytes());

        // `.text` section at opt + 240: RVA 0x1000, raw_off 0x200, size 0x1000
        let sec = opt + 240;
        pe[sec..sec + 5].copy_from_slice(b".text");
        pe[sec + 8..sec + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[sec + 16..sec + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());

        let rva_off = |rva: usize| -> usize { 0x200 + (rva - 0x1000) };

        // `xlAutoOpen` at RVA 0x1000: mov eax, 1; ret
        pe[rva_off(0x1000)..rva_off(0x1000) + 6].copy_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);

        // `WEIGHTED_SUM(double a = xmm0, double b = xmm1, double w = xmm2)` at RVA 0x1040:
        // mulsd xmm0, xmm2 (F2 0F 59 C2)
        // addsd xmm0, xmm1 (F2 0F 58 C1)
        // ret              (C3)
        pe[rva_off(0x1040)..rva_off(0x1040) + 9].copy_from_slice(&[0xF2, 0x0F, 0x59, 0xC2, 0xF2, 0x0F, 0x58, 0xC1, 0xC3]);

        // Export directory at RVA 0x1800 with 2 sorted exports: `WEIGHTED_SUM` (ord 0), `xlAutoOpen` (ord 1)
        let eo = rva_off(0x1800);
        pe[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes()); // Base = 1
        pe[eo + 20..eo + 24].copy_from_slice(&2u32.to_le_bytes()); // NumberOfFunctions = 2
        pe[eo + 24..eo + 28].copy_from_slice(&2u32.to_le_bytes()); // NumberOfNames = 2
        pe[eo + 28..eo + 32].copy_from_slice(&0x1830u32.to_le_bytes()); // AddressOfFunctions
        pe[eo + 32..eo + 36].copy_from_slice(&0x1838u32.to_le_bytes()); // AddressOfNames
        pe[eo + 36..eo + 40].copy_from_slice(&0x1840u32.to_le_bytes()); // AddressOfNameOrdinals

        // Functions: [0] = 0x1040 (WEIGHTED_SUM), [1] = 0x1000 (xlAutoOpen)
        pe[rva_off(0x1830)..rva_off(0x1830) + 4].copy_from_slice(&0x1040u32.to_le_bytes());
        pe[rva_off(0x1834)..rva_off(0x1834) + 4].copy_from_slice(&0x1000u32.to_le_bytes());

        // Names: [0] = 0x1850 ("WEIGHTED_SUM"), [1] = 0x1860 ("xlAutoOpen")
        pe[rva_off(0x1838)..rva_off(0x1838) + 4].copy_from_slice(&0x1850u32.to_le_bytes());
        pe[rva_off(0x183C)..rva_off(0x183C) + 4].copy_from_slice(&0x1860u32.to_le_bytes());

        // Ordinals: [0] = 0, [1] = 1
        pe[rva_off(0x1840)..rva_off(0x1840) + 2].copy_from_slice(&0u16.to_le_bytes());
        pe[rva_off(0x1842)..rva_off(0x1842) + 2].copy_from_slice(&1u16.to_le_bytes());

        pe[rva_off(0x1850)..rva_off(0x1850) + 13].copy_from_slice(b"WEIGHTED_SUM\0");
        pe[rva_off(0x1860)..rva_off(0x1860) + 11].copy_from_slice(b"xlAutoOpen\0");

        pe
    }

    #[test]
    fn xll_inspect_and_call_evaluate_udf_and_write_cell_with_undo_and_recalc() {
        let xll_bytes = build_synthetic_xll_pe64();
        let hex = to_hex(&xll_bytes);

        let mut s = Session::new();
        s.new_workbook();

        let info = s.execute("xll.inspect", json!({ "hex": hex })).expect("xll.inspect");
        assert_eq!(info["pluginFormat"], "excel_xll");
        assert_eq!(info["binaryFormat"], "pe64");
        assert_eq!(info["arch"], "x86_64");
        assert_eq!(info["entrypointSymbol"], "xlAutoOpen");
        assert_eq!(info["registeredCommands"], json!(["WEIGHTED_SUM"]));

        // Pure evaluation without target cell writes nothing and records no undo step
        let pure_res = s.execute("xll.call", json!({ "hex": hex, "function": "WEIGHTED_SUM", "args": [10.0, 7.5, 2.0] })).expect("pure xll.call");
        assert_eq!(pure_res["result"], 27.5);
        assert!(pure_res.get("cell").is_none());
        assert!(s.doc().expect("doc").undo.is_empty());

        // Populate A1 = 12.0, A2 = 5.0, C2 = "=B2*2", then evaluate XLL UDF into B2 with cell-ref + literal args
        s.execute("cell.set", json!({ "cell": "A1", "input": "12" })).expect("A1");
        s.execute("cell.set", json!({ "cell": "A2", "input": "5" })).expect("A2");
        s.execute("cell.set", json!({ "cell": "C2", "input": "=B2*2" })).expect("C2");

        let cell_res = s
            .execute("xll.call", json!({ "hex": hex, "function": "WEIGHTED_SUM", "args": ["A1", "A2", 3.0], "cell": "B2" }))
            .expect("xll.call into B2");
        assert_eq!(cell_res["result"], 41.0);
        assert_eq!(cell_res["cell"], "B2");

        let cell_val = |sess: &Session, a1: &str| sess.doc().expect("doc").wb.active().expect("sheet").value(CellRef::parse(a1).expect("ref"));
        assert_eq!(cell_val(&s, "B2"), Value::number(41.0));
        assert_eq!(cell_val(&s, "C2"), Value::number(82.0));

        // Undo & Redo round-trip cleanly
        s.execute("edit.undo", json!({})).expect("undo xll.call");
        assert_eq!(cell_val(&s, "B2"), Value::Empty);
        assert_eq!(cell_val(&s, "C2"), Value::number(0.0));

        s.execute("edit.redo", json!({})).expect("redo xll.call");
        assert_eq!(cell_val(&s, "B2"), Value::number(41.0));
        assert_eq!(cell_val(&s, "C2"), Value::number(82.0));

        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = std::env::temp_dir().join(format!("gridcraft_xll_test_{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("temp dir");
            let xll_path = dir.join("quant_udf.xll");
            std::fs::write(&xll_path, &xll_bytes).expect("write .xll");
            let path_str = xll_path.to_string_lossy().into_owned();

            let file_res =
                s.execute("xll.call", json!({ "path": path_str, "function": "WEIGHTED_SUM", "args": [4.0, 1.5, 2.5] })).expect("xll.call path");
            assert_eq!(file_res["result"], 11.5);
            let _ = std::fs::remove_dir_all(&dir);
        }

        // Error handling
        assert!(s.execute("xll.call", json!({ "hex": hex, "function": "MISSING_UDF", "args": [1.0] })).is_err());
        assert!(s.execute("xll.inspect", json!({ "hex": "001122" })).is_err());
    }
}
