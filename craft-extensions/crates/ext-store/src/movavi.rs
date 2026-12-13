//! Movavi `.mpack` archive reader/unpacker and `Package::InApp` (`config_V4/config.json`)
//! on-disk effect store package discovery, bridged cleanly into native Craft [`Manifest`] records
//! alongside `.ccx` and `.zxp` packages.

use std::fmt;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use craft_ext_core::cep::{CepError, ZxpInspection, inspect_zxp_bytes};
use craft_ext_core::manifest::{FileEntry, Kind, MANIFEST_NAME, MAX_MANIFEST_BYTES, Manifest, ManifestError};
use craft_ext_core::movavi::{
    MAX_MOVAVI_MANIFEST_BYTES, MOVAVI_CONFIG_CANDIDATES, MOVAVI_CONFIG_V4_PATH, MovaviCategoryCounts, MovaviError, MovaviHostApp,
    MovaviPackAssetItem, MovaviPackageManifest, infer_category_from_asset_path,
};
use craft_ext_core::path::{PathError, validate_all, validate_path};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::unpack::{Caps, MAX_ENTRIES};
use crate::uxp::{CcxError, CcxPackage, inspect_ccx_archive};

const RATIO_FLOOR: u64 = 1024 * 1024;
const MAX_DISCOVERY_ITEMS: usize = 512;

/// Validated Movavi `.mpack` package metadata and bridged Craft [`Manifest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MpackPackage {
    /// Parsed Movavi `Package::InApp` (`config_V4/config.json`) manifest.
    pub movavi_manifest: MovaviPackageManifest,
    /// Relative path inside the `.mpack` where the Movavi JSON config was found.
    pub manifest_path: String,
    /// Bridged native Craft [`Manifest`] with SHA-256 checksums for every payload file.
    pub craft_manifest: Manifest,
    /// Hashed payload entries inside the `.mpack` archive (excluding the JSON config itself).
    pub files: Vec<FileEntry>,
}

/// One Movavi effect pack discovered on disk (either a `.mpack` archive or unpacked `Package::InApp` folder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredMovaviPackage {
    pub path: PathBuf,
    pub is_archive: bool,
    pub manifest: MovaviPackageManifest,
}

/// Unified store-level archive inspection result across Craft native, Adobe `.ccx`/`.zxp`, and Movavi `.mpack`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnyArchiveInspection {
    CraftNative(Manifest),
    AdobeCcx(CcxPackage),
    AdobeZxp(ZxpInspection),
    MovaviMpack(MpackPackage),
}

/// Why a Movavi `.mpack` archive was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MpackError {
    TooBig,
    NotAnArchive,
    TooManyEntries,
    BadPath(PathError),
    Encrypted,
    Link,
    MissingConfig,
    Manifest(MovaviError),
    EmptyPayload,
    FileTooBig,
    TotalTooBig,
    SizeMismatch,
    Bomb,
    Unsupported,
    Write,
}

impl fmt::Display for MpackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooBig => f.write_str("the .mpack package exceeds the archive size limit"),
            Self::NotAnArchive => f.write_str("the .mpack file is not a valid ZIP archive"),
            Self::TooManyEntries => f.write_str("the .mpack archive contains too many entries"),
            Self::BadPath(e) => write!(f, "unsafe path in .mpack archive: {e}"),
            Self::Encrypted => f.write_str("encrypted .mpack entries are not allowed"),
            Self::Link => f.write_str("symbolic links in .mpack archives are not allowed"),
            Self::MissingConfig => f.write_str("the .mpack archive is missing config_V4/config.json (or config.json)"),
            Self::Manifest(e) => write!(f, "{e}"),
            Self::EmptyPayload => f.write_str("the .mpack archive contains no effect payload files"),
            Self::FileTooBig => f.write_str("a file in the .mpack archive exceeds the per-file size limit"),
            Self::TotalTooBig => f.write_str("the .mpack unpacked payload exceeds the total size limit"),
            Self::SizeMismatch => f.write_str("an .mpack entry's unpacked length disagreed with its ZIP header"),
            Self::Bomb => f.write_str("an .mpack entry exceeded the maximum decompression ratio"),
            Self::Unsupported => f.write_str("the .mpack archive uses an unsupported compression stream"),
            Self::Write => f.write_str("failed to write unpacked .mpack files to disk"),
        }
    }
}

