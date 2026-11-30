//! Clean-room Substance 3D Archive (`.sbsar`) inspector and TextureCraft PBR texture-set importer.
//!
//! TextureCraft keeps its own lightweight `.sbsar` reader (using `quick-xml`, `zip`, `flate2`, and
//! `image`) so third-party Substance 3D `.sbsar` files (both PKZIP and 7z `7z\xBC\xAF\x27\x1C`
//! containers) can be inspected for graph metadata, exposed parameters, output channels, and
//! imported directly as PBR channel maps ([`import_sbsar_texture_set`]).

use std::io::{Cursor, Read};

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};
use texturecraft_core::Channel;

use crate::{DecodedImage, FormatError, Result, decode_image, guard, malformed};

/// Canonical Substance 3D Archive extension.
pub const SBSAR_EXT: &str = "sbsar";

/// 7z container magic signature (`7z\xBC\xAF\x27\x1C`).
pub const SEVEN_ZIP_MAGIC: [u8; 6] = [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C];

const KIND: &str = "Substance 3D archive (.sbsar)";
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MAX_SBSAR_BYTES: usize = 256 << 20;
const MAX_XML_BYTES: u64 = 16 << 20;
const MAX_ENTRY_BYTES: u64 = 128 << 20;
const MAX_ENTRIES: usize = 512;
const MAX_XML_ELEMENTS: usize = 100_000;
const MAX_PNG_CHUNKS: usize = 4096;

/// Outer container format of a `.sbsar` file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SbsarContainer {
    Zip,
    SevenZip,
}

/// Exposed parameter descriptor inside a `.sbsar` graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SbsarInput {
    pub identifier: String,
    pub label: String,
    pub widget: String,
    pub default_value: Option<String>,
}

/// Output channel descriptor inside a `.sbsar` graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SbsarOutput {
    pub identifier: String,
    pub label: String,
    pub usage: String,
    pub channel: Option<Channel>,
}

/// Material graph descriptor inside a `.sbsar` archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SbsarGraph {
    pub pkgurl: String,
    pub identifier: String,
    pub label: String,
    pub inputs: Vec<SbsarInput>,
    pub outputs: Vec<SbsarOutput>,
}

/// Summary of an inspected `.sbsar` archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SbsarInspection {
    pub container: SbsarContainer,
    pub graphs: Vec<SbsarGraph>,
    pub embedded_texture_count: usize,
}

/// Decoded PBR texture set imported from a `.sbsar` archive into TextureCraft channels.
#[derive(Clone, Debug)]
pub struct SbsarTextureSet {
    pub name: String,
    pub inspection: SbsarInspection,
    pub channels: Vec<(Channel, DecodedImage)>,
    pub thumbnail: Option<DecodedImage>,
}

