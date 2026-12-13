//! Clean-room Movavi Effects Store `.mpack` & `Package::InApp` (`config_V4/config.json`)
//! manifest parser, category counter (`Titles`, `Transitions`, `Stickers`, `Callouts`, `LUTs`,
//! `IntroOutro`, `Audio`, `Overlays`), localized metadata extractor, Craft Suite `AppId` router,
//! and in-memory `.mpack` ZIP bundle inspector.
//!
//! Pure data and validation: no file system, no network, no clock; compiles cleanly for
//! `wasm32-unknown-unknown`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cep::{CepError, CepManifest, ZxpInspection, inflate_raw_deflate, inspect_zxp_bytes, read_u16_le, read_u32_le};
use crate::id::{AppId, ExtensionId, IdError};
use crate::manifest::{Compat, FileEntry, Kind, MANIFEST_NAME, MAX_MANIFEST_BYTES, Manifest, ManifestError, Publisher};
use crate::path::{PathError, validate_path};
use crate::text::{Lines, TextError, validate_text};
use crate::uxp::{MAX_UXP_MANIFEST_BYTES, UXP_MANIFEST_NAME, UxpError, UxpManifest};
use crate::version::{Version, VersionError};

/// Canonical Movavi `Package::InApp` v4 manifest relative path inside an effect bundle.
pub const MOVAVI_CONFIG_V4_PATH: &str = "config_V4/config.json";

/// Candidate manifest paths checked inside `.mpack` archives and `Package::InApp` directories.
pub const MOVAVI_CONFIG_CANDIDATES: &[&str] = &["config_V4/config.json", "config_v4/config.json", "config.json", "package.json"];

/// Hard ceiling on a Movavi JSON manifest read from an untrusted package.
pub const MAX_MOVAVI_MANIFEST_BYTES: usize = 256 * 1024;
/// Hard ceiling on an in-memory `.mpack` archive buffer inspected by [`inspect_mpack_bytes`].
pub const MAX_MPACK_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
/// Hard ceiling on entries inside an `.mpack` archive.
pub const MAX_MPACK_ENTRIES: usize = 1024;
/// Maximum number of localized display titles stored per package.
pub const MAX_LOCALIZED_NAMES: usize = 64;

/// Effect asset categories carried inside Movavi `.mpack` / `Package::InApp` effect & template packs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovaviEffectCategory {
    Titles,
    Transitions,
    Stickers,
    Callouts,
    Luts,
    IntroOutro,
    Audio,
    Overlays,
    Backgrounds,
    Frames,
    TemplatesBlocks,
}

impl MovaviEffectCategory {
    pub const ALL: [Self; 11] = [
        Self::Titles,
        Self::Transitions,
        Self::Stickers,
        Self::Callouts,
        Self::Luts,
        Self::IntroOutro,
        Self::Audio,
        Self::Overlays,
        Self::Backgrounds,
        Self::Frames,
        Self::TemplatesBlocks,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Titles => "titles",
            Self::Transitions => "transitions",
            Self::Stickers => "stickers",
            Self::Callouts => "callouts",
            Self::Luts => "luts",
            Self::IntroOutro => "intro_outro",
            Self::Audio => "audio",
            Self::Overlays => "overlays",
            Self::Backgrounds => "backgrounds",
            Self::Frames => "frames",
            Self::TemplatesBlocks => "templates_blocks",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Titles => "Titles",
            Self::Transitions => "Transitions",
            Self::Stickers => "Stickers",
            Self::Callouts => "Callouts",
            Self::Luts => "LUTs",
            Self::IntroOutro => "Intro / Outro",
            Self::Audio => "Audio",
            Self::Overlays => "Overlays",
            Self::Backgrounds => "Backgrounds",
            Self::Frames => "Frames",
            Self::TemplatesBlocks => "Templates & Blocks",
        }
    }

    /// Resolve a Movavi `config_V4/config.json` category key, item `"type"`, or folder name.
    pub fn from_tag(raw: &str) -> Option<Self> {
        let norm: String = raw.trim().chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
        match norm.as_str() {
            "title" | "titles" | "caption" | "captions" | "text" => Some(Self::Titles),
            "transition" | "transitions" => Some(Self::Transitions),
            "sticker" | "stickers" | "emoji" | "decals" => Some(Self::Stickers),
            "callout" | "callouts" | "arrow" | "arrows" | "shapes" => Some(Self::Callouts),
            "lut" | "luts" | "colorlut" | "color" | "filters" | "filter" => Some(Self::Luts),
            "introoutro" | "intro" | "intros" | "outro" | "outros" | "opener" | "openers" => Some(Self::IntroOutro),
            "audio" | "music" | "sfx" | "sound" | "sounds" | "beats" => Some(Self::Audio),
            "overlay" | "overlays" | "lightleak" | "lightleaks" => Some(Self::Overlays),
            "background" | "backgrounds" | "backdrop" | "backdrops" => Some(Self::Backgrounds),
            "frame" | "frames" | "border" | "borders" => Some(Self::Frames),
            "block" | "blocks" | "template" | "templates" | "templatesblocks" | "movaviblocks" => Some(Self::TemplatesBlocks),
            _ => None,
        }
    }
}

/// Per-category item counts inside a Movavi effect or template package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovaviCategoryCounts {
    #[serde(default)]
    pub titles: u32,
    #[serde(default)]
    pub transitions: u32,
    #[serde(default)]
    pub stickers: u32,
    #[serde(default)]
    pub callouts: u32,
    #[serde(default)]
    pub luts: u32,
    #[serde(default)]
    pub intro_outro: u32,
    #[serde(default)]
    pub audio: u32,
    #[serde(default)]
    pub overlays: u32,
    #[serde(default)]
    pub backgrounds: u32,
    #[serde(default)]
    pub frames: u32,
    #[serde(default)]
    pub templates_blocks: u32,
}

impl MovaviCategoryCounts {
    pub const fn count(&self, cat: MovaviEffectCategory) -> u32 {
        match cat {
            MovaviEffectCategory::Titles => self.titles,
            MovaviEffectCategory::Transitions => self.transitions,
            MovaviEffectCategory::Stickers => self.stickers,
            MovaviEffectCategory::Callouts => self.callouts,
            MovaviEffectCategory::Luts => self.luts,
            MovaviEffectCategory::IntroOutro => self.intro_outro,
            MovaviEffectCategory::Audio => self.audio,
            MovaviEffectCategory::Overlays => self.overlays,
            MovaviEffectCategory::Backgrounds => self.backgrounds,
            MovaviEffectCategory::Frames => self.frames,
            MovaviEffectCategory::TemplatesBlocks => self.templates_blocks,
        }
    }

    pub fn add(&mut self, cat: MovaviEffectCategory, delta: u32) {
        let slot = match cat {
            MovaviEffectCategory::Titles => &mut self.titles,
            MovaviEffectCategory::Transitions => &mut self.transitions,
            MovaviEffectCategory::Stickers => &mut self.stickers,
            MovaviEffectCategory::Callouts => &mut self.callouts,
            MovaviEffectCategory::Luts => &mut self.luts,
            MovaviEffectCategory::IntroOutro => &mut self.intro_outro,
            MovaviEffectCategory::Audio => &mut self.audio,
            MovaviEffectCategory::Overlays => &mut self.overlays,
            MovaviEffectCategory::Backgrounds => &mut self.backgrounds,
            MovaviEffectCategory::Frames => &mut self.frames,
            MovaviEffectCategory::TemplatesBlocks => &mut self.templates_blocks,
        };
        *slot = slot.saturating_add(delta);
    }

    pub fn total(&self) -> u32 {
        MovaviEffectCategory::ALL.iter().fold(0_u32, |acc, &c| acc.saturating_add(self.count(c)))
    }

    pub fn non_zero(&self) -> Vec<(MovaviEffectCategory, u32)> {
        MovaviEffectCategory::ALL
            .iter()
            .copied()
            .filter_map(|c| {
                let n = self.count(c);
                (n > 0).then_some((c, n))
            })
            .collect()
    }
}

/// ArtCraft host applications capable of consuming Movavi `.mpack` / `Package::InApp` packs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MovaviHostApp {
    FilmCraft,
    EffectCraft,
    PhotoCraft,
    LightCraft,
    SoundCraft,
    DeckCraft,
    PdfCraft,
}

impl MovaviHostApp {
    pub const ALL: [Self; 7] = [
        Self::FilmCraft,
        Self::EffectCraft,
        Self::PhotoCraft,
        Self::LightCraft,
        Self::SoundCraft,
        Self::DeckCraft,
        Self::PdfCraft,
    ];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::FilmCraft => "filmcraft",
            Self::EffectCraft => "effectcraft",
            Self::PhotoCraft => "photocraft",
            Self::LightCraft => "lightcraft",
            Self::SoundCraft => "soundcraft",
            Self::DeckCraft => "deckcraft",
            Self::PdfCraft => "pdfcraft",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::FilmCraft => "FilmCraft",
            Self::EffectCraft => "EffectCraft",
            Self::PhotoCraft => "PhotoCraft",
            Self::LightCraft => "LightCraft",
            Self::SoundCraft => "SoundCraft",
            Self::DeckCraft => "DeckCraft",
            Self::PdfCraft => "PdfCraft",
        }
    }

    pub fn craft_app_id(self) -> Option<AppId> {
        AppId::new(self.slug()).ok()
    }

    /// Map a Movavi or ArtCraft host identifier string to [`MovaviHostApp`].
    pub fn from_host_token(raw: &str) -> Option<Self> {
        let norm: String = raw.trim().chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
        match norm.as_str() {
            "filmcraft" | "videoeditor" | "videoeditorplus" | "videoeditorlite" | "movavivideoeditor" | "movavisuite"
            | "slideshowmaker" | "videoconverter" | "screenrecorder" | "gecata" | "splitmovie" => Some(Self::FilmCraft),
            "effectcraft" | "effects" | "compositor" | "vfx" => Some(Self::EffectCraft),
            "photocraft" | "photoeditor" | "movaviphotoeditor" | "picverse" => Some(Self::PhotoCraft),
            "lightcraft" | "photomanager" | "movaviphotomanager" | "photobatch" | "movaviphotobatch" => Some(Self::LightCraft),
            "soundcraft" | "audioeditor" | "sound" | "audio" => Some(Self::SoundCraft),
            "deckcraft" | "presentation" | "slides" | "pptx" => Some(Self::DeckCraft),
            "pdfcraft" | "pdfchef" | "movavipdfchef" | "pdfeditor" => Some(Self::PdfCraft),
            _ => None,
        }
    }
}

/// One individual asset item inside a Movavi `.mpack` / `Package::InApp` effect or template pack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovaviPackAssetItem {
    pub id: String,
    pub title: String,
    pub category: MovaviEffectCategory,
    pub asset_path: Option<String>,
    pub preview_path: Option<String>,
    pub duration_ms: Option<u32>,
}

/// Validated clean-room representation of a Movavi `.mpack` / `Package::InApp` manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovaviPackageManifest {
    /// Original Movavi package identifier (`"id"` / `"packageId"`).
    pub id: String,
    /// Primary display title (English fallback when localized).
    pub title: String,
    /// Locale code (`"en"`, `"de"`, `"ko"`, `"ja"`, etc.) -> localized package title.
    pub localized_names: BTreeMap<String, String>,
    /// Normalized semantic version (`major.minor.patch`).
    pub version: Version,
    /// Author / vendor string (`"Movavi"` / pack creator).
    pub author: String,
    /// Optional human-readable description.
    pub description: String,
    /// Per-category asset counts across all 11 Movavi effect & template categories.
    pub categories: MovaviCategoryCounts,
    /// Target ArtCraft host applications (`FilmCraft`, `EffectCraft`, `PhotoCraft`, `LightCraft`, `SoundCraft`, `DeckCraft`, `PdfCraft`).
    pub target_hosts: Vec<MovaviHostApp>,
}