impl std::error::Error for MpackError {}

/// Inspect and validate an in-memory `.mpack` ZIP archive without touching the filesystem.
pub fn inspect_mpack_archive(bytes: &[u8], caps: Caps) -> Result<MpackPackage, MpackError> {
    process_mpack_archive(bytes, None, caps)
}

/// Validate and safely unpack a `.mpack` ZIP archive into `dest`, returning its bridged [`MpackPackage`].
pub fn unpack_mpack_into(bytes: &[u8], dest: &Path, caps: Caps) -> Result<MpackPackage, MpackError> {
    process_mpack_archive(bytes, Some(dest), caps)
}

fn config_rank(rel_path: &str) -> Option<u8> {
    if rel_path.eq_ignore_ascii_case("config_V4/config.json") {
        Some(0)
    } else if rel_path.ends_with("/config_V4/config.json") || rel_path.ends_with("/config_v4/config.json") {
        Some(1)
    } else if rel_path.eq_ignore_ascii_case("config.json") {
        Some(2)
    } else if rel_path.eq_ignore_ascii_case("package.json") {
        Some(3)
    } else {
        None
    }
}

fn process_mpack_archive(bytes: &[u8], dest: Option<&Path>, caps: Caps) -> Result<MpackPackage, MpackError> {
    if bytes.len() as u64 > caps.max_archive {
        return Err(MpackError::TooBig);
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| MpackError::NotAnArchive)?;
    if zip.len() > MAX_ENTRIES {
        return Err(MpackError::TooManyEntries);
    }

    let mut file_entries: Vec<(usize, String)> = Vec::new();
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).map_err(|_| MpackError::NotAnArchive)?;
        let raw_name = entry.name().map_err(|_| MpackError::NotAnArchive)?.into_owned();
        let trimmed = raw_name.strip_suffix('/').unwrap_or(&raw_name);
        if !trimmed.is_empty() {
            validate_path(trimmed).map_err(MpackError::BadPath)?;
        }
        if entry.encrypted() {
            return Err(MpackError::Encrypted);
        }
        if entry.is_symlink() {
            return Err(MpackError::Link);
        }
        if !entry.is_dir() && !trimmed.is_empty() {
            file_entries.push((index, trimmed.to_string()));
        }
    }

    validate_all(file_entries.iter().map(|(_, p)| p.as_str())).map_err(MpackError::BadPath)?;

    let (manifest_idx, manifest_path) = file_entries
        .iter()
        .filter_map(|(idx, path)| config_rank(path).map(|r| (r, *idx, path.clone())))
        .min_by_key(|(r, _, _)| *r)
        .map(|(_, idx, path)| (idx, path))
        .ok_or(MpackError::MissingConfig)?;

    let mut manifest_bytes = Vec::new();
    {
        let entry = zip.by_index(manifest_idx).map_err(|_| MpackError::Unsupported)?;
        entry.take(MAX_MOVAVI_MANIFEST_BYTES as u64 + 1).read_to_end(&mut manifest_bytes).map_err(|_| MpackError::Unsupported)?;
    }
    let mut movavi_manifest = MovaviPackageManifest::from_json_bytes(&manifest_bytes).map_err(MpackError::Manifest)?;

    if let Some(root) = dest {
        fs::create_dir_all(root).map_err(|_| MpackError::Write)?;
    }

    let limits = Kind::Resource.limits();
    let mut total_unpacked: u64 = 0;
    let mut hashed_files: Vec<FileEntry> = Vec::new();
    let mut inferred_counts = MovaviCategoryCounts::default();
    let mut buf = vec![0_u8; 64 * 1024];

    for (index, rel_path) in &file_entries {
        if *rel_path == manifest_path {
            if let Some(root) = dest {
                write_manifest_copy(root, rel_path, &manifest_bytes)?;
            }
            continue;
        }
        if let Some(cat) = infer_category_from_asset_path(rel_path) {
            inferred_counts.add(cat, 1);
        }
        let hashed = stream_and_hash_entry(&mut zip, *index, rel_path, dest, &limits, caps, &mut total_unpacked, &mut buf)?;
        hashed_files.push(hashed);
    }

    if hashed_files.is_empty() {
        return Err(MpackError::EmptyPayload);
    }
    if movavi_manifest.categories.total() == 0 && inferred_counts.total() > 0 {
        movavi_manifest.categories = inferred_counts;
        refresh_inferred_hosts(&mut movavi_manifest);
    }

    let craft_manifest = movavi_manifest.to_craft_manifest(hashed_files.clone()).map_err(MpackError::Manifest)?;
    Ok(MpackPackage { movavi_manifest, manifest_path, craft_manifest, files: hashed_files })
}

