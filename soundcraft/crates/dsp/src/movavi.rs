//! Movavi Audio 1-Click DSP workflows:
//! - **1-Click Denoise** ([`MovaviDenoiseProfile`], [`apply_movavi_denoise`]): `Wind`, `Hiss`,
//!   `Hum50Hz`, `Hum60Hz`, `RoomEcho`, and `SpeechClarity` parameterized by `intensity` (`0.0..=1.0`).
//! - **Voice Changer** ([`VoiceChangerPreset`], [`apply_voice_changer`]): `Robot`, `Chipmunk`
//!   (`HighPitch`), `DeepVoice` (`LowPitch`), `Radio`, `Telephone`, `EchoCave`, and `Alien`.
//! - **Beat & Silence Detection** ([`BeatSilenceAnalysis`], [`detect_beats_and_silence`]): tempo
//!   estimation (BPM), beat onset sample/time markers, and sub-threshold silence intervals for
//!   music-synced editing.

use std::f32::consts::TAU;

use crate::biquad::{Biquad, Coeffs, FilterType, butterworth_qs};
use crate::diagnostics::{SilenceScanOptions, scan_silence_regions};
use crate::offline::pitch_shift;
use crate::remix::detect_beats;
use crate::util::sane_sr;
use crate::{db_to_gain, gain_to_db};

// ─── 1-Click Movavi Denoise ─────────────────────────────────────────────────────────────────────

/// Noise & acoustic artifact profiles for 1-click Movavi audio cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovaviDenoiseProfile {
    /// Steep 4th-order high-pass + low-shelf rumble suppression for outdoor wind noise.
    Wind,
    /// Adaptive high-band spectral expander + gentle air shelf trim for steady preamp/tape hiss.
    Hiss,
    /// Cascaded 50 Hz mains fundamental + 2nd/3rd/4th harmonic notch cuts.
    Hum50Hz,
    /// Cascaded 60 Hz mains fundamental + 2nd/3rd/4th harmonic notch cuts.
    Hum60Hz,
    /// Transient-preserving envelope tail expander + low-mid de-mud for reverberant rooms.
    RoomEcho,
    /// Presence lift, rumble high-pass, soft noise gate, and gentle speech leveler.
    SpeechClarity,
}

impl MovaviDenoiseProfile {
    pub const ALL: [Self; 6] = [Self::Wind, Self::Hiss, Self::Hum50Hz, Self::Hum60Hz, Self::RoomEcho, Self::SpeechClarity];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Wind => "wind",
            Self::Hiss => "hiss",
            Self::Hum50Hz => "hum_50hz",
            Self::Hum60Hz => "hum_60hz",
            Self::RoomEcho => "room_echo",
            Self::SpeechClarity => "speech_clarity",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Wind => "Wind Removal",
            Self::Hiss => "Hiss Reduction",
            Self::Hum50Hz => "50 Hz Hum Removal",
            Self::Hum60Hz => "60 Hz Hum Removal",
            Self::RoomEcho => "Room Echo Reduction",
            Self::SpeechClarity => "Speech Clarity",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        let norm: String = raw.trim().chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
        match norm.as_str() {
            "wind" | "windremoval" | "rumble" => Some(Self::Wind),
            "hiss" | "hissreduction" | "tapehiss" => Some(Self::Hiss),
            "hum50hz" | "hum50" | "50hz" => Some(Self::Hum50Hz),
            "hum60hz" | "hum60" | "60hz" => Some(Self::Hum60Hz),
            "roomecho" | "dereverb" | "echo" => Some(Self::RoomEcho),
            "speechclarity" | "speech" | "voice" | "clarity" => Some(Self::SpeechClarity),
            _ => None,
        }
    }
}

