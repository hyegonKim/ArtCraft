//! Cross-platform Zero-JIT C/C++ audio plugin binary host commands (`plugin.inspect_dll`,
//! `plugin.process_dll`, and `plugin.process_clip_dll`) supporting `.clap`, `.vst3`, and Adobe
//! Audition `.amio` DLLs across native and WebAssembly targets.

use craft_audio::AudioBuffer;
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipContent, FileFormat};

use super::{CommandSpec, always, bad, clip_ids_param, has_selection, str_param};
use crate::native_vm::{AudioDllHost, Limits, PluginHostError};
use crate::{Engine, EngineError, Result, cmd};

/// Upper bound on total samples processed in a single `plugin.process_dll` call.
const MAX_DLL_SAMPLES: usize = 16_000_000;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "plugin.inspect_dll",
            "Inspect Native Audio Plug-in DLL",
            [],
            None,
            "{path?: string, hex?: string, name?: string} → {pluginFormat, binaryFormat, arch, guestOs, pluginId, name, vendor, version, entrypointSymbol, companionCount}",
            always,
            inspect_dll
        ),
        cmd!(
            query "plugin.process_dll",
            "Process Audio Through Native Plug-in DLL",
            [],
            None,
            "{path?: string, hex?: string, name?: string, channels: [[f32, …], …], sampleRate?: number} → {channels, sampleRate, pluginFormat, pluginId}",
            always,
            process_dll
        ),
        cmd!(
            "plugin.process_clip_dll",
            "Process Clip Through Native Plug-in DLL",
            [],
            None,
            "{path?: string, hex?: string, name?: string, clip?: id, clips?: [id, …]} → {processed, pluginFormat, pluginId}",
            has_selection,
            process_clip_dll
        ),
    ]
}

fn map_vm_err(cmd_id: &str, err: PluginHostError) -> EngineError {
    match err {
        PluginHostError::UnsupportedArch(msg) => EngineError::Unsupported(msg),
        other => bad(cmd_id, other.to_string()),
    }
}

fn decode_hex_bytes(cmd_id: &str, hex: &str) -> Result<Vec<u8>> {
    let clean: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let body = clean.strip_prefix(b"0x").or_else(|| clean.strip_prefix(b"0X")).unwrap_or(&clean);
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return Err(bad(cmd_id, "`hex` must contain an even number of hexadecimal digits"));
    }
    let mut out = Vec::with_capacity(body.len() / 2);
    for &[hi_ch, lo_ch] in body.as_chunks::<2>().0 {
        let hi = hex_nibble(hi_ch).ok_or_else(|| bad(cmd_id, "invalid hexadecimal character in `hex`"))?;
        let lo = hex_nibble(lo_ch).ok_or_else(|| bad(cmd_id, "invalid hexadecimal character in `hex`"))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn load_audio_dll_host(cmd_id: &str, p: &Value) -> Result<AudioDllHost> {
    if let Some(hex) = str_param(p, "hex") {
        let bytes = decode_hex_bytes(cmd_id, hex)?;
        let hint = str_param(p, "name").or_else(|| str_param(p, "fileHint")).or_else(|| str_param(p, "path"));
        return AudioDllHost::from_bytes(bytes, hint, Limits::default()).map_err(|e| map_vm_err(cmd_id, e));
    }
    let Some(path) = str_param(p, "path") else {
        return Err(bad(cmd_id, "pass `path` or `hex`"));
    };
    if cfg!(target_arch = "wasm32") {
        return Err(EngineError::Unsupported("reading DLL files by `path` is unavailable on wasm32; pass `hex`".into()));
    }
    let bytes = crate::io::read_file(path)?;
    AudioDllHost::from_bytes(bytes, Some(path), Limits::default()).map_err(|e| map_vm_err(cmd_id, e))
}

fn inspect_dll(_e: &mut Engine, p: &Value) -> Result<Value> {
    let host = load_audio_dll_host("plugin.inspect_dll", p)?;
    let mut val = serde_json::to_value(host.summary()).map_err(|e| EngineError::Io(e.to_string()))?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("companionCount".into(), json!(host.companions().len()));
    }
    Ok(val)
}

