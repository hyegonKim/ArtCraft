//! Safe wrappers around [`crate::native_vm`] for compiled C++ Adobe Illustrator `.aip` vector path
//! filters and Photoshop `.8bf` raster bitmap filters in AniCraft.

use serde::{Deserialize, Serialize};

use crate::native_vm::{
    AipBezierSegment, AipHost, AipRegistrationProbe, AipSubpath, Filter8bfHost, ImageBuffer8bf, Limits as VmLimits, PixelDepth8bf, PluginDescriptor,
    PluginFormat, PluginHostError, inspect_plugin_binary,
};
use crate::{Error, Limits, Result};

/// Summary returned by [`inspect_native_plugin`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativePluginInspection {
    pub descriptor: PluginDescriptor,
    pub filters: Vec<String>,
    pub effects: Vec<String>,
    pub menus: usize,
}

/// Whether `bytes` has a 64-bit PE32+, Mach-O / Universal Fat, or ELF64 header supported by
/// [`crate::native_vm`].
pub fn is_native_plugin_bytes(bytes: &[u8]) -> bool {
    crate::native_vm::pe::is_pe_binary(bytes) || crate::native_vm::macho::is_macho_or_fat(bytes) || crate::native_vm::elf::is_elf64(bytes)
}

/// Resolves a macOS CFBundle directory (`Foo.aip/Contents/MacOS/Foo` or `Foo.plugin/Contents/MacOS/...`)
/// to its inner Mach-O executable file when `path` is a bundle directory on disk.
#[cfg(not(target_arch = "wasm32"))]
pub fn resolve_bundle_executable(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let ext = path.extension()?;
    if !(ext.eq_ignore_ascii_case("aip")
        || ext.eq_ignore_ascii_case("bundle")
        || ext.eq_ignore_ascii_case("plugin")
        || ext.eq_ignore_ascii_case("8bf"))
        || !path.is_dir()
    {
        return None;
    }
    let macos_dir = path.join("Contents").join("MacOS");
    if let Some(stem) = path.file_stem() {
        let direct = macos_dir.join(stem);
        if direct.is_file() {
            return Some(direct);
        }
    }
    let mut entries: Vec<std::path::PathBuf> =
        std::fs::read_dir(macos_dir).ok()?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file()).collect();
    entries.sort();
    entries.into_iter().next()
}

fn map_vm_err(e: PluginHostError) -> Error {
    let detail = e.to_string();
    match e {
        PluginHostError::InvalidBinary(_) | PluginHostError::UnsupportedArch(_) | PluginHostError::MissingEntrypoint(_) => Error::Module(detail),
        PluginHostError::Limit(_) => Error::Limit("instruction budget".into()),
        PluginHostError::Abi(_) => Error::Abi(detail),
        PluginHostError::MemoryFault(_) | PluginHostError::CpuTrap(_) => Error::Trap(detail),
        PluginHostError::PluginError(_) => Error::Failed(detail),
    }
}

fn to_vm_limits(limits: &Limits) -> VmLimits {
    VmLimits {
        max_binary_bytes: limits.max_module_bytes.max(64 << 20),
        max_memory_bytes: limits.max_memory_bytes.max(64 << 20),
        instruction_budget: limits.fuel.clamp(100_000, 1_000_000_000),
        max_call_depth: limits.max_recursion_depth.clamp(16, 512),
    }
}

/// Inspects a compiled C++ native plugin binary (`.aip`, `.8bf`, `.bundle`, `.plugin`, `.so`)
/// and, for `.aip` binaries, probes registered filter/effect/menu titles in an isolated VM.
pub fn inspect_native_plugin(bytes: &[u8], file_hint: Option<&str>, limits: &Limits) -> Result<NativePluginInspection> {
    let vm_limits = to_vm_limits(limits);
    if bytes.len() > vm_limits.max_binary_bytes {
        return Err(Error::Module(format!("module is {} bytes (limit {})", bytes.len(), vm_limits.max_binary_bytes)));
    }
    let descriptor = inspect_plugin_binary(bytes, file_hint).map_err(map_vm_err)?;
    let probe = if descriptor.plugin_format == PluginFormat::IllustratorAip {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            AipHost::from_bytes(bytes.to_vec(), file_hint, vm_limits).and_then(|h| h.probe_registration())
        }))
        .ok()
        .and_then(std::result::Result::ok)
        .unwrap_or_else(AipRegistrationProbe::default)
    } else {
        AipRegistrationProbe::default()
    };
    Ok(NativePluginInspection { descriptor, filters: probe.filters, effects: probe.effects, menus: probe.menus })
}