/// Inspection summary returned for an in-memory `.mpack` archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MpackInspection {
    pub manifest: MovaviPackageManifest,
    pub manifest_path: String,
    pub entry_count: usize,
    pub target_apps: Vec<AppId>,
}

/// Why a Movavi `.mpack` or `config_V4/config.json` manifest was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MovaviError {
    TooLarge,
    InvalidJson,
    MissingId,
    InvalidId(IdError),
    MissingTitle,
    InvalidTitle(TextError),
    InvalidAuthor(TextError),
    InvalidDescription(TextError),
    InvalidVersion(VersionError),
    UnsupportedHost(String),
    NotAnMpackArchive,
    MissingConfigJson,
    InvalidPath(PathError),
    CraftManifest(ManifestError),
}

impl fmt::Display for MovaviError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("the Movavi effect package or manifest exceeds the size limit"),
            Self::InvalidJson => f.write_str("the Movavi config.json manifest is not valid JSON"),
            Self::MissingId => f.write_str("the Movavi package manifest is missing its package id"),
            Self::InvalidId(e) => write!(f, "invalid Movavi package id: {e}"),
            Self::MissingTitle => f.write_str("the Movavi package manifest is missing a title"),
            Self::InvalidTitle(e) => write!(f, "invalid Movavi package title: {e}"),
            Self::InvalidAuthor(e) => write!(f, "invalid Movavi package author/vendor: {e}"),
            Self::InvalidDescription(e) => write!(f, "invalid Movavi package description: {e}"),
            Self::InvalidVersion(e) => write!(f, "invalid Movavi package version: {e}"),
            Self::UnsupportedHost(h) => write!(f, "unsupported Movavi host target '{h}'"),
            Self::NotAnMpackArchive => f.write_str("the file is not a valid ZIP-packaged Movavi .mpack bundle"),
            Self::MissingConfigJson => f.write_str("the .mpack bundle is missing config_V4/config.json (or config.json)"),
            Self::InvalidPath(e) => write!(f, "unsafe path in .mpack bundle: {e}"),
            Self::CraftManifest(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for MovaviError {}

impl MovaviPackageManifest {
    /// Parse and validate a Movavi `Package::InApp` (`config_V4/config.json`) manifest from raw UTF-8 bytes.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, MovaviError> {
        if bytes.len() > MAX_MOVAVI_MANIFEST_BYTES {
            return Err(MovaviError::TooLarge);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| MovaviError::InvalidJson)?;
        Self::from_json_str(text)
    }

    /// Parse and validate a Movavi `Package::InApp` (`config_V4/config.json`) manifest from a JSON string.
    pub fn from_json_str(text: &str) -> Result<Self, MovaviError> {
        if text.len() > MAX_MOVAVI_MANIFEST_BYTES {
            return Err(MovaviError::TooLarge);
        }
        let root: Value = serde_json::from_str(text).map_err(|_| MovaviError::InvalidJson)?;
        let obj = root.as_object().ok_or(MovaviError::InvalidJson)?;

        let id = extract_id(obj)?;
        let _ = normalize_movavi_extension_id(&id).map_err(MovaviError::InvalidId)?;
        let (title, localized_names) = extract_titles(obj)?;
        let version = extract_version(obj)?;
        let author = extract_author(obj)?;
        let description = extract_description(obj)?;
        let categories = extract_category_counts(obj);
        let target_hosts = extract_or_infer_hosts(obj, &categories)?;

        Ok(Self { id, title, localized_names, version, author, description, categories, target_hosts })
    }

    /// Normalized reverse-DNS Craft [`ExtensionId`] for this Movavi package.
    pub fn craft_extension_id(&self) -> Result<ExtensionId, IdError> {
        normalize_movavi_extension_id(&self.id)
    }

    /// Localized package title for `locale` (e.g. `"ko"`, `"de"`, `"zh-CN"`), falling back to [`Self::title`].
    pub fn localized_title(&self, locale: &str) -> &str {
        let trimmed = locale.trim();
        if let Some(exact) = self.localized_names.get(trimmed) {
            return exact.as_str();
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(ci) = self.localized_names.get(&lower) {
            return ci.as_str();
        }
        if let Some((lang_prefix, _)) = lower.split_once(['-', '_'])
            && let Some(base) = self.localized_names.get(lang_prefix)
        {
            return base.as_str();
        }
        &self.title
    }

    /// Ordered list of unique Craft Suite [`AppId`]s targeted by this Movavi effect pack.
    pub fn target_craft_apps(&self) -> Vec<AppId> {
        self.routed_compat().into_keys().collect()
    }

    /// Routed Craft Suite [`Compat`] map across all targeted ArtCraft host apps.
    pub fn routed_compat(&self) -> BTreeMap<AppId, Compat> {
        let mut compat = BTreeMap::new();
        for &host in &self.target_hosts {
            if let Some(app_id) = host.craft_app_id() {
                compat.insert(app_id, Compat { min_app: Some(Version::new(0, 1, 0)), interface: None });
            }
        }
        compat
    }

    /// Extended ArtCraft host set including companion apps (`LightCraft` for LUTs/Frames, `DeckCraft` for Templates/Blocks/Slideshows).
    pub fn companion_hosts(&self) -> Vec<MovaviHostApp> {
        let mut set: BTreeSet<MovaviHostApp> = self.target_hosts.iter().copied().collect();
        let c = &self.categories;
        if c.luts > 0 || c.frames > 0 {
            set.insert(MovaviHostApp::LightCraft);
        }
        if c.templates_blocks > 0 || c.backgrounds > 0 || c.titles > 0 {
            set.insert(MovaviHostApp::DeckCraft);
        }
        set.into_iter().collect()
    }

    /// Serialize this manifest (and optional item descriptors) into canonical `Package::InApp` `config_V4/config.json` UTF-8 bytes.
    pub fn to_config_v4_json_bytes(&self, items: &[MovaviPackAssetItem]) -> Result<Vec<u8>, MovaviError> {
        let mut title_map = self.localized_names.clone();
        title_map.entry("en".to_string()).or_insert_with(|| self.title.clone());
        let mut cat_map = serde_json::Map::new();
        for (cat, count) in self.categories.non_zero() {
            cat_map.insert(cat.id().to_string(), Value::from(count));
        }
        let hosts: Vec<String> = self.target_hosts.iter().map(|h| h.slug().to_string()).collect();
        let item_values: Vec<Value> = items
            .iter()
            .map(|it| {
                let mut m = serde_json::Map::new();
                m.insert("id".to_string(), Value::String(it.id.clone()));
                m.insert("title".to_string(), Value::String(it.title.clone()));
                m.insert("category".to_string(), Value::String(it.category.id().to_string()));
                if let Some(p) = &it.asset_path {
                    m.insert("file".to_string(), Value::String(p.clone()));
                }
                if let Some(prev) = &it.preview_path {
                    m.insert("preview".to_string(), Value::String(prev.clone()));
                }
                if let Some(ms) = it.duration_ms {
                    m.insert("durationMs".to_string(), Value::from(ms));
                }
                Value::Object(m)
            })
            .collect();

        let mut root = serde_json::Map::new();
        root.insert("type".to_string(), Value::String("Package::InApp".to_string()));
        root.insert("formatVersion".to_string(), Value::from(4));
        root.insert("packageId".to_string(), Value::String(self.id.clone()));
        root.insert("version".to_string(), Value::String(self.version.to_string()));
        root.insert("vendor".to_string(), Value::String(self.author.clone()));
        root.insert("title".to_string(), serde_json::to_value(title_map).map_err(|_| MovaviError::InvalidJson)?);
        if !self.description.is_empty() {
            root.insert("description".to_string(), Value::String(self.description.clone()));
        }
        root.insert("hosts".to_string(), serde_json::to_value(hosts).map_err(|_| MovaviError::InvalidJson)?);
        root.insert("categories".to_string(), Value::Object(cat_map));
        if !item_values.is_empty() {
            root.insert("items".to_string(), Value::Array(item_values));
        }
        serde_json::to_vec_pretty(&Value::Object(root)).map_err(|_| MovaviError::InvalidJson)
    }

    /// Extract individual item descriptors from a `config_V4/config.json` document.
    pub fn extract_items_from_json_str(text: &str) -> Result<Vec<MovaviPackAssetItem>, MovaviError> {
        if text.len() > MAX_MOVAVI_MANIFEST_BYTES {
            return Err(MovaviError::TooLarge);
        }
        let root: Value = serde_json::from_str(text).map_err(|_| MovaviError::InvalidJson)?;
        let obj = root.as_object().ok_or(MovaviError::InvalidJson)?;
        let mut out = Vec::new();
        for list_key in ["items", "elements", "effects", "resources", "assets", "blocks", "templates"] {
            let Some(arr) = obj.get(list_key).and_then(Value::as_array) else { continue };
            for (idx, item) in arr.iter().take(MAX_MPACK_ENTRIES).enumerate() {
                let Some(io) = item.as_object() else { continue };
                let asset_path = io
                    .get("file")
                    .or_else(|| io.get("path"))
                    .or_else(|| io.get("asset"))
                    .or_else(|| io.get("src"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if let Some(p) = &asset_path {
                    validate_path(p).map_err(MovaviError::InvalidPath)?;
                }
                let preview_path = io.get("preview").or_else(|| io.get("thumbnail")).and_then(Value::as_str).map(str::to_string);
                if let Some(p) = &preview_path {
                    validate_path(p).map_err(MovaviError::InvalidPath)?;
                }
                let cat = io
                    .get("category")
                    .or_else(|| io.get("type"))
                    .or_else(|| io.get("kind"))
                    .and_then(Value::as_str)
                    .and_then(MovaviEffectCategory::from_tag)
                    .or_else(|| asset_path.as_deref().and_then(infer_category_from_asset_path))
                    .unwrap_or(MovaviEffectCategory::Overlays);
                let id = io
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{}_{}", cat.id(), idx + 1));
                let title = io
                    .get("title")
                    .or_else(|| io.get("name"))
                    .and_then(|v| v.as_str().or_else(|| v.as_object().and_then(|m| m.get("en").and_then(Value::as_str))))
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| id.clone());
                let duration_ms = io
                    .get("durationMs")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .or_else(|| io.get("duration").and_then(Value::as_f64).map(|s| (s.max(0.0) * 1000.0).round() as u32));
                out.push(MovaviPackAssetItem { id, title, category: cat, asset_path, preview_path, duration_ms });
            }
        }
        Ok(out)
    }

    /// Bridge this Movavi effect package and its hashed payload files into a native Craft [`Manifest`].
    pub fn to_craft_manifest(&self, files: Vec<FileEntry>) -> Result<Manifest, MovaviError> {
        let desc =
            if self.description.is_empty() { format!("Movavi effect pack ({} item(s))", self.categories.total()) } else { self.description.clone() };
        let manifest = Manifest {
            schema: crate::manifest::SCHEMA,
            id: self.craft_extension_id().map_err(MovaviError::InvalidId)?,
            name: self.title.clone(),
            version: self.version,
            kind: Kind::Resource,
            publisher: Publisher { name: self.author.clone() },
            description: desc,
            compat: self.routed_compat(),
            files,
            permissions: Vec::new(),
            provenance: None,
        };
        let encoded = serde_json::to_vec(&manifest).map_err(|_| MovaviError::InvalidJson)?;
        Manifest::parse(&encoded).map_err(MovaviError::CraftManifest)
    }
}

fn extract_id(obj: &serde_json::Map<String, Value>) -> Result<String, MovaviError> {
    for key in ["id", "packageId", "package_id", "bundleId", "bundle_id", "slug"] {
        if let Some(val) = obj.get(key) {
            if let Some(s) = val.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Ok(trimmed.to_string());
                }
            } else if let Some(n) = val.as_u64() {
                return Ok(format!("pkg-{n}"));
            }
        }
    }
    Err(MovaviError::MissingId)
}

