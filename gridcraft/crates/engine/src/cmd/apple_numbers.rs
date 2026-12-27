//! Apple Numbers 16 clean-room workflows for GridCraft:
//! - `numbers.importBundle` & `numbers.exportBundle`: Multi-sheet Apple Numbers 16 `.numbers`
//!   (PKZIP + Snappy `.iwa` + Protobuf) bundle round-trip with automatic numeric/text cell typing.
//! - `numbers.summarizeCategories`: Apple Numbers 16 **Smart Categories** engine — groups rows by a
//!   key column and computes live `Subtotal`, `Average`, `Count`, `Min`, and `Max` category rollups
//!   (with optional `"Smart Categories"` summary sheet materialization).

use craft_apple_formats::{
    IWorkAppKind, IWorkDocument, NumbersSheet, base64_decode, base64_encode, encode_iwork_bundle,
    parse_iwork_bundle,
};
use gridcraft_core::CellRef;
use serde_json::{Value as Json, json};

use super::{CommandSpec, Result, Session, always, bad, bool_param, cmd, has_doc, str_param};

const MAX_NUMBERS_BYTES: usize = 128 * 1024 * 1024;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            noundo "numbers.importBundle",
            "Import Apple Numbers Spreadsheet (.numbers)…",
            ["File", "Import"],
            None,
            "{path?: string, base64?: string, data?: string} → {title, version, sheetCount, rowsImported, iwaArchiveCount}",
            always,
            import_numbers_bundle
        ),
        cmd!(
            query "numbers.exportBundle",
            "Export Apple Numbers Spreadsheet (.numbers)…",
            ["File", "Export"],
            None,
            "{outPath?: string, title?: string} → {title, version, sheetCount, byteLen, base64}",
            has_doc,
            export_numbers_bundle
        ),
        cmd!(
            "numbers.summarizeCategories",
            "Numbers Smart Categories",
            ["Data", "Outline"],
            None,
            "{categoryColumn?: \"A\", valueColumn?: \"B\", header?: bool, writeSummarySheet?: bool} → {categoryCount, totalRows, grandSubtotal, categories: [{category, count, subtotal, average, min, max}]}",
            has_doc,
            summarize_categories
        ),
    ]
}

fn col_letter_to_index(col: &str) -> Option<u32> {
    let trimmed = col.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(n) = trimmed.parse::<u32>() {
        return Some(n);
    }
    let mut acc = 0u32;
    for b in trimmed.bytes() {
        let upper = b.to_ascii_uppercase();
        if !upper.is_ascii_uppercase() {
            return None;
        }
        acc = acc.checked_mul(26)?.checked_add(u32::from(upper - b'A' + 1))?;
    }
    acc.checked_sub(1)
}

fn cell_str_to_json(cell: &str) -> Json {
    let trimmed = cell.trim();
    if trimmed.is_empty() {
        return Json::Null;
    }
    if let Ok(num) = trimmed.parse::<f64>()
        && num.is_finite()
    {
        return json!(num);
    }
    if trimmed.eq_ignore_ascii_case("true") {
        return Json::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return Json::Bool(false);
    }
    Json::String(cell.to_string())
}

fn import_numbers_bundle(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "numbers.importBundle";
    let raw = if let Some(b64) = str_param(p, "base64")
        .or_else(|| str_param(p, "data"))
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let decoded = base64_decode(b64);
        if decoded.is_empty() {
            return Err(bad(CMD, "invalid or empty base64 in `base64`/`data`"));
        }
        decoded
    } else if let Some(path) = str_param(p, "path").map(str::trim).filter(|v| !v.is_empty()) {
        crate::io::read_file(path)?
    } else {
        return Err(bad(CMD, "provide `path`, `base64`, or `data` for Apple Numbers `.numbers` bundle"));
    };
    if raw.len() > MAX_NUMBERS_BYTES {
        return Err(bad(CMD, "`.numbers` bundle exceeds 128 MiB limit"));
    }

    let parsed = parse_iwork_bundle(&raw, Some(IWorkAppKind::Numbers)).map_err(|e| bad(CMD, e))?;
    if s.active().is_none() {
        s.new_workbook();
    }

    let sheets_src = if parsed.sheets.is_empty() {
        let fallback_rows: Vec<Vec<String>> = parsed
            .extracted_paragraphs
            .iter()
            .map(|line| line.split('\t').map(str::to_string).collect())
            .collect();
        vec![NumbersSheet {
            name: "Table 1".into(),
            tab_color_hex: None,
            rows: fallback_rows,
        }]
    } else {
        parsed.sheets.clone()
    };

    let mut rows_imported = 0usize;
    for (idx, ns) in sheets_src.iter().enumerate() {
        let sheet_name = if ns.name.trim().is_empty() {
            format!("Sheet{}", idx + 1)
        } else {
            ns.name.trim().to_string()
        };
        if idx == 0 {
            let _ = s.execute("sheet.rename", json!({ "name": sheet_name }));
        } else {
            let _ = s.execute("home.insertSheet", json!({ "name": sheet_name }));
        }
        if !ns.rows.is_empty() {
            let values_matrix: Vec<Vec<Json>> = ns
                .rows
                .iter()
                .map(|r| r.iter().map(|c| cell_str_to_json(c)).collect())
                .collect();
            rows_imported += values_matrix.len();
            s.execute("range.setValues", json!({ "range": "A1", "values": values_matrix }))?;
        }
    }

    Ok(json!({
        "title": parsed.title,
        "version": parsed.version,
        "sheetCount": sheets_src.len(),
        "rowsImported": rows_imported,
        "iwaArchiveCount": parsed.iwa_archive_count,
    }))
}