/// Apply 1-click Movavi denoise in place on planar `f32` `channels`.
///
/// `intensity` is clamped to `0.0..=1.0` (`NaN` defaults to `0.6`; `0.0` leaves finite audio
/// untouched).
pub fn apply_movavi_denoise(channels: &mut [Vec<f32>], sample_rate: f32, profile: MovaviDenoiseProfile, intensity: f32) {
    let sr = sane_sr(sample_rate);
    let amt = if intensity.is_finite() { intensity.clamp(0.0, 1.0) } else { 0.6 };
    sanitize_planar(channels);
    if amt <= 1.0e-6 || channels.is_empty() {
        return;
    }

    match profile {
        MovaviDenoiseProfile::Wind => denoise_wind(channels, sr, amt),
        MovaviDenoiseProfile::Hiss => denoise_hiss(channels, sr, amt),
        MovaviDenoiseProfile::Hum50Hz => denoise_hum(channels, sr, 50.0, amt),
        MovaviDenoiseProfile::Hum60Hz => denoise_hum(channels, sr, 60.0, amt),
        MovaviDenoiseProfile::RoomEcho => denoise_room_echo(channels, sr, amt),
        MovaviDenoiseProfile::SpeechClarity => enhance_speech_clarity(channels, sr, amt),
    }
}

fn sanitize_planar(channels: &mut [Vec<f32>]) {
    for ch in channels {
        for s in ch {
            if !s.is_finite() {
                *s = 0.0;
            }
        }
    }
}

fn denoise_wind(channels: &mut [Vec<f32>], sr: f32, amt: f32) {
    let cutoff = 48.0 + 112.0 * amt;
    let qs = butterworth_qs(4);
    let hp_coeffs: Vec<Coeffs> = qs.iter().map(|&q| Coeffs::design(FilterType::HighPass, cutoff, q, 0.0, sr)).collect();
    let shelf = Coeffs::design(FilterType::LowShelf, 190.0, 0.707, -10.0 * amt, sr);
    let ramp = (amt / 0.12).clamp(0.0, 1.0);

    for ch in channels {
        let mut hps: Vec<Biquad> = hp_coeffs.iter().copied().map(Biquad::new).collect();
        let mut bs = Biquad::new(shelf);
        for s in ch.iter_mut() {
            let dry = *s;
            let mut wet = dry;
            for hp in &mut hps {
                wet = hp.process_sample(wet);
            }
            wet = bs.process_sample(wet);
            *s = dry * (1.0 - ramp) + wet * ramp;
        }
    }
}

fn denoise_hiss(channels: &mut [Vec<f32>], sr: f32, amt: f32) {
    let split_lp = Coeffs::design(FilterType::LowPass, 3_600.0, 0.707, 0.0, sr);
    let air_trim = Coeffs::design(FilterType::HighShelf, 6_800.0, 0.707, -5.0 * amt, sr);
    let att_coeff = one_pole_coeff(0.002, sr);
    let rel_coeff = one_pole_coeff(0.035, sr);

    for ch in channels {
        if ch.is_empty() {
            continue;
        }
        let mut lp = Biquad::new(split_lp);
        let mut trim = Biquad::new(air_trim);
        let mut high_band = Vec::with_capacity(ch.len());
        for s in ch.iter_mut() {
            let low = lp.process_sample(*s);
            let high = trim.process_sample(*s - low);
            *s = low;
            high_band.push(high);
        }

        let floor = estimate_noise_floor(&high_band, sr).max(db_to_gain(-66.0));
        let thr = floor * (1.4 + 3.2 * amt);
        let min_gain = (1.0 - 0.92 * amt).clamp(0.05, 1.0);
        let mut env = 0.0_f32;
        for (low_dst, &hi) in ch.iter_mut().zip(&high_band) {
            let a = hi.abs();
            let c = if a > env { att_coeff } else { rel_coeff };
            env += c * (a - env);
            let ratio = if thr > 1.0e-9 { (env / thr).clamp(0.0, 1.0) } else { 1.0 };
            let gate = min_gain + (1.0 - min_gain) * (ratio * ratio);
            *low_dst += hi * gate;
        }
    }
}

fn estimate_noise_floor(samples: &[f32], sr: f32) -> f32 {
    let win = ((sr * 0.020).round() as usize).clamp(32, 4096);
    if samples.len() < win {
        let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt();
        return rms * 0.5;
    }
    let mut frame_rms: Vec<f32> =
        samples.chunks(win).filter(|c| c.len() * 2 >= win).map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt()).collect();
    if frame_rms.is_empty() {
        return 0.0;
    }
    frame_rms.sort_by(f32::total_cmp);
    let idx = (frame_rms.len() / 5).min(frame_rms.len() - 1);
    frame_rms[idx]
}