fn write_manifest_copy(root: &Path, rel_path: &str, manifest_bytes: &[u8]) -> Result<(), MpackError> {
    let out_path = root.join(rel_path);
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|_| MpackError::Write)?;
    }
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(out_path).map_err(|_| MpackError::Write)?;
    f.write_all(manifest_bytes).map_err(|_| MpackError::Write)
}

#[allow(clippy::too_many_arguments)]
fn stream_and_hash_entry(
    zip: &mut ZipArchive<Cursor<&[u8]>>,
    index: usize,
    rel_path: &str,
    dest: Option<&Path>,
    limits: &craft_ext_core::manifest::Limits,
    caps: Caps,
    total_unpacked: &mut u64,
    buf: &mut [u8],
) -> Result<FileEntry, MpackError> {
    let entry = zip.by_index(index).map_err(|_| MpackError::Unsupported)?;
    let declared_size = entry.size();
    if declared_size > limits.max_file {
        return Err(MpackError::FileTooBig);
    }
    if declared_size > RATIO_FLOOR && declared_size / entry.compressed_size().max(1) > caps.max_ratio {
        return Err(MpackError::Bomb);
    }

    let mut out_file = match dest {
        Some(root) => {
            let target = root.join(rel_path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|_| MpackError::Write)?;
            }
            Some(fs::OpenOptions::new().write(true).create_new(true).open(target).map_err(|_| MpackError::Write)?)
        }
        None => None,
    };

    let mut reader = entry.take(declared_size.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut file_bytes: u64 = 0;

    loop {
        let n = reader.read(buf).map_err(|_| MpackError::Unsupported)?;
        if n == 0 {
            break;
        }
        file_bytes = file_bytes.saturating_add(n as u64);
        if file_bytes > declared_size {
            return Err(MpackError::SizeMismatch);
        }
        *total_unpacked = total_unpacked.saturating_add(n as u64);
        if *total_unpacked > limits.max_total {
            return Err(MpackError::TotalTooBig);
        }
        let chunk = buf.get(..n).ok_or(MpackError::Unsupported)?;
        hasher.update(chunk);
        if let Some(out) = out_file.as_mut() {
            out.write_all(chunk).map_err(|_| MpackError::Write)?;
        }
    }

    if file_bytes != declared_size {
        return Err(MpackError::SizeMismatch);
    }

    let sha256: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(FileEntry { path: rel_path.to_string(), sha256, size: file_bytes })
}

