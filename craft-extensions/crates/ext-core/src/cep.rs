//! Clean-room Adobe CEP (Common Extensibility Platform) `CSXS/manifest.xml` (`<ExtensionManifest>`)
//! and `.zxp` package inspector, `<Host Name="..." />` -> Craft Suite [`AppId`] router, CEF/Node.js
//! capability auditor, and native [`Manifest`] converter (`wasm32`-safe, zero I/O).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::id::{AppId, ExtensionId, IdError};
use crate::manifest::{Compat, FileEntry, Kind, MAX_APPS, Manifest, ManifestError, Publisher};
use crate::path::{PathError, validate_path};
use crate::text::{Lines, TextError, validate_text};
use crate::uxp::map_sap_code_to_slug;
use crate::version::{Version, VersionError};

pub const CEP_MANIFEST_PATH: &str = "CSXS/manifest.xml";
pub const ZXP_SIGNATURE_PATH: &str = "META-INF/signatures.xml";
pub const MAX_CEP_MANIFEST_BYTES: usize = 128 * 1024;
pub const MAX_ZXP_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_ZXP_ENTRIES: usize = 1024;
pub const MAX_CEP_EXTENSIONS: usize = 64;

/// Map an Adobe CEP `<Host Name="..." />` code (`PHXS`, `PHSP`, `ILST`, `PPRO`, `AEFT`, `IDSN`,
/// `AUDT`, `FLPR`, `AICY`, `DRWV`, `KBRG`) to its canonical Craft Suite `app_id` slug.
pub fn map_cep_host_to_slug(host_name: &str) -> Option<&'static str> {
    map_sap_code_to_slug(host_name)
}

/// Map an Adobe CEP `<Host Name="..." />` code to a validated Craft Suite [`AppId`].
pub fn map_cep_host_to_app_id(host_name: &str) -> Option<AppId> {
    let slug = map_cep_host_to_slug(host_name)?;
    AppId::new(slug).ok()
}

/// Host application entry inside `<HostList>` of `CSXS/manifest.xml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CepHost {
    pub name: String,
    pub min_version: Version,
    pub max_version: Option<Version>,
}

impl CepHost {
    /// Resolve this CEP host (`PHXS`, `ILST`, `PPRO`, `AEFT`, `IDSN`, `AUDT`, `FLPR`, ...) to a Craft [`AppId`].
    pub fn craft_app_id(&self) -> Option<AppId> {
        map_cep_host_to_app_id(&self.name)
    }
}

/// UI presentation type of a CEP extension (`<UI><Type>...</Type></UI>`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CepUiType {
    #[default]
    Panel,
    ModalDialog,
    Modeless,
    Custom,
}

/// One `<Extension>` dispatch entry inside `CSXS/manifest.xml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CepDispatchExtension {
    pub id: String,
    pub menu_label: Option<String>,
    pub ui_type: CepUiType,
    pub main_path: Option<String>,
    pub script_path: Option<String>,
    pub cef_parameters: Vec<String>,
}

/// Security capability summary audited from CEP `<CEFCommandLine>` parameters and ExtendScript hooks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CepSecurityAudit {
    pub enables_nodejs: bool,
    pub mixed_context: bool,
    pub has_host_extendscript: bool,
    pub cef_flags: Vec<String>,
}

impl CepSecurityAudit {
    /// True if the CEP bundle requests Node.js or mixed Node+DOM context inside CEF.
    pub fn requires_elevated_review(&self) -> bool {
        self.enables_nodejs || self.mixed_context
    }
}

/// Validated Adobe CEP `CSXS/manifest.xml` (`<ExtensionManifest>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CepManifest {
    pub manifest_version: String,
    pub extension_bundle_id: String,
    pub extension_bundle_version: Version,
    pub extension_bundle_name: String,
    pub csxs_runtime_version: Option<Version>,
    pub hosts: Vec<CepHost>,
    pub extensions: Vec<CepDispatchExtension>,
}

/// In-memory inspection result of an Adobe `.zxp` archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZxpInspection {
    pub manifest: CepManifest,
    pub signed: bool,
    pub entry_count: usize,
    pub target_apps: Vec<AppId>,
    pub security_audit: CepSecurityAudit,
}

/// Validation or parsing error for a CEP `CSXS/manifest.xml` or `.zxp` archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CepError {
    TooLarge,
    InvalidXml,
    MissingRootElement,
    InvalidBundleId(IdError),
    InvalidBundleName(TextError),
    InvalidVersion(VersionError),
    InvalidPath(PathError),
    NoHosts,
    TooManyHosts,
    UnsupportedHost(String),
    InvalidHostVersionRange { host: String },
    TooManyExtensions,
    DuplicateExtensionId(String),
    NotAZxpArchive,
    MissingManifestXml,
    CraftManifest(ManifestError),
}