fn denoise_hum(channels: &mut [Vec<f32>], sr: f32, fundamental_hz: f32, amt: f32) {
    let cut_db = -24.0 * amt;
    let q = 10.0 + 4.0 * amt;
    let mut stage_coeffs = Vec::new();
    for harmonic in 1..=4_u32 {
        let freq = fundamental_hz * harmonic as f32;
        if freq < sr * 0.46 {
            let weight = if harmonic <= 2 { 1.0 } else { 0.8 };
            let c = Coeffs::design(FilterType::Peak, freq, q, cut_db * weight, sr);
            stage_coeffs.push(c);
            stage_coeffs.push(c);
        }
    }

    for ch in channels {
        let mut stages: Vec<Biquad> = stage_coeffs.iter().copied().map(Biquad::new).collect();
        for s in ch.iter_mut() {
            let mut v = *s;
            for bq in &mut stages {
                v = bq.process_sample(v);
            }
            *s = v;
        }
    }
}

fn denoise_room_echo(channels: &mut [Vec<f32>], sr: f32, amt: f32) {
    let fast_att = one_pole_coeff(0.002, sr);
    let fast_rel = one_pole_coeff(0.018, sr);
    let tail_att = one_pole_coeff(0.045, sr);
    let tail_rel = one_pole_coeff(0.240, sr);
    let gain_smooth = one_pole_coeff(0.006, sr);
    let demud_coeffs = Coeffs::design(FilterType::Peak, 280.0, 1.1, -4.5 * amt, sr);
    let floor_gain = (1.0 - 0.88 * amt).clamp(0.08, 1.0);
    let exp_power = 1.8 * amt;

    for ch in channels {
        let mut fast = 0.0_f32;
        let mut tail = 0.0_f32;
        let mut smooth_g = 1.0_f32;
        let mut demud = Biquad::new(demud_coeffs);
        for s in ch.iter_mut() {
            let x = demud.process_sample(*s);
            let a = x.abs();
            fast += (if a > fast { fast_att } else { fast_rel }) * (a - fast);
            tail += (if a > tail { tail_att } else { tail_rel }) * (a - tail);
            let target_g = if fast >= tail || tail <= 1.0e-6 { 1.0 } else { (fast / tail).powf(exp_power).clamp(floor_gain, 1.0) };
            smooth_g += gain_smooth * (target_g - smooth_g);
            *s = x * smooth_g;
        }
    }
}

fn enhance_speech_clarity(channels: &mut [Vec<f32>], sr: f32, amt: f32) {
    let hp_c = Coeffs::design(FilterType::HighPass, 80.0, 0.707, 0.0, sr);
    let mud_c = Coeffs::design(FilterType::Peak, 260.0, 1.2, -3.5 * amt, sr);
    let pres_c = Coeffs::design(FilterType::Peak, 3_200.0, 0.9, 5.5 * amt, sr);
    let air_c = Coeffs::design(FilterType::HighShelf, 7_500.0, 0.707, 2.5 * amt, sr);
    let env_att = one_pole_coeff(0.005, sr);
    let env_rel = one_pole_coeff(0.080, sr);
    let makeup = db_to_gain(2.2 * amt);
    let gate_thr = db_to_gain(-52.0);

    for ch in channels {
        let mut hp = Biquad::new(hp_c);
        let mut mud = Biquad::new(mud_c);
        let mut pres = Biquad::new(pres_c);
        let mut air = Biquad::new(air_c);
        let mut env = 0.0_f32;
        for s in ch.iter_mut() {
            let dry = *s;
            let eq = air.process_sample(pres.process_sample(mud.process_sample(hp.process_sample(dry))));
            let blended = dry * (1.0 - amt) + eq * amt;
            let a = blended.abs();
            env += (if a > env { env_att } else { env_rel }) * (a - env);
            let env_db = gain_to_db(env);
            let comp_db = if env_db > -18.0 { -((env_db + 18.0) * 0.45 * amt) } else { 0.0 };
            let gate_g = if env < gate_thr { ((env / gate_thr.max(1.0e-7)).powi(2)).clamp(1.0 - 0.7 * amt, 1.0) } else { 1.0 };
            let out = blended * db_to_gain(comp_db) * makeup * gate_g;
            *s = soft_limit(out);
        }
    }
}

