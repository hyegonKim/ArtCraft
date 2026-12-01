//! Pure-Rust Zero-JIT VM fallback & mobile (`iPadOS` / `Android` / `WebAssembly`) CLAP host.
//!
//! Runs `.clap`, `.clap.craftpkg`, `.clap.zip`, and cross-OS (e.g. Windows PE64 `.clap` DLLs on
//! macOS / iPad / Galaxy Tab) binaries through [`craft_native_plugin_host::AudioDllHost`] with
//! **zero `unsafe` code and zero `dlopen` (`libloading`)**.

use crate::{ClapDescriptor, ClapError, ID_PREFIX};
use craft_native_plugin_host::{AudioDllHost, Limits, PluginFormat};
use soundcraft_dsp::{Category, ParamInfo, Plugin, PluginInfo, Taper, Unit};
use std::path::Path;
#[cfg(any(target_os = "ios", target_os = "android"))]
use {
    crate::{parse_id, scan as paths},
    std::collections::{HashMap, HashSet},
    std::path::PathBuf,
    std::sync::{Mutex, OnceLock, PoisonError},
};

static VM_PARAMS: [ParamInfo; 2] = [
    ParamInfo { id: "mix", name: "Dry / Wet", min: 0.0, max: 100.0, default: 100.0, unit: Unit::Percent, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "gain_db", name: "Output Trim", min: -24.0, max: 24.0, default: 0.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
];

/// Sandboxed Zero-JIT CLAP plugin instance (`x86_64` / `AArch64` -> pure Safe Rust).
pub struct VmClapPlugin {
    host: AudioDllHost,
    info: &'static PluginInfo,
    sample_rate: f64,
    channels: usize,
    mix: f32,
    gain_db: f32,
}

impl VmClapPlugin {
    pub fn new(host: AudioDllHost, info: &'static PluginInfo) -> Self {
        Self { host, info, sample_rate: 48_000.0, channels: 2, mix: 100.0, gain_db: 0.0 }
    }
}

impl Plugin for VmClapPlugin {
    fn info(&self) -> &'static PluginInfo {
        self.info
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 { f64::from(sample_rate) } else { 48_000.0 };
        self.channels = channels.clamp(1, 8);
    }

    fn reset(&mut self) {}

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        match id {
            "mix" => {
                self.mix = VM_PARAMS[0].clamp(value);
                true
            }
            "gain_db" => {
                self.gain_db = VM_PARAMS[1].clamp(value);
                true
            }
            _ => false,
        }
    }

    fn param(&self, id: &str) -> Option<f32> {
        match id {
            "mix" => Some(self.mix),
            "gain_db" => Some(self.gain_db),
            _ => None,
        }
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let ch = io.len().min(self.channels);
        if ch == 0 || frames == 0 {
            return;
        }
        let n = io.iter().take(ch).map(Vec::len).min().unwrap_or(0).min(frames);
        if n == 0 {
            return;
        }
        let mut dry = Vec::with_capacity(ch);
        for chan in io.iter().take(ch) {
            dry.push(chan[..n].to_vec());
        }
        let Ok(wet) = self.host.process_f32(&dry, self.sample_rate) else {
            return;
        };
        let wet_mix = (self.mix / 100.0).clamp(0.0, 1.0);
        let dry_mix = 1.0 - wet_mix;
        let lin_gain = 10.0_f32.powf(self.gain_db / 20.0);
        for (c, dst_chan) in io.iter_mut().take(ch).enumerate() {
            let Some(wet_chan) = wet.get(c.min(wet.len().saturating_sub(1))) else { continue };
            let dry_chan = &dry[c];
            for i in 0..n.min(wet_chan.len()) {
                let w = if wet_chan[i].is_finite() { wet_chan[i] } else { dry_chan[i] };
                dst_chan[i] = (dry_chan[i] * dry_mix + w * wet_mix) * lin_gain;
            }
        }
    }
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

pub(crate) fn leak_vm_info(id: &str, name: &str, category: Category, is_instrument: bool) -> &'static PluginInfo {
    let short: String = name.chars().take(8).collect();
    Box::leak(Box::new(PluginInfo {
        id: leak(id.to_string()),
        name: leak(name.to_string()),
        short_name: leak(short),
        category,
        params: &VM_PARAMS,
        is_instrument,
        audiosuite: true,
    }))
}