fn export_numbers_bundle(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "numbers.exportBundle";
    let d = s.doc()?;
    let title = str_param(p, "title")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| d.display_title().to_string());

    let mut sheets_out = Vec::with_capacity(d.wb.sheets.len());
    let mut extracted = vec![title.clone()];
    for sh in &d.wb.sheets {
        let mut max_r = 0u32;
        let mut max_c = 0u32;
        let mut has_cells = false;
        for (cref, _) in sh.cells.iter() {
            has_cells = true;
            max_r = max_r.max(cref.row);
            max_c = max_c.max(cref.col);
        }
        let mut rows = Vec::new();
        if has_cells {
            let cap_r = max_r.min(4095);
            let cap_c = max_c.min(255);
            for r in 0..=cap_r {
                let mut row_vals = Vec::with_capacity((cap_c + 1) as usize);
                for c in 0..=cap_c {
                    let txt = sh.value(CellRef::new(r, c)).display();
                    row_vals.push(txt);
                }
                extracted.push(row_vals.join("\t"));
                rows.push(row_vals);
            }
        }
        sheets_out.push(NumbersSheet {
            name: sh.name.clone(),
            tab_color_hex: None,
            rows,
        });
    }

    let iwork = IWorkDocument {
        kind: IWorkAppKind::Numbers,
        title: title.clone(),
        version: "16.0".into(),
        iwa_archive_count: sheets_out.len().saturating_add(1),
        extracted_paragraphs: extracted,
        slides: Vec::new(),
        sheets: sheets_out,
        has_preview_jpg: false,
    };
    let archive = encode_iwork_bundle(&iwork).map_err(|e| bad(CMD, e))?;
    if let Some(out_path) = str_param(p, "outPath").map(str::trim).filter(|v| !v.is_empty()) {
        std::fs::write(out_path, &archive).map_err(|e| bad(CMD, format!("{out_path}: {e}")))?;
    }

    Ok(json!({
        "title": title,
        "version": "16.0",
        "sheetCount": iwork.sheets.len(),
        "byteLen": archive.len(),
        "base64": base64_encode(&archive),
    }))
}