impl fmt::Display for CepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("CEP manifest or .zxp archive exceeds size limit"),
            Self::InvalidXml => f.write_str("CSXS/manifest.xml is not valid UTF-8 XML"),
            Self::MissingRootElement => f.write_str("CSXS/manifest.xml is missing <ExtensionManifest>"),
            Self::InvalidBundleId(e) => write!(f, "invalid ExtensionBundleId: {e}"),
            Self::InvalidBundleName(e) => write!(f, "invalid ExtensionBundleName: {e}"),
            Self::InvalidVersion(e) => write!(f, "invalid CEP version: {e}"),
            Self::InvalidPath(e) => write!(f, "unsafe CEP resource path: {e}"),
            Self::NoHosts => f.write_str("CEP manifest must declare at least one <Host> in <HostList>"),
            Self::TooManyHosts => f.write_str("CEP manifest declares too many host applications"),
            Self::UnsupportedHost(h) => write!(f, "unsupported CEP Host Name '{h}'"),
            Self::InvalidHostVersionRange { host } => write!(f, "CEP host '{host}' has maxVersion lower than minVersion"),
            Self::TooManyExtensions => f.write_str("CEP manifest declares too many <Extension> entries"),
            Self::DuplicateExtensionId(id) => write!(f, "duplicate CEP Extension Id '{id}'"),
            Self::NotAZxpArchive => f.write_str("the .zxp input is not a valid PKZIP archive"),
            Self::MissingManifestXml => f.write_str("the .zxp archive is missing CSXS/manifest.xml"),
            Self::CraftManifest(e) => write!(f, "cannot convert CEP manifest to Craft manifest: {e}"),
        }
    }
}

impl std::error::Error for CepError {}

impl CepManifest {
    /// Parse and validate a `CSXS/manifest.xml` UTF-8 string.
    pub fn from_xml_str(xml: &str) -> Result<Self, CepError> {
        Self::from_xml_bytes(xml.as_bytes())
    }

    /// Parse and validate raw `CSXS/manifest.xml` bytes with hard size limits.
    pub fn from_xml_bytes(bytes: &[u8]) -> Result<Self, CepError> {
        if bytes.len() > MAX_CEP_MANIFEST_BYTES {
            return Err(CepError::TooLarge);
        }
        let xml = std::str::from_utf8(bytes).map_err(|_| CepError::InvalidXml)?;
        let root = parse_xml_tree(xml).ok_or(CepError::InvalidXml)?;
        if !root.tag.eq_ignore_ascii_case("ExtensionManifest") {
            return Err(CepError::MissingRootElement);
        }

        let manifest_version = root.attr("Version").unwrap_or("7.0").trim().to_string();
        let bundle_id =
            root.attr("ExtensionBundleId").map(str::trim).filter(|s| !s.is_empty()).ok_or(CepError::InvalidBundleId(IdError::Empty))?.to_string();
        let raw_bundle_ver = root.attr("ExtensionBundleVersion").unwrap_or("1.0.0").trim();
        let extension_bundle_version = parse_cep_version(raw_bundle_ver).map_err(CepError::InvalidVersion)?;

        let raw_name = root.attr("ExtensionBundleName").map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&bundle_id);
        validate_text(raw_name, 64, Lines::One).map_err(CepError::InvalidBundleName)?;
        let extension_bundle_name = raw_name.to_string();

        let mut hosts = Vec::new();
        let mut csxs_runtime_version: Option<Version> = None;
        let mut declared_ext_ids: Vec<String> = Vec::new();
        let mut dispatch_by_id: BTreeMap<String, CepDispatchExtension> = BTreeMap::new();

        for child in &root.children {
            if child.tag.eq_ignore_ascii_case("ExtensionList") {
                for ext_el in &child.children {
                    if ext_el.tag.eq_ignore_ascii_case("Extension")
                        && let Some(id) = ext_el.attr("Id").map(str::trim).filter(|s| !s.is_empty())
                    {
                        declared_ext_ids.push(id.to_string());
                    }
                }
            } else if child.tag.eq_ignore_ascii_case("ExecutionEnvironment") {
                for env_el in &child.children {
                    if env_el.tag.eq_ignore_ascii_case("HostList") {
                        for h_el in &env_el.children {
                            if !h_el.tag.eq_ignore_ascii_case("Host") {
                                continue;
                            }
                            let Some(name) = h_el.attr("Name").map(str::trim).filter(|s| !s.is_empty()) else {
                                continue;
                            };
                            let ver_spec = h_el.attr("Version").unwrap_or("1.0");
                            let (min_version, max_version) = parse_cep_version_range(ver_spec).map_err(CepError::InvalidVersion)?;
                            hosts.push(CepHost { name: name.to_ascii_uppercase(), min_version, max_version });
                        }
                    } else if env_el.tag.eq_ignore_ascii_case("RequiredRuntimeList") {
                        for rt_el in &env_el.children {
                            if rt_el.tag.eq_ignore_ascii_case("RequiredRuntime")
                                && rt_el.attr("Name").is_none_or(|n| n.trim().eq_ignore_ascii_case("CSXS"))
                                && let Some(v_str) = rt_el.attr("Version")
                                && let Ok(v) = parse_cep_version(v_str)
                            {
                                csxs_runtime_version = Some(v);
                            }
                        }
                    }
                }
            } else if child.tag.eq_ignore_ascii_case("DispatchInfoList") {
                for ext_el in &child.children {
                    if !ext_el.tag.eq_ignore_ascii_case("Extension") {
                        continue;
                    }
                    let Some(ext_id) = ext_el.attr("Id").map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let parsed_ext = parse_dispatch_extension(ext_id, ext_el)?;
                    dispatch_by_id.insert(ext_id.to_string(), parsed_ext);
                }
            }
        }