fn refresh_inferred_hosts(manifest: &mut MovaviPackageManifest) {
    if manifest.target_hosts != vec![MovaviHostApp::FilmCraft, MovaviHostApp::EffectCraft] {
        return;
    }
    let mut hosts = std::collections::BTreeSet::new();
    let c = &manifest.categories;
    if c.titles > 0
        || c.transitions > 0
        || c.stickers > 0
        || c.callouts > 0
        || c.intro_outro > 0
        || c.overlays > 0
        || c.backgrounds > 0
        || c.frames > 0
        || c.templates_blocks > 0
    {
        hosts.insert(MovaviHostApp::FilmCraft);
        hosts.insert(MovaviHostApp::EffectCraft);
    }
    if c.templates_blocks > 0 {
        hosts.insert(MovaviHostApp::DeckCraft);
    }
    if c.luts > 0 {
        hosts.insert(MovaviHostApp::FilmCraft);
        hosts.insert(MovaviHostApp::EffectCraft);
        hosts.insert(MovaviHostApp::PhotoCraft);
    }
    if c.audio > 0 {
        hosts.insert(MovaviHostApp::FilmCraft);
        hosts.insert(MovaviHostApp::SoundCraft);
    }
    if !hosts.is_empty() {
        manifest.target_hosts = hosts.into_iter().collect();
    }
}

/// Pack a [`MovaviPackageManifest`], optional item descriptors, and payload files into a Deflate-compressed `.mpack` archive.
pub fn pack_mpack_archive(
    manifest: &MovaviPackageManifest,
    items: &[MovaviPackAssetItem],
    payload_files: &[(&str, &[u8])],
    caps: Caps,
) -> Result<Vec<u8>, MpackError> {
    if payload_files.is_empty() {
        return Err(MpackError::EmptyPayload);
    }
    if payload_files.len().saturating_add(1) > MAX_ENTRIES {
        return Err(MpackError::TooManyEntries);
    }
    validate_all(payload_files.iter().map(|(p, _)| *p)).map_err(MpackError::BadPath)?;
    let cfg_bytes = manifest.to_config_v4_json_bytes(items).map_err(MpackError::Manifest)?;

    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer.start_file(MOVAVI_CONFIG_V4_PATH, opts).map_err(|_| MpackError::Write)?;
    writer.write_all(&cfg_bytes).map_err(|_| MpackError::Write)?;

    let limits = Kind::Resource.limits();
    let mut total: u64 = 0;
    for &(rel_path, data) in payload_files {
        if rel_path.eq_ignore_ascii_case(MOVAVI_CONFIG_V4_PATH) {
            continue;
        }
        let len = data.len() as u64;
        if len > limits.max_file {
            return Err(MpackError::FileTooBig);
        }
        total = total.saturating_add(len);
        if total > limits.max_total {
            return Err(MpackError::TotalTooBig);
        }
        writer.start_file(rel_path, opts).map_err(|_| MpackError::Write)?;
        writer.write_all(data).map_err(|_| MpackError::Write)?;
    }

    let bytes = writer.finish().map_err(|_| MpackError::Write)?.into_inner();
    let _ = inspect_mpack_archive(&bytes, caps)?;
    Ok(bytes)
}

/// Pack and atomically write a validated `.mpack` archive to `dest`.
pub fn write_mpack_file(
    dest: &Path,
    manifest: &MovaviPackageManifest,
    items: &[MovaviPackAssetItem],
    payload_files: &[(&str, &[u8])],
    caps: Caps,
) -> Result<MpackPackage, MpackError> {
    let bytes = pack_mpack_archive(manifest, items, payload_files, caps)?;
    let inspected = inspect_mpack_archive(&bytes, caps)?;
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|_| MpackError::Write)?;
    }
    fs::write(dest, &bytes).map_err(|_| MpackError::Write)?;
    Ok(inspected)
}