/// Output of [`apply_aip_contours`]: kept contours per input (`None` when disposed without
/// replacement), newly added contours, and the plugin descriptor.
#[derive(Clone, Debug, PartialEq)]
pub struct AipContoursOutput {
    pub kept: Vec<Option<AipSubpath>>,
    pub added: Vec<AipSubpath>,
    pub descriptor: PluginDescriptor,
}

/// Executes a compiled C++ Adobe Illustrator `.aip` / `.bundle` vector filter or live effect on
/// cubic Bezier `contours`.
pub fn apply_aip_contours(
    bytes: &[u8],
    file_hint: Option<&str>,
    contours: &[AipSubpath],
    param_scalar: f64,
    limits: &Limits,
) -> Result<AipContoursOutput> {
    let vm_limits = to_vm_limits(limits);
    if bytes.len() > vm_limits.max_binary_bytes {
        return Err(Error::Module(format!("module is {} bytes (limit {})", bytes.len(), vm_limits.max_binary_bytes)));
    }
    let scalar = if param_scalar.is_finite() { param_scalar } else { 0.0 };
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<AipContoursOutput> {
        let host = AipHost::from_bytes(bytes.to_vec(), file_hint, vm_limits).map_err(map_vm_err)?;
        let descriptor = host.descriptor().clone();
        let (kept, added) = host.execute_paths_detailed(contours, scalar).map_err(map_vm_err)?;
        Ok(AipContoursOutput { kept, added, descriptor })
    }));
    run.map_err(|_| Error::Trap("the native .aip runtime panicked".into()))?
}

/// Executes a compiled C++ Adobe Illustrator `.aip` / `.bundle` vector filter on `contours` and
/// returns the flattened list of surviving and newly added `AipSubpath` contours.
pub fn apply_aip_subpaths(
    bytes: &[u8],
    file_hint: Option<&str>,
    contours: &[AipSubpath],
    param_scalar: f64,
    limits: &Limits,
) -> Result<(Vec<AipSubpath>, PluginDescriptor)> {
    let out = apply_aip_contours(bytes, file_hint, contours, param_scalar, limits)?;
    let merged: Vec<AipSubpath> = out.kept.into_iter().flatten().chain(out.added).collect();
    Ok((merged, out.descriptor))
}

/// Executes a compiled C++ Adobe Photoshop `.8bf` / `.plugin` / `.so` raster filter on straight
/// `RGBA8` pixels (`width * height * 4` bytes) in an isolated user-mode VM.
pub fn apply_8bf_rgba8(
    bytes: &[u8],
    file_hint: Option<&str>,
    width: u32,
    height: u32,
    rgba: &[u8],
    limits: &Limits,
) -> Result<(Vec<u8>, PluginDescriptor)> {
    let vm_limits = to_vm_limits(limits);
    if bytes.len() > vm_limits.max_binary_bytes {
        return Err(Error::Module(format!("module is {} bytes (limit {})", bytes.len(), vm_limits.max_binary_bytes)));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| Error::Params("bitmap dimensions overflow".into()))?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err(Error::Params(format!("expected {expected} RGBA8 bytes for {width}x{height} bitmap, got {}", rgba.len())));
    }
    if expected > vm_limits.max_memory_bytes / 4 {
        return Err(Error::Limit("memory budget (the bitmap is too large for the .8bf VM)".into()));
    }
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(Vec<u8>, PluginDescriptor)> {
        let host = Filter8bfHost::from_bytes(bytes.to_vec(), file_hint, vm_limits).map_err(map_vm_err)?;
        let samples: Vec<f32> = rgba.iter().map(|&b| f32::from(b) / 255.0).collect();
        let input = ImageBuffer8bf::from_rgba_f32(width, height, samples, PixelDepth8bf::U8).map_err(map_vm_err)?;
        let out = host.execute_with_limits(&input, vm_limits).map_err(map_vm_err)?;
        let out_rgba: Vec<u8> = out.samples.iter().map(|&v| if v.is_finite() { (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8 } else { 0 }).collect();
        Ok((out_rgba, host.descriptor().clone()))
    }));
    run.map_err(|_| Error::Trap("the native .8bf runtime panicked".into()))?
}