        let mut extensions = Vec::new();
        let mut seen_ids = BTreeSet::new();
        for id in declared_ext_ids {
            if !seen_ids.insert(id.clone()) {
                return Err(CepError::DuplicateExtensionId(id));
            }
            if let Some(ext) = dispatch_by_id.remove(&id) {
                extensions.push(ext);
            } else {
                extensions.push(CepDispatchExtension {
                    id,
                    menu_label: None,
                    ui_type: CepUiType::Panel,
                    main_path: None,
                    script_path: None,
                    cef_parameters: Vec::new(),
                });
            }
        }
        for (id, ext) in dispatch_by_id {
            if !seen_ids.insert(id.clone()) {
                return Err(CepError::DuplicateExtensionId(id));
            }
            extensions.push(ext);
        }

        let manifest = Self {
            manifest_version,
            extension_bundle_id: bundle_id,
            extension_bundle_version,
            extension_bundle_name,
            csxs_runtime_version,
            hosts,
            extensions,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    /// Normalize `ExtensionBundleId` into a canonical Craft [`ExtensionId`].
    pub fn craft_extension_id(&self) -> Result<ExtensionId, IdError> {
        validate_cep_bundle_id(&self.extension_bundle_id)?;
        let lowered = self.extension_bundle_id.to_ascii_lowercase();
        if lowered.contains('.') { ExtensionId::new(&lowered) } else { ExtensionId::new(&format!("cep.{lowered}")) }
    }

    /// Map every declared `<Host Name="..." />` to its target Craft Suite [`AppId`] and [`Compat`].
    pub fn routed_compat(&self) -> Result<BTreeMap<AppId, Compat>, CepError> {
        let mut out: BTreeMap<AppId, Compat> = BTreeMap::new();
        for h in &self.hosts {
            let app_id = h.craft_app_id().ok_or_else(|| CepError::UnsupportedHost(h.name.clone()))?;
            out.entry(app_id)
                .and_modify(|cur| {
                    if cur.min_app.is_none_or(|existing| h.min_version > existing) {
                        cur.min_app = Some(h.min_version);
                    }
                })
                .or_insert(Compat { min_app: Some(h.min_version), interface: None });
        }
        Ok(out)
    }

    /// Ordered list of unique Craft Suite [`AppId`]s targeted by this CEP manifest.
    pub fn target_craft_apps(&self) -> Result<Vec<AppId>, CepError> {
        Ok(self.routed_compat()?.into_keys().collect())
    }

    /// Audit `<CEFCommandLine>` flags and ExtendScript hooks across all extensions in the bundle.
    pub fn audit_security(&self) -> CepSecurityAudit {
        let mut audit = CepSecurityAudit::default();
        for ext in &self.extensions {
            if ext.script_path.is_some() {
                audit.has_host_extendscript = true;
            }
            for param in &ext.cef_parameters {
                let norm = param.trim().to_ascii_lowercase();
                if norm == "--enable-nodejs" {
                    audit.enables_nodejs = true;
                }
                if norm == "--mixed-context" {
                    audit.mixed_context = true;
                }
                if !audit.cef_flags.contains(param) {
                    audit.cef_flags.push(param.clone());
                }
            }
        }
        audit
    }

    /// Convert this validated CEP manifest and hashed file list into a native Craft [`Manifest`].
    pub fn to_craft_manifest(&self, publisher_name: &str, files: Vec<FileEntry>) -> Result<Manifest, CepError> {
        let manifest = Manifest {
            schema: crate::manifest::SCHEMA,
            id: self.craft_extension_id().map_err(CepError::InvalidBundleId)?,
            name: self.extension_bundle_name.clone(),
            version: self.extension_bundle_version,
            kind: Kind::Resource,
            publisher: Publisher { name: publisher_name.to_string() },
            description: format!("CEP v{} bridge ({} extension(s))", self.manifest_version, self.extensions.len().max(1)),
            compat: self.routed_compat()?,
            files,
            permissions: Vec::new(),
            provenance: None,
        };
        let encoded = serde_json::to_vec(&manifest).map_err(|_| CepError::InvalidXml)?;
        Manifest::parse(&encoded).map_err(CepError::CraftManifest)
    }

    fn validate(&self) -> Result<(), CepError> {
        self.craft_extension_id().map_err(CepError::InvalidBundleId)?;
        if self.hosts.is_empty() {
            return Err(CepError::NoHosts);
        }
        if self.hosts.len() > MAX_APPS {
            return Err(CepError::TooManyHosts);
        }
        for h in &self.hosts {
            if h.craft_app_id().is_none() {
                return Err(CepError::UnsupportedHost(h.name.clone()));
            }
            if let Some(max_v) = h.max_version
                && max_v < h.min_version
            {
                return Err(CepError::InvalidHostVersionRange { host: h.name.clone() });
            }
        }
        if self.extensions.len() > MAX_CEP_EXTENSIONS {
            return Err(CepError::TooManyExtensions);
        }
        Ok(())
    }
}

/// Inspect an in-memory Adobe `.zxp` (ZIP-packaged CEP extension) buffer safely without touching disk.
pub fn inspect_zxp_bytes(bytes: &[u8]) -> Result<ZxpInspection, CepError> {
    if bytes.len() > MAX_ZXP_ARCHIVE_BYTES {
        return Err(CepError::TooLarge);
    }
    if bytes.len() < 30 || bytes.get(..4) != Some(b"PK\x03\x04") {
        return Err(CepError::NotAZxpArchive);
    }

    let mut pos = 0usize;
    let mut entry_count = 0usize;
    let mut signed = false;
    let mut manifest_bytes: Option<Vec<u8>> = None;

    while pos.saturating_add(30) <= bytes.len() {
        if bytes.get(pos..pos + 4) != Some(b"PK\x03\x04") {
            break;
        }
        entry_count += 1;
        if entry_count > MAX_ZXP_ENTRIES {
            return Err(CepError::TooLarge);
        }
        let flags = read_u16_le(bytes, pos + 6).ok_or(CepError::NotAZxpArchive)?;
        let method = read_u16_le(bytes, pos + 8).ok_or(CepError::NotAZxpArchive)?;
        let comp_size = read_u32_le(bytes, pos + 18).ok_or(CepError::NotAZxpArchive)? as usize;
        let name_len = usize::from(read_u16_le(bytes, pos + 26).ok_or(CepError::NotAZxpArchive)?);
        let extra_len = usize::from(read_u16_le(bytes, pos + 28).ok_or(CepError::NotAZxpArchive)?);

        let name_start = pos.checked_add(30).ok_or(CepError::NotAZxpArchive)?;
        let name_end = name_start.checked_add(name_len).ok_or(CepError::NotAZxpArchive)?;
        let data_start = name_end.checked_add(extra_len).ok_or(CepError::NotAZxpArchive)?;
        let data_end = data_start.checked_add(comp_size).ok_or(CepError::NotAZxpArchive)?;
        if data_end > bytes.len() {
            return Err(CepError::NotAZxpArchive);
        }

        let raw_name = std::str::from_utf8(bytes.get(name_start..name_end).ok_or(CepError::NotAZxpArchive)?).map_err(|_| CepError::NotAZxpArchive)?;
        let clean_name = raw_name.strip_suffix('/').unwrap_or(raw_name);
        if !clean_name.is_empty() {
            validate_path(clean_name).map_err(CepError::InvalidPath)?;
        }

        if clean_name.eq_ignore_ascii_case(ZXP_SIGNATURE_PATH) {
            signed = true;
        } else if clean_name.eq_ignore_ascii_case(CEP_MANIFEST_PATH) && manifest_bytes.is_none() {
            let payload = bytes.get(data_start..data_end).ok_or(CepError::NotAZxpArchive)?;
            let unpacked = match method {
                0 => {
                    if payload.len() > MAX_CEP_MANIFEST_BYTES {
                        return Err(CepError::TooLarge);
                    }
                    payload.to_vec()
                }
                8 => inflate_raw_deflate(payload, MAX_CEP_MANIFEST_BYTES).ok_or(CepError::NotAZxpArchive)?,
                _ => return Err(CepError::NotAZxpArchive),
            };
            manifest_bytes = Some(unpacked);
        }

        if (flags & 0x08) != 0 && comp_size == 0 {
            break;
        }
        pos = data_end;
    }

    let xml_bytes = manifest_bytes.ok_or(CepError::MissingManifestXml)?;
    let manifest = CepManifest::from_xml_bytes(&xml_bytes)?;
    let target_apps = manifest.target_craft_apps()?;
    let security_audit = manifest.audit_security();

    Ok(ZxpInspection { manifest, signed, entry_count, target_apps, security_audit })
}

fn parse_dispatch_extension(ext_id: &str, ext_el: &XmlNode) -> Result<CepDispatchExtension, CepError> {
    let mut menu_label = None;
    let mut ui_type = CepUiType::Panel;
    let mut main_path = None;
    let mut script_path = None;
    let mut cef_parameters = Vec::new();

    if let Some(dispatch) = ext_el.children.iter().find(|c| c.tag.eq_ignore_ascii_case("DispatchInfo")) {
        for section in &dispatch.children {
            if section.tag.eq_ignore_ascii_case("Resources") {
                for r in &section.children {
                    if r.tag.eq_ignore_ascii_case("MainPath") {
                        let p = normalize_cep_rel_path(&r.text)?;
                        if !p.is_empty() {
                            main_path = Some(p);
                        }
                    } else if r.tag.eq_ignore_ascii_case("ScriptPath") {
                        let p = normalize_cep_rel_path(&r.text)?;
                        if !p.is_empty() {
                            script_path = Some(p);
                        }
                    } else if r.tag.eq_ignore_ascii_case("CEFCommandLine") {
                        for p_el in &r.children {
                            if p_el.tag.eq_ignore_ascii_case("Parameter") {
                                let flag = p_el.text.trim();
                                if !flag.is_empty() {
                                    cef_parameters.push(flag.to_string());
                                }
                            }
                        }
                    }
                }
            } else if section.tag.eq_ignore_ascii_case("UI") {
                for u in &section.children {
                    if u.tag.eq_ignore_ascii_case("Menu") {
                        let m = u.text.trim();
                        if !m.is_empty() {
                            validate_text(m, 64, Lines::One).map_err(CepError::InvalidBundleName)?;
                            menu_label = Some(m.to_string());
                        }
                    } else if u.tag.eq_ignore_ascii_case("Type") {
                        ui_type = match u.text.trim().to_ascii_lowercase().as_str() {
                            "modaldialog" => CepUiType::ModalDialog,
                            "modeless" => CepUiType::Modeless,
                            "custom" | "embedded" => CepUiType::Custom,
                            _ => CepUiType::Panel,
                        };
                    }
                }
            }
        }
    }

    Ok(CepDispatchExtension { id: ext_id.to_string(), menu_label, ui_type, main_path, script_path, cef_parameters })
}

fn normalize_cep_rel_path(raw: &str) -> Result<String, CepError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let rel = trimmed.strip_prefix("./").unwrap_or(trimmed);
    validate_path(rel).map_err(CepError::InvalidPath)?;
    Ok(rel.to_string())
}

