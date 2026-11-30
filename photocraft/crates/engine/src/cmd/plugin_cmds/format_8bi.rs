//! `plugin.inspect8bi`, `plugin.import8bi`, and `plugin.export8bi` commands for cross-platform
//! Photoshop `.8bi` C++ image format plug-ins.

use std::fmt::Write as _;

use photocraft_color::{ColorMode, PixelFormat, SampleType};
use photocraft_doc::{Document, Layer, LayerContent};
use photocraft_geom::{Rect, Size};
use photocraft_plugins::native_vm::{CompanionLibrary, ImageBuffer8bf, Limits as VmLimits, PixelDepth8bf};
use photocraft_raster::{Surface, from_rgba_into};
use serde_json::{Value, json};

use super::{bad, err};
use crate::{EngineError, Result, Session};

const MAX_8BI_BYTES: u64 = 64 << 20;

fn decode_hex(hex: &str, cmd: &str, field: &str) -> Result<Vec<u8>> {
    let trimmed = hex.trim();
    if !trimmed.len().is_multiple_of(2) {
        return Err(bad(cmd, format!("`{field}` must have an even number of hex digits")));
    }
    if (trimmed.len() / 2) as u64 > MAX_8BI_BYTES {
        return Err(bad(cmd, format!("`{field}` exceeds the 64 MiB limit")));
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    for pair in trimmed.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).map_err(|_| bad(cmd, format!("`{field}` contains invalid ASCII")))?;
        let b = u8::from_str_radix(s, 16).map_err(|_| bad(cmd, format!("`{field}` contains non-hex digits")))?;
        out.push(b);
    }
    Ok(out)
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn read_bounded_path(path: &str, cmd: &str, field: &str) -> Result<Vec<u8>> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(bad(cmd, format!("`{field}` must be a non-empty file path")));
    }
    crate::file_cmds::read_file_limited(trimmed, MAX_8BI_BYTES).map_err(|e| EngineError::Other(format!("{trimmed}: {e}")))
}

fn non_empty_str<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn parse_companions(p: &Value, cmd: &str) -> Result<Vec<CompanionLibrary>> {
    let Some(val) = p.get("companions") else {
        return Ok(Vec::new());
    };
    let arr = val.as_array().ok_or_else(|| bad(cmd, "`companions` must be an array of {name, hex} objects"))?;
    if arr.len() > photocraft_plugins::native_vm::linker::MAX_COMPANION_MODULES {
        return Err(bad(cmd, "too many companion libraries"));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let name = non_empty_str(item, "name").ok_or_else(|| bad(cmd, "companion entry is missing `name`"))?.to_string();
        let bytes = if let Some(hex) = item.get("hex").and_then(Value::as_str) {
            decode_hex(hex, cmd, "companions[].hex")?
        } else if let Some(cpath) = item.get("path").and_then(Value::as_str) {
            read_bounded_path(cpath, cmd, "companions[].path")?
        } else {
            return Err(bad(cmd, "companion entry needs `hex` or `path`"));
        };
        out.push(CompanionLibrary { name, bytes });
    }
    Ok(out)
}

fn load_plugin_for_inspect(p: &Value) -> Result<(Vec<u8>, Option<String>)> {
    const CMD: &str = "plugin.inspect8bi";
    let hint = non_empty_str(p, "name").or_else(|| non_empty_str(p, "filename")).map(str::to_owned);
    if let Some(v) = p.get("hex").or_else(|| p.get("pluginHex")) {
        let hex = v.as_str().ok_or_else(|| bad(CMD, "`hex` must be a hex string"))?;
        return Ok((decode_hex(hex, CMD, "hex")?, hint));
    }
    if let Some(v) = p.get("path").or_else(|| p.get("pluginPath")) {
        let path = v.as_str().ok_or_else(|| bad(CMD, "`path` must be a file path"))?;
        let bytes = read_bounded_path(path, CMD, "path")?;
        return Ok((bytes, hint.or_else(|| Some(path.trim().to_owned()))));
    }
    Err(bad(CMD, "give `path` (native) or `hex` (.8bi binary bytes)"))
}

pub(super) fn inspect_8bi(_s: &mut Session, p: &Value) -> Result<Value> {
    let (bytes, hint) = load_plugin_for_inspect(p)?;
    let desc = photocraft_plugins::inspect_8bi(&bytes, hint.as_deref()).map_err(err)?;
    serde_json::to_value(desc).map_err(|e| EngineError::Other(e.to_string()))
}

struct Import8biInputs {
    plugin_bytes: Vec<u8>,
    plugin_hint: Option<String>,
    image_bytes: Vec<u8>,
    label: String,
}