/// Convenience constructor for a corner anchor in `AIPathSegment` coordinates.
pub const fn aip_corner_anchor(x: f64, y: f64) -> AipBezierSegment {
    AipBezierSegment { p: [x, y], h_in: [x, y], h_out: [x, y], corner: true }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_min_pe64(export_name: &str, code: &[u8]) -> Vec<u8> {
        let mut img = vec![0u8; 0x3000];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let pe = 0x80usize;
        img[pe..pe + 4].copy_from_slice(b"PE\0\0");
        img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes());
        img[pe + 6..pe + 8].copy_from_slice(&2u16.to_le_bytes());
        img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes());
        img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes());
        let opt = pe + 24;
        img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
        img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
        img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
        img[opt + 36..opt + 40].copy_from_slice(&0x0400u32.to_le_bytes());
        img[opt + 56..opt + 60].copy_from_slice(&0x4000u32.to_le_bytes());
        img[opt + 60..opt + 64].copy_from_slice(&0x0400u32.to_le_bytes());
        img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        let dd = opt + 112;
        img[dd..dd + 4].copy_from_slice(&0x2000u32.to_le_bytes());
        img[dd + 4..dd + 8].copy_from_slice(&0x200u32.to_le_bytes());
        let sh = opt + 0xF0;
        for (idx, (name, vsize, rva, rsz, roff)) in
            [(b".text\0", 0x1000u32, 0x1000u32, 0x0800u32, 0x0400u32), (b".edata", 0x1000, 0x2000, 0x0400, 0x0C00)].into_iter().enumerate()
        {
            let o = sh + idx * 40;
            img[o..o + 6].copy_from_slice(name);
            img[o + 8..o + 12].copy_from_slice(&vsize.to_le_bytes());
            img[o + 12..o + 16].copy_from_slice(&rva.to_le_bytes());
            img[o + 16..o + 20].copy_from_slice(&rsz.to_le_bytes());
            img[o + 20..o + 24].copy_from_slice(&roff.to_le_bytes());
        }
        img[0x0400..0x0400 + code.len()].copy_from_slice(code);
        let eo = 0x0C00usize;
        img[eo + 16..eo + 20].copy_from_slice(&1u32.to_le_bytes());
        img[eo + 20..eo + 24].copy_from_slice(&1u32.to_le_bytes());
        img[eo + 24..eo + 28].copy_from_slice(&1u32.to_le_bytes());
        img[eo + 28..eo + 32].copy_from_slice(&0x2040u32.to_le_bytes());
        img[eo + 32..eo + 36].copy_from_slice(&0x2044u32.to_le_bytes());
        img[eo + 36..eo + 40].copy_from_slice(&0x2048u32.to_le_bytes());
        img[eo + 0x40..eo + 0x44].copy_from_slice(&0x1000u32.to_le_bytes());
        img[eo + 0x44..eo + 0x48].copy_from_slice(&0x2050u32.to_le_bytes());
        img[eo + 0x50..eo + 0x50 + export_name.len()].copy_from_slice(export_name.as_bytes());
        img
    }

    #[test]
    fn inspect_and_noop_native_wrappers_succeed() {
        let pe = build_min_pe64("PluginMain", &[0x31, 0xC0, 0xC3]); // xor eax, eax; ret
        assert!(is_native_plugin_bytes(&pe));
        let info = inspect_native_plugin(&pe, Some("Noop.aip"), &Limits::default()).unwrap();
        assert_eq!(info.descriptor.plugin_format, PluginFormat::IllustratorAip);
        assert_eq!(info.descriptor.entrypoint_symbol, "PluginMain");

        let contours = vec![AipSubpath { closed: true, segments: vec![aip_corner_anchor(0.0, 0.0), aip_corner_anchor(10.0, 0.0)] }];
        let (out, _) = apply_aip_subpaths(&pe, Some("Noop.aip"), &contours, 0.0, &Limits::default()).unwrap();
        assert_eq!(out, contours);
    }
}