fn validate_cep_bundle_id(raw: &str) -> Result<(), IdError> {
    if raw.is_empty() {
        return Err(IdError::Empty);
    }
    if raw.len() > 60 {
        return Err(IdError::TooLong);
    }
    if !raw.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) {
        return Err(IdError::BadCharacter);
    }
    for seg in raw.split('.') {
        let edge_ok = |c: Option<char>| matches!(c, Some(ch) if ch.is_ascii_alphanumeric());
        if !edge_ok(seg.chars().next()) || !edge_ok(seg.chars().next_back()) {
            return Err(IdError::BadShape);
        }
    }
    Ok(())
}

fn parse_cep_version(raw: &str) -> Result<Version, VersionError> {
    let t = raw.trim();
    if let Ok(v) = Version::parse(t) {
        return Ok(v);
    }
    let parts: Vec<&str> = t.split('.').collect();
    match parts.len() {
        1 => Version::parse(&format!("{t}.0.0")),
        2 => Version::parse(&format!("{t}.0")),
        _ => {
            // CEP sometimes writes 4-segment versions like `11.0.0.5`: keep major.minor.patch
            if parts.len() == 4 && parts[3].chars().all(|c| c.is_ascii_digit()) {
                Version::parse(&format!("{}.{}.{}", parts[0], parts[1], parts[2]))
            } else {
                Err(VersionError)
            }
        }
    }
}