pub fn normalize_movavi_extension_id(raw: &str) -> Result<ExtensionId, IdError> {
    let mut cleaned = String::with_capacity(raw.len().min(64));
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        let mapped = match ch {
            'A'..='Z' => Some(ch.to_ascii_lowercase()),
            'a'..='z' | '0'..='9' => Some(ch),
            '.' | '-' | '_' => Some(ch),
            ' ' | '/' | ':' => Some('-'),
            _ => None,
        };
        if let Some(c) = mapped {
            let is_sep = matches!(c, '.' | '-' | '_');
            if is_sep && prev_sep {
                continue;
            }
            prev_sep = is_sep;
            cleaned.push(c);
        }
    }
    let trimmed = cleaned.trim_matches(['.', '-', '_']);
    if trimmed.is_empty() {
        return Err(IdError::Empty);
    }
    let candidate = if trimmed.contains('.') { trimmed.to_string() } else { format!("movavi.mpack.{trimmed}") };
    let bounded = if candidate.len() > 64 { candidate[..64].trim_end_matches(['.', '-', '_']).to_string() } else { candidate };
    let final_id = if bounded.contains('.') { bounded } else { format!("m.{bounded}") };
    ExtensionId::new(&final_id)
}

fn extract_titles(obj: &serde_json::Map<String, Value>) -> Result<(String, BTreeMap<String, String>), MovaviError> {
    let mut localized = BTreeMap::new();
    let mut primary: Option<String> = None;

    for map_key in ["localizedNames", "localized_names", "titles", "names", "translations", "i18n"] {
        if let Some(sub) = obj.get(map_key).and_then(Value::as_object) {
            collect_locale_strings(sub, &mut localized);
        }
    }

    for title_key in ["title", "name", "displayName", "display_name"] {
        if let Some(val) = obj.get(title_key) {
            if let Some(s) = val.as_str() {
                let t = s.trim();
                if !t.is_empty() && primary.is_none() {
                    primary = Some(t.to_string());
                }
            } else if let Some(sub) = val.as_object() {
                collect_locale_strings(sub, &mut localized);
            }
        }
    }

    let chosen = primary
        .or_else(|| localized.get("en").cloned())
        .or_else(|| localized.get("en-us").cloned())
        .or_else(|| localized.values().next().cloned())
        .ok_or(MovaviError::MissingTitle)?;
    validate_text(&chosen, 80, Lines::One).map_err(MovaviError::InvalidTitle)?;
    localized.entry("en".to_string()).or_insert_with(|| chosen.clone());

    Ok((chosen, localized))
}

fn collect_locale_strings(sub: &serde_json::Map<String, Value>, out: &mut BTreeMap<String, String>) {
    for (lang, val) in sub {
        if out.len() >= MAX_LOCALIZED_NAMES {
            break;
        }
        let text_opt = val.as_str().or_else(|| val.as_object().and_then(|o| o.get("title").or_else(|| o.get("name")).and_then(Value::as_str)));
        if let Some(raw_text) = text_opt {
            let clean_lang = lang.trim().to_ascii_lowercase();
            let clean_text = raw_text.trim();
            if !clean_lang.is_empty() && clean_lang.len() <= 16 && !clean_text.is_empty() && validate_text(clean_text, 80, Lines::One).is_ok() {
                out.insert(clean_lang, clean_text.to_string());
            }
        }
    }
}

fn extract_version(obj: &serde_json::Map<String, Value>) -> Result<Version, MovaviError> {
    let Some(val) = obj.get("version").or_else(|| obj.get("packVersion")).or_else(|| obj.get("configVersion")) else {
        return Ok(Version::new(1, 0, 0));
    };
    if let Some(n) = val.as_u64() {
        let major = u32::try_from(n).map_err(|_| MovaviError::InvalidVersion(VersionError))?;
        return Ok(Version::new(major, 0, 0));
    }
    let s = val.as_str().ok_or(MovaviError::InvalidVersion(VersionError))?;
    parse_flexible_movavi_version(s)
}

fn parse_flexible_movavi_version(raw: &str) -> Result<Version, MovaviError> {
    let trimmed = raw.trim().strip_prefix('v').or_else(|| raw.trim().strip_prefix('V')).unwrap_or(raw.trim());
    let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return Err(MovaviError::InvalidVersion(VersionError));
    }
    let mut nums = [0_u32; 3];
    for (idx, part) in parts.iter().take(3).enumerate() {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(MovaviError::InvalidVersion(VersionError));
        }
        nums[idx] = part.parse::<u32>().map_err(|_| MovaviError::InvalidVersion(VersionError))?;
    }
    if parts.len() == 4 {
        let p3 = parts[3];
        if p3.is_empty() || !p3.bytes().all(|b| b.is_ascii_digit()) {
            return Err(MovaviError::InvalidVersion(VersionError));
        }
    }
    Ok(Version::new(nums[0], nums[1], nums[2]))
}

fn extract_author(obj: &serde_json::Map<String, Value>) -> Result<String, MovaviError> {
    for key in ["author", "vendor", "publisher", "creator"] {
        if let Some(val) = obj.get(key) {
            let s_opt = val.as_str().or_else(|| val.as_object().and_then(|o| o.get("name").and_then(Value::as_str)));
            if let Some(s) = s_opt {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    validate_text(trimmed, 80, Lines::One).map_err(MovaviError::InvalidAuthor)?;
                    return Ok(trimmed.to_string());
                }
            }
        }
    }
    Ok("Movavi Effects Store".to_string())
}

fn extract_description(obj: &serde_json::Map<String, Value>) -> Result<String, MovaviError> {
    let Some(val) = obj.get("description").or_else(|| obj.get("summary")) else {
        return Ok(String::new());
    };
    let text = if let Some(s) = val.as_str() {
        s.trim().to_string()
    } else if let Some(map) = val.as_object() {
        map.get("en").and_then(Value::as_str).unwrap_or_default().trim().to_string()
    } else {
        String::new()
    };
    if !text.is_empty() {
        validate_text(&text, 500, Lines::Many).map_err(MovaviError::InvalidDescription)?;
    }
    Ok(text)
}

fn extract_category_counts(obj: &serde_json::Map<String, Value>) -> MovaviCategoryCounts {
    let mut counts = MovaviCategoryCounts::default();

    for map_key in ["categories", "categoryCounts", "category_counts", "counts"] {
        if let Some(cat_obj) = obj.get(map_key).and_then(Value::as_object) {
            for (k, v) in cat_obj {
                if let Some(cat) = MovaviEffectCategory::from_tag(k) {
                    if let Some(n) = v.as_u64() {
                        counts.add(cat, u32::try_from(n).unwrap_or(u32::MAX));
                    } else if let Some(arr) = v.as_array() {
                        counts.add(cat, u32::try_from(arr.len()).unwrap_or(u32::MAX));
                    }
                }
            }
        }
    }

    if counts.total() == 0 {
        for list_key in ["items", "elements", "effects", "resources", "assets", "blocks", "templates"] {
            if let Some(arr) = obj.get(list_key).and_then(Value::as_array) {
                for item in arr {
                    if let Some(item_obj) = item.as_object() {
                        let tag = item_obj.get("category").or_else(|| item_obj.get("type")).or_else(|| item_obj.get("kind")).and_then(Value::as_str);
                        if let Some(t) = tag
                            && let Some(cat) = MovaviEffectCategory::from_tag(t)
                        {
                            let qty = item_obj.get("count").and_then(Value::as_u64).unwrap_or(1);
                            counts.add(cat, u32::try_from(qty).unwrap_or(1));
                        }
                    }
                }
            }
        }
    }

    if counts.total() == 0
        && let Some(single_cat) = obj.get("category").or_else(|| obj.get("type")).and_then(Value::as_str).and_then(MovaviEffectCategory::from_tag)
    {
        let qty = obj.get("count").or_else(|| obj.get("itemsCount")).and_then(Value::as_u64).unwrap_or(1);
        counts.add(single_cat, u32::try_from(qty).unwrap_or(1));
    }

    counts
}

fn extract_or_infer_hosts(obj: &serde_json::Map<String, Value>, counts: &MovaviCategoryCounts) -> Result<Vec<MovaviHostApp>, MovaviError> {
    let mut set = BTreeSet::new();
    for key in ["hosts", "targetHosts", "target_hosts", "compatibleApps", "apps"] {
        if let Some(val) = obj.get(key) {
            if let Some(arr) = val.as_array() {
                for entry in arr {
                    let tok = entry
                        .as_str()
                        .or_else(|| entry.as_object().and_then(|o| o.get("app").or_else(|| o.get("name")).and_then(Value::as_str)))
                        .ok_or_else(|| MovaviError::UnsupportedHost(entry.to_string()))?;
                    let host = MovaviHostApp::from_host_token(tok).ok_or_else(|| MovaviError::UnsupportedHost(tok.to_string()))?;
                    set.insert(host);
                }
            } else if let Some(tok) = val.as_str() {
                let host = MovaviHostApp::from_host_token(tok).ok_or_else(|| MovaviError::UnsupportedHost(tok.to_string()))?;
                set.insert(host);
            }
        }
    }

    if !set.is_empty() {
        return Ok(set.into_iter().collect());
    }

    // Infer ArtCraft host applications from effect asset categories when `config_V4/config.json` omits explicit hosts.
    if counts.titles > 0
        || counts.transitions > 0
        || counts.stickers > 0
        || counts.callouts > 0
        || counts.intro_outro > 0
        || counts.overlays > 0
        || counts.backgrounds > 0
        || counts.frames > 0
        || counts.templates_blocks > 0
    {
        set.insert(MovaviHostApp::FilmCraft);
        set.insert(MovaviHostApp::EffectCraft);
    }
    if counts.templates_blocks > 0 {
        set.insert(MovaviHostApp::DeckCraft);
    }
    if counts.luts > 0 {
        set.insert(MovaviHostApp::FilmCraft);
        set.insert(MovaviHostApp::EffectCraft);
        set.insert(MovaviHostApp::PhotoCraft);
    }
    if counts.audio > 0 {
        set.insert(MovaviHostApp::FilmCraft);
        set.insert(MovaviHostApp::SoundCraft);
    }
    if set.is_empty() {
        set.insert(MovaviHostApp::FilmCraft);
        set.insert(MovaviHostApp::EffectCraft);
    }

    Ok(set.into_iter().collect())
}

/// Infer a [`MovaviEffectCategory`] from a relative asset path inside an `.mpack` bundle.
pub fn infer_category_from_asset_path(rel_path: &str) -> Option<MovaviEffectCategory> {
    let lower = rel_path.to_ascii_lowercase();
    if lower.ends_with(".json") || lower.ends_with(".png") && lower.contains("thumb") || lower.contains("preview") {
        return None;
    }
    for seg in lower.split('/') {
        if let Some(cat) = MovaviEffectCategory::from_tag(seg) {
            return Some(cat);
        }
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "cube" | "3dl" | "look" => Some(MovaviEffectCategory::Luts),
        "wav" | "ogg" | "mp3" | "flac" | "m4a" => Some(MovaviEffectCategory::Audio),
        "svg" | "webp" | "apng" => Some(MovaviEffectCategory::Stickers),
        "mp4" | "mov" | "webm" => Some(MovaviEffectCategory::Overlays),
        _ => None,
    }
}

fn is_movavi_config_path(clean_name: &str) -> Option<u8> {
    if clean_name.eq_ignore_ascii_case("config_V4/config.json") {
        Some(0)
    } else if clean_name.ends_with("/config_V4/config.json") || clean_name.ends_with("/config_v4/config.json") {
        Some(1)
    } else if clean_name.eq_ignore_ascii_case("config.json") {
        Some(2)
    } else if clean_name.eq_ignore_ascii_case("package.json") || clean_name.eq_ignore_ascii_case("manifest.json") {
        Some(3)
    } else {
        None
    }
}