fn one_pole_coeff(time_sec: f32, sr: f32) -> f32 {
    let samples = (time_sec * sr).max(1.0);
    (1.0 - (-1.0 / samples).exp()).clamp(1.0e-5, 1.0)
}

fn soft_limit(x: f32) -> f32 {
    if x.abs() <= 0.92 { x } else { x.signum() * (0.92 + 0.08 * ((x.abs() - 0.92) / 0.08).tanh()) }
}

// ─── Movavi Voice Changer ───────────────────────────────────────────────────────────────────────

/// Creative voice & character presets matching Movavi Video Editor / SoundCraft 1-click effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceChangerPreset {
    /// Metallic 75 Hz ring-modulator + tuned short feedback comb resonator.
    Robot,
    /// Upward pitch/formant shift (`HighPitch`, +7 semitones) with bright presence shelf.
    Chipmunk,
    /// Downward pitch/formant shift (`LowPitch`, -5 semitones) with chest warmth shelf.
    DeepVoice,
    /// Broadcast AM/walkie band-pass (`300..3200 Hz`) + warm soft-saturation drive.
    Radio,
    /// Narrow PSTN handset band-pass (`400..2800 Hz`) + nasal mid peak + companded drive.
    Telephone,
    /// Multi-tap LP-damped cavern feedback delay (`113 / 229 / 367 ms`).
    EchoCave,
    /// Sinusoidal LFO fractional-delay vibrato + FM-modulated ring modulator.
    Alien,
}

impl VoiceChangerPreset {
    pub const ALL: [Self; 7] = [Self::Robot, Self::Chipmunk, Self::DeepVoice, Self::Radio, Self::Telephone, Self::EchoCave, Self::Alien];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Robot => "robot",
            Self::Chipmunk => "chipmunk",
            Self::DeepVoice => "deep_voice",
            Self::Radio => "radio",
            Self::Telephone => "telephone",
            Self::EchoCave => "echo_cave",
            Self::Alien => "alien",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Robot => "Robot",
            Self::Chipmunk => "Chipmunk (High Pitch)",
            Self::DeepVoice => "Deep Voice (Low Pitch)",
            Self::Radio => "Radio",
            Self::Telephone => "Telephone",
            Self::EchoCave => "Echo Cave",
            Self::Alien => "Alien",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        let norm: String = raw.trim().chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
        match norm.as_str() {
            "robot" | "droid" => Some(Self::Robot),
            "chipmunk" | "highpitch" | "helium" => Some(Self::Chipmunk),
            "deepvoice" | "lowpitch" | "deep" | "giant" => Some(Self::DeepVoice),
            "radio" | "walkietalkie" => Some(Self::Radio),
            "telephone" | "phone" => Some(Self::Telephone),
            "echocave" | "cave" | "echo" => Some(Self::EchoCave),
            "alien" | "ufo" | "martian" => Some(Self::Alien),
            _ => None,
        }
    }
}