fn parse_cep_version_range(raw: &str) -> Result<(Version, Option<Version>), VersionError> {
    let t = raw.trim();
    let inner = t.trim_start_matches(['[', '(']).trim_end_matches([']', ')']).trim();
    if let Some((lo, hi)) = inner.split_once(',') {
        let min_v = parse_cep_version(lo)?;
        let hi_trim = hi.trim();
        if hi_trim.is_empty() || hi_trim == "*" { Ok((min_v, None)) } else { Ok((min_v, Some(parse_cep_version(hi_trim)?))) }
    } else {
        Ok((parse_cep_version(inner)?, None))
    }
}

// ============================================================================
// Minimal bounded XML parser + raw DEFLATE helper (`#![forbid(unsafe_code)]`)
// ============================================================================

#[derive(Default)]
struct XmlNode {
    tag: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    }
}

fn parse_xml_tree(xml: &str) -> Option<XmlNode> {
    let s = xml.trim_start_matches('\u{feff}');
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    let mut elements = 0usize;

    while pos < bytes.len() {
        let Some(lt_rel) = bytes[pos..].iter().position(|&b| b == b'<') else {
            if let Some(top) = stack.last_mut()
                && let Some(txt) = s.get(pos..)
            {
                top.text.push_str(&unescape_xml(txt));
            }
            break;
        };
        if lt_rel > 0
            && let Some(top) = stack.last_mut()
            && let Some(txt) = s.get(pos..pos + lt_rel)
        {
            top.text.push_str(&unescape_xml(txt));
        }
        pos += lt_rel;

        if bytes.get(pos..pos + 4) == Some(b"<!--") {
            let end = bytes.get(pos + 4..)?.windows(3).position(|w| w == b"-->")?;
            pos += 4 + end + 3;
            continue;
        }
        if bytes.get(pos..pos + 2) == Some(b"<?") {
            let end = bytes.get(pos + 2..)?.windows(2).position(|w| w == b"?>")?;
            pos += 2 + end + 2;
            continue;
        }
        if bytes.get(pos..pos + 2) == Some(b"<!") {
            let gt = bytes.get(pos + 2..)?.iter().position(|&b| b == b'>')?;
            pos += 2 + gt + 1;
            continue;
        }
        if bytes.get(pos..pos + 2) == Some(b"</") {
            let gt = bytes.get(pos + 2..)?.iter().position(|&b| b == b'>')?;
            let close_name = s.get(pos + 2..pos + 2 + gt)?.trim();
            let close_local = close_name.rsplit_once(':').map_or(close_name, |(_, l)| l);
            pos += 2 + gt + 1;
            let popped = stack.pop()?;
            if !popped.tag.eq_ignore_ascii_case(close_local) {
                return None;
            }
            if let Some(parent) = stack.last_mut() {
                parent.children.push(popped);
            } else {
                root = Some(popped);
                break;
            }
            continue;
        }

        let (next_pos, self_closing, node) = parse_start_tag(s, pos)?;
        pos = next_pos;
        elements += 1;
        if elements > 4096 || stack.len() > 32 {
            return None;
        }
        if self_closing {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(node);
            } else {
                return Some(node);
            }
        } else {
            stack.push(node);
        }
    }

    if !stack.is_empty() {
        return None;
    }
    root
}