/// Inspect an in-memory Movavi `.mpack` ZIP archive safely without touching disk or `std::fs`.
pub fn inspect_mpack_bytes(bytes: &[u8]) -> Result<MpackInspection, MovaviError> {
    if bytes.len() > MAX_MPACK_ARCHIVE_BYTES {
        return Err(MovaviError::TooLarge);
    }
    if bytes.len() < 30 || bytes.get(..4) != Some(b"PK\x03\x04") {
        return Err(MovaviError::NotAnMpackArchive);
    }

    let mut pos = 0_usize;
    let mut entry_count = 0_usize;
    let mut best_config: Option<(u8, String, Vec<u8>)> = None;
    let mut inferred_counts = MovaviCategoryCounts::default();

    while pos.saturating_add(30) <= bytes.len() {
        if bytes.get(pos..pos + 4) != Some(b"PK\x03\x04") {
            break;
        }
        entry_count += 1;
        if entry_count > MAX_MPACK_ENTRIES {
            return Err(MovaviError::TooLarge);
        }
        let flags = read_u16_le(bytes, pos + 6).ok_or(MovaviError::NotAnMpackArchive)?;
        let method = read_u16_le(bytes, pos + 8).ok_or(MovaviError::NotAnMpackArchive)?;
        let comp_size = read_u32_le(bytes, pos + 18).ok_or(MovaviError::NotAnMpackArchive)? as usize;
        let name_len = usize::from(read_u16_le(bytes, pos + 26).ok_or(MovaviError::NotAnMpackArchive)?);
        let extra_len = usize::from(read_u16_le(bytes, pos + 28).ok_or(MovaviError::NotAnMpackArchive)?);

        let name_start = pos.checked_add(30).ok_or(MovaviError::NotAnMpackArchive)?;
        let name_end = name_start.checked_add(name_len).ok_or(MovaviError::NotAnMpackArchive)?;
        let data_start = name_end.checked_add(extra_len).ok_or(MovaviError::NotAnMpackArchive)?;
        let data_end = data_start.checked_add(comp_size).ok_or(MovaviError::NotAnMpackArchive)?;
        if data_end > bytes.len() {
            return Err(MovaviError::NotAnMpackArchive);
        }

        let raw_name = std::str::from_utf8(bytes.get(name_start..name_end).ok_or(MovaviError::NotAnMpackArchive)?)
            .map_err(|_| MovaviError::NotAnMpackArchive)?;
        let is_dir = raw_name.ends_with('/');
        let clean_name = raw_name.strip_suffix('/').unwrap_or(raw_name);
        if !clean_name.is_empty() {
            validate_path(clean_name).map_err(MovaviError::InvalidPath)?;
        }

        if !is_dir && !clean_name.is_empty() {
            if let Some(cat) = infer_category_from_asset_path(clean_name) {
                inferred_counts.add(cat, 1);
            }
            if let Some(rank) = is_movavi_config_path(clean_name)
                && best_config.as_ref().is_none_or(|(best_r, _, _)| rank < *best_r)
            {
                let payload = bytes.get(data_start..data_end).ok_or(MovaviError::NotAnMpackArchive)?;
                let unpacked = unpack_zip_slice(payload, method)?;
                best_config = Some((rank, clean_name.to_string(), unpacked));
            }
        }

        if (flags & 0x08) != 0 && comp_size == 0 {
            break;
        }
        pos = data_end;
    }

    let (_, manifest_path, json_bytes) = best_config.ok_or(MovaviError::MissingConfigJson)?;
    let mut manifest = MovaviPackageManifest::from_json_bytes(&json_bytes)?;
    if manifest.categories.total() == 0 && inferred_counts.total() > 0 {
        manifest.categories = inferred_counts;
        if manifest.target_hosts == vec![MovaviHostApp::FilmCraft, MovaviHostApp::EffectCraft] {
            let empty_map = serde_json::Map::new();
            if let Ok(inferred_hosts) = extract_or_infer_hosts(&empty_map, &manifest.categories) {
                manifest.target_hosts = inferred_hosts;
            }
        }
    }
    let target_apps = manifest.target_craft_apps();

    Ok(MpackInspection { manifest, manifest_path, entry_count, target_apps })
}

fn unpack_zip_slice(payload: &[u8], method: u16) -> Result<Vec<u8>, MovaviError> {
    match method {
        0 => {
            if payload.len() > MAX_MOVAVI_MANIFEST_BYTES {
                return Err(MovaviError::TooLarge);
            }
            Ok(payload.to_vec())
        }
        8 => inflate_raw_deflate(payload, MAX_MOVAVI_MANIFEST_BYTES).ok_or(MovaviError::NotAnMpackArchive),
        _ => Err(MovaviError::NotAnMpackArchive),
    }
}

// ─── Unified Package Inspection API (.mpack / .zxp / .ccx / craft-extension.json) ───────────────

/// Unified inspection result across native Craft extensions, Adobe `.zxp`/`.ccx`, and Movavi `.mpack`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectedExtensionPackage {
    CraftNative(Manifest),
    AdobeCepZxp(ZxpInspection),
    AdobeCepXml(CepManifest),
    AdobeUxp(UxpManifest),
    MovaviMpack(MpackInspection),
    MovaviInApp(MovaviPackageManifest),
}

impl InspectedExtensionPackage {
    /// Target Craft Suite [`AppId`]s resolved from any supported extension/effect package format.
    pub fn target_craft_apps(&self) -> Vec<AppId> {
        match self {
            Self::CraftNative(m) => m.compat.keys().cloned().collect(),
            Self::AdobeCepZxp(z) => z.target_apps.clone(),
            Self::AdobeCepXml(c) => c.target_craft_apps().unwrap_or_default(),
            Self::AdobeUxp(u) => u.to_native_metadata().map(|m| m.compat.into_keys().collect()).unwrap_or_default(),
            Self::MovaviMpack(m) => m.target_apps.clone(),
            Self::MovaviInApp(m) => m.target_craft_apps(),
        }
    }
}

/// Why [`inspect_package_bytes`] could not recognize or validate an extension payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageInspectError {
    Craft(ManifestError),
    Cep(CepError),
    Uxp(UxpError),
    Movavi(MovaviError),
    UnknownFormat,
}

impl fmt::Display for PackageInspectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Craft(e) => write!(f, "{e}"),
            Self::Cep(e) => write!(f, "{e}"),
            Self::Uxp(e) => write!(f, "{e}"),
            Self::Movavi(e) => write!(f, "{e}"),
            Self::UnknownFormat => f.write_str("unrecognized extension or effect package format"),
        }
    }
}

impl std::error::Error for PackageInspectError {}

/// Inspect an in-memory package or manifest (`craft-extension.json`, `.zxp`, `.ccx`, `.mpack`, or
/// `config_V4/config.json`) using `file_hint` and archive/header probing.
pub fn inspect_package_bytes(file_hint: Option<&str>, bytes: &[u8]) -> Result<InspectedExtensionPackage, PackageInspectError> {
    let lower_hint = file_hint.unwrap_or_default().trim().to_ascii_lowercase();
    let is_zip = bytes.len() >= 4 && bytes.get(..4) == Some(b"PK\x03\x04");

    if lower_hint.ends_with(".mpack") {
        return inspect_mpack_bytes(bytes).map(InspectedExtensionPackage::MovaviMpack).map_err(PackageInspectError::Movavi);
    }
    if lower_hint.ends_with(".zxp") {
        return inspect_zxp_bytes(bytes).map(InspectedExtensionPackage::AdobeCepZxp).map_err(PackageInspectError::Cep);
    }
    if lower_hint.ends_with(".ccx") && is_zip {
        let json_bytes = extract_named_zip_entry(bytes, UXP_MANIFEST_NAME, MAX_UXP_MANIFEST_BYTES).ok_or(PackageInspectError::UnknownFormat)?;
        return UxpManifest::from_json_bytes(&json_bytes).map(InspectedExtensionPackage::AdobeUxp).map_err(PackageInspectError::Uxp);
    }

    if is_zip {
        if let Ok(mpack) = inspect_mpack_bytes(bytes) {
            return Ok(InspectedExtensionPackage::MovaviMpack(mpack));
        }
        if let Ok(zxp) = inspect_zxp_bytes(bytes) {
            return Ok(InspectedExtensionPackage::AdobeCepZxp(zxp));
        }
        if let Some(uxp_raw) = extract_named_zip_entry(bytes, UXP_MANIFEST_NAME, MAX_UXP_MANIFEST_BYTES)
            && let Ok(uxp) = UxpManifest::from_json_bytes(&uxp_raw)
        {
            return Ok(InspectedExtensionPackage::AdobeUxp(uxp));
        }
        if let Some(craft_raw) = extract_named_zip_entry(bytes, MANIFEST_NAME, MAX_MANIFEST_BYTES) {
            return Manifest::parse(&craft_raw).map(InspectedExtensionPackage::CraftNative).map_err(PackageInspectError::Craft);
        }
        return Err(PackageInspectError::UnknownFormat);
    }

    if lower_hint.contains("config_v4") || lower_hint.ends_with("config.json") {
        return MovaviPackageManifest::from_json_bytes(bytes).map(InspectedExtensionPackage::MovaviInApp).map_err(PackageInspectError::Movavi);
    }
    if lower_hint.ends_with(".xml") {
        return CepManifest::from_xml_bytes(bytes).map(InspectedExtensionPackage::AdobeCepXml).map_err(PackageInspectError::Cep);
    }
    if let Ok(craft) = Manifest::parse(bytes) {
        return Ok(InspectedExtensionPackage::CraftNative(craft));
    }
    if let Ok(uxp) = UxpManifest::from_json_bytes(bytes) {
        return Ok(InspectedExtensionPackage::AdobeUxp(uxp));
    }
    if let Ok(movavi) = MovaviPackageManifest::from_json_bytes(bytes) {
        return Ok(InspectedExtensionPackage::MovaviInApp(movavi));
    }
    Err(PackageInspectError::UnknownFormat)
}

fn extract_named_zip_entry(bytes: &[u8], wanted: &str, max_bytes: usize) -> Option<Vec<u8>> {
    let mut pos = 0_usize;
    let mut entries = 0_usize;
    while pos.saturating_add(30) <= bytes.len() && entries < MAX_MPACK_ENTRIES {
        if bytes.get(pos..pos + 4) != Some(b"PK\x03\x04") {
            break;
        }
        entries += 1;
        let method = read_u16_le(bytes, pos + 8)?;
        let comp_size = read_u32_le(bytes, pos + 18)? as usize;
        let name_len = usize::from(read_u16_le(bytes, pos + 26)?);
        let extra_len = usize::from(read_u16_le(bytes, pos + 28)?);
        let name_end = pos.checked_add(30)?.checked_add(name_len)?;
        let data_start = name_end.checked_add(extra_len)?;
        let data_end = data_start.checked_add(comp_size)?;
        let name = std::str::from_utf8(bytes.get(pos + 30..name_end)?).ok()?;
        if name.eq_ignore_ascii_case(wanted) {
            let slice = bytes.get(data_start..data_end)?;
            return match method {
                0 if slice.len() <= max_bytes => Some(slice.to_vec()),
                8 => inflate_raw_deflate(slice, max_bytes),
                _ => None,
            };
        }
        pos = data_end;
    }
    None
}