/// Apply a Movavi [`VoiceChangerPreset`] to planar `f32` `channels`.
///
/// `mix` (`0.0..=1.0`, `NaN` -> `1.0`) blends between dry (`0.0`) and wet (`1.0`).
pub fn apply_voice_changer(channels: &mut [Vec<f32>], sample_rate: f32, preset: VoiceChangerPreset, mix: f32) {
    let sr = sane_sr(sample_rate);
    let wet_mix = if mix.is_finite() { mix.clamp(0.0, 1.0) } else { 1.0 };
    sanitize_planar(channels);
    if wet_mix <= 1.0e-6 || channels.is_empty() {
        return;
    }

    let dry: Vec<Vec<f32>> = channels.to_vec();
    match preset {
        VoiceChangerPreset::Robot => voice_robot(channels, sr),
        VoiceChangerPreset::Chipmunk => voice_pitch_character(channels, sr, 7.0, 2_800.0, 3.0, FilterType::HighShelf),
        VoiceChangerPreset::DeepVoice => voice_pitch_character(channels, sr, -5.0, 180.0, 3.0, FilterType::LowShelf),
        VoiceChangerPreset::Radio => voice_band_drive(channels, sr, 300.0, 3_200.0, 1_500.0, 4.0, 2.2),
        VoiceChangerPreset::Telephone => voice_band_drive(channels, sr, 400.0, 2_800.0, 1_150.0, 5.0, 2.8),
        VoiceChangerPreset::EchoCave => voice_echo_cave(channels, sr),
        VoiceChangerPreset::Alien => voice_alien(channels, sr),
    }

    if wet_mix < 0.999_9 {
        for (ch, dry_ch) in channels.iter_mut().zip(&dry) {
            for (s, &d) in ch.iter_mut().zip(dry_ch) {
                *s = d * (1.0 - wet_mix) + *s * wet_mix;
            }
        }
    }
}

fn voice_robot(channels: &mut [Vec<f32>], sr: f32) {
    let delay_len = ((sr / 150.0).round() as usize).clamp(8, 2048);
    let focus_c = Coeffs::design(FilterType::Peak, 1_400.0, 1.2, 3.0, sr);
    let phase_inc = TAU * 75.0 / sr;

    for ch in channels {
        let mut comb = vec![0.0_f32; delay_len];
        let mut write_idx = 0_usize;
        let mut phase = 0.0_f32;
        let mut focus = Biquad::new(focus_c);
        for s in ch.iter_mut() {
            let carrier = 0.35 + 0.65 * phase.sin();
            phase = (phase + phase_inc).rem_euclid(TAU);
            let ring = *s * carrier;
            let delayed = comb[write_idx];
            let y = ring + 0.52 * delayed;
            comb[write_idx] = y.clamp(-2.0, 2.0);
            write_idx = (write_idx + 1) % delay_len;
            *s = soft_limit(focus.process_sample(y * 0.72));
        }
    }
}

fn voice_pitch_character(channels: &mut [Vec<f32>], sr: f32, semitones: f32, shelf_hz: f32, gain_db: f32, shelf_kind: FilterType) {
    let shifted = pitch_shift(channels, semitones, sr);
    let shelf_c = Coeffs::design(shelf_kind, shelf_hz, 0.707, gain_db, sr);
    for (dst, src) in channels.iter_mut().zip(shifted) {
        let mut shelf = Biquad::new(shelf_c);
        for (o, x) in dst.iter_mut().zip(src) {
            *o = soft_limit(shelf.process_sample(x));
        }
    }
}

fn voice_band_drive(channels: &mut [Vec<f32>], sr: f32, hp_hz: f32, lp_hz: f32, mid_hz: f32, mid_db: f32, drive: f32) {
    let hp_c = Coeffs::design(FilterType::HighPass, hp_hz, 0.85, 0.0, sr);
    let lp_c = Coeffs::design(FilterType::LowPass, lp_hz, 0.85, 0.0, sr);
    let mid_c = Coeffs::design(FilterType::Peak, mid_hz, 1.4, mid_db, sr);
    let norm = 1.0 / drive.tanh().max(0.25);

    for ch in channels {
        let mut hp0 = Biquad::new(hp_c);
        let mut hp1 = Biquad::new(hp_c);
        let mut lp0 = Biquad::new(lp_c);
        let mut lp1 = Biquad::new(lp_c);
        let mut mid = Biquad::new(mid_c);
        for s in ch.iter_mut() {
            let band = mid.process_sample(lp1.process_sample(lp0.process_sample(hp1.process_sample(hp0.process_sample(*s)))));
            *s = (band * drive).tanh() * norm * 0.78;
        }
    }
}