fn load_plugin_and_import_bytes(p: &Value) -> Result<Import8biInputs> {
    const CMD: &str = "plugin.import8bi";
    let plugin_name = non_empty_str(p, "pluginName").map(str::to_owned);
    let (plugin_bytes, plugin_hint, used_plain_hex) = if let Some(v) = p.get("pluginHex") {
        let s = v.as_str().ok_or_else(|| bad(CMD, "`pluginHex` must be a hex string"))?;
        (decode_hex(s, CMD, "pluginHex")?, plugin_name, false)
    } else if let Some(v) = p.get("pluginPath") {
        let path = v.as_str().ok_or_else(|| bad(CMD, "`pluginPath` must be a file path"))?;
        let bytes = read_bounded_path(path, CMD, "pluginPath")?;
        (bytes, plugin_name.or_else(|| Some(path.trim().to_owned())), false)
    } else if let Some(v) = p.get("hex") {
        let s = v.as_str().ok_or_else(|| bad(CMD, "`hex` must be a hex string"))?;
        (decode_hex(s, CMD, "hex")?, plugin_name, true)
    } else {
        return Err(bad(CMD, "give `pluginPath` (native) or `pluginHex` (.8bi binary bytes)"));
    };

    let custom_label = non_empty_str(p, "name").or_else(|| non_empty_str(p, "imageName")).map(str::to_owned);
    let (image_bytes, label) = if let Some(v) = p.get("imageHex").or_else(|| p.get("fileHex")) {
        let s = v.as_str().ok_or_else(|| bad(CMD, "`imageHex` must be a hex string"))?;
        (decode_hex(s, CMD, "imageHex")?, custom_label.unwrap_or_else(|| "Imported .8bi".into()))
    } else if let Some(v) = p.get("imagePath").or_else(|| (!used_plain_hex).then(|| p.get("path")).flatten()).or_else(|| p.get("path")) {
        let path = v.as_str().ok_or_else(|| bad(CMD, "`imagePath` must be a file path"))?;
        let bytes = read_bounded_path(path, CMD, "imagePath")?;
        let stem = crate::file_cmds::stem(path.trim());
        let fallback = if stem.is_empty() { "Imported .8bi".into() } else { stem };
        (bytes, custom_label.unwrap_or(fallback))
    } else {
        return Err(bad(CMD, "give `imagePath` (native) or `imageHex` (encoded image bytes)"));
    };

    Ok(Import8biInputs { plugin_bytes, plugin_hint, image_bytes, label })
}

fn surface_from_rgba(fmt: PixelFormat, width: u32, height: u32, rgba: &[f32]) -> Surface {
    let n = fmt.channels();
    let mut encoded = Vec::with_capacity((width as usize) * (height as usize) * n);
    let mut scratch = [0.0f32; 8];
    for px in rgba.as_chunks::<4>().0 {
        let written = from_rgba_into(&fmt, *px, &mut scratch);
        encoded.extend_from_slice(&scratch[..written]);
    }
    let mut surf = Surface::new(fmt);
    surf.write_region(Rect::new(0, 0, width as i32, height as i32), &encoded);
    surf.prune();
    surf
}

pub(super) fn import_8bi(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "plugin.import8bi";
    let mut as_layer = p.get("asLayer").and_then(Value::as_bool).unwrap_or(false);
    if let Some(target_val) = p.get("target") {
        match target_val.as_str() {
            Some("layer") => as_layer = true,
            Some("document") => as_layer = false,
            _ => return Err(bad(CMD, "`target` must be \"document\" or \"layer\"")),
        }
    }
    if as_layer && s.active().is_none() {
        return Err(EngineError::NoDocument);
    }

    let companions = parse_companions(p, CMD)?;
    let Import8biInputs { plugin_bytes, plugin_hint, image_bytes, label } = load_plugin_and_import_bytes(p)?;
    let decoded = photocraft_plugins::read_8bi_rgba_f32_with_companions(&plugin_bytes, companions, plugin_hint.as_deref(), &image_bytes, VmLimits::default())
        .map_err(err)?;

    let depth_bits = decoded.depth.bits();
    if as_layer {
        let mut created_id = photocraft_doc::LayerId(0);
        s.edit("Import .8bi", |doc, active| {
            if matches!(doc.mode, ColorMode::Bitmap | ColorMode::Indexed) {
                return Err(EngineError::Other(format!("cannot import an .8bi pixel layer into {:?} mode", doc.mode)));
            }
            let fmt = doc.pixel_format();
            let surf = surface_from_rgba(fmt, decoded.width, decoded.height, &decoded.rgba);
            let layer = Layer::new(label.clone(), LayerContent::Raster(surf));
            created_id = layer.id;
            doc.layers.push(layer);
            *active = Some(created_id);
            Ok(())
        })?;
        let doc_idx = s.active_index().unwrap_or(0);
        return Ok(json!({
            "document": doc_idx,
            "layer": created_id.0,
            "width": decoded.width,
            "height": decoded.height,
            "depth": depth_bits,
        }));
    }

    let sample = match decoded.depth {
        PixelDepth8bf::U8 => SampleType::U8,
        PixelDepth8bf::U16 => SampleType::U16,
        PixelDepth8bf::F32 => SampleType::F32,
    };
    let mut doc = Document::new(&label, Size::new(decoded.width, decoded.height), ColorMode::Rgb, sample);
    let fmt = PixelFormat { mode: ColorMode::Rgb, sample, alpha: true };
    let surf = surface_from_rgba(fmt, decoded.width, decoded.height, &decoded.rgba);
    let layer = Layer::new(label, LayerContent::Raster(surf));
    let layer_id = layer.id;
    doc.layers.push(layer);
    let doc_idx = s.add_document(doc, None);
    Ok(json!({
        "document": doc_idx,
        "layer": layer_id.0,
        "width": decoded.width,
        "height": decoded.height,
        "depth": depth_bits,
    }))
}