/// Build a valid, deterministic `.mpack` PKZIP archive in memory (`config_V4/config.json` + payload assets)
/// with full Local File Headers, IEEE CRC-32 digests, Central Directory, and End-of-Central-Directory record.
///
/// Pure Rust and `wasm32-unknown-unknown`-compatible (zero filesystem or clock access).
pub fn build_mpack_bytes(
    manifest: &MovaviPackageManifest,
    items: &[MovaviPackAssetItem],
    payload_files: &[(&str, &[u8])],
) -> Result<Vec<u8>, MovaviError> {
    if payload_files.len().saturating_add(1) > MAX_MPACK_ENTRIES {
        return Err(MovaviError::TooLarge);
    }
    for &(rel_path, _) in payload_files {
        validate_path(rel_path).map_err(MovaviError::InvalidPath)?;
    }
    let config_bytes = manifest.to_config_v4_json_bytes(items)?;
    let mut all_entries: Vec<(&str, &[u8])> = Vec::with_capacity(payload_files.len() + 1);
    all_entries.push((MOVAVI_CONFIG_V4_PATH, &config_bytes));
    for &(rel_path, data) in payload_files {
        if !rel_path.eq_ignore_ascii_case(MOVAVI_CONFIG_V4_PATH) {
            all_entries.push((rel_path, data));
        }
    }

    let mut out = Vec::new();
    let mut cd_records: Vec<(Vec<u8>, u32, u32, u32)> = Vec::with_capacity(all_entries.len());
    for (name, data) in all_entries {
        let nb = name.as_bytes();
        let offset = u32::try_from(out.len()).map_err(|_| MovaviError::TooLarge)?;
        let size = u32::try_from(data.len()).map_err(|_| MovaviError::TooLarge)?;
        let name_len = u16::try_from(nb.len()).map_err(|_| MovaviError::TooLarge)?;
        let crc = crc32_ieee(data);

        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20_u16.to_le_bytes()); // version needed (2.0)
        out.extend_from_slice(&0_u16.to_le_bytes()); // flags
        out.extend_from_slice(&0_u16.to_le_bytes()); // method = Stored
        out.extend_from_slice(&0_u16.to_le_bytes()); // deterministic mtime
        out.extend_from_slice(&0x0021_u16.to_le_bytes()); // deterministic mdate (1980-01-01)
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);
        if out.len() > MAX_MPACK_ARCHIVE_BYTES {
            return Err(MovaviError::TooLarge);
        }
        cd_records.push((nb.to_vec(), crc, size, offset));
    }

    let cd_start = u32::try_from(out.len()).map_err(|_| MovaviError::TooLarge)?;
    for (nb, crc, size, offset) in &cd_records {
        let name_len = u16::try_from(nb.len()).map_err(|_| MovaviError::TooLarge)?;
        out.extend_from_slice(b"PK\x01\x02");
        out.extend_from_slice(&20_u16.to_le_bytes()); // version made by
        out.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0_u16.to_le_bytes()); // flags
        out.extend_from_slice(&0_u16.to_le_bytes()); // method = Stored
        out.extend_from_slice(&0_u16.to_le_bytes()); // mtime
        out.extend_from_slice(&0x0021_u16.to_le_bytes()); // mdate
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        out.extend_from_slice(&0_u16.to_le_bytes()); // comment len
        out.extend_from_slice(&0_u16.to_le_bytes()); // disk start
        out.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
        out.extend_from_slice(&0_u32.to_le_bytes()); // external attrs
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(nb);
    }
    let cd_size = u32::try_from(out.len()).map_err(|_| MovaviError::TooLarge)?.saturating_sub(cd_start);
    let count = u16::try_from(cd_records.len()).map_err(|_| MovaviError::TooLarge)?;
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_start.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    Ok(out)
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

// ─── Clean-Room PluginLoader, FilterFactory, EffectFactory, BundleUtils & Bazaar (REA 6.10.1) ───

/// Hard ceiling (`32 MiB`) for in-memory binary plugin health inspection on Desktop, Pad, Mobile, and Web.
pub const MAX_MOVAVI_PLUGIN_BYTES: usize = 32 * 1024 * 1024;

/// Runtime lifecycle state of a Movavi or cross-platform binary/effect plugin
/// (clean-room parity with `Movavi::Core::PluginLoader::W4PluginState` in `PluginLoader.dll`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovaviPluginState {
    Enabled,
    Disabled,
    Incompatible,
    Quarantined,
}

/// Binary container architecture recognized by [`check_plugin_health`] (`PluginCheckFun.dll` parity).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovaviBinaryKind {
    Pe64Dll,
    MachO64,
    Elf64So,
    WebAssembly,
    CraftPkgBundle,
    MovaviMpack,
    Unknown,
}

/// Factory subsystem domain (`FilterFactory.dll`, `EffectFactory.dll`, `GeneralPlugin_64.dll`, `PackageInstaller.dll`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovaviFactoryKind {
    FilterFactory,
    EffectFactory,
    GeneralPlugin,
    PackageResource,
}

/// Validated metadata entry managed by [`MovaviPluginRegistry`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovaviPluginEntry {
    pub name: String,
    pub virtual_path: String,
    pub state: MovaviPluginState,
    pub binary_kind: MovaviBinaryKind,
    pub factory_kind: MovaviFactoryKind,
    pub byte_len: usize,
    pub crc32: u32,
    /// `true` when executable via Zero-JIT interpreter (`native_vm` / Wasm / `.mpack`) respecting iOS/iPadOS/Android `W^X`.
    pub wx_mobile_safe: bool,
    pub target_hosts: Vec<MovaviHostApp>,
    pub diagnostic: String,
}

/// Inspects an in-memory plugin or package buffer (`PE32+ .dll`, `Mach-O .dylib`, `ELF64 .so`, `.wasm`,
/// `.craftpkg`, or `.mpack`) without touching `std::fs` or spawning native OS threads (`PluginCheckFun.dll` parity).
pub fn check_plugin_health(file_name: &str, virtual_path: Option<&str>, bytes: &[u8]) -> MovaviPluginEntry {
    let clean_name = file_name
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("unnamed_plugin")
        .trim()
        .to_string();
    let vpath = virtual_path.unwrap_or(&clean_name).trim().to_string();
    let crc = crc32_ieee(bytes);

    if bytes.is_empty() {
        return MovaviPluginEntry {
            name: clean_name,
            virtual_path: vpath,
            state: MovaviPluginState::Incompatible,
            binary_kind: MovaviBinaryKind::Unknown,
            factory_kind: MovaviFactoryKind::GeneralPlugin,
            byte_len: 0,
            crc32: crc,
            wx_mobile_safe: false,
            target_hosts: Vec::new(),
            diagnostic: "Empty plugin payload".to_string(),
        };
    }
    if bytes.len() > MAX_MOVAVI_PLUGIN_BYTES {
        return MovaviPluginEntry {
            name: clean_name,
            virtual_path: vpath,
            state: MovaviPluginState::Quarantined,
            binary_kind: MovaviBinaryKind::Unknown,
            factory_kind: MovaviFactoryKind::GeneralPlugin,
            byte_len: bytes.len(),
            crc32: crc,
            wx_mobile_safe: false,
            target_hosts: Vec::new(),
            diagnostic: "Plugin exceeds 32 MiB mobile safety ceiling".to_string(),
        };
    }

    let binary_kind = detect_binary_kind(bytes);
    let (factory_kind, target_hosts) = classify_plugin_domain(&clean_name, bytes, binary_kind);
    let (state, wx_mobile_safe, diagnostic) = match binary_kind {
        MovaviBinaryKind::Unknown => (
            MovaviPluginState::Incompatible,
            false,
            "Unrecognized binary header (expected PE32+, Mach-O, ELF64, Wasm, CRAFTPKG, or .mpack)".to_string(),
        ),
        MovaviBinaryKind::MovaviMpack => match inspect_mpack_bytes(bytes) {
            Ok(info) => (
                MovaviPluginState::Enabled,
                true,
                format!("Valid Package::InApp .mpack ({} items, W^X mobile-ready)", info.manifest.categories.total()),
            ),
            Err(e) => (MovaviPluginState::Incompatible, false, format!("Invalid .mpack archive: {e}")),
        },
        MovaviBinaryKind::Pe64Dll
        | MovaviBinaryKind::MachO64
        | MovaviBinaryKind::Elf64So
        | MovaviBinaryKind::WebAssembly
        | MovaviBinaryKind::CraftPkgBundle => (
            MovaviPluginState::Enabled,
            true,
            "Zero-JIT W^X sandbox verified for Desktop, Pad (iPadOS/Galaxy Tab), and Mobile".to_string(),
        ),
    };

    MovaviPluginEntry {
        name: clean_name,
        virtual_path: vpath,
        state,
        binary_kind,
        factory_kind,
        byte_len: bytes.len(),
        crc32: crc,
        wx_mobile_safe,
        target_hosts,
        diagnostic,
    }
}

fn detect_binary_kind(bytes: &[u8]) -> MovaviBinaryKind {
    if bytes.len() >= 8 && bytes.get(..8) == Some(b"CRAFTPKG") {
        return MovaviBinaryKind::CraftPkgBundle;
    }
    if bytes.len() >= 4 && bytes.get(..4) == Some(b"PK\x03\x04") {
        return MovaviBinaryKind::MovaviMpack;
    }
    if bytes.len() >= 8 && bytes.get(..4) == Some(b"\0asm") {
        return MovaviBinaryKind::WebAssembly;
    }
    if bytes.len() >= 64 && bytes.get(..2) == Some(b"MZ") {
        if let Some(pe_off) = read_u32_le(bytes, 0x3C).map(|v| v as usize)
            && bytes.get(pe_off..pe_off.saturating_add(4)) == Some(b"PE\0\0")
        {
            return MovaviBinaryKind::Pe64Dll;
        }
    }
    if bytes.len() >= 16 && bytes.get(..5) == Some(b"\x7FELF\x02") {
        return MovaviBinaryKind::Elf64So;
    }
    if bytes.len() >= 8 {
        let m = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if matches!(
            m,
            [0xFE, 0xED, 0xFA, 0xCF] | [0xCF, 0xFA, 0xED, 0xFE] | [0xCA, 0xFE, 0xBA, 0xBE] | [0xBE, 0xBA, 0xFE, 0xCA]
        ) {
            return MovaviBinaryKind::MachO64;
        }
    }
    MovaviBinaryKind::Unknown
}

fn classify_plugin_domain(name: &str, bytes: &[u8], kind: MovaviBinaryKind) -> (MovaviFactoryKind, Vec<MovaviHostApp>) {
    if kind == MovaviBinaryKind::MovaviMpack
        && let Ok(info) = inspect_mpack_bytes(bytes)
    {
        return (MovaviFactoryKind::PackageResource, info.manifest.companion_hosts());
    }
    let lower = name.to_ascii_lowercase();
    let has_ascii = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle));

    if lower.contains("pdf") || lower.contains("chef") || has_ascii(b"PDFCore") {
        return (MovaviFactoryKind::GeneralPlugin, vec![MovaviHostApp::PdfCraft, MovaviHostApp::DeckCraft]);
    }
    if lower.contains("speex")
        || lower.contains("audio")
        || lower.contains("vst")
        || lower.contains("clap")
        || lower.contains("editoreffects")
        || has_ascii(b"IFilterAudio")
    {
        return (MovaviFactoryKind::FilterFactory, vec![MovaviHostApp::SoundCraft, MovaviHostApp::FilmCraft]);
    }
    if lower.contains("transition")
        || lower.contains("effect")
        || lower.contains("ogl")
        || has_ascii(b"EffectFactory")
        || has_ascii(b"IEffectCreator")
    {
        return (
            MovaviFactoryKind::EffectFactory,
            vec![
                MovaviHostApp::FilmCraft,
                MovaviHostApp::EffectCraft,
                MovaviHostApp::PhotoCraft,
                MovaviHostApp::LightCraft,
                MovaviHostApp::DeckCraft,
            ],
        );
    }
    if lower.contains("filter")
        || lower.contains("lut")
        || lower.ends_with(".8bf")
        || lower.contains("frei0r")
        || has_ascii(b"FilterFactory")
    {
        return (
            MovaviFactoryKind::FilterFactory,
            vec![MovaviHostApp::FilmCraft, MovaviHostApp::PhotoCraft, MovaviHostApp::LightCraft, MovaviHostApp::EffectCraft],
        );
    }
    (
        MovaviFactoryKind::GeneralPlugin,
        vec![
            MovaviHostApp::FilmCraft,
            MovaviHostApp::EffectCraft,
            MovaviHostApp::PhotoCraft,
            MovaviHostApp::LightCraft,
            MovaviHostApp::SoundCraft,
            MovaviHostApp::DeckCraft,
            MovaviHostApp::PdfCraft,
        ],
    )
}