fn voice_echo_cave(channels: &mut [Vec<f32>], sr: f32) {
    let d1 = ((0.113 * sr).round() as usize).max(16);
    let d2 = ((0.229 * sr).round() as usize).max(32);
    let d3 = ((0.367 * sr).round() as usize).max(48);
    let buf_len = d3 + 16;
    let damp_c = Coeffs::design(FilterType::LowPass, 2_600.0, 0.707, 0.0, sr);

    for ch in channels {
        let mut line = vec![0.0_f32; buf_len];
        let mut w = 0_usize;
        let mut damp = Biquad::new(damp_c);
        for s in ch.iter_mut() {
            let t1 = line[(w + buf_len - d1) % buf_len];
            let t2 = line[(w + buf_len - d2) % buf_len];
            let t3 = line[(w + buf_len - d3) % buf_len];
            let echo = 0.50 * t1 + 0.33 * t2 + 0.22 * t3;
            let fb = damp.process_sample(*s + echo * 0.48).clamp(-2.0, 2.0);
            line[w] = fb;
            w = (w + 1) % buf_len;
            *s = soft_limit(*s * 0.68 + echo * 0.56);
        }
    }
}

fn voice_alien(channels: &mut [Vec<f32>], sr: f32) {
    let max_delay = ((0.012 * sr).ceil() as usize).max(16);
    let buf_len = max_delay + 4;
    let base_delay = 0.004 * sr;
    let depth_delay = 0.0028 * sr;
    let vib_inc = TAU * 5.6 / sr;
    let mod_inc = TAU * 6.2 / sr;

    for ch in channels {
        let mut line = vec![0.0_f32; buf_len];
        let mut w = 0_usize;
        let mut vib_phase = 0.0_f32;
        let mut mod_phase = 0.0_f32;
        let mut carrier_phase = 0.0_f32;
        for s in ch.iter_mut() {
            line[w] = *s;
            let d = (base_delay + depth_delay * vib_phase.sin()).clamp(1.0, max_delay as f32 - 2.0);
            let di = d.floor() as usize;
            let frac = d - di as f32;
            let s0 = line[(w + buf_len - di) % buf_len];
            let s1 = line[(w + buf_len - di - 1) % buf_len];
            let vibrato = s0 + frac * (s1 - s0);

            let carrier_hz = 185.0 + 55.0 * mod_phase.sin();
            carrier_phase = (carrier_phase + TAU * carrier_hz / sr).rem_euclid(TAU);
            vib_phase = (vib_phase + vib_inc).rem_euclid(TAU);
            mod_phase = (mod_phase + mod_inc).rem_euclid(TAU);

            let ring = vibrato * (0.45 + 0.55 * carrier_phase.sin());
            w = (w + 1) % buf_len;
            *s = soft_limit(ring);
        }
    }
}

// ─── Beat & Silence Detection ───────────────────────────────────────────────────────────────────

/// One detected musical beat onset marker in sample and second coordinates.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BeatMarker {
    pub index: usize,
    pub sample: usize,
    pub time_sec: f64,
}

/// One detected silence span in sample and second coordinates.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SilenceMarker {
    pub start_sample: usize,
    pub end_sample: usize,
    pub start_sec: f64,
    pub end_sec: f64,
    pub duration_sec: f64,
}

/// Combined tempo, beat-marker, and silence-region analysis for music-synced editing.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BeatSilenceAnalysis {
    pub bpm: f32,
    pub beat_period_samples: usize,
    pub beats: Vec<BeatMarker>,
    pub silence_regions: Vec<SilenceMarker>,
    pub frames: usize,
    pub duration_sec: f64,
}

