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
}