fn load_plugin_and_export_dest(p: &Value) -> Result<(Vec<u8>, Option<String>, Option<String>)> {
    const CMD: &str = "plugin.export8bi";
    let plugin_name = non_empty_str(p, "pluginName").or_else(|| non_empty_str(p, "name")).map(str::to_owned);
    let explicit_out = match p.get("outputPath").or_else(|| p.get("outPath")).or_else(|| p.get("imagePath")) {
        Some(v) => {
            let s = v.as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| bad(CMD, "`outputPath` must be a non-empty path"))?;
            Some(s.to_owned())
        }
        None => None,
    };

    if let Some(v) = p.get("pluginHex").or_else(|| p.get("hex")) {
        let hex = v.as_str().ok_or_else(|| bad(CMD, "`pluginHex` must be a hex string"))?;
        let fallback_out = if explicit_out.is_none() { non_empty_str(p, "path").map(str::to_owned) } else { None };
        return Ok((decode_hex(hex, CMD, "pluginHex")?, plugin_name, explicit_out.or(fallback_out)));
    }
    if let Some(v) = p.get("pluginPath") {
        let path = v.as_str().ok_or_else(|| bad(CMD, "`pluginPath` must be a file path"))?;
        let bytes = read_bounded_path(path, CMD, "pluginPath")?;
        let fallback_out = if explicit_out.is_none() { non_empty_str(p, "path").map(str::to_owned) } else { None };
        return Ok((bytes, plugin_name.or_else(|| Some(path.trim().to_owned())), explicit_out.or(fallback_out)));
    }
    if let Some(v) = p.get("path") {
        let path = v.as_str().ok_or_else(|| bad(CMD, "`path` must be a file path"))?;
        let bytes = read_bounded_path(path, CMD, "path")?;
        return Ok((bytes, plugin_name.or_else(|| Some(path.trim().to_owned())), explicit_out));
    }
    Err(bad(CMD, "give `pluginPath` / `path` (native) or `pluginHex` / `hex` (.8bi binary bytes)"))
}

fn parse_export_depth(p: &Value, default_sample: SampleType) -> Result<PixelDepth8bf> {
    match p.get("depth") {
        None | Some(Value::Null) => Ok(match default_sample {
            SampleType::U8 => PixelDepth8bf::U8,
            SampleType::U16 => PixelDepth8bf::U16,
            SampleType::F32 => PixelDepth8bf::F32,
        }),
        Some(v) => match v.as_u64() {
            Some(8) => Ok(PixelDepth8bf::U8),
            Some(16) => Ok(PixelDepth8bf::U16),
            Some(32) => Ok(PixelDepth8bf::F32),
            _ => Err(bad("plugin.export8bi", "`depth` must be 8, 16, or 32")),
        },
    }
}

pub(super) fn export_8bi(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "plugin.export8bi";
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let bounds = st.doc.bounds();
    let (w, h) = (bounds.width(), bounds.height());
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(bad(CMD, format!("document canvas {w}x{h} is outside .8bi bounds (1..=16384)")));
    }
    let depth = parse_export_depth(p, st.doc.depth)?;
    let companions = parse_companions(p, CMD)?;
    let (plugin_bytes, plugin_hint, out_path) = load_plugin_and_export_dest(p)?;

    let comp = photocraft_compose::render(&st.doc, bounds);
    let rgba: Vec<f32> = comp.px.iter().copied().flatten().collect();
    let img = ImageBuffer8bf::from_rgba_f32(w, h, rgba, depth).map_err(|e| EngineError::Other(e.to_string()))?;
    let encoded =
        photocraft_plugins::write_8bi_rgba_f32_with_companions(&plugin_bytes, companions, plugin_hint.as_deref(), &img, VmLimits::default()).map_err(err)?;

    if let Some(dest) = &out_path {
        crate::file_cmds::write_file(dest, &encoded)?;
    }

    Ok(json!({
        "width": w,
        "height": h,
        "depth": depth.bits(),
        "bytes": encoded.len(),
        "hex": encode_hex(&encoded),
        "path": out_path,
    }))
}