fn summarize_categories(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "numbers.summarizeCategories";
    let cat_col = col_letter_to_index(str_param(p, "categoryColumn").unwrap_or("A"))
        .ok_or_else(|| bad(CMD, "invalid `categoryColumn`"))?;
    let val_col = col_letter_to_index(str_param(p, "valueColumn").unwrap_or("B"))
        .ok_or_else(|| bad(CMD, "invalid `valueColumn`"))?;
    let has_header = bool_param(p, "header").unwrap_or(true);
    let write_sheet = bool_param(p, "writeSummarySheet").unwrap_or(false);

    #[derive(Default)]
    struct Bucket {
        count: usize,
        sum: f64,
        min: f64,
        max: f64,
    }

    let mut order: Vec<String> = Vec::new();
    let mut map: std::collections::HashMap<String, Bucket> = std::collections::HashMap::new();
    let mut total_rows = 0usize;
    let mut grand_subtotal = 0.0_f64;

    {
        let d = s.doc()?;
        let sh = d.wb.active().ok_or_else(|| bad(CMD, "no active sheet"))?;
        let max_r = sh.cells.iter().map(|(c, _)| c.row).max().unwrap_or(0);
        let start_r = u32::from(has_header);
        for r in start_r..=max_r {
            let cat = sh.value(CellRef::new(r, cat_col)).display().trim().to_string();
            if cat.is_empty() {
                continue;
            }
            let val_txt = sh.value(CellRef::new(r, val_col)).display();
            let num = val_txt.trim().parse::<f64>().unwrap_or(0.0);
            total_rows += 1;
            grand_subtotal += num;
            if let Some(b) = map.get_mut(&cat) {
                b.count += 1;
                b.sum += num;
                b.min = b.min.min(num);
                b.max = b.max.max(num);
            } else {
                order.push(cat.clone());
                map.insert(cat, Bucket { count: 1, sum: num, min: num, max: num });
            }
        }
    }

    let mut categories_json = Vec::with_capacity(order.len());
    let mut summary_rows: Vec<Vec<Json>> = vec![vec![
        json!("Category"),
        json!("Count"),
        json!("Subtotal"),
        json!("Average"),
        json!("Min"),
        json!("Max"),
    ]];

    for cat in &order {
        if let Some(b) = map.get(cat) {
            let avg = if b.count > 0 { b.sum / (b.count as f64) } else { 0.0 };
            categories_json.push(json!({
                "category": cat,
                "count": b.count,
                "subtotal": b.sum,
                "average": avg,
                "min": b.min,
                "max": b.max,
            }));
            summary_rows.push(vec![
                json!(cat),
                json!(b.count as f64),
                json!(b.sum),
                json!(avg),
                json!(b.min),
                json!(b.max),
            ]);
        }
    }

    if write_sheet {
        let _ = s.execute("home.insertSheet", json!({ "name": "Smart Categories" }))?;
        s.execute("range.setValues", json!({ "range": "A1", "values": summary_rows }))?;
    }

    Ok(json!({
        "categoryCount": categories_json.len(),
        "totalRows": total_rows,
        "grandSubtotal": grand_subtotal,
        "summarySheetCreated": write_sheet,
        "categories": categories_json,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_numbers16_bundle_roundtrip_and_smart_categories_work() {
        let mut s = Session::new();
        let seed = IWorkDocument {
            kind: IWorkAppKind::Numbers,
            title: "Creator Studio Revenue".into(),
            version: "16.0".into(),
            iwa_archive_count: 2,
            extracted_paragraphs: Vec::new(),
            slides: Vec::new(),
            sheets: vec![NumbersSheet {
                name: "Q4 Ledger".into(),
                tab_color_hex: Some("#34C759".into()),
                rows: vec![
                    vec!["Department".into(), "Amount".into()],
                    vec!["Video".into(), "1200".into()],
                    vec!["Audio".into(), "850".into()],
                    vec!["Video".into(), "1800".into()],
                    vec!["Audio".into(), "650".into()],
                ],
            }],
            has_preview_jpg: false,
        };
        let bytes = encode_iwork_bundle(&seed).expect("encode .numbers");

        // 1. Import `.numbers` bundle
        let imp = s
            .execute("numbers.importBundle", json!({ "base64": base64_encode(&bytes) }))
            .expect("numbers.importBundle");
        assert_eq!(imp["sheetCount"], 1);
        assert_eq!(imp["rowsImported"], 5);

        // 2. Run Numbers 16 Smart Categories (`Video` subtotal = 3000, `Audio` subtotal = 1500)
        let cats = s
            .execute(
                "numbers.summarizeCategories",
                json!({
                    "categoryColumn": "A",
                    "valueColumn": "B",
                    "header": true,
                    "writeSummarySheet": true
                }),
            )
            .expect("numbers.summarizeCategories");
        assert_eq!(cats["categoryCount"], 2);
        assert_eq!(cats["totalRows"], 4);
        assert_eq!(cats["grandSubtotal"], 4500.0);
        assert_eq!(cats["categories"][0]["category"], "Video");
        assert_eq!(cats["categories"][0]["subtotal"], 3000.0);
        assert_eq!(cats["categories"][0]["average"], 1500.0);
        assert_eq!(cats["categories"][1]["category"], "Audio");
        assert_eq!(cats["categories"][1]["subtotal"], 1500.0);

        // 3. Export back to `.numbers` bundle (now 2 sheets including `"Smart Categories"`)
        let exp = s
            .execute("numbers.exportBundle", json!({ "title": "Exported Numbers 16" }))
            .expect("numbers.exportBundle");
        assert_eq!(exp["sheetCount"], 2);
        assert!(exp["byteLen"].as_u64().unwrap() > 140);
    }
}