/// Discover Movavi `.mpack` archives and unpacked `Package::InApp` (`config_V4/config.json`)
/// directories inside `root` (non-recursive + 1-level child package folders).
pub fn discover_movavi_packages(root: &Path, caps: Caps) -> Vec<DiscoveredMovaviPackage> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        if out.len() >= MAX_DISCOVERY_ITEMS {
            break;
        }
        let path = entry.path();
        if path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mpack")) {
            if let Ok(meta) = fs::metadata(&path)
                && meta.len() <= caps.max_archive
                && let Ok(bytes) = fs::read(&path)
                && let Ok(pkg) = inspect_mpack_archive(&bytes, caps)
            {
                out.push(DiscoveredMovaviPackage { path, is_archive: true, manifest: pkg.movavi_manifest });
            }
        } else if path.is_dir()
            && let Some(manifest) = read_inapp_directory_manifest(&path)
        {
            out.push(DiscoveredMovaviPackage { path, is_archive: false, manifest });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn read_inapp_directory_manifest(dir: &Path) -> Option<MovaviPackageManifest> {
    for rel in MOVAVI_CONFIG_CANDIDATES {
        let candidate = dir.join(rel);
        if !candidate.is_file() {
            continue;
        }
        let mut bytes = Vec::new();
        let file = fs::File::open(&candidate).ok()?;
        file.take(MAX_MOVAVI_MANIFEST_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
        if let Ok(manifest) = MovaviPackageManifest::from_json_bytes(&bytes) {
            return Some(manifest);
        }
    }
    None
}

/// Error returned by [`inspect_any_archive`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnyArchiveError {
    Craft(ManifestError),
    Ccx(CcxError),
    Zxp(CepError),
    Mpack(MpackError),
    Unrecognized,
}

impl fmt::Display for AnyArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Craft(e) => write!(f, "{e}"),
            Self::Ccx(e) => write!(f, "{e}"),
            Self::Zxp(e) => write!(f, "{e}"),
            Self::Mpack(e) => write!(f, "{e}"),
            Self::Unrecognized => f.write_str("unrecognized extension package archive"),
        }
    }
}

impl std::error::Error for AnyArchiveError {}

/// Inspect any supported extension/effect ZIP archive (`.mpack`, `.ccx`, `.zxp`, or native Craft ZIP).
pub fn inspect_any_archive(
    file_hint: Option<&str>,
    bytes: &[u8],
    publisher_fallback: &str,
    caps: Caps,
) -> Result<AnyArchiveInspection, AnyArchiveError> {
    let lower = file_hint.unwrap_or_default().trim().to_ascii_lowercase();
    if lower.ends_with(".mpack") {
        return inspect_mpack_archive(bytes, caps).map(AnyArchiveInspection::MovaviMpack).map_err(AnyArchiveError::Mpack);
    }
    if lower.ends_with(".ccx") {
        return inspect_ccx_archive(bytes, publisher_fallback, caps).map(AnyArchiveInspection::AdobeCcx).map_err(AnyArchiveError::Ccx);
    }
    if lower.ends_with(".zxp") {
        return inspect_zxp_bytes(bytes).map(AnyArchiveInspection::AdobeZxp).map_err(AnyArchiveError::Zxp);
    }

    if let Ok(craft) = inspect_native_craft_zip(bytes, caps) {
        return Ok(AnyArchiveInspection::CraftNative(craft));
    }
    if let Ok(mpack) = inspect_mpack_archive(bytes, caps) {
        return Ok(AnyArchiveInspection::MovaviMpack(mpack));
    }
    if let Ok(ccx) = inspect_ccx_archive(bytes, publisher_fallback, caps) {
        return Ok(AnyArchiveInspection::AdobeCcx(ccx));
    }
    if let Ok(zxp) = inspect_zxp_bytes(bytes) {
        return Ok(AnyArchiveInspection::AdobeZxp(zxp));
    }
    Err(AnyArchiveError::Unrecognized)
}