fn parse_planar_channels(cmd_id: &str, p: &Value) -> Result<Vec<Vec<f32>>> {
    let arr = p.get("channels").and_then(Value::as_array).ok_or_else(|| bad(cmd_id, "`channels` array of planar f32 channel arrays required"))?;
    if arr.is_empty() || arr.len() > 8 {
        return Err(bad(cmd_id, "`channels` must contain between 1 and 8 channels"));
    }
    let mut expected_frames: Option<usize> = None;
    let mut total_samples = 0usize;
    let mut out = Vec::with_capacity(arr.len());
    for ch_val in arr {
        let samples_arr = ch_val.as_array().ok_or_else(|| bad(cmd_id, "each entry in `channels` must be an array of numbers"))?;
        if let Some(expected) = expected_frames {
            if samples_arr.len() != expected {
                return Err(bad(cmd_id, "all channels in `channels` must have the same frame count"));
            }
        } else {
            expected_frames = Some(samples_arr.len());
        }
        total_samples = total_samples
            .checked_add(samples_arr.len())
            .filter(|&n| n <= MAX_DLL_SAMPLES)
            .ok_or_else(|| bad(cmd_id, "audio buffer exceeds maximum sample budget"))?;
        let mut ch = Vec::with_capacity(samples_arr.len());
        for s in samples_arr {
            let v = s.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(cmd_id, "channel samples must be finite numbers"))?;
            ch.push(v as f32);
        }
        out.push(ch);
    }
    Ok(out)
}

fn sample_rate_param(cmd_id: &str, e: &Engine, p: &Value) -> Result<f64> {
    let Some(raw) = p.get("sampleRate").or_else(|| p.get("sample_rate")) else {
        return Ok(e.session().sample_rate.as_f64());
    };
    let sr = raw
        .as_f64()
        .filter(|v| v.is_finite() && (1_000.0..=768_000.0).contains(v))
        .ok_or_else(|| bad(cmd_id, "`sampleRate` must be between 1000 and 768000 Hz"))?;
    Ok(sr)
}

fn process_dll(e: &mut Engine, p: &Value) -> Result<Value> {
    let host = load_audio_dll_host("plugin.process_dll", p)?;
    let channels = parse_planar_channels("plugin.process_dll", p)?;
    let sample_rate = sample_rate_param("plugin.process_dll", e, p)?;
    let processed = host.process_f32(&channels, sample_rate).map_err(|err| map_vm_err("plugin.process_dll", err))?;
    let summary = host.summary();
    Ok(json!({
        "channels": processed,
        "sampleRate": sample_rate,
        "pluginFormat": summary.plugin_format,
        "pluginId": summary.plugin_id,
    }))
}

fn process_clip_dll(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD_ID: &str = "plugin.process_clip_dll";
    let host = load_audio_dll_host(CMD_ID, p)?;
    let ids = clip_ids_param(e, p);
    if ids.is_empty() {
        return Err(bad(CMD_ID, "select audio clips first"));
    }
    let sr = e.session().sample_rate;
    let mut done = 0usize;
    for id in ids {
        let Some((track, clip)) = e.session().find_clip(id).map(|(t, c)| (t, c.clone())) else {
            continue;
        };
        if !clip.is_audio() {
            continue;
        }
        let nch = e.session().track(track).map_or(1, |t| t.channels()).clamp(1, 8);
        crate::io::refuse_longer(e.session(), CMD_ID, &clip.name, "process", clip.length, crate::io::render_limit(nch))?;
        let audio = render_raw_clip_audio(e, track, &clip);
        let out = host.process_f32(&audio, sr.as_f64()).map_err(|err| map_vm_err(CMD_ID, err))?;
        let frames = out.first().map_or(0, Vec::len);
        let new_name = format!("{}-{}", clip.name, host.summary().name);
        let s = e.session_mut();
        let src = crate::io::add_source(s, &new_name, AudioBuffer { sample_rate: sr.hz(), channels: out }, None, FileFormat::Wav);
        let mut nc: Clip = clip.clone();
        nc.name = new_name;
        nc.content = ClipContent::Audio { source: src, offset: 0 };
        nc.length = i64::try_from(frames).unwrap_or(nc.length);
        nc.stretch = 1.0;
        nc.gain_db = 0.0;
        nc.gain_env.clear();
        nc.clamp_fades();
        if let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) {
            pl.clips.retain(|c| c.id != id);
        }
        crate::edit::place_clip(s, track, nc);
        done += 1;
    }
    let summary = host.summary();
    Ok(json!({
        "processed": done,
        "pluginFormat": summary.plugin_format,
        "pluginId": summary.plugin_id,
    }))
}