fn parse_start_tag(s: &str, lt: usize) -> Option<(usize, bool, XmlNode)> {
    let b = s.as_bytes();
    let mut i = lt + 1;
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    let t_start = i;
    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' {
        i += 1;
    }
    if i == t_start {
        return None;
    }
    let raw_tag = s.get(t_start..i)?;
    let tag = raw_tag.rsplit_once(':').map_or(raw_tag, |(_, l)| l).to_string();
    let mut attrs = Vec::new();

    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            return None;
        }
        if b[i] == b'>' {
            return Some((i + 1, false, XmlNode { tag, attrs, text: String::new(), children: Vec::new() }));
        }
        if b.get(i..i + 2) == Some(b"/>") {
            return Some((i + 2, true, XmlNode { tag, attrs, text: String::new(), children: Vec::new() }));
        }
        let k_start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        if i == k_start {
            return None;
        }
        let raw_k = s.get(k_start..i)?;
        let key = raw_k.rsplit_once(':').map_or(raw_k, |(_, l)| l).to_string();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if b.get(i) != Some(&b'=') {
            return None;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let q = *b.get(i)?;
        if q != b'"' && q != b'\'' {
            return None;
        }
        i += 1;
        let v_start = i;
        while i < b.len() && b[i] != q {
            i += 1;
        }
        let val = unescape_xml(s.get(v_start..i)?);
        i = i.checked_add(1)?;
        attrs.push((key, val));
    }
}

