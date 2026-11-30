//! Safe cross-platform Photoshop `.8bi` C++ image format plug-in inspection, decoding, and encoding.
//!
//! Wraps [`crate::native_vm::Format8biHost`] and [`crate::native_vm::inspect_plugin_binary`] so
//! compiled 64-bit `PE32+`, `Mach-O` / Universal, and `ELF64` `.8bi` reader/writer modules run inside
//! PhotoCraft's zero-JIT sandboxed guest VM with automatic or explicit companion shared libraries.

use crate::native_vm::{
    CompanionLibrary, Format8biHost, ImageBuffer8bf, Limits as VmLimits, PixelDepth8bf, PluginDescriptor, PluginFormat, PluginHostError, inspect_plugin_binary,
};
use crate::{Error, Result};

/// Decoded RGBA image returned by [`read_8bi_rgba_f32`] and [`read_8bi_rgba_f32_with_companions`].
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded8biImage {
    pub width: u32,
    pub height: u32,
    pub depth: PixelDepth8bf,
    /// Interleaved straight-alpha RGBA samples normalized to `[0.0, 1.0]` (`width * height * 4`).
    pub rgba: Vec<f32>,
}

pub(crate) fn native_8bi_err(e: PluginHostError) -> Error {
    match e {
        PluginHostError::InvalidBinary(m) | PluginHostError::UnsupportedArch(m) => Error::Module(m),
        PluginHostError::MissingEntrypoint(m) | PluginHostError::Abi(m) => Error::Abi(m),
        PluginHostError::MemoryFault(m) | PluginHostError::CpuTrap(m) => Error::Trap(m),
        PluginHostError::Limit(m) => {
            if m.contains("instruction budget") {
                Error::Limit("instruction budget".into())
            } else if m.contains("binary size") {
                Error::Module(m)
            } else {
                Error::Limit(m)
            }
        }
        PluginHostError::PluginError(code) => Error::Failed(format!(".8bi format plug-in returned error code {code}")),
    }
}

/// Inspects a compiled `.8bi` C++ image format binary without executing guest instructions.
pub fn inspect_8bi(plugin_bytes: &[u8], file_hint: Option<&str>) -> Result<PluginDescriptor> {
    let mut desc = inspect_plugin_binary(plugin_bytes, file_hint.or(Some("format.8bi"))).map_err(native_8bi_err)?;
    if matches!(desc.pipl.format_hint, Some(PluginFormat::AfterEffectsAex | PluginFormat::PremierePrm | PluginFormat::IllustratorAip))
        || desc.pipl.kind_4cc == "8BFM"
    {
        return Err(Error::Abi(format!("plug-in kind {:?} is not a Photoshop .8bi image format module", desc.pipl.kind_4cc)));
    }
    if matches!(desc.pipl.kind_4cc.as_str(), "" | "8BIF" | "8BYM") || file_hint.and_then(PluginFormat::from_extension) == Some(PluginFormat::Photoshop8bi) {
        desc.plugin_format = PluginFormat::Photoshop8bi;
    }
    Ok(desc)
}

/// Decodes `image_bytes` through a compiled `.8bi` C++ format plug-in with default VM limits.
/// When `file_hint` is a native file path, companion `.dll`/`.dylib`/`.so` libraries in the same
/// directory or bundle are discovered and linked automatically.
pub fn read_8bi_rgba_f32(plugin_bytes: &[u8], file_hint: Option<&str>, image_bytes: &[u8]) -> Result<Decoded8biImage> {
    read_8bi_rgba_f32_with_companions(plugin_bytes, Vec::new(), file_hint, image_bytes, VmLimits::default())
}

/// Decodes `image_bytes` through a compiled `.8bi` C++ format plug-in with explicit `companions`
/// (auto-discovered from `file_hint` on native targets when `companions` is empty) and `limits`.
pub fn read_8bi_rgba_f32_with_companions(
    plugin_bytes: &[u8],
    companions: Vec<CompanionLibrary>,
    file_hint: Option<&str>,
    image_bytes: &[u8],
    limits: VmLimits,
) -> Result<Decoded8biImage> {
    let _ = inspect_8bi(plugin_bytes, file_hint)?;
    let host =
        Format8biHost::from_bytes_with_companions(plugin_bytes.to_vec(), companions, file_hint.or(Some("format.8bi")), limits).map_err(native_8bi_err)?;
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| host.read_image(image_bytes)));
    let decoded = run.map_err(|_| Error::Trap("the runtime panicked".into()))?.map_err(native_8bi_err)?;
    let int_depth = decoded.depth != PixelDepth8bf::F32;
    let rgba = decoded
        .samples
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            if !v.is_finite() {
                0.0
            } else if int_depth || i % 4 == 3 {
                v.clamp(0.0, 1.0)
            } else {
                v
            }
        })
        .collect();
    Ok(Decoded8biImage { width: decoded.width, height: decoded.height, depth: decoded.depth, rgba })
}

/// Encodes interleaved straight-alpha `rgba` (`width * height * 4` floats) via a compiled `.8bi`
/// C++ format plug-in with default VM limits. Companion libraries are discovered from `file_hint`
/// automatically on native targets.
pub fn write_8bi_rgba_f32(plugin_bytes: &[u8], file_hint: Option<&str>, width: u32, height: u32, rgba: &[f32], depth: PixelDepth8bf) -> Result<Vec<u8>> {
    let buf = ImageBuffer8bf::from_rgba_f32(width, height, rgba.to_vec(), depth).map_err(native_8bi_err)?;
    write_8bi_rgba_f32_with_companions(plugin_bytes, Vec::new(), file_hint, &buf, VmLimits::default())
}

/// Encodes `image` via a compiled `.8bi` C++ format plug-in with explicit `companions`
/// (auto-discovered from `file_hint` on native targets when `companions` is empty) and `limits`.
pub fn write_8bi_rgba_f32_with_companions(
    plugin_bytes: &[u8],
    companions: Vec<CompanionLibrary>,
    file_hint: Option<&str>,
    image: &ImageBuffer8bf,
    limits: VmLimits,
) -> Result<Vec<u8>> {
    if image.width == 0 || image.height == 0 || image.width > 16384 || image.height > 16384 {
        return Err(Error::Params(format!("invalid .8bi dimensions {}x{}", image.width, image.height)));
    }
    let _ = inspect_8bi(plugin_bytes, file_hint)?;
    let host =
        Format8biHost::from_bytes_with_companions(plugin_bytes.to_vec(), companions, file_hint.or(Some("format.8bi")), limits).map_err(native_8bi_err)?;
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| host.write_image(image)));
    run.map_err(|_| Error::Trap("the runtime panicked".into()))?.map_err(native_8bi_err)
}