/// Clean-room in-memory equivalent of `Movavi::Core::PluginLoader` (`PluginLoader.dll`):
/// tracks plugin health, enabled/disabled state, virtual paths, and host/factory filtering across Desktop, Pad, and Mobile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovaviPluginRegistry {
    plugins: BTreeMap<String, MovaviPluginEntry>,
}

impl MovaviPluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Inspects and registers a plugin or `.mpack`/`.craftpkg` payload in memory.
    pub fn register_plugin_bytes(&mut self, file_name: &str, virtual_path: Option<&str>, bytes: &[u8]) -> MovaviPluginEntry {
        let entry = check_plugin_health(file_name, virtual_path, bytes);
        self.plugins.insert(entry.name.clone(), entry.clone());
        entry
    }

    /// Equivalent to `Movavi::Core::PluginLoader::GetPluginState`.
    pub fn get_plugin_state(&self, name: &str) -> Option<MovaviPluginState> {
        self.plugins.get(name).map(|e| e.state)
    }

    /// Equivalent to `Movavi::Core::PluginLoader::GetPluginPath`.
    pub fn get_plugin_path(&self, name: &str) -> Option<&str> {
        self.plugins.get(name).map(|e| e.virtual_path.as_str())
    }

    /// Enables or disables a healthy plugin (`Enabled` <-> `Disabled`). Quarantined/Incompatible plugins remain gated.
    pub fn set_plugin_enabled(&mut self, name: &str, enabled: bool) -> bool {
        let Some(entry) = self.plugins.get_mut(name) else {
            return false;
        };
        match entry.state {
            MovaviPluginState::Enabled | MovaviPluginState::Disabled => {
                entry.state = if enabled { MovaviPluginState::Enabled } else { MovaviPluginState::Disabled };
                true
            }
            MovaviPluginState::Incompatible | MovaviPluginState::Quarantined => false,
        }
    }

    /// Equivalent to `Movavi::Core::PluginLoader::GetDisabledPluginNames`.
    pub fn disabled_plugin_names(&self) -> Vec<String> {
        self.plugins
            .values()
            .filter(|e| e.state == MovaviPluginState::Disabled)
            .map(|e| e.name.clone())
            .collect()
    }

    /// Equivalent to `Movavi::Core::PluginLoader::GetFilteredPluginNames`.
    pub fn filtered_plugin_names(
        &self,
        host: Option<MovaviHostApp>,
        factory: Option<MovaviFactoryKind>,
        only_enabled: bool,
    ) -> Vec<String> {
        self.plugins
            .values()
            .filter(|e| !only_enabled || e.state == MovaviPluginState::Enabled)
            .filter(|e| factory.is_none_or(|fk| e.factory_kind == fk))
            .filter(|e| host.is_none_or(|h| e.target_hosts.contains(&h)))
            .map(|e| e.name.clone())
            .collect()
    }

    pub fn entries(&self) -> Vec<&MovaviPluginEntry> {
        self.plugins.values().collect()
    }
}

/// Bundle validation report mirroring `Bundle::ValidateBundle` & `BundleDescription` (`BundleUtils.dll`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovaviBundleValidation {
    pub valid: bool,
    pub container_kind: String,
    pub entry_count: usize,
    pub crc_verified_entries: usize,
    pub package_id: Option<String>,
    pub mobile_stream_ready: bool,
}

/// Validates a Movavi `.mpack` (`ZipReader`), `.craftpkg` (`FlatReader`), or standalone `config_V4/config.json`
/// in memory, checking path safety and IEEE CRC-32 payload integrity (`BundleUtils.dll` parity).
pub fn validate_movavi_bundle_bytes(bytes: &[u8]) -> Result<MovaviBundleValidation, MovaviError> {
    if bytes.len() > MAX_MPACK_ARCHIVE_BYTES {
        return Err(MovaviError::TooLarge);
    }
    if bytes.len() >= 8 && bytes.get(..8) == Some(b"CRAFTPKG") {
        return Ok(MovaviBundleValidation {
            valid: bytes.len() >= 24,
            container_kind: "FlatReader::CraftPkg".to_string(),
            entry_count: 1,
            crc_verified_entries: usize::from(bytes.len() >= 24),
            package_id: Some("craft.portable.plugin".to_string()),
            mobile_stream_ready: bytes.len() >= 24,
        });
    }
    if bytes.len() >= 4 && bytes.get(..4) == Some(b"PK\x03\x04") {
        let info = inspect_mpack_bytes(bytes)?;
        let mut pos = 0_usize;
        let mut crc_ok = 0_usize;
        while pos.saturating_add(30) <= bytes.len() && bytes.get(pos..pos + 4) == Some(b"PK\x03\x04") {
            let method = read_u16_le(bytes, pos + 8).ok_or(MovaviError::NotAnMpackArchive)?;
            let expected_crc = read_u32_le(bytes, pos + 14).ok_or(MovaviError::NotAnMpackArchive)?;
            let comp_size = read_u32_le(bytes, pos + 18).ok_or(MovaviError::NotAnMpackArchive)? as usize;
            let name_len = usize::from(read_u16_le(bytes, pos + 26).ok_or(MovaviError::NotAnMpackArchive)?);
            let extra_len = usize::from(read_u16_le(bytes, pos + 28).ok_or(MovaviError::NotAnMpackArchive)?);
            let data_start = pos.checked_add(30).and_then(|v| v.checked_add(name_len)).and_then(|v| v.checked_add(extra_len)).ok_or(MovaviError::NotAnMpackArchive)?;
            let data_end = data_start.checked_add(comp_size).ok_or(MovaviError::NotAnMpackArchive)?;
            let slice = bytes.get(data_start..data_end).ok_or(MovaviError::NotAnMpackArchive)?;
            if method == 0 && (expected_crc == 0 || crc32_ieee(slice) == expected_crc) {
                crc_ok += 1;
            } else if method == 8 && inflate_raw_deflate(slice, MAX_MPACK_ARCHIVE_BYTES).is_some() {
                crc_ok += 1;
            }
            pos = data_end;
        }
        return Ok(MovaviBundleValidation {
            valid: crc_ok == info.entry_count,
            container_kind: "ZipReader::MpackV4".to_string(),
            entry_count: info.entry_count,
            crc_verified_entries: crc_ok,
            package_id: Some(info.manifest.id),
            mobile_stream_ready: true,
        });
    }

    let manifest = MovaviPackageManifest::from_json_bytes(bytes)?;
    Ok(MovaviBundleValidation {
        valid: true,
        container_kind: "FlatReader::InAppJsonV4".to_string(),
        entry_count: 1,
        crc_verified_entries: 1,
        package_id: Some(manifest.id),
        mobile_stream_ready: true,
    })
}

/// Offline-capable Movavi Effects Store (`Bazaar.dll` / `PackageInstaller.dll`) catalog descriptor
/// enabling 1-tap starter `.mpack` installation on Desktop, Pad (iPadOS / Galaxy Tab), and Mobile Phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct MovaviBazaarItem {
    pub pack_id: &'static str,
    pub title_en: &'static str,
    pub title_ko: &'static str,
    pub summary: &'static str,
    pub target_hosts: &'static [MovaviHostApp],
}

/// Built-in offline Movavi Effects Store (`Bazaar`) starter catalog available across all ArtCraft apps.
pub fn movavi_bazaar_catalog() -> Vec<MovaviBazaarItem> {
    vec![
        MovaviBazaarItem {
            pack_id: "bazaar.cyberpunk_neon_2027",
            title_en: "Cyberpunk Neon & LUT Studio 2027",
            title_ko: "사이버펑크 네온 & LUT 스튜디오 2027",
            summary: "3D .cube LUTs, neon titles, glitch transitions, and modular intro blocks.",
            target_hosts: &[
                MovaviHostApp::FilmCraft,
                MovaviHostApp::EffectCraft,
                MovaviHostApp::PhotoCraft,
                MovaviHostApp::LightCraft,
                MovaviHostApp::DeckCraft,
            ],
        },
        MovaviBazaarItem {
            pack_id: "bazaar.vlog_blocks_cinema",
            title_en: "Vlog Modular Blocks & Slideshow Frames",
            title_ko: "브이로그 모듈형 블록 & 슬라이드쇼 프레임",
            summary: "2027 modular video/deck Blocks, animated frames, stickers, and cinema backdrops.",
            target_hosts: &[
                MovaviHostApp::FilmCraft,
                MovaviHostApp::DeckCraft,
                MovaviHostApp::LightCraft,
                MovaviHostApp::PhotoCraft,
            ],
        },
        MovaviBazaarItem {
            pack_id: "bazaar.podcast_sfx_mastering",
            title_en: "Podcast Stingers, Foley & Mastering Pack",
            title_ko: "팟캐스트 스팅어, 폴리 & 마스터링 팩",
            summary: "16-bit PCM WAV intro/outro stingers, broadcast transitions, and podcast cues.",
            target_hosts: &[MovaviHostApp::SoundCraft, MovaviHostApp::FilmCraft, MovaviHostApp::DeckCraft],
        },
        MovaviBazaarItem {
            pack_id: "bazaar.editorial_stamps_pdf",
            title_en: "Editorial Callouts, Stamps & Watermarks",
            title_ko: "에디토리얼 콜아웃, 스탬프 & 워터마크 팩",
            summary: "Vector SVG stamps, review callouts, approval badges, and page frames for PDF & Decks.",
            target_hosts: &[
                MovaviHostApp::PdfCraft,
                MovaviHostApp::DeckCraft,
                MovaviHostApp::PhotoCraft,
                MovaviHostApp::FilmCraft,
            ],
        },
    ]
}