/// Returns `true` if `bytes` look like a ZIP or 7z `.sbsar` archive.
pub fn is_sbsar(bytes: &[u8]) -> bool {
    if bytes.len() > MAX_SBSAR_BYTES {
        return false;
    }
    if bytes.starts_with(&SEVEN_ZIP_MAGIC) {
        return bytes.len() >= 32
            && (contains_subslice(bytes, b"<sbsdescription")
                || contains_subslice(bytes, b"<package")
                || contains_subslice(bytes, b"<graph")
                || contains_subslice(bytes, b".sbsasm")
                || contains_subslice(bytes, b".sbsbin"));
    }
    if bytes.starts_with(b"PK\x03\x04") {
        let Ok(mut z) = zip::ZipArchive::new(Cursor::new(bytes)) else {
            return false;
        };
        for i in 0..z.len().min(MAX_ENTRIES) {
            let Ok(entry) = z.by_index_raw(i) else { continue };
            let Ok(raw_name) = entry.name() else { continue };
            let lower = raw_name.to_ascii_lowercase();
            if lower.ends_with(".sbsasm") || lower.ends_with(".sbsbin") {
                return true;
            }
            if lower.ends_with(".xml") {
                drop(entry);
                if let Ok(f) = z.by_index(i) {
                    let mut head = Vec::with_capacity(512);
                    if f.take(512).read_to_end(&mut head).is_ok() && (contains_subslice(&head, b"<sbsdescription") || contains_subslice(&head, b"<package")) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Inspects a `.sbsar` archive without decoding full pixel buffers.
pub fn inspect_sbsar_bytes(bytes: &[u8]) -> Result<SbsarInspection> {
    guard(KIND, || {
        let (inspection, _) = collect_sbsar_parts(bytes)?;
        Ok(inspection)
    })
}

/// Imports a `.sbsar` archive's metadata and embedded PBR channel maps as a [`SbsarTextureSet`].
pub fn import_sbsar_texture_set(bytes: &[u8]) -> Result<SbsarTextureSet> {
    guard(KIND, || {
        let (inspection, raw_maps) = collect_sbsar_parts(bytes)?;
        let name = inspection.graphs.first().map(|g| g.label.clone()).unwrap_or_else(|| "Substance Material".to_string());

        let mut channels: Vec<(Channel, DecodedImage)> = Vec::new();
        let mut thumbnail: Option<DecodedImage> = None;

        for (entry_name, usage_opt, img_bytes) in raw_maps {
            let Ok(decoded) = decode_image(&img_bytes) else {
                continue;
            };
            let usage = usage_opt.or_else(|| infer_usage_from_name(&entry_name, &inspection));
            if usage.as_deref() == Some("thumbnail") {
                if thumbnail.is_none() {
                    thumbnail = Some(decoded);
                }
                continue;
            }
            if let Some(ch) = usage.as_deref().and_then(map_usage_to_channel) {
                if !channels.iter().any(|(existing, _)| *existing == ch) {
                    channels.push((ch, decoded));
                }
            } else if thumbnail.is_none() {
                thumbnail = Some(decoded);
            }
        }

        Ok(SbsarTextureSet { name, inspection, channels, thumbnail })
    })
}

type RawSbsarMap = (String, Option<String>, Vec<u8>);

fn collect_sbsar_parts(bytes: &[u8]) -> Result<(SbsarInspection, Vec<RawSbsarMap>)> {
    if bytes.is_empty() {
        return Err(malformed(KIND, "archive is empty"));
    }
    if bytes.len() > MAX_SBSAR_BYTES {
        return Err(FormatError::TooLarge(format!("archive exceeds {MAX_SBSAR_BYTES} bytes")));
    }

    if bytes.starts_with(b"PK\x03\x04") {
        collect_zip_parts(bytes)
    } else if bytes.starts_with(&SEVEN_ZIP_MAGIC) {
        collect_7z_parts(bytes)
    } else {
        Err(malformed(KIND, "expected PKZIP or 7z .sbsar container header"))
    }
}

fn collect_zip_parts(bytes: &[u8]) -> Result<(SbsarInspection, Vec<RawSbsarMap>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| malformed(KIND, e))?;
    if z.len() > MAX_ENTRIES {
        return Err(FormatError::TooLarge(format!("archive contains {} entries (limit {MAX_ENTRIES})", z.len())));
    }

    let mut parsed_xml: Option<Vec<SbsarGraph>> = None;
    let mut has_asm = false;
    let mut raw_images: Vec<(String, Option<String>, Vec<u8>)> = Vec::new();

    for i in 0..z.len() {
        let entry = z.by_index(i).map_err(|e| malformed(KIND, e))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|e| malformed(KIND, e))?.into_owned();
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".sbsasm") || lower.ends_with(".sbsbin") {
            has_asm = true;
            continue;
        }
        if lower.ends_with(".xml") && parsed_xml.is_none() {
            if entry.size() > MAX_XML_BYTES {
                return Err(FormatError::TooLarge(format!("{name} exceeds {MAX_XML_BYTES} bytes")));
            }
            let mut xml_bytes = Vec::new();
            entry.take(MAX_XML_BYTES + 1).read_to_end(&mut xml_bytes).map_err(|e| malformed(KIND, e))?;
            if xml_bytes.len() as u64 <= MAX_XML_BYTES
                && let Some(graphs) = try_parse_xml_graphs(&xml_bytes)
            {
                parsed_xml = Some(graphs);
            }
            continue;
        }
        if [".png", ".jpg", ".jpeg", ".webp", ".tga", ".bmp", ".tif", ".tiff"].iter().any(|ext| lower.ends_with(ext)) {
            if entry.size() > MAX_ENTRY_BYTES {
                return Err(FormatError::TooLarge(format!("{name} exceeds {MAX_ENTRY_BYTES} bytes")));
            }
            let mut data = Vec::new();
            entry.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut data).map_err(|e| malformed(KIND, e))?;
            if data.len() as u64 <= MAX_ENTRY_BYTES {
                raw_images.push((name, None, data));
            }
        }
    }

    let graphs = match (parsed_xml, has_asm) {
        (Some(g), _) => g,
        (None, true) => Vec::new(),
        (None, false) => return Err(malformed(KIND, "ZIP archive contains no <sbsdescription> XML or .sbsasm/.sbsbin stream")),
    };

    let mut inspection = SbsarInspection { container: SbsarContainer::Zip, graphs, embedded_texture_count: 0 };
    for (name, usage_slot, _) in &mut raw_images {
        *usage_slot = infer_usage_from_name(name, &inspection);
    }
    inspection.embedded_texture_count = raw_images.len();
    Ok((inspection, raw_images))
}

fn collect_7z_parts(bytes: &[u8]) -> Result<(SbsarInspection, Vec<RawSbsarMap>)> {
    if bytes.len() < 32 {
        return Err(malformed(KIND, "truncated 7z header"));
    }
    let graphs = scan_7z_xml_graphs(bytes);
    let output_usages: Vec<String> = graphs.as_ref().and_then(|gs| gs.first()).map(|g| g.outputs.iter().map(|o| o.usage.clone()).collect()).unwrap_or_default();

    let mut raw_images = Vec::new();
    let mut cursor = 0usize;
    while cursor + PNG_MAGIC.len() < bytes.len() && raw_images.len() < MAX_ENTRIES {
        let Some(rel) = find_subslice(&bytes[cursor..], PNG_MAGIC) else {
            break;
        };
        let png_start = cursor + rel;
        if let Some(png_end) = find_png_stream_end(bytes, png_start) {
            let idx = raw_images.len();
            let usage = if output_usages.len() == 1 && idx == 0 {
                Some(output_usages[0].clone())
            } else if idx > 0 {
                output_usages.get(idx - 1).cloned()
            } else {
                Some("thumbnail".to_string())
            };
            let name = match &usage {
                Some(u) => format!("{u}_{idx}.png"),
                None => format!("embedded_{idx}.png"),
            };
            raw_images.push((name, usage, bytes[png_start..png_end].to_vec()));
            cursor = png_end;
        } else {
            cursor = png_start + PNG_MAGIC.len();
        }
    }

    if graphs.is_none() && raw_images.is_empty() && !contains_subslice(bytes, b".sbsasm") && !contains_subslice(bytes, b".sbsbin") {
        return Err(malformed(KIND, "7z archive contains no recognizable Substance metadata or embedded PNG streams"));
    }

    let inspection = SbsarInspection { container: SbsarContainer::SevenZip, graphs: graphs.unwrap_or_default(), embedded_texture_count: raw_images.len() };
    Ok((inspection, raw_images))
}

fn try_parse_xml_graphs(bytes: &[u8]) -> Option<Vec<SbsarGraph>> {
    if let Some(g) = parse_xml_graphs_raw(bytes) {
        return Some(g);
    }
    let mut inflated = Vec::new();
    let mut dec = flate2::read::ZlibDecoder::new(bytes).take(MAX_XML_BYTES);
    if dec.read_to_end(&mut inflated).is_ok() {
        return parse_xml_graphs_raw(&inflated);
    }
    None
}

fn attr_map(e: &BytesStart<'_>) -> Vec<(String, String)> {
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    e.attributes()
        .with_checks(false)
        .flatten()
        .map(|a| {
            let key = text(a.key.local_name().as_ref());
            let val = a.normalized_value(XmlVersion::Implicit1_0).map_or_else(|_| text(&a.value), |v| v.into_owned());
            (key, val)
        })
        .collect()
}

fn get_attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn parse_xml_graphs_raw(bytes: &[u8]) -> Option<Vec<SbsarGraph>> {
    let mut reader = quick_xml::Reader::from_reader(bytes);
    let mut saw_sbs_root = false;
    let mut graphs: Vec<SbsarGraph> = Vec::new();
    let mut cur_graph: Option<SbsarGraph> = None;
    let mut cur_input: Option<SbsarInput> = None;
    let mut cur_output: Option<SbsarOutput> = None;
    let mut elements = 0usize;

    loop {
        let ev = reader.read_event().ok()?;
        match ev {
            Event::Eof => break,
            Event::Start(ref e) | Event::Empty(ref e) => {
                elements += 1;
                if elements > MAX_XML_ELEMENTS {
                    return None;
                }
                let is_empty = matches!(ev, Event::Empty(_));
                let tag = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                let attrs = attr_map(e);

                match tag.as_str() {
                    "sbsdescription" | "package" => {
                        saw_sbs_root = true;
                    }
                    "graph" => {
                        saw_sbs_root = true;
                        let pkgurl = get_attr(&attrs, "pkgurl").unwrap_or("").to_string();
                        let identifier = get_attr(&attrs, "identifier").filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| {
                            pkgurl.trim_start_matches("pkg:///").trim_start_matches("pkg://").rsplit('/').next().unwrap_or("material").to_string()
                        });
                        let label = get_attr(&attrs, "label").filter(|s| !s.is_empty()).unwrap_or(&identifier).to_string();
                        let g = SbsarGraph { pkgurl, identifier, label, inputs: Vec::new(), outputs: Vec::new() };
                        if is_empty {
                            graphs.push(g);
                        } else {
                            cur_graph = Some(g);
                        }
                    }
                    "input" | "paraminput" if cur_graph.is_some() => {
                        if let Some(id) = get_attr(&attrs, "identifier").filter(|s| !s.is_empty() && !s.starts_with('$')) {
                            let inp = SbsarInput {
                                identifier: id.to_string(),
                                label: get_attr(&attrs, "label").unwrap_or(id).to_string(),
                                widget: get_attr(&attrs, "widget").unwrap_or("default").to_string(),
                                default_value: get_attr(&attrs, "default").map(str::to_string),
                            };
                            if is_empty {
                                if let Some(g) = cur_graph.as_mut() {
                                    g.inputs.push(inp);
                                }
                            } else {
                                cur_input = Some(inp);
                            }
                        }
                    }
                    "gui" => {
                        if let Some(inp) = cur_input.as_mut() {
                            if let Some(lbl) = get_attr(&attrs, "label").filter(|s| !s.is_empty()) {
                                inp.label = lbl.to_string();
                            }
                            if let Some(w) = get_attr(&attrs, "widget").filter(|s| !s.is_empty()) {
                                inp.widget = w.to_string();
                            }
                        } else if let Some(out) = cur_output.as_mut()
                            && let Some(lbl) = get_attr(&attrs, "label").filter(|s| !s.is_empty())
                        {
                            out.label = lbl.to_string();
                        }
                    }
                    "output" if cur_graph.is_some() => {
                        if let Some(id) = get_attr(&attrs, "identifier").filter(|s| !s.is_empty()) {
                            let raw_u = get_attr(&attrs, "usage").unwrap_or(id);
                            let usage = canonical_pbr_usage(raw_u).unwrap_or(raw_u).to_string();
                            let channel = map_usage_to_channel(&usage);
                            let out = SbsarOutput { identifier: id.to_string(), label: get_attr(&attrs, "label").unwrap_or(id).to_string(), usage, channel };
                            if is_empty {
                                if let Some(g) = cur_graph.as_mut() {
                                    g.outputs.push(out);
                                }
                            } else {
                                cur_output = Some(out);
                            }
                        }
                    }
                    "usage" if cur_output.is_some() => {
                        if let Some(name) = get_attr(&attrs, "name").or_else(|| get_attr(&attrs, "v"))
                            && let Some(out) = cur_output.as_mut()
                        {
                            let usage = canonical_pbr_usage(name).unwrap_or(name).to_string();
                            out.channel = map_usage_to_channel(&usage);
                            out.usage = usage;
                        }
                    }
                    _ => {}
                }
            }
            Event::End(ref e) => {
                let tag = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                match tag.as_str() {
                    "input" | "paraminput" => {
                        if let (Some(g), Some(inp)) = (cur_graph.as_mut(), cur_input.take()) {
                            g.inputs.push(inp);
                        }
                    }
                    "output" => {
                        if let (Some(g), Some(out)) = (cur_graph.as_mut(), cur_output.take()) {
                            g.outputs.push(out);
                        }
                    }
                    "graph" => {
                        if let Some(g) = cur_graph.take() {
                            graphs.push(g);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    saw_sbs_root.then_some(graphs)
}

fn scan_7z_xml_graphs(bytes: &[u8]) -> Option<Vec<SbsarGraph>> {
    for (open_tag, close_tag) in
        [(&b"<sbsdescription"[..], &b"</sbsdescription>"[..]), (&b"<package"[..], &b"</package>"[..]), (&b"<graph "[..], &b"</graph>"[..])]
    {
        if let Some(start) = find_subslice(bytes, open_tag)
            && let Some(rel_end) = find_subslice(&bytes[start..], close_tag)
        {
            let end = start + rel_end + close_tag.len();
            if (end - start) as u64 <= MAX_XML_BYTES
                && let Some(graphs) = parse_xml_graphs_raw(&bytes[start..end])
            {
                return Some(graphs);
            }
        }
    }
    None
}

fn find_png_stream_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start..start.checked_add(8)?) != Some(PNG_MAGIC) {
        return None;
    }
    let mut pos = start + 8;
    for _ in 0..MAX_PNG_CHUNKS {
        let hdr = bytes.get(pos..pos.checked_add(8)?)?;
        let chunk_len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        if chunk_len as u64 > MAX_ENTRY_BYTES {
            return None;
        }
        let chunk_type = &hdr[4..8];
        let next = pos.checked_add(12)?.checked_add(chunk_len)?;
        if next > bytes.len() {
            return None;
        }
        if chunk_type == b"IEND" {
            return Some(next);
        }
        pos = next;
    }
    None
}

fn infer_usage_from_name(name: &str, inspection: &SbsarInspection) -> Option<String> {
    let stem = name.rsplit(['/', '\\']).next().unwrap_or(name).rsplit_once('.').map_or(name, |(s, _)| s).to_ascii_lowercase();

    for g in &inspection.graphs {
        for out in &g.outputs {
            let oid = out.identifier.to_ascii_lowercase();
            if stem == oid || stem.ends_with(&format!("_{oid}")) || stem.starts_with(&format!("{oid}_")) {
                return Some(out.usage.clone());
            }
        }
    }
    for token in stem.split(['_', '-', '.', ' ']).rev() {
        if let Some(u) = canonical_pbr_usage(token) {
            return Some(u.to_string());
        }
    }
    canonical_pbr_usage(&stem).map(str::to_string)
}

/// Maps a Substance output usage identifier to its canonical PBR usage string.
pub fn canonical_pbr_usage(raw: &str) -> Option<&'static str> {
    let norm: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    match norm.as_str() {
        "basecolor" | "albedo" | "diffuse" | "color" => Some("baseColor"),
        "normal" | "normalmap" => Some("normal"),
        "roughness" | "rough" => Some("roughness"),
        "metallic" | "metalness" | "metal" => Some("metallic"),
        "height" | "displacement" | "bump" => Some("height"),
        "ambientocclusion" | "ao" | "occlusion" => Some("ambientOcclusion"),
        "emissive" | "emission" => Some("emissive"),
        "opacity" | "alpha" => Some("opacity"),
        "coat" | "coatweight" | "clearcoat" => Some("coatWeight"),
        "coatroughness" | "clearcoatroughness" => Some("coatRoughness"),
        "thumbnail" | "preview" | "icon" => Some("thumbnail"),
        _ => None,
    }
}

/// Maps a canonical PBR usage string to TextureCraft's [`Channel`].
pub fn map_usage_to_channel(usage: &str) -> Option<Channel> {
    match canonical_pbr_usage(usage)? {
        "baseColor" => Some(Channel::BaseColor),
        "normal" => Some(Channel::Normal),
        "roughness" => Some(Channel::Roughness),
        "metallic" => Some(Channel::Metallic),
        "height" => Some(Channel::Height),
        "ambientOcclusion" => Some(Channel::AmbientOcclusion),
        "emissive" => Some(Channel::Emissive),
        "opacity" => Some(Channel::Opacity),
        "coatWeight" => Some(Channel::CoatWeight),
        "coatRoughness" => Some(Channel::CoatRoughness),
        _ => None,
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    find_subslice(haystack, needle).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn solid_png(r: u8, g: u8, b: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([r, g, b, 255]));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    const XML_DESC: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<sbsdescription asmfile="brushed_steel.sbsbin" formatversion="1.1.0">
  <graphs>
    <graph pkgurl="pkg:///brushed_steel" label="Brushed Steel">
      <inputs>
        <input identifier="brush_intensity" label="Brush Intensity" widget="slider" default="0.65"/>
      </inputs>
      <outputs>
        <output identifier="basecolor" label="Base Color"><usages><usage name="baseColor"/></usages></output>
        <output identifier="metallic" label="Metallic" usage="metallic"/>
        <output identifier="roughness" label="Roughness" usage="roughness"/>
        <output identifier="normal" label="Normal" usage="normal"/>
      </outputs>
    </graph>
  </graphs>
</sbsdescription>"#;

    #[test]
    fn imports_zip_and_7z_sbsar_into_texturecraft_pbr_channels() {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("brushed_steel.xml", opts).unwrap();
            z.write_all(XML_DESC.as_bytes()).unwrap();
            z.start_file("brushed_steel.sbsbin", opts).unwrap();
            z.write_all(b"SBSBIN").unwrap();
            z.start_file("maps/basecolor.png", opts).unwrap();
            z.write_all(&solid_png(190, 195, 200)).unwrap();
            z.start_file("maps/metallic.png", opts).unwrap();
            z.write_all(&solid_png(255, 255, 255)).unwrap();
            z.start_file("maps/roughness.png", opts).unwrap();
            z.write_all(&solid_png(80, 80, 80)).unwrap();
            z.start_file("maps/normal.png", opts).unwrap();
            z.write_all(&solid_png(128, 128, 255)).unwrap();
            z.start_file("preview.png", opts).unwrap();
            z.write_all(&solid_png(160, 160, 170)).unwrap();
            z.finish().unwrap();
        }
        let zip_sbsar = buf.into_inner();
        assert!(is_sbsar(&zip_sbsar));

        let set = import_sbsar_texture_set(&zip_sbsar).unwrap();
        assert_eq!(set.name, "Brushed Steel");
        assert_eq!(set.inspection.container, SbsarContainer::Zip);
        assert_eq!(set.inspection.graphs[0].inputs[0].identifier, "brush_intensity");
        assert_eq!(set.channels.len(), 4);
        assert!(set.channels.iter().any(|(c, img)| *c == Channel::BaseColor && img.width == 4));
        assert!(set.channels.iter().any(|(c, _)| *c == Channel::Metallic));
        assert!(set.channels.iter().any(|(c, _)| *c == Channel::Roughness));
        assert!(set.channels.iter().any(|(c, _)| *c == Channel::Normal));
        assert!(set.thumbnail.is_some());

        // 7z container stream test
        let mut s7z = Vec::new();
        s7z.extend_from_slice(&SEVEN_ZIP_MAGIC);
        s7z.extend_from_slice(&[0x00, 0x04]);
        s7z.extend_from_slice(&[0u8; 24]);
        s7z.extend_from_slice(XML_DESC.as_bytes());
        s7z.extend_from_slice(&solid_png(160, 160, 170)); // thumbnail
        s7z.extend_from_slice(&solid_png(190, 195, 200)); // baseColor

        assert!(is_sbsar(&s7z));
        let set_7z = import_sbsar_texture_set(&s7z).unwrap();
        assert_eq!(set_7z.inspection.container, SbsarContainer::SevenZip);
        assert_eq!(set_7z.channels.len(), 1);
        assert_eq!(set_7z.channels[0].0, Channel::BaseColor);
        assert!(set_7z.thumbnail.is_some());

        assert!(inspect_sbsar_bytes(b"corrupt").is_err());
    }
}