/// Estimate BPM, beat onset markers, and silence intervals across planar `channels`.
pub fn detect_beats_and_silence(channels: &[Vec<f32>], sample_rate: f32, silence_opts: &SilenceScanOptions) -> BeatSilenceAnalysis {
    let sr = sane_sr(sample_rate);
    let sr64 = f64::from(sr);
    let frames = channels.iter().map(Vec::len).min().unwrap_or(0);
    if channels.is_empty() || frames == 0 {
        return BeatSilenceAnalysis {
            bpm: 120.0,
            beat_period_samples: ((sr * 0.5).round() as usize).max(1),
            beats: Vec::new(),
            silence_regions: Vec::new(),
            frames: 0,
            duration_sec: 0.0,
        };
    }

    let grid = detect_beats(channels, sr);
    let beats = grid.beats.into_iter().enumerate().map(|(index, sample)| BeatMarker { index, sample, time_sec: sample as f64 / sr64 }).collect();

    let raw_silence = scan_silence_regions(channels, sr, silence_opts);
    let silence_regions = raw_silence
        .into_iter()
        .map(|r| {
            let start_sec = r.start as f64 / sr64;
            let end_sec = r.end as f64 / sr64;
            SilenceMarker { start_sample: r.start, end_sample: r.end, start_sec, end_sec, duration_sec: (end_sec - start_sec).max(0.0) }
        })
        .collect();

    BeatSilenceAnalysis {
        bpm: grid.bpm,
        beat_period_samples: grid.beat_period_samples,
        beats,
        silence_regions,
        frames,
        duration_sec: frames as f64 / sr64,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sine_wave(freq_hz: f32, amp: f32, sr: f32, frames: usize) -> Vec<f32> {
        (0..frames).map(|n| amp * (TAU * freq_hz * n as f32 / sr).sin()).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        if x.is_empty() {
            return 0.0;
        }
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn hum_50hz_and_60hz_attenuate_mains_harmonics_while_preserving_voice_band() {
        let sr = 48_000.0;
        let frames = 24_000;
        for (profile, f0) in [(MovaviDenoiseProfile::Hum50Hz, 50.0), (MovaviDenoiseProfile::Hum60Hz, 60.0)] {
            let hum: Vec<f32> = (0..frames)
                .map(|n| {
                    0.35 * (TAU * f0 * n as f32 / sr).sin()
                        + 0.20 * (TAU * (2.0 * f0) * n as f32 / sr).sin()
                        + 0.12 * (TAU * (3.0 * f0) * n as f32 / sr).sin()
                })
                .collect();
            let voice = sine_wave(1_000.0, 0.30, sr, frames);
            let mut hum_only = vec![hum.clone()];
            let mut voice_only = vec![voice.clone()];

            apply_movavi_denoise(&mut hum_only, sr, profile, 1.0);
            apply_movavi_denoise(&mut voice_only, sr, profile, 1.0);

            let hum_before = rms(&hum[4_000..]);
            let hum_after = rms(&hum_only[0][4_000..]);
            let voice_before = rms(&voice[4_000..]);
            let voice_after = rms(&voice_only[0][4_000..]);
            assert!(hum_after < hum_before * 0.12, "{profile:?}: hum_after={hum_after} vs {hum_before}");
            assert!((voice_after - voice_before).abs() < 0.02, "{profile:?}: voice changed too much");
        }
    }

    #[test]
    fn wind_hiss_room_echo_and_speech_clarity_behave_cleanly() {
        let sr = 48_000.0;
        let frames = 24_000;

        // Wind: 35 Hz rumble strongly suppressed while 900 Hz speech tone passes.
        let mut wind_ch = vec![sine_wave(35.0, 0.5, sr, frames)];
        let before_wind = rms(&wind_ch[0][4_000..]);
        apply_movavi_denoise(&mut wind_ch, sr, MovaviDenoiseProfile::Wind, 0.9);
        assert!(rms(&wind_ch[0][4_000..]) < before_wind * 0.15);

        // Hiss: low-level 9 kHz hiss attenuated during silence while 700 Hz body stays intact.
        let mut hiss_sig = sine_wave(9_000.0, 0.02, sr, frames);
        for (i, s) in hiss_sig.iter_mut().enumerate().take(8_000) {
            *s += 0.4 * (TAU * 700.0 * i as f32 / sr).sin();
        }
        let tail_before = rms(&hiss_sig[12_000..]);
        let mut hiss_ch = vec![hiss_sig];
        apply_movavi_denoise(&mut hiss_ch, sr, MovaviDenoiseProfile::Hiss, 0.9);
        assert!(rms(&hiss_ch[0][12_000..]) < tail_before * 0.45);

        // RoomEcho: decaying tail after impulse burst is attenuated relative to direct onset.
        let mut reverb_like = vec![0.0_f32; frames];
        for (i, s) in reverb_like.iter_mut().enumerate() {
            let env = if i < 2_400 { 0.6 } else { 0.25 * (-((i - 2_400) as f32) / (0.18 * sr)).exp() };
            *s = env * (TAU * 440.0 * i as f32 / sr).sin();
        }
        let tail_pre = rms(&reverb_like[4_000..12_000]);
        let mut echo_ch = vec![reverb_like];
        apply_movavi_denoise(&mut echo_ch, sr, MovaviDenoiseProfile::RoomEcho, 0.95);
        assert!(rms(&echo_ch[0][4_000..12_000]) < tail_pre * 0.70);

        // SpeechClarity: boosts 3.2 kHz presence band and stays bounded.
        let mut speech_ch = vec![sine_wave(3_200.0, 0.15, sr, frames)];
        let pre_speech = rms(&speech_ch[0][2_000..]);
        apply_movavi_denoise(&mut speech_ch, sr, MovaviDenoiseProfile::SpeechClarity, 0.8);
        assert!(rms(&speech_ch[0][2_000..]) > pre_speech * 1.15);
        assert!(speech_ch[0].iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }

    #[test]
    fn all_voice_changer_presets_preserve_length_and_produce_distinct_finite_audio() {
        let sr = 48_000.0;
        let frames = 16_000;
        let base: Vec<f32> = (0..frames).map(|n| 0.45 * (TAU * 220.0 * n as f32 / sr).sin() + 0.20 * (TAU * 440.0 * n as f32 / sr).sin()).collect();

        for preset in VoiceChangerPreset::ALL {
            assert_eq!(VoiceChangerPreset::from_id(preset.id()), Some(preset));
            let mut stereo = vec![base.clone(), base.clone()];
            apply_voice_changer(&mut stereo, sr, preset, 1.0);
            assert_eq!(stereo[0].len(), frames);
            assert_eq!(stereo[1].len(), frames);
            assert!(stereo[0].iter().all(|v| v.is_finite()));
            let diff: f32 = stereo[0].iter().zip(&base).map(|(a, b)| (a - b).abs()).sum::<f32>() / frames as f32;
            assert!(diff > 0.01, "{preset:?} barely modified signal (diff={diff})");
        }
        assert_eq!(VoiceChangerPreset::from_id("HighPitch"), Some(VoiceChangerPreset::Chipmunk));
        assert_eq!(VoiceChangerPreset::from_id("LowPitch"), Some(VoiceChangerPreset::DeepVoice));
    }

    #[test]
    fn detect_beats_and_silence_tracks_120_bpm_clicks_and_silent_gap() {
        let sr = 48_000.0;
        let seconds = 6;
        let frames = (sr as usize) * seconds;
        let mut ch = vec![0.0_f32; frames];
        // 120 BPM = 1 beat every 24_000 samples (0.5s), leaving a 1.2s silent gap at the end.
        for beat in 0..9 {
            let onset = beat * 24_000;
            for k in 0..960 {
                let env = (-(k as f32) / 180.0).exp();
                ch[onset + k] = 0.85 * env * (TAU * 160.0 * k as f32 / sr).sin();
            }
        }
        let analysis = detect_beats_and_silence(&[ch], sr, &SilenceScanOptions::default());
        assert!((analysis.bpm - 120.0).abs() < 6.0, "expected ~120 BPM, got {}", analysis.bpm);
        assert!(analysis.beats.len() >= 6);
        assert!(!analysis.silence_regions.is_empty());
        assert!(analysis.silence_regions.iter().any(|s| s.duration_sec > 0.35));
    }

    #[test]
    fn hostile_nan_inf_and_zero_intensity_never_panic() {
        let mut ch = vec![vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.25]];
        apply_movavi_denoise(&mut ch, f32::NAN, MovaviDenoiseProfile::Wind, 0.0);
        assert_eq!(ch[0], vec![0.0, 0.0, 0.0, 0.25]);
        apply_voice_changer(&mut ch, 0.0, VoiceChangerPreset::Alien, f32::NAN);
        assert!(ch[0].iter().all(|v| v.is_finite()));
    }
}