fn inspect_native_craft_zip(bytes: &[u8], caps: Caps) -> Result<Manifest, ManifestError> {
    if bytes.len() as u64 > caps.max_archive {
        return Err(ManifestError::TooLarge);
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| ManifestError::NotReadable)?;
    let entry = zip.by_name(MANIFEST_NAME).map_err(|_| ManifestError::NotReadable)?;
    let mut raw = Vec::new();
    entry.take(MAX_MANIFEST_BYTES as u64 + 1).read_to_end(&mut raw).map_err(|_| ManifestError::NotReadable)?;
    Manifest::parse(&raw)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testutil::zip_of;
    use craft_ext_core::id::AppId;
    use serde_json::json;

    fn sample_mpack_config_bytes() -> Vec<u8> {
        json!({
            "id": "com.movavi.store.retro_vhs_27",
            "title": {
                "en": "Retro VHS & Synth Pack",
                "ru": "Ретро VHS пакет",
                "ko": "레트로 VHS & 신스 팩"
            },
            "version": "3.2.0",
            "author": "Movavi Effects Store",
            "categories": {
                "Titles": 5,
                "Transitions": 4,
                "Stickers": 6,
                "Callouts": 2,
                "LUTs": 3,
                "IntroOutro": 2,
                "Audio": 4,
                "Overlays": 5
            }
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn inspects_unpacks_and_bridges_deflated_mpack_archive() {
        let cfg = sample_mpack_config_bytes();
        let lut = b"TITLE \"VHS\"\nLUT_3D_SIZE 2\n0.0 0.0 0.0\n1.0 1.0 1.0\n";
        let title_svg = b"<svg xmlns='http://www.w3.org/2000/svg'></svg>";
        let sfx = b"RIFF\x24\x00\x00\x00WAVEfmt ";
        let mpack = zip_of(&[
            ("config_V4/config.json", &cfg),
            ("luts/vhs_warm.cube", lut),
            ("titles/retro_opener.svg", title_svg),
            ("audio/tape_start.wav", sfx),
        ]);

        let inspected = inspect_mpack_archive(&mpack, Caps::default()).unwrap();
        assert_eq!(inspected.manifest_path, "config_V4/config.json");
        assert_eq!(inspected.movavi_manifest.localized_title("ko"), "레트로 VHS & 신스 팩");
        assert_eq!(inspected.movavi_manifest.categories.total(), 31);
        assert_eq!(inspected.files.len(), 3);
        assert!(inspected.craft_manifest.compat.contains_key(&AppId::new("filmcraft").unwrap()));
        assert!(inspected.craft_manifest.compat.contains_key(&AppId::new("effectcraft").unwrap()));
        assert!(inspected.craft_manifest.compat.contains_key(&AppId::new("photocraft").unwrap()));
        assert!(inspected.craft_manifest.compat.contains_key(&AppId::new("soundcraft").unwrap()));

        let temp = tempfile::tempdir().unwrap();
        let unpack_dir = temp.path().join("unpacked_mpack");
        let unpacked = unpack_mpack_into(&mpack, &unpack_dir, Caps::default()).unwrap();
        assert_eq!(unpacked, inspected);
        assert_eq!(fs::read(unpack_dir.join("luts/vhs_warm.cube")).unwrap(), lut);
        assert!(unpack_dir.join("config_V4/config.json").is_file());

        // Unified archive inspector recognizes .mpack with and without file_hint
        let via_any = inspect_any_archive(Some("retro_vhs.mpack"), &mpack, "Movavi", Caps::default()).unwrap();
        assert_eq!(via_any, AnyArchiveInspection::MovaviMpack(inspected.clone()));
        let via_probe = inspect_any_archive(None, &mpack, "Movavi", Caps::default()).unwrap();
        assert_eq!(via_probe, AnyArchiveInspection::MovaviMpack(inspected));
    }

    #[test]
    fn discovers_both_mpack_archives_and_unpacked_package_inapp_directories() {
        let temp = tempfile::tempdir().unwrap();
        let cfg1 = sample_mpack_config_bytes();
        let mpack = zip_of(&[("config_V4/config.json", &cfg1), ("luts/film.cube", b"LUT")]);
        fs::write(temp.path().join("pack_one.mpack"), &mpack).unwrap();

        let inapp_dir = temp.path().join("Package_InApp_Audio");
        fs::create_dir_all(inapp_dir.join("config_V4")).unwrap();
        let cfg2 = json!({
            "id": "cinematic_whooshes",
            "title": "Cinematic Whooshes",
            "version": "1.4.0",
            "vendor": "Movavi Sound",
            "categories": { "Audio": 18 }
        })
        .to_string();
        fs::write(inapp_dir.join("config_V4/config.json"), cfg2).unwrap();

        let discovered = discover_movavi_packages(temp.path(), Caps::default());
        assert_eq!(discovered.len(), 2);
        assert!(!discovered[0].is_archive);
        assert_eq!(discovered[0].manifest.title, "Cinematic Whooshes");
        assert_eq!(discovered[0].manifest.target_hosts, vec![MovaviHostApp::FilmCraft, MovaviHostApp::SoundCraft]);
        assert!(discovered[1].is_archive);
        assert_eq!(discovered[1].manifest.title, "Retro VHS & Synth Pack");
    }

    #[test]
    fn rejects_traversal_empty_payload_and_missing_config_mpacks() {
        let cfg = sample_mpack_config_bytes();
        let traversal = zip_of(&[("config_V4/config.json", &cfg), ("../evil.cube", b"bad")]);
        assert_eq!(inspect_mpack_archive(&traversal, Caps::default()), Err(MpackError::BadPath(PathError::DotSegment)));

        let empty_payload = zip_of(&[("config_V4/config.json", &cfg)]);
        assert_eq!(inspect_mpack_archive(&empty_payload, Caps::default()), Err(MpackError::EmptyPayload));

        let no_cfg = zip_of(&[("luts/only.cube", b"LUT")]);
        assert_eq!(inspect_mpack_archive(&no_cfg, Caps::default()), Err(MpackError::MissingConfig));
    }

    #[test]
    fn writes_and_discovers_authored_deflated_mpack_archive() {
        use craft_ext_core::movavi::MovaviEffectCategory;
        use craft_ext_core::version::Version;
        use std::collections::BTreeMap;

        let mut categories = MovaviCategoryCounts::default();
        categories.templates_blocks = 1;
        categories.luts = 1;
        let manifest = MovaviPackageManifest {
            id: "com.movavi.store.authored_2027".to_string(),
            title: "Authored 2027 Blocks Pack".to_string(),
            localized_names: BTreeMap::from([("ko".to_string(), "2027 제작 블록 팩".to_string())]),
            version: Version::new(27, 1, 0),
            author: "ArtCraft Creator".to_string(),
            description: "Exported from ArtCraft.".to_string(),
            categories,
            target_hosts: vec![MovaviHostApp::FilmCraft, MovaviHostApp::DeckCraft, MovaviHostApp::LightCraft],
        };
        let items = vec![MovaviPackAssetItem {
            id: "block_intro".to_string(),
            title: "Intro Block".to_string(),
            category: MovaviEffectCategory::TemplatesBlocks,
            asset_path: Some("blocks/intro.json".to_string()),
            preview_path: None,
            duration_ms: Some(3000),
        }];
        let temp = tempfile::tempdir().unwrap();
        let out_file = temp.path().join("authored_2027.mpack");
        let pkg = write_mpack_file(
            &out_file,
            &manifest,
            &items,
            &[("blocks/intro.json", br#"{"type":"Intro"}"#), ("luts/grade.cube", b"LUT_3D_SIZE 2\n")],
            Caps::default(),
        )
        .unwrap();
        assert_eq!(pkg.files.len(), 2);
        assert_eq!(pkg.movavi_manifest.categories.templates_blocks, 1);

        let discovered = discover_movavi_packages(temp.path(), Caps::default());
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].manifest.localized_title("ko"), "2027 제작 블록 팩");
    }
}