fn unescape_xml(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    raw.replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

pub(crate) fn read_u16_le(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

pub(crate) fn read_u32_le(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

pub(crate) fn inflate_raw_deflate(data: &[u8], max_out: usize) -> Option<Vec<u8>> {
    struct Bits<'a> {
        b: &'a [u8],
        p: usize,
        bit: u8,
    }
    impl Bits<'_> {
        fn take(&mut self, n: u8) -> Option<u32> {
            let mut v = 0u32;
            for s in 0..n {
                let byte = *self.b.get(self.p)?;
                v |= u32::from((byte >> self.bit) & 1) << s;
                self.bit += 1;
                if self.bit == 8 {
                    self.bit = 0;
                    self.p += 1;
                }
            }
            Some(v)
        }
    }
    struct Huff {
        counts: [u16; 16],
        first_code: [u32; 16],
        first_sym: [usize; 16],
        syms: Vec<u16>,
    }
    impl Huff {
        fn build(lens: &[u8]) -> Option<Self> {
            let mut counts = [0u16; 16];
            for &l in lens {
                if usize::from(l) >= 16 {
                    return None;
                }
                if l > 0 {
                    counts[usize::from(l)] = counts[usize::from(l)].saturating_add(1);
                }
            }
            let (mut first_code, mut first_sym, mut code, mut idx) = ([0u32; 16], [0usize; 16], 0u32, 0usize);
            for bits in 1..16 {
                code = (code + u32::from(counts[bits - 1])) << 1;
                first_code[bits] = code;
                first_sym[bits] = idx;
                idx += usize::from(counts[bits]);
            }
            let mut offs = first_sym;
            let mut syms = vec![0u16; idx];
            for (sym, &l) in lens.iter().enumerate() {
                if l > 0 {
                    if let Some(slot) = syms.get_mut(offs[usize::from(l)]) {
                        *slot = sym as u16;
                    }
                    offs[usize::from(l)] += 1;
                }
            }
            Some(Self { counts, first_code, first_sym, syms })
        }
        fn dec(&self, br: &mut Bits<'_>) -> Option<u16> {
            let mut code = 0u32;
            for bits in 1..16 {
                code = (code << 1) | br.take(1)?;
                if let Some(rel) = code.checked_sub(self.first_code[bits])
                    && rel < u32::from(self.counts[bits])
                {
                    return self.syms.get(self.first_sym[bits] + rel as usize).copied();
                }
            }
            None
        }
    }

    const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
    const LEN_EXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXT: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
    const CL_ORD: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

    let mut br = Bits { b: data, p: 0, bit: 0 };
    let mut out = Vec::new();
    loop {
        let bfinal = br.take(1)?;
        let btype = br.take(2)?;
        match btype {
            0 => {
                if br.bit != 0 {
                    br.bit = 0;
                    br.p += 1;
                }
                let len = usize::from(read_u16_le(br.b, br.p)?);
                let nlen = usize::from(read_u16_le(br.b, br.p + 2)?);
                br.p += 4;
                if (len ^ 0xFFFF) != nlen || out.len().saturating_add(len) > max_out {
                    return None;
                }
                out.extend_from_slice(br.b.get(br.p..br.p.checked_add(len)?)?);
                br.p += len;
            }
            1 | 2 => {
                let (lt, dt) = if btype == 1 {
                    let mut ll = [0u8; 288];
                    ll[..144].fill(8);
                    ll[144..256].fill(9);
                    ll[256..280].fill(7);
                    ll[280..288].fill(8);
                    (Huff::build(&ll)?, Huff::build(&[5u8; 32])?)
                } else {
                    let hlit = br.take(5)? as usize + 257;
                    let hdist = br.take(5)? as usize + 1;
                    let hclen = br.take(4)? as usize + 4;
                    let mut cl = [0u8; 19];
                    for i in 0..hclen {
                        cl[CL_ORD[i]] = br.take(3)? as u8;
                    }
                    let ct = Huff::build(&cl)?;
                    let mut comb = Vec::with_capacity(hlit + hdist);
                    while comb.len() < hlit + hdist {
                        match ct.dec(&mut br)? {
                            s @ 0..=15 => comb.push(s as u8),
                            16 => {
                                let prev = *comb.last()?;
                                let rep = br.take(2)? as usize + 3;
                                comb.extend(std::iter::repeat_n(prev, rep.min(hlit + hdist - comb.len())));
                            }
                            17 => {
                                let rep = br.take(3)? as usize + 3;
                                comb.extend(std::iter::repeat_n(0, rep.min(hlit + hdist - comb.len())));
                            }
                            18 => {
                                let rep = br.take(7)? as usize + 11;
                                comb.extend(std::iter::repeat_n(0, rep.min(hlit + hdist - comb.len())));
                            }
                            _ => return None,
                        }
                    }
                    (Huff::build(&comb[..hlit])?, Huff::build(&comb[hlit..])?)
                };
                loop {
                    let sym = lt.dec(&mut br)?;
                    if sym < 256 {
                        if out.len() >= max_out {
                            return None;
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let li = usize::from(sym - 257);
                        let length = usize::from(*LEN_BASE.get(li)?) + br.take(*LEN_EXT.get(li)?)? as usize;
                        let di = usize::from(dt.dec(&mut br)?);
                        let dist = usize::from(*DIST_BASE.get(di)?) + br.take(*DIST_EXT.get(di)?)? as usize;
                        if dist == 0 || dist > out.len() || out.len().saturating_add(length) > max_out {
                            return None;
                        }
                        for _ in 0..length {
                            let b = *out.get(out.len() - dist)?;
                            out.push(b);
                        }
                    }
                }
            }
            _ => return None,
        }
        if bfinal == 1 {
            break;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_CEP_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ExtensionManifest Version="11.0" ExtensionBundleId="com.acme.CreativeTools" ExtensionBundleVersion="3.2.1" ExtensionBundleName="Acme Creative Tools">
  <ExtensionList>
    <Extension Id="com.acme.CreativeTools.panel" Version="3.2.1" />
  </ExtensionList>
  <ExecutionEnvironment>
    <HostList>
      <Host Name="PHXS" Version="[24.0,99.9]" />
      <Host Name="ILST" Version="[27.0,99.9]" />
      <Host Name="PPRO" Version="23.0" />
      <Host Name="AEFT" Version="[23.5,99.9]" />
      <Host Name="IDSN" Version="18.0" />
      <Host Name="AUDT" Version="23.0" />
      <Host Name="FLPR" Version="23.0" />
    </HostList>
    <RequiredRuntimeList>
      <RequiredRuntime Name="CSXS" Version="11.0" />
    </RequiredRuntimeList>
  </ExecutionEnvironment>
  <DispatchInfoList>
    <Extension Id="com.acme.CreativeTools.panel">
      <DispatchInfo>
        <Resources>
          <MainPath>./client/index.html</MainPath>
          <ScriptPath>./host/bridge.jsx</ScriptPath>
          <CEFCommandLine>
            <Parameter>--enable-nodejs</Parameter>
          </CEFCommandLine>
        </Resources>
        <UI>
          <Type>Panel</Type>
          <Menu>Acme Creative Panel</Menu>
        </UI>
      </DispatchInfo>
    </Extension>
  </DispatchInfoList>
</ExtensionManifest>"#;

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = Vec::new();
        for &(name, payload) in entries {
            zip.extend_from_slice(b"PK\x03\x04");
            zip.extend_from_slice(&20u16.to_le_bytes()); // version needed
            zip.extend_from_slice(&0u16.to_le_bytes()); // flags
            zip.extend_from_slice(&0u16.to_le_bytes()); // stored
            zip.extend_from_slice(&0u16.to_le_bytes()); // mod time
            zip.extend_from_slice(&0u16.to_le_bytes()); // mod date
            zip.extend_from_slice(&0u32.to_le_bytes()); // crc32
            zip.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            zip.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
            zip.extend_from_slice(&0u16.to_le_bytes());
            zip.extend_from_slice(name.as_bytes());
            zip.extend_from_slice(payload);
        }
        zip
    }

    #[test]
    fn maps_all_cep_host_codes_and_parses_csxs_manifest_and_zxp_archive() {
        let expected = [
            ("PHXS", "photocraft"),
            ("PHSP", "photocraft"),
            ("ILST", "vectorcraft"),
            ("PPRO", "filmcraft"),
            ("AEFT", "effectcraft"),
            ("IDSN", "designcraft"),
            ("AUDT", "soundcraft"),
            ("FLPR", "anicraft"),
        ];
        for (code, app) in expected {
            assert_eq!(map_cep_host_to_slug(code), Some(app), "{code}");
            assert_eq!(map_cep_host_to_app_id(code).unwrap().as_str(), app, "{code}");
        }

        let cep = CepManifest::from_xml_str(SAMPLE_CEP_XML).unwrap();
        assert_eq!(cep.extension_bundle_id, "com.acme.CreativeTools");
        assert_eq!(cep.craft_extension_id().unwrap().as_str(), "com.acme.creativetools");
        assert_eq!(cep.extension_bundle_version, Version::new(3, 2, 1));
        assert_eq!(cep.csxs_runtime_version, Some(Version::new(11, 0, 0)));
        assert_eq!(cep.hosts.len(), 7);
        assert_eq!(cep.extensions.len(), 1);
        assert_eq!(cep.extensions[0].main_path.as_deref(), Some("client/index.html"));
        assert_eq!(cep.extensions[0].script_path.as_deref(), Some("host/bridge.jsx"));
        assert_eq!(cep.extensions[0].menu_label.as_deref(), Some("Acme Creative Panel"));

        let audit = cep.audit_security();
        assert!(audit.enables_nodejs);
        assert!(audit.has_host_extendscript);
        assert!(audit.requires_elevated_review());

        let zxp = build_stored_zip(&[
            ("META-INF/signatures.xml", b"<Signatures/>"),
            ("CSXS/manifest.xml", SAMPLE_CEP_XML.as_bytes()),
            ("client/index.html", b"<!doctype html>"),
            ("host/bridge.jsx", b"function ping(){}"),
        ]);
        let info = inspect_zxp_bytes(&zxp).unwrap();
        assert!(info.signed);
        assert_eq!(info.entry_count, 4);
        assert_eq!(info.target_apps.len(), 7);
        assert!(info.target_apps.contains(&AppId::new("photocraft").unwrap()));
        assert!(info.target_apps.contains(&AppId::new("effectcraft").unwrap()));
        assert!(info.target_apps.contains(&AppId::new("anicraft").unwrap()));

        let craft =
            cep.to_craft_manifest("Acme Studio", vec![FileEntry { path: "client/index.html".into(), sha256: "b".repeat(64), size: 15 }]).unwrap();
        assert_eq!(craft.id.as_str(), "com.acme.creativetools");

        // Rejects path traversal in ZXP and unknown CEP host codes
        let evil_zxp = build_stored_zip(&[("CSXS/manifest.xml", SAMPLE_CEP_XML.as_bytes()), ("../escape.jsx", b"evil")]);
        assert!(matches!(inspect_zxp_bytes(&evil_zxp), Err(CepError::InvalidPath(_))));
        let bad_host_xml = SAMPLE_CEP_XML.replace("PHXS", "BOGUS");
        assert_eq!(CepManifest::from_xml_str(&bad_host_xml), Err(CepError::UnsupportedHost("BOGUS".into())));
    }
}