pub(crate) fn descriptor_from_host(host: &AudioDllHost, path: &Path) -> Result<ClapDescriptor, ClapError> {
    let sum = host.summary();
    if sum.plugin_format != PluginFormat::ClapAudio && sum.plugin_format != PluginFormat::MovaviModule {
        return Err(ClapError::Load(path.display().to_string(), format!("not a CLAP binary ({:?})", sum.plugin_format)));
    }
    let raw_id = sum.plugin_id.strip_prefix("clap:").unwrap_or(&sum.plugin_id).trim();
    let plugin_id = if raw_id.is_empty() { "org.artcraft.vm.clap".to_string() } else { raw_id.to_string() };
    Ok(ClapDescriptor {
        id: format!("{ID_PREFIX}{plugin_id}"),
        plugin_id,
        name: sum.name.clone(),
        vendor: sum.vendor.clone(),
        version: sum.version.clone(),
        description: format!("Zero-JIT VM ({:?}/{:?})", sum.arch, sum.guest_os),
        features: vec!["audio-effect".into()],
        category: Category::Other,
        is_instrument: false,
        path: path.to_path_buf(),
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_bundle_vm(path: &Path) -> Result<Vec<ClapDescriptor>, ClapError> {
    let host = AudioDllHost::from_path(path, Limits::default()).map_err(|e| ClapError::Load(path.display().to_string(), e.to_string()))?;
    Ok(vec![descriptor_from_host(&host, path)?])
}

#[cfg(not(target_arch = "wasm32"))]
pub fn instantiate_vm_from_path(path: &Path, info: &'static PluginInfo) -> Result<Box<dyn Plugin>, ClapError> {
    let host = AudioDllHost::from_path(path, Limits::default()).map_err(|e| ClapError::Instantiate(info.id.to_string(), e.to_string()))?;
    let mut plug = VmClapPlugin::new(host, info);
    plug.prepare(48_000.0, 1024, 2);
    Ok(Box::new(plug))
}

/// Instantiates a `.clap` or `.clap.craftpkg` / `.zip` directly from an in-memory byte slice
/// (used on iPadOS `Files.app` / Android SAF `content://` / WebAssembly with zero disk files!).
pub fn instantiate_from_bytes(bytes: Vec<u8>, file_hint: Option<&str>) -> Result<(ClapDescriptor, Box<dyn Plugin>), ClapError> {
    let hint_label = file_hint.unwrap_or("memory.clap");
    let host =
        AudioDllHost::from_bytes(bytes, Some(hint_label), Limits::default()).map_err(|e| ClapError::Load(hint_label.to_string(), e.to_string()))?;
    let desc = descriptor_from_host(&host, Path::new(hint_label))?;
    let info = leak_vm_info(&desc.id, &desc.name, desc.category, desc.is_instrument);
    let mut plug = VmClapPlugin::new(host, info);
    plug.prepare(48_000.0, 1024, 2);
    Ok((desc, Box::new(plug)))
}

// ---------------------------------------------------------------------------
// Standalone pure-Rust registry used on iPadOS (`ios`) & Galaxy Tab (`android`)
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "ios", target_os = "android"))]
#[derive(Default)]
struct MobileRegistry {
    scanned: Option<Vec<ClapDescriptor>>,
    extra_dirs: Vec<PathBuf>,
    infos: HashMap<String, &'static PluginInfo>,
    failed: HashSet<String>,
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn mobile_registry() -> &'static Mutex<MobileRegistry> {
    static R: OnceLock<Mutex<MobileRegistry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(MobileRegistry::default()))
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub mod mobile_api {
    use super::*;

    pub fn scan_paths(dirs: &[PathBuf]) -> Vec<ClapDescriptor> {
        let mut out = Vec::new();
        for path in paths::find_bundles(dirs) {
            if let Ok(ds) = load_bundle_vm(&path) {
                for d in ds {
                    if !out.iter().any(|o: &ClapDescriptor| o.id == d.id) {
                        out.push(d);
                    }
                }
            }
        }
        out.sort_by_key(|d| d.name.to_lowercase());
        out
    }

    fn ensure_scanned(r: &mut MobileRegistry) -> &Vec<ClapDescriptor> {
        if r.scanned.is_none() {
            let mut dirs = paths::default_search_paths();
            dirs.extend(r.extra_dirs.iter().cloned());
            r.scanned = Some(scan_paths(&dirs));
        }
        r.scanned.get_or_insert_with(Vec::new)
    }

    pub fn cached() -> Option<Vec<ClapDescriptor>> {
        mobile_registry().lock().unwrap_or_else(PoisonError::into_inner).scanned.clone()
    }

    pub fn scan() -> Vec<ClapDescriptor> {
        let mut r = mobile_registry().lock().unwrap_or_else(PoisonError::into_inner);
        ensure_scanned(&mut r).clone()
    }

    pub fn rescan() -> Vec<ClapDescriptor> {
        let mut r = mobile_registry().lock().unwrap_or_else(PoisonError::into_inner);
        r.scanned = None;
        r.failed.clear();
        ensure_scanned(&mut r).clone()
    }

    pub fn add_search_dir(dir: &Path) -> usize {
        let mut r = mobile_registry().lock().unwrap_or_else(PoisonError::into_inner);
        if !r.extra_dirs.iter().any(|d| d == dir) {
            r.extra_dirs.push(dir.to_path_buf());
        }
        let found = scan_paths(&[dir.to_path_buf()]);
        let n = found.len();
        let list = r.scanned.get_or_insert_with(Vec::new);
        for d in found {
            if !list.iter().any(|o| o.id == d.id) {
                list.push(d);
            }
        }
        n
    }

    pub fn load_bundle(path: &Path) -> Result<Vec<ClapDescriptor>, ClapError> {
        load_bundle_vm(path)
    }

    pub fn instantiate(id: &str) -> Result<Box<dyn Plugin>, ClapError> {
        let _ = parse_id(id).ok_or_else(|| ClapError::NotFound(id.to_string()))?;
        let (desc, info) = {
            let mut r = mobile_registry().lock().unwrap_or_else(PoisonError::into_inner);
            if r.failed.contains(id) {
                return Err(ClapError::Instantiate(id.to_string(), "failed before".into()));
            }
            let desc = ensure_scanned(&mut r).iter().find(|d| d.id == id).cloned().ok_or_else(|| ClapError::NotFound(id.to_string()))?;
            let info = *r.infos.entry(id.to_string()).or_insert_with(|| leak_vm_info(&desc.id, &desc.name, desc.category, desc.is_instrument));
            (desc, info)
        };
        instantiate_vm_from_path(&desc.path, info)
    }

    pub fn plugin_info(id: &str) -> Option<&'static PluginInfo> {
        parse_id(id)?;
        let mut r = mobile_registry().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&i) = r.infos.get(id) {
            return Some(i);
        }
        let desc = ensure_scanned(&mut r).iter().find(|d| d.id == id).cloned()?;
        let info = leak_vm_info(&desc.id, &desc.name, desc.category, desc.is_instrument);
        r.infos.insert(id.to_string(), info);
        Some(info)
    }
}