fn render_raw_clip_audio(e: &Engine, track: soundcraft_model::TrackId, clip: &Clip) -> Vec<Vec<f32>> {
    let mut tmp = e.session().clone();
    if let Some(c) = tmp.find_clip_mut(clip.id) {
        c.fade_in = Default::default();
        c.fade_out = Default::default();
        c.gain_db = 0.0;
        c.gain_env.clear();
    }
    if let Some(pl) = tmp.track_mut(track).and_then(|t| t.playlist_mut()) {
        pl.clips.retain(|c| c.id == clip.id);
    }
    soundcraft_mix::render_clips(&tmp, track, clip.range())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use craft_audio::AudioBuffer;
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

    use crate::Engine;

    fn hex_encode(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
        }
        s
    }

    /// Builds a minimal 64-bit PE32+ (`x86_64`) DLL with a single exported function at RVA `0x1000`.
    fn build_pe64_single_export_dll(export_name: &str, code: &[u8]) -> Vec<u8> {
        let mut img = vec![0u8; 0x0600];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());

        let pe = 0x80usize;
        img[pe..pe + 4].copy_from_slice(b"PE\0\0");
        img[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        img[pe + 6..pe + 8].copy_from_slice(&2u16.to_le_bytes()); // 2 sections
        img[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes()); // SizeOfOptionalHeader
        img[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes()); // DLL | LARGE_ADDRESS_AWARE

        let opt = pe + 24;
        img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes()); // PE32+
        img[opt + 24..opt + 32].copy_from_slice(&0x0000_0001_8000_0000u64.to_le_bytes());
        img[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes()); // SectionAlignment
        img[opt + 36..opt + 40].copy_from_slice(&0x0200u32.to_le_bytes()); // FileAlignment
        img[opt + 56..opt + 60].copy_from_slice(&0x3000u32.to_le_bytes()); // SizeOfImage
        img[opt + 60..opt + 64].copy_from_slice(&0x0200u32.to_le_bytes()); // SizeOfHeaders
        img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
        // DataDirectory[0] = Export Directory at RVA 0x2000
        img[opt + 112..opt + 116].copy_from_slice(&0x2000u32.to_le_bytes());
        img[opt + 116..opt + 120].copy_from_slice(&0x0200u32.to_le_bytes());

        let sec = opt + 0xF0;
        // Section 0: .text at RVA 0x1000, file offset 0x0200
        img[sec..sec + 6].copy_from_slice(b".text\0");
        img[sec + 8..sec + 12].copy_from_slice(&0x0200u32.to_le_bytes());
        img[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec + 16..sec + 20].copy_from_slice(&0x0200u32.to_le_bytes());
        img[sec + 20..sec + 24].copy_from_slice(&0x0200u32.to_le_bytes());
        // Section 1: .rdata at RVA 0x2000, file offset 0x0400
        let sec1 = sec + 40;
        img[sec1..sec1 + 7].copy_from_slice(b".rdata\0");
        img[sec1 + 8..sec1 + 12].copy_from_slice(&0x0200u32.to_le_bytes());
        img[sec1 + 12..sec1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 16..sec1 + 20].copy_from_slice(&0x0200u32.to_le_bytes());
        img[sec1 + 20..sec1 + 24].copy_from_slice(&0x0400u32.to_le_bytes());

        img[0x0200..0x0200 + code.len()].copy_from_slice(code);

        // Export Directory at file 0x0400 (RVA 0x2000)
        let ed = 0x0400usize;
        img[ed + 12..ed + 16].copy_from_slice(&0x2040u32.to_le_bytes()); // Name RVA ("test.dll")
        img[ed + 16..ed + 20].copy_from_slice(&1u32.to_le_bytes()); // Base
        img[ed + 20..ed + 24].copy_from_slice(&1u32.to_le_bytes()); // NumberOfFunctions
        img[ed + 24..ed + 28].copy_from_slice(&1u32.to_le_bytes()); // NumberOfNames
        img[ed + 28..ed + 32].copy_from_slice(&0x2028u32.to_le_bytes()); // AddressOfFunctions
        img[ed + 32..ed + 36].copy_from_slice(&0x202Cu32.to_le_bytes()); // AddressOfNames
        img[ed + 36..ed + 40].copy_from_slice(&0x2030u32.to_le_bytes()); // AddressOfNameOrdinals

        img[0x0428..0x042C].copy_from_slice(&0x1000u32.to_le_bytes()); // fn[0] = RVA 0x1000
        img[0x042C..0x0430].copy_from_slice(&0x2050u32.to_le_bytes()); // name[0] = RVA 0x2050
        img[0x0430..0x0432].copy_from_slice(&0u16.to_le_bytes()); // ord[0] = 0
        img[0x0440..0x0449].copy_from_slice(b"test.dll\0");
        img[0x0450..0x0450 + export_name.len()].copy_from_slice(export_name.as_bytes());
        img[0x0450 + export_name.len()] = 0;
        img
    }

    /// Synthetic Win64 `.amio` C++ plugin whose `AmioEntryPoint` scales all planar `f32` samples by `0.5`.
    fn synthetic_half_gain_amio_dll() -> Vec<u8> {
        let code: &[u8] = &[
            0x4D, 0x85, 0xC0, // 00: test r8, r8 (frames)
            0x74, 0x3C, // 03: jz done (0x41)
            0x4D, 0x85, 0xC9, // 05: test r9, r9 (channels)
            0x74, 0x37, // 08: jz done (0x41)
            0x4C, 0x8B, 0x12, // 0A: mov r10, [rdx] (ptrs_arr)
            0xB8, 0x00, 0x00, 0x00, 0x3F, // 0D: mov eax, 0x3F000000 (0.5f32)
            0x66, 0x0F, 0x6E, 0xC8, // 12: movd xmm1, eax
            0x45, 0x31, 0xDB, // 16: xor r11d, r11d
            // ch_loop (0x19):
            0x4D, 0x39, 0xCB, // 19: cmp r11, r9
            0x73, 0x23, // 1C: jae done (0x41)
            0x4B, 0x8B, 0x04, 0xDA, // 1E: mov rax, [r10 + r11*8]
            0x31, 0xC9, // 22: xor ecx, ecx
            // frame_loop (0x24):
            0x4C, 0x39, 0xC1, // 24: cmp rcx, r8
            0x73, 0x13, // 27: jae next_ch (0x3C)
            0xF3, 0x0F, 0x10, 0x04, 0x88, // 29: movss xmm0, [rax + rcx*4]
            0xF3, 0x0F, 0x59, 0xC1, // 2E: mulss xmm0, xmm1
            0xF3, 0x0F, 0x11, 0x04, 0x88, // 32: movss [rax + rcx*4], xmm0
            0x48, 0xFF, 0xC1, // 37: inc rcx
            0xEB, 0xE8, // 3A: jmp frame_loop (0x24)
            // next_ch (0x3C):
            0x49, 0xFF, 0xC3, // 3C: inc r11
            0xEB, 0xD8, // 3F: jmp ch_loop (0x19)
            // done (0x41):
            0x31, 0xC0, // 41: xor eax, eax
            0xC3, // 43: ret
        ];
        build_pe64_single_export_dll("AmioEntryPoint", code)
    }

    #[test]
    fn inspect_and_process_synthetic_amio_dll() {
        let mut e = Engine::default();
        let hex = hex_encode(&synthetic_half_gain_amio_dll());

        let meta = e.execute("plugin.inspect_dll", &json!({"hex": hex, "name": "HalfGain.amio"})).unwrap();
        assert_eq!(meta["pluginFormat"], "audition_amio");
        assert_eq!(meta["arch"], "x86_64");
        assert_eq!(meta["guestOs"], "windows");
        assert_eq!(meta["pluginId"], "amio:HalfGain");
        assert_eq!(meta["name"], "HalfGain");
        assert_eq!(meta["entrypointSymbol"], "AmioEntryPoint");

        let res = e
            .execute(
                "plugin.process_dll",
                &json!({
                    "hex": hex,
                    "name": "HalfGain.amio",
                    "sampleRate": 48000.0,
                    "channels": [[1.0, -0.5, 0.25, 0.0], [0.8, -0.4, 0.2, -1.0]],
                }),
            )
            .unwrap();
        assert_eq!(res["pluginFormat"], "audition_amio");
        let ch0: Vec<f32> = res["channels"][0].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
        let ch1: Vec<f32> = res["channels"][1].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
        assert_eq!(ch0, vec![0.5, -0.25, 0.125, 0.0]);
        assert_eq!(ch1, vec![0.4, -0.2, 0.1, -0.5]);
    }

    #[test]
    fn inspect_synthetic_clap_dll_header() {
        let mut e = Engine::default();
        // Minimal `clap_entry` export (36 bytes of zeroed struct -> probe falls back cleanly to static metadata)
        let clap_bytes = build_pe64_single_export_dll("clap_entry", &[0u8; 48]);
        let meta = e.execute("plugin.inspect_dll", &json!({"hex": hex_encode(&clap_bytes), "name": "SynthGain.clap"})).unwrap();
        assert_eq!(meta["pluginFormat"], "clap_audio");
        assert_eq!(meta["arch"], "x86_64");
        assert_eq!(meta["guestOs"], "windows");
        assert_eq!(meta["entrypointSymbol"], "clap_entry");
    }

    #[test]
    fn process_clip_dll_transforms_session_clip_and_undoes() {
        let mut e = Engine::default();
        let hex = hex_encode(&synthetic_half_gain_amio_dll());
        let tid = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Lead"));
        let cid = {
            let s = e.session_mut();
            let src = crate::io::add_source(
                s,
                "tone",
                AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.8, -0.6, 0.4, -0.2]] },
                None,
                FileFormat::Wav,
            );
            let cid = s.new_clip_id();
            crate::edit::place_clip(s, tid, Clip::audio(cid, "tone", src, 0, 0, 4));
            s.edit.selected_clips = vec![cid];
            cid
        };

        let out = e.execute("plugin.process_clip_dll", &json!({"hex": hex, "name": "HalfGain.amio", "clip": cid.0})).unwrap();
        assert_eq!(out["processed"], 1);
        let rendered = soundcraft_mix::render_clips(e.session(), tid, soundcraft_time::Range::new(0, 4));
        for (got, want) in rendered[0].iter().zip([0.4f32, -0.3, 0.2, -0.1]) {
            assert!((got - want).abs() < 1e-5, "got {got}, want {want}");
        }

        assert!(e.undo());
        let restored = soundcraft_mix::render_clips(e.session(), tid, soundcraft_time::Range::new(0, 4));
        for (got, want) in restored[0].iter().zip([0.8f32, -0.6, 0.4, -0.2]) {
            assert!((got - want).abs() < 1e-5, "got {got}, want {want}");
        }
    }

    #[test]
    fn inspect_installed_audition_amio_wav_if_present() {
        let amio_path = std::path::Path::new(r"C:\Program Files\Adobe\Adobe Audition 2027\PlugIns\Amio\AmioWav.amio");
        if !amio_path.is_file() {
            return;
        }
        let mut e = Engine::default();
        let meta = e.execute("plugin.inspect_dll", &json!({"path": amio_path.to_string_lossy()})).unwrap();
        assert_eq!(meta["pluginFormat"], "audition_amio");
        assert_eq!(meta["arch"], "x86_64");
        assert_eq!(meta["guestOs"], "windows");
        assert_eq!(meta["name"], "AmioWav");
        assert!(!meta["entrypointSymbol"].as_str().unwrap_or_default().is_empty());
    }
}