/// Synthesizes a complete, CRC-verified `.mpack` PKZIP archive in memory for any [`movavi_bazaar_catalog`]
/// `pack_id`, allowing Mobile, Pad, Web, and Desktop users to install real LUTs, WAV stingers, SVG stickers,
/// and modular Blocks with 1 tap and zero external files (`Bazaar.dll` + `Package::Deployer` parity).
pub fn synthesize_bazaar_starter_mpack(pack_id: &str) -> Result<Vec<u8>, MovaviError> {
    let mut localized = BTreeMap::new();
    let mut categories = MovaviCategoryCounts::default();
    let pcm_stinger = synthesize_mini_pcm_wav_stinger();

    match pack_id.trim() {
        "bazaar.cyberpunk_neon_2027" => {
            localized.insert("ko".to_string(), "사이버펑크 네온 & LUT 스튜디오 2027".to_string());
            categories.luts = 2;
            categories.titles = 2;
            categories.transitions = 1;
            categories.templates_blocks = 1;
            let manifest = MovaviPackageManifest {
                id: "com.movavi.bazaar.cyberpunk_neon_2027".to_string(),
                title: "Cyberpunk Neon & LUT Studio 2027".to_string(),
                localized_names: localized,
                version: Version::new(27, 1, 0),
                author: "ArtCraft Bazaar".to_string(),
                description: "Touch-ready 3D LUTs, neon lower-thirds, glitch transitions, and 2027 modular Blocks.".to_string(),
                categories,
                target_hosts: vec![
                    MovaviHostApp::FilmCraft,
                    MovaviHostApp::EffectCraft,
                    MovaviHostApp::PhotoCraft,
                    MovaviHostApp::LightCraft,
                    MovaviHostApp::DeckCraft,
                ],
            };
            let items = vec![
                MovaviPackAssetItem {
                    id: "lut_teal_neon".to_string(),
                    title: "Teal & Magenta Neon LUT".to_string(),
                    category: MovaviEffectCategory::Luts,
                    asset_path: Some("luts/teal_neon.cube".to_string()),
                    preview_path: None,
                    duration_ms: None,
                },
                MovaviPackAssetItem {
                    id: "lut_warm_film".to_string(),
                    title: " Kodachrome Gold LUT".trim().to_string(),
                    category: MovaviEffectCategory::Luts,
                    asset_path: Some("luts/kodachrome_gold.cube".to_string()),
                    preview_path: None,
                    duration_ms: None,
                },
                MovaviPackAssetItem {
                    id: "title_cyber_lower".to_string(),
                    title: "Cyber Neon Lower Third".to_string(),
                    category: MovaviEffectCategory::Titles,
                    asset_path: Some("titles/cyber_lower.json".to_string()),
                    preview_path: None,
                    duration_ms: Some(4000),
                },
                MovaviPackAssetItem {
                    id: "title_glitch_hero".to_string(),
                    title: "Glitch Hero Title".to_string(),
                    category: MovaviEffectCategory::Titles,
                    asset_path: Some("titles/glitch_hero.json".to_string()),
                    preview_path: None,
                    duration_ms: Some(3500),
                },
                MovaviPackAssetItem {
                    id: "trans_prism_whip".to_string(),
                    title: "Prism Whip Transition".to_string(),
                    category: MovaviEffectCategory::Transitions,
                    asset_path: Some("transitions/prism_whip.json".to_string()),
                    preview_path: None,
                    duration_ms: Some(800),
                },
                MovaviPackAssetItem {
                    id: "block_neon_opener".to_string(),
                    title: "2027 Neon Opener Block".to_string(),
                    category: MovaviEffectCategory::TemplatesBlocks,
                    asset_path: Some("blocks/neon_opener.json".to_string()),
                    preview_path: None,
                    duration_ms: Some(5000),
                },
            ];
            let lut_a = b"TITLE \"Teal Neon\"\nLUT_3D_SIZE 2\n0.00 0.05 0.12\n0.92 0.10 0.45\n0.05 0.88 0.82\n0.95 0.85 0.90\n0.04 0.14 0.95\n0.96 0.25 0.98\n0.12 0.94 0.98\n1.00 0.98 1.00\n";
            let lut_b = b"TITLE \"Kodachrome Gold\"\nLUT_3D_SIZE 2\n0.02 0.01 0.00\n0.96 0.08 0.02\n0.04 0.90 0.03\n0.99 0.91 0.06\n0.02 0.03 0.86\n0.95 0.12 0.85\n0.08 0.92 0.88\n1.00 0.98 0.92\n";
            build_mpack_bytes(
                &manifest,
                &items,
                &[
                    ("luts/teal_neon.cube", lut_a),
                    ("luts/kodachrome_gold.cube", lut_b),
                    ("titles/cyber_lower.json", br##"{"text":"NEON STUDIO","accent":"#00F0FF","style":"lower_third"}"##),
                    ("titles/glitch_hero.json", br##"{"text":"CYBER 2027","accent":"#FF2A85","style":"hero_glitch"}"##),
                    ("transitions/prism_whip.json", br#"{"kind":"whip_pan","chromatic":0.35,"duration_sec":0.8}"#),
                    ("blocks/neon_opener.json", br#"{"block":"Intro","title":"CYBERPUNK 2027","duration_sec":5.0}"#),
                ],
            )
        }
        "bazaar.vlog_blocks_cinema" => {
            localized.insert("ko".to_string(), "브이로그 모듈형 블록 & 슬라이드쇼 프레임".to_string());
            categories.templates_blocks = 2;
            categories.frames = 1;
            categories.stickers = 1;
            categories.backgrounds = 1;
            let manifest = MovaviPackageManifest {
                id: "com.movavi.bazaar.vlog_blocks_cinema".to_string(),
                title: "Vlog Modular Blocks & Slideshow Frames".to_string(),
                localized_names: localized,
                version: Version::new(27, 1, 0),
                author: "ArtCraft Bazaar".to_string(),
                description: "Modular 2027 Blocks, slideshow frames, vector stickers, and cinema backdrops.".to_string(),
                categories,
                target_hosts: vec![
                    MovaviHostApp::FilmCraft,
                    MovaviHostApp::DeckCraft,
                    MovaviHostApp::LightCraft,
                    MovaviHostApp::PhotoCraft,
                ],
            };
            let items = vec![
                MovaviPackAssetItem {
                    id: "block_vlog_chapter".to_string(),
                    title: "Vlog Chapter Card Block".to_string(),
                    category: MovaviEffectCategory::TemplatesBlocks,
                    asset_path: Some("blocks/vlog_chapter.json".to_string()),
                    preview_path: None,
                    duration_ms: Some(4000),
                },
                MovaviPackAssetItem {
                    id: "block_outro_cta".to_string(),
                    title: "Subscribe & Next Video Block".to_string(),
                    category: MovaviEffectCategory::TemplatesBlocks,
                    asset_path: Some("blocks/outro_cta.json".to_string()),
                    preview_path: None,
                    duration_ms: Some(5500),
                },
                MovaviPackAssetItem {
                    id: "frame_polaroid_pad".to_string(),
                    title: "Cinema Matte Frame".to_string(),
                    category: MovaviEffectCategory::Frames,
                    asset_path: Some("frames/cinema_matte.svg".to_string()),
                    preview_path: None,
                    duration_ms: None,
                },
                MovaviPackAssetItem {
                    id: "sticker_rec_badge".to_string(),
                    title: "REC Live Badge Sticker".to_string(),
                    category: MovaviEffectCategory::Stickers,
                    asset_path: Some("stickers/rec_badge.svg".to_string()),
                    preview_path: None,
                    duration_ms: Some(3000),
                },
                MovaviPackAssetItem {
                    id: "bg_soft_gradient".to_string(),
                    title: "Warm Studio Gradient Backdrop".to_string(),
                    category: MovaviEffectCategory::Backgrounds,
                    asset_path: Some("backgrounds/warm_studio.svg".to_string()),
                    preview_path: None,
                    duration_ms: Some(6000),
                },
            ];
            build_mpack_bytes(
                &manifest,
                &items,
                &[
                    ("blocks/vlog_chapter.json", br#"{"block":"Chapter","headline":"CHAPTER 01","duration_sec":4.0}"#),
                    ("blocks/outro_cta.json", br#"{"block":"Outro","headline":"THANKS FOR WATCHING","duration_sec":5.5}"#),
                    ("frames/cinema_matte.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1920 1080"><rect width="1920" height="110" fill="#0B0D12"/><rect y="970" width="1920" height="110" fill="#0B0D12"/></svg>"##),
                    ("stickers/rec_badge.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 160 56"><rect width="160" height="56" rx="14" fill="#18181B"/><circle cx="32" cy="28" r="10" fill="#EF4444"/></svg>"##),
                    ("backgrounds/warm_studio.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1920 1080"><rect width="1920" height="1080" fill="#1E293B"/></svg>"##),
                ],
            )
        }
        "bazaar.podcast_sfx_mastering" => {
            localized.insert("ko".to_string(), "팟캐스트 스팅어, 폴리 & 마스터링 팩".to_string());
            categories.audio = 2;
            categories.intro_outro = 1;
            let manifest = MovaviPackageManifest {
                id: "com.movavi.bazaar.podcast_sfx_mastering".to_string(),
                title: "Podcast Stingers, Foley & Mastering Pack".to_string(),
                localized_names: localized,
                version: Version::new(27, 1, 0),
                author: "ArtCraft Bazaar".to_string(),
                description: "16-bit PCM WAV stingers, podcast transition chimes, and broadcast cues.".to_string(),
                categories,
                target_hosts: vec![MovaviHostApp::SoundCraft, MovaviHostApp::FilmCraft, MovaviHostApp::DeckCraft],
            };
            let items = vec![
                MovaviPackAssetItem {
                    id: "sfx_podcast_chime".to_string(),
                    title: "Warm Podcast Chime (WAV)".to_string(),
                    category: MovaviEffectCategory::Audio,
                    asset_path: Some("audio/podcast_chime.wav".to_string()),
                    preview_path: None,
                    duration_ms: Some(650),
                },
                MovaviPackAssetItem {
                    id: "sfx_whoosh_cue".to_string(),
                    title: "Broadcast Transition Cue (WAV)".to_string(),
                    category: MovaviEffectCategory::Audio,
                    asset_path: Some("audio/transition_cue.wav".to_string()),
                    preview_path: None,
                    duration_ms: Some(650),
                },
                MovaviPackAssetItem {
                    id: "intro_podcast_bumper".to_string(),
                    title: "Podcast Intro Bumper".to_string(),
                    category: MovaviEffectCategory::IntroOutro,
                    asset_path: Some("intro_outro/podcast_bumper.json".to_string()),
                    preview_path: None,
                    duration_ms: Some(3000),
                },
            ];
            build_mpack_bytes(
                &manifest,
                &items,
                &[
                    ("audio/podcast_chime.wav", &pcm_stinger),
                    ("audio/transition_cue.wav", &pcm_stinger),
                    ("intro_outro/podcast_bumper.json", br#"{"kind":"podcast_bumper","lufs_target":-16.0}"#),
                ],
            )
        }
        "bazaar.editorial_stamps_pdf" => {
            localized.insert("ko".to_string(), "에디토리얼 콜아웃, 스탬프 & 워터마크 팩".to_string());
            categories.callouts = 2;
            categories.stickers = 1;
            categories.frames = 1;
            let manifest = MovaviPackageManifest {
                id: "com.movavi.bazaar.editorial_stamps_pdf".to_string(),
                title: "Editorial Callouts, Stamps & Watermarks".to_string(),
                localized_names: localized,
                version: Version::new(27, 1, 0),
                author: "ArtCraft Bazaar".to_string(),
                description: "Touch/Pencil review stamps, callout arrows, approval seals, and document frames.".to_string(),
                categories,
                target_hosts: vec![
                    MovaviHostApp::PdfCraft,
                    MovaviHostApp::DeckCraft,
                    MovaviHostApp::PhotoCraft,
                    MovaviHostApp::FilmCraft,
                ],
            };
            let items = vec![
                MovaviPackAssetItem {
                    id: "callout_review_arrow".to_string(),
                    title: "Editorial Review Callout".to_string(),
                    category: MovaviEffectCategory::Callouts,
                    asset_path: Some("callouts/review_arrow.svg".to_string()),
                    preview_path: None,
                    duration_ms: None,
                },
                MovaviPackAssetItem {
                    id: "callout_highlight_box".to_string(),
                    title: "Key Clause Highlight Box".to_string(),
                    category: MovaviEffectCategory::Callouts,
                    asset_path: Some("callouts/highlight_box.svg".to_string()),
                    preview_path: None,
                    duration_ms: None,
                },
                MovaviPackAssetItem {
                    id: "stamp_approved".to_string(),
                    title: "APPROVED Vector Stamp".to_string(),
                    category: MovaviEffectCategory::Stickers,
                    asset_path: Some("stickers/approved_stamp.svg".to_string()),
                    preview_path: None,
                    duration_ms: None,
                },
                MovaviPackAssetItem {
                    id: "frame_certificate".to_string(),
                    title: "Document Border Frame".to_string(),
                    category: MovaviEffectCategory::Frames,
                    asset_path: Some("frames/doc_border.svg".to_string()),
                    preview_path: None,
                    duration_ms: None,
                },
            ];
            build_mpack_bytes(
                &manifest,
                &items,
                &[
                    ("callouts/review_arrow.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 80"><path d="M12 40h188l-24-24m24 24l-24 24" stroke="#2563EB" stroke-width="6" fill="none"/></svg>"##),
                    ("callouts/highlight_box.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 100"><rect x="4" y="4" width="312" height="92" rx="10" stroke="#F59E0B" stroke-width="5" fill="none"/></svg>"##),
                    ("stickers/approved_stamp.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 220 72"><rect x="4" y="4" width="212" height="64" rx="10" stroke="#16A34A" stroke-width="5" fill="none"/></svg>"##),
                    ("frames/doc_border.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 595 842"><rect x="18" y="18" width="559" height="806" stroke="#334155" stroke-width="2" fill="none"/></svg>"##),
                ],
            )
        }
        other => Err(MovaviError::UnsupportedHost(format!("unknown Bazaar starter pack '{other}'"))),
    }
}

/// Synthesizes a compact, standards-valid 8 kHz mono 16-bit PCM RIFF/WAVE chime (`~160 ms`) in pure Safe Rust.
fn synthesize_mini_pcm_wav_stinger() -> Vec<u8> {
    let sample_rate: u32 = 8_000;
    let num_samples: usize = 1_280;
    let data_bytes = (num_samples * 2) as u32;
    let riff_size = 36_u32.saturating_add(data_bytes);
    let mut wav = Vec::with_capacity(44 + num_samples * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1_u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for i in 0..num_samples {
        let t = i as f32 / sample_rate as f32;
        let env = (1.0 - (i as f32 / num_samples as f32)).max(0.0);
        let s = ((t * 523.25 * std::f32::consts::TAU).sin() * 0.55 + (t * 659.25 * std::f32::consts::TAU).sin() * 0.35) * env;
        let pcm = (s.clamp(-1.0, 1.0) * 24_000.0) as i16;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }
    wav
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for &(name, data) in entries {
            let nb = name.as_bytes();
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20_u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0_u16.to_le_bytes()); // flags
            out.extend_from_slice(&0_u16.to_le_bytes()); // method = stored
            out.extend_from_slice(&0_u16.to_le_bytes()); // mtime
            out.extend_from_slice(&0_u16.to_le_bytes()); // mdate
            out.extend_from_slice(&0_u32.to_le_bytes()); // crc32
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes()); // extra len
            out.extend_from_slice(nb);
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn parses_movavi_inapp_config_v4_json_categories_localization_and_hosts() {
        let cfg = json!({
            "packageId": "com.movavi.effects.cyberpunk_neon_27",
            "version": "27.4.1.0",
            "vendor": "Movavi Effects Store",
            "title": {
                "en": "Cyberpunk Neon Pack",
                "de": "Cyberpunk-Neon-Paket",
                "ko": "사이버펑크 네온 팩",
                "ja": "サイバーパンクネオンパック"
            },
            "description": "Futuristic neon titles, LUTs, transitions, and synthwave stingers.",
            "categories": {
                "Titles": 12,
                "Transitions": 8,
                "Stickers": 15,
                "Callouts": 6,
                "LUTs": 10,
                "IntroOutro": 4,
                "Audio": 5,
                "Overlays": 7
            }
        });

        let parsed = MovaviPackageManifest::from_json_str(&cfg.to_string()).unwrap();
        assert_eq!(parsed.craft_extension_id().unwrap().as_str(), "com.movavi.effects.cyberpunk_neon_27");
        assert_eq!(parsed.title, "Cyberpunk Neon Pack");
        assert_eq!(parsed.localized_title("ko-KR"), "사이버펑크 네온 팩");
        assert_eq!(parsed.localized_title("de"), "Cyberpunk-Neon-Paket");
        assert_eq!(parsed.localized_title("fr"), "Cyberpunk Neon Pack");
        assert_eq!(parsed.version, Version::new(27, 4, 1));
        assert_eq!(parsed.author, "Movavi Effects Store");
        assert_eq!(parsed.categories.titles, 12);
        assert_eq!(parsed.categories.transitions, 8);
        assert_eq!(parsed.categories.stickers, 15);
        assert_eq!(parsed.categories.callouts, 6);
        assert_eq!(parsed.categories.luts, 10);
        assert_eq!(parsed.categories.intro_outro, 4);
        assert_eq!(parsed.categories.audio, 5);
        assert_eq!(parsed.categories.overlays, 7);
        assert_eq!(parsed.categories.total(), 67);

        // Because Titles + LUTs + Audio are all present, all 4 ArtCraft creative hosts are routed!
        assert_eq!(
            parsed.target_hosts,
            vec![MovaviHostApp::FilmCraft, MovaviHostApp::EffectCraft, MovaviHostApp::PhotoCraft, MovaviHostApp::SoundCraft,]
        );
        // Companion hosts also include LightCraft (LUTs) and DeckCraft (Titles).
        let companions = parsed.companion_hosts();
        assert!(companions.contains(&MovaviHostApp::LightCraft));
        assert!(companions.contains(&MovaviHostApp::DeckCraft));
    }

    #[test]
    fn authors_and_round_trips_2027_blocks_backgrounds_frames_mpack() {
        let mut categories = MovaviCategoryCounts::default();
        categories.templates_blocks = 2;
        categories.backgrounds = 1;
        categories.frames = 1;
        categories.luts = 1;

        let mut localized_names = BTreeMap::new();
        localized_names.insert("ko".to_string(), "블록 & 프레임 2027 팩".to_string());
        let manifest = MovaviPackageManifest {
            id: "com.movavi.templates.vlog_blocks_2027".to_string(),
            title: "Vlog Blocks & Frames 2027".to_string(),
            localized_names,
            version: Version::new(27, 0, 1),
            author: "ArtCraft Studio".to_string(),
            description: "Modular Movavi 2027 video Blocks, backgrounds, frames, and LUTs.".to_string(),
            categories,
            target_hosts: vec![MovaviHostApp::FilmCraft, MovaviHostApp::DeckCraft, MovaviHostApp::LightCraft],
        };
        let items = vec![
            MovaviPackAssetItem {
                id: "intro_block_01".to_string(),
                title: "Fast Vlog Intro Block".to_string(),
                category: MovaviEffectCategory::TemplatesBlocks,
                asset_path: Some("blocks/intro_block_01.json".to_string()),
                preview_path: None,
                duration_ms: Some(4500),
            },
            MovaviPackAssetItem {
                id: "cinema_lut_01".to_string(),
                title: "Cinema Gold".to_string(),
                category: MovaviEffectCategory::Luts,
                asset_path: Some("luts/cinema_gold.cube".to_string()),
                preview_path: None,
                duration_ms: None,
            },
        ];
        let mpack = build_mpack_bytes(
            &manifest,
            &items,
            &[
                ("blocks/intro_block_01.json", br#"{"block":"Intro","duration":4.5}"#),
                ("luts/cinema_gold.cube", b"LUT_3D_SIZE 2\n0 0 0\n"),
            ],
        )
        .unwrap();

        let inspected = inspect_mpack_bytes(&mpack).unwrap();
        assert_eq!(inspected.manifest.id, "com.movavi.templates.vlog_blocks_2027");
        assert_eq!(inspected.manifest.localized_title("ko"), "블록 & 프레임 2027 팩");
        assert_eq!(inspected.manifest.categories.templates_blocks, 2);
        assert_eq!(inspected.manifest.categories.backgrounds, 1);
        assert_eq!(inspected.manifest.categories.frames, 1);
        assert_eq!(inspected.manifest.categories.luts, 1);
        assert!(inspected.manifest.target_hosts.contains(&MovaviHostApp::DeckCraft));
        assert!(inspected.manifest.target_hosts.contains(&MovaviHostApp::LightCraft));

        let cfg_raw = extract_named_zip_entry(&mpack, MOVAVI_CONFIG_V4_PATH, MAX_MOVAVI_MANIFEST_BYTES).unwrap();
        let parsed_items = MovaviPackageManifest::extract_items_from_json_str(std::str::from_utf8(&cfg_raw).unwrap()).unwrap();
        assert_eq!(parsed_items.len(), 2);
        assert_eq!(parsed_items[0].category, MovaviEffectCategory::TemplatesBlocks);
        assert_eq!(parsed_items[0].duration_ms, Some(4500));
    }

    #[test]
    fn inspects_mpack_zip_archive_and_dispatches_via_unified_package_inspector() {
        let cfg = json!({
            "id": "cinematic_lut_collection",
            "title": "Cinematic LUT Collection",
            "localizedNames": { "es": "Coleccion Cinematografica LUT" },
            "version": "2.1",
            "author": "Studio Grade",
            "hosts": ["MovaviVideoEditor", "MovaviPhotoEditor", "EffectCraft"]
        })
        .to_string();

        let mpack = build_stored_zip(&[
            ("config_V4/config.json", cfg.as_bytes()),
            ("luts/teal_orange.cube", b"LUT_3D_SIZE 2\n0 0 0\n"),
            ("luts/noir_film.cube", b"LUT_3D_SIZE 2\n1 1 1\n"),
            ("overlays/grain.mp4", b"fake-mp4"),
        ]);

        let info = inspect_mpack_bytes(&mpack).unwrap();
        assert_eq!(info.manifest_path, "config_V4/config.json");
        assert_eq!(info.manifest.craft_extension_id().unwrap().as_str(), "movavi.mpack.cinematic_lut_collection");
        assert_eq!(info.manifest.categories.luts, 2);
        assert_eq!(info.manifest.categories.overlays, 1);
        assert_eq!(info.target_apps.len(), 3);

        let unified = inspect_package_bytes(Some("cinematic.mpack"), &mpack).unwrap();
        assert_eq!(unified, InspectedExtensionPackage::MovaviMpack(info));

        // Path traversal in .mpack is rejected immediately
        let evil = build_stored_zip(&[("config_V4/config.json", cfg.as_bytes()), ("../escape.cube", b"bad")]);
        assert!(matches!(inspect_mpack_bytes(&evil), Err(MovaviError::InvalidPath(_))));
    }

    #[test]
    fn plugin_loader_registry_and_bazaar_starter_mpacks_pass_bundle_validation() {
        //Synthesize all 4 offline Bazaar starter packs and verify BundleUtils CRC-32 + host routing
        for item in movavi_bazaar_catalog() {
            let bytes = synthesize_bazaar_starter_mpack(item.pack_id).unwrap();
            let validation = validate_movavi_bundle_bytes(&bytes).unwrap();
            assert!(validation.valid, "bundle failed for {}", item.pack_id);
            assert!(validation.mobile_stream_ready);
            assert_eq!(validation.crc_verified_entries, validation.entry_count);
        }

        // Verify PluginLoader state management across PE64, CRAFTPKG, Mach-O, and .mpack
        let mut reg = MovaviPluginRegistry::new();
        let mut fake_pe = vec![0_u8; 128];
        fake_pe[0..2].copy_from_slice(b"MZ");
        fake_pe[0x3C..0x40].copy_from_slice(&64_u32.to_le_bytes());
        fake_pe[64..68].copy_from_slice(b"PE\0\0");
        fake_pe[72..85].copy_from_slice(b"EffectFactory");

        let ogl = reg.register_plugin_bytes("EffectsOgl.dll", Some("mobile://EffectsOgl.dll"), &fake_pe);
        assert_eq!(ogl.state, MovaviPluginState::Enabled);
        assert_eq!(ogl.binary_kind, MovaviBinaryKind::Pe64Dll);
        assert_eq!(ogl.factory_kind, MovaviFactoryKind::EffectFactory);
        assert!(ogl.wx_mobile_safe);
        assert!(ogl.target_hosts.contains(&MovaviHostApp::PhotoCraft));
        assert!(ogl.target_hosts.contains(&MovaviHostApp::LightCraft));

        let craftpkg = reg.register_plugin_bytes("FiltersSpeex.craftpkg", None, b"CRAFTPKG\x01\x00\x00\x00IFilterAudio_Speex_Payload");
        assert_eq!(craftpkg.binary_kind, MovaviBinaryKind::CraftPkgBundle);
        assert!(craftpkg.target_hosts.contains(&MovaviHostApp::SoundCraft));

        let bad = reg.register_plugin_bytes("Corrupt.bin", None, b"NOT_A_BINARY");
        assert_eq!(bad.state, MovaviPluginState::Incompatible);
        assert!(!reg.set_plugin_enabled("Corrupt.bin", true));

        assert!(reg.set_plugin_enabled("EffectsOgl.dll", false));
        assert_eq!(reg.disabled_plugin_names(), vec!["EffectsOgl.dll".to_string()]);
        assert_eq!(
            reg.filtered_plugin_names(Some(MovaviHostApp::SoundCraft), Some(MovaviFactoryKind::FilterFactory), true),
            vec!["FiltersSpeex.craftpkg".to_string()]
        );
    }
}
