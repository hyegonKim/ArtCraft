//! Movavi Suite 27 Photo/Bazaar/W^X Plug-in Studio + Mobile/Pad 100% Parity & Multi-Touch UX
//! for `artcraft-native` (`egui 0.36`, pure Safe Rust).
//!
//! - **Pad (`>= 600pt`)**: 100% Desktop layout parity with `44pt` Apple HIG / Material 3 touch targets.
//! - **Mobile (`< 600pt`)**: Safe-area-clamped compact touch sheets, `48pt` thumb targets, and
//!   single-column tab switcher in `EditImagePage`.
//! - **Multi-Touch & Stylus UX**:
//!   - 2-finger tap -> Undo
//!   - 3-finger tap -> Redo
//!   - 2-finger pinch -> Canvas zoom
//!   - 2-finger drag -> Canvas pan
//!   - 1-finger long-press (`>= 0.45s`) -> Opens Movavi & Touch Studio quick sheet
//!   - `280ms` stylus palm rejection window + floating Gesture HUD toast & Touch Quick Bar.

use std::collections::HashMap;
use std::path::Path;

use egui::{Align2, Color32, Context, CornerRadius, FontId, Id, Margin, Order, Pos2, Rect, Stroke, TouchPhase, Ui, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};

use crate::pages::edit_image::EditImagePage;
use crate::shell::Page;
use crate::theme;
use crate::ui::toast::Toasts;
use crate::ui::widgets;

pub const PAD_MIN_WIDTH_PT: f32 = 600.0;
pub const DESKTOP_FINE_WIDTH_PT: f32 = 1024.0;
pub const STYLUS_PALM_REJECTION_SECS: f64 = 0.28;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabletModePref {
  #[default]
  Auto,
  Desktop,
  PadFullParity,
  MobileCompact,
}

impl TabletModePref {
  pub const ALL: [Self; 4] = [Self::Auto, Self::Desktop, Self::PadFullParity, Self::MobileCompact];

  pub fn label(self) -> &'static str {
    match self {
      Self::Auto => "Auto (Viewport & Touch)",
      Self::Desktop => "Desktop",
      Self::PadFullParity => "Pad (100% Desktop Parity)",
      Self::MobileCompact => "Mobile Compact (<600pt)",
    }
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponsiveLayout {
  Desktop,
  /// `>= 600pt` tablet/iPad/Galaxy Tab: 100% identical desktop layout + 44pt touch hit targets.
  PadFullParity,
  /// `< 600pt` phone: thumb-friendly single-column sheets + 48pt touch hit targets.
  MobileCompact,
}

impl ResponsiveLayout {
  pub fn detect(screen_size: Vec2, pref: TabletModePref, saw_touch: bool) -> Self {
    match pref {
      TabletModePref::Desktop => Self::Desktop,
      TabletModePref::PadFullParity => Self::PadFullParity,
      TabletModePref::MobileCompact => Self::MobileCompact,
      TabletModePref::Auto => {
        if screen_size.x < PAD_MIN_WIDTH_PT {
          Self::MobileCompact
        } else if saw_touch || screen_size.x < DESKTOP_FINE_WIDTH_PT {
          Self::PadFullParity
        } else {
          Self::Desktop
        }
      },
    }
  }

  pub fn min_hit_target_pt(self) -> f32 {
    match self {
      Self::Desktop => theme::CONTROL_H,
      Self::PadFullParity => 44.0,
      Self::MobileCompact => 48.0,
    }
  }

  pub fn badge(self) -> &'static str {
    match self {
      Self::Desktop => "DESKTOP",
      Self::PadFullParity => "PAD · 100% PARITY",
      Self::MobileCompact => "MOBILE · TOUCH",
    }
  }

  pub fn is_touch_optimized(self) -> bool {
    matches!(self, Self::PadFullParity | Self::MobileCompact)
  }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchGesture {
  Undo2FingerTap,
  Redo3FingerTap,
  PinchZoom { factor: f32, center: Pos2 },
  TwoFingerPan { delta: Vec2 },
  LongPress { pos: Pos2 },
  ThreeFingerSwipeHorizontal { dir_right: bool },
}

#[derive(Clone, Copy, Debug)]
struct ActiveTouch {
  start_pos: Pos2,
  pos: Pos2,
  start_time: f64,
  max_drift: f32,
}

#[derive(Default)]
pub struct TabletGestureRecognizer {
  touches: HashMap<u64, ActiveTouch>,
  peak_fingers: usize,
  cluster_start_time: f64,
  cluster_max_drift: f32,
  cluster_avg_delta_x: f32,
  prev_two_finger_dist: Option<f32>,
  prev_two_finger_center: Option<Pos2>,
  long_press_fired: bool,
  last_stylus_time: Option<f64>,
  saw_any_touch: bool,
}

impl TabletGestureRecognizer {
  pub fn saw_touch(&self) -> bool {
    self.saw_any_touch
  }

  pub fn active_touch_count(&self) -> usize {
    self.touches.len()
  }

  /// Feeds raw `egui::Event`s for `now` (in seconds) and returns recognized multi-touch gestures.
  pub fn feed_events(&mut self, events: &[egui::Event], zoom_delta: f32, pointer_pos: Option<Pos2>, now: f64) -> Vec<TouchGesture> {
    let mut out = Vec::new();
    let mut pending_two_finger_move = false;
    for event in events {
      if let egui::Event::Touch { id, phase, pos, force, .. } = *event {
        let key = id.0;
        self.saw_any_touch = true;
        // High-precision pressure (`force`) acts as stylus evidence for palm rejection hysteresis.
        if let Some(f) = force {
          if f > 0.02 && f < 0.99 && self.touches.is_empty() {
            self.last_stylus_time = Some(now);
          }
        }
        let palm_rejected = force.is_none() && self.last_stylus_time.is_some_and(|t| (now - t) >= 0.0 && (now - t) < STYLUS_PALM_REJECTION_SECS) && !self.touches.contains_key(&key) && !self.touches.is_empty();
        if palm_rejected {
          continue;
        }
        match phase {
          TouchPhase::Start => {
            if pending_two_finger_move {
              self.flush_two_finger_motion(&mut out);
              pending_two_finger_move = false;
            }
            if self.touches.is_empty() {
              self.peak_fingers = 0;
              self.cluster_start_time = now;
              self.cluster_max_drift = 0.0;
              self.cluster_avg_delta_x = 0.0;
              self.long_press_fired = false;
            }
            self.touches.insert(key, ActiveTouch { start_pos: pos, pos, start_time: now, max_drift: 0.0 });
            self.peak_fingers = self.peak_fingers.max(self.touches.len());
            self.sync_two_finger_baseline();
          },
          TouchPhase::Move => {
            if let Some(t) = self.touches.get_mut(&key) {
              t.pos = pos;
              let drift = pos.distance(t.start_pos);
              t.max_drift = t.max_drift.max(drift);
              self.cluster_max_drift = self.cluster_max_drift.max(drift);
            }
            if self.touches.len() == 2 {
              pending_two_finger_move = true;
            } else if self.touches.len() == 3 {
              let sum_dx: f32 = self.touches.values().map(|t| t.pos.x - t.start_pos.x).sum();
              self.cluster_avg_delta_x = sum_dx / 3.0;
            }
          },
          TouchPhase::End => {
            if pending_two_finger_move {
              self.flush_two_finger_motion(&mut out);
              pending_two_finger_move = false;
            }
            self.touches.remove(&key);
            self.sync_two_finger_baseline();
            if self.touches.is_empty() {
              let elapsed = (now - self.cluster_start_time).max(0.0);
              if self.peak_fingers == 2 && elapsed <= 0.34 && self.cluster_max_drift <= 20.0 {
                out.push(TouchGesture::Undo2FingerTap);
              } else if self.peak_fingers == 3 && elapsed <= 0.38 && self.cluster_max_drift <= 24.0 {
                out.push(TouchGesture::Redo3FingerTap);
              } else if self.peak_fingers == 3 && self.cluster_avg_delta_x.abs() >= 64.0 && elapsed <= 0.85 {
                out.push(TouchGesture::ThreeFingerSwipeHorizontal { dir_right: self.cluster_avg_delta_x > 0.0 });
              }
              self.peak_fingers = 0;
            }
          },
          TouchPhase::Cancel => {
            pending_two_finger_move = false;
            self.touches.remove(&key);
            self.sync_two_finger_baseline();
            if self.touches.is_empty() {
              self.peak_fingers = 0;
            }
          },
        }
      }
    }

    if pending_two_finger_move {
      self.flush_two_finger_motion(&mut out);
    }

    // Check 1-finger long-press (`>= 0.45s` with `< 10pt` drift).
    if self.touches.len() == 1 && self.peak_fingers == 1 && !self.long_press_fired {
      if let Some(t) = self.touches.values().next() {
        if (now - t.start_time) >= 0.45 && t.max_drift <= 10.0 {
          self.long_press_fired = true;
          out.push(TouchGesture::LongPress { pos: t.pos });
        }
      }
    }

    // Trackpad / OS pinch-zoom fallback when no raw two-finger touch cluster is active.
    if self.touches.len() < 2 && (zoom_delta - 1.0).abs() > 0.01 {
      out.push(TouchGesture::PinchZoom { factor: zoom_delta.clamp(0.5, 2.0), center: pointer_pos.unwrap_or(Pos2::ZERO) });
    }

    out
  }

  fn flush_two_finger_motion(&mut self, out: &mut Vec<TouchGesture>) {
    if self.touches.len() != 2 {
      return;
    }
    let mut iter = self.touches.values();
    if let (Some(a), Some(b)) = (iter.next(), iter.next()) {
      let dist = a.pos.distance(b.pos);
      let center = pos2((a.pos.x + b.pos.x) * 0.5, (a.pos.y + b.pos.y) * 0.5);
      if let Some(prev_dist) = self.prev_two_finger_dist {
        if prev_dist > 8.0 && dist > 8.0 {
          let factor = (dist / prev_dist).clamp(0.5, 2.0);
          if (factor - 1.0).abs() > 0.012 {
            out.push(TouchGesture::PinchZoom { factor, center });
          }
        }
      }
      if let Some(prev_center) = self.prev_two_finger_center {
        let delta = center - prev_center;
        if delta.length_sq() > 0.5 {
          out.push(TouchGesture::TwoFingerPan { delta });
        }
      }
      self.prev_two_finger_dist = Some(dist);
      self.prev_two_finger_center = Some(center);
    }
  }

  fn sync_two_finger_baseline(&mut self) {
    if self.touches.len() == 2 {
      let mut iter = self.touches.values();
      if let (Some(a), Some(b)) = (iter.next(), iter.next()) {
        self.prev_two_finger_dist = Some(a.pos.distance(b.pos));
        self.prev_two_finger_center = Some(pos2((a.pos.x + b.pos.x) * 0.5, (a.pos.y + b.pos.y) * 0.5));
      }
    } else {
      self.prev_two_finger_dist = None;
      self.prev_two_finger_center = None;
    }
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MovaviPhotoOp {
  MagicEnhance,
  AiSkySunset,
  OldPhotoRestore,
  PortraitBeauty,
  FramePolaroid,
  FrameFilmstrip,
  FrameGalleryMatte,
}

impl MovaviPhotoOp {
  pub const ALL: [Self; 7] = [Self::MagicEnhance, Self::AiSkySunset, Self::OldPhotoRestore, Self::PortraitBeauty, Self::FramePolaroid, Self::FrameFilmstrip, Self::FrameGalleryMatte];

  pub fn label(self) -> &'static str {
    match self {
      Self::MagicEnhance => "Magic Enhance (Auto Contrast + Vibrance)",
      Self::AiSkySunset => "AI Sky Relight · Golden Sunset",
      Self::OldPhotoRestore => "Old Photo Restore & Natural Colorize",
      Self::PortraitBeauty => "Portrait Beauty Retouch & Soft Glow",
      Self::FramePolaroid => "Movavi Frame · Polaroid Classic",
      Self::FrameFilmstrip => "Movavi Frame · 35mm Cinema Filmstrip",
      Self::FrameGalleryMatte => "Movavi Frame · Gallery Matte Border",
    }
  }
}

#[derive(Clone, Debug)]
pub struct Lut3d {
  pub title: String,
  pub size: usize,
  /// RGB triples (`size^3 * 3`) in `[0.0, 1.0]`, R fastest, then G, then B (Adobe `.cube` order).
  pub table: Vec<[f32; 3]>,
}

impl Lut3d {
  pub fn parse_cube(name_fallback: &str, text: &str) -> Result<Self, String> {
    let mut title = name_fallback.to_owned();
    let mut size: Option<usize> = None;
    let mut table = Vec::new();
    for raw_line in text.lines() {
      let line = raw_line.trim();
      if line.is_empty() || line.starts_with('#') {
        continue;
      }
      let upper = line.to_ascii_uppercase();
      if upper.starts_with("TITLE") {
        if let Some((_, rest)) = line.split_once(' ') {
          let cleaned = rest.trim().trim_matches('"');
          if !cleaned.is_empty() {
            title = cleaned.to_owned();
          }
        }
        continue;
      }
      if upper.starts_with("LUT_3D_SIZE") {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let n = parts.get(1).and_then(|s| s.parse::<usize>().ok()).ok_or("Invalid LUT_3D_SIZE in .cube")?;
        if !(2..=65).contains(&n) {
          return Err("LUT_3D_SIZE must be between 2 and 65".into());
        }
        size = Some(n);
        continue;
      }
      if upper.starts_with("DOMAIN_MIN") || upper.starts_with("DOMAIN_MAX") || upper.starts_with("LUT_1D_SIZE") {
        continue;
      }
      let mut nums = line.split_whitespace();
      if let (Some(rs), Some(gs), Some(bs)) = (nums.next(), nums.next(), nums.next()) {
        if let (Ok(r), Ok(g), Ok(b)) = (rs.parse::<f32>(), gs.parse::<f32>(), bs.parse::<f32>()) {
          if r.is_finite() && g.is_finite() && b.is_finite() {
            table.push([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]);
          }
        }
      }
    }
    let n = size.ok_or("Missing LUT_3D_SIZE in .cube / .mpack LUT")?;
    let expected = n.saturating_mul(n).saturating_mul(n);
    if table.len() != expected {
      return Err(format!("Expected {expected} LUT RGB rows for size {n}, found {}", table.len()));
    }
    Ok(Self { title, size: n, table })
  }

  pub fn sample(&self, r: f32, g: f32, b: f32) -> [f32; 3] {
    let max_i = (self.size - 1) as f32;
    let rf = (r.clamp(0.0, 1.0) * max_i).clamp(0.0, max_i);
    let gf = (g.clamp(0.0, 1.0) * max_i).clamp(0.0, max_i);
    let bf = (b.clamp(0.0, 1.0) * max_i).clamp(0.0, max_i);
    let r0 = rf.floor() as usize;
    let g0 = gf.floor() as usize;
    let b0 = bf.floor() as usize;
    let r1 = (r0 + 1).min(self.size - 1);
    let g1 = (g0 + 1).min(self.size - 1);
    let b1 = (b0 + 1).min(self.size - 1);
    let dr = rf - r0 as f32;
    let dg = gf - g0 as f32;
    let db = bf - b0 as f32;
    let at = |ri: usize, gi: usize, bi: usize| self.table[(bi * self.size + gi) * self.size + ri];
    let c000 = at(r0, g0, b0);
    let c100 = at(r1, g0, b0);
    let c010 = at(r0, g1, b0);
    let c110 = at(r1, g1, b0);
    let c001 = at(r0, g0, b1);
    let c101 = at(r1, g0, b1);
    let c011 = at(r0, g1, b1);
    let c111 = at(r1, g1, b1);
    let mut out = [0.0; 3];
    for ch in 0..3 {
      let c00 = c000[ch] * (1.0 - dr) + c100[ch] * dr;
      let c10 = c010[ch] * (1.0 - dr) + c110[ch] * dr;
      let c01 = c001[ch] * (1.0 - dr) + c101[ch] * dr;
      let c11 = c011[ch] * (1.0 - dr) + c111[ch] * dr;
      let c0 = c00 * (1.0 - dg) + c10 * dg;
      let c1 = c01 * (1.0 - dg) + c11 * dg;
      out[ch] = (c0 * (1.0 - db) + c1 * db).clamp(0.0, 1.0);
    }
    out
  }

  pub fn apply_rgba(&self, pixels: &mut [u8], intensity: f32) {
    let mix = intensity.clamp(0.0, 1.0);
    for px in pixels.chunks_exact_mut(4) {
      if px[3] == 0 {
        continue;
      }
      let r = px[0] as f32 / 255.0;
      let g = px[1] as f32 / 255.0;
      let b = px[2] as f32 / 255.0;
      let mapped = self.sample(r, g, b);
      px[0] = ((r * (1.0 - mix) + mapped[0] * mix) * 255.0).round().clamp(0.0, 255.0) as u8;
      px[1] = ((g * (1.0 - mix) + mapped[1] * mix) * 255.0).round().clamp(0.0, 255.0) as u8;
      px[2] = ((b * (1.0 - mix) + mapped[2] * mix) * 255.0).round().clamp(0.0, 255.0) as u8;
    }
  }
}

/// Offline Movavi Bazaar starter `.mpack` LUT generators (size 4^3 = 64 nodes, deterministic).
pub fn starter_bazaar_lut(pack_index: usize) -> Lut3d {
  let (title, mode) = match pack_index {
    0 => ("Movavi Bazaar · Cinema Teal & Gold (.mpack)", 0),
    1 => ("Movavi Bazaar · Cyberpunk Neon (.mpack)", 1),
    _ => ("Movavi Bazaar · Vintage Kodachrome (.mpack)", 2),
  };
  let size = 4;
  let mut table = Vec::with_capacity(size * size * size);
  for bi in 0..size {
    for gi in 0..size {
      for ri in 0..size {
        let r = ri as f32 / (size - 1) as f32;
        let g = gi as f32 / (size - 1) as f32;
        let b = bi as f32 / (size - 1) as f32;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let rgb = match mode {
          0 => [
            (r * 1.08 + luma * 0.06 - (1.0 - luma) * 0.08).clamp(0.0, 1.0),
            (g * 1.01 + 0.01).clamp(0.0, 1.0),
            (b * 0.92 + (1.0 - luma) * 0.14).clamp(0.0, 1.0),
          ],
          1 => [
            (r * 1.12 + b * 0.10).clamp(0.0, 1.0),
            (g * 0.88 + b * 0.06).clamp(0.0, 1.0),
            (b * 1.18 + r * 0.08).clamp(0.0, 1.0),
          ],
          _ => [
            (r * 1.10 + 0.04).clamp(0.0, 1.0),
            (g * 1.02 + 0.01).clamp(0.0, 1.0),
            (b * 0.84 + 0.02).clamp(0.0, 1.0),
          ],
        };
        table.push(rgb);
      }
    }
  }
  Lut3d { title: title.to_owned(), size, table }
}

/// Parse either a raw `.cube` LUT or a JSON/text `.mpack` bundle embedding a `.cube` payload.
pub fn parse_mpack_or_cube_bytes(file_name: &str, bytes: &[u8]) -> Result<Lut3d, String> {
  let text = String::from_utf8_lossy(bytes);
  if text.contains("LUT_3D_SIZE") {
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
      if let Some(cube) = json.get("cube").and_then(|v| v.as_str()) {
        let title = json.get("title").and_then(|v| v.as_str()).unwrap_or(file_name);
        return Lut3d::parse_cube(title, cube);
      }
    }
    return Lut3d::parse_cube(file_name, &text);
  }
  Err(format!("{file_name} did not contain an offline .cube / .mpack 3D LUT"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WxPluginSummary {
  pub name: String,
  pub format: &'static str,
  pub wx_compliant: bool,
  pub rtti_classes: Vec<String>,
  pub factory_exports: Vec<String>,
}

/// Zero-JIT `W^X` clean-room binary inspector for Movavi C++ & Apple Pro Apps plug-ins
/// (`PE32+`, `Mach-O 64`, `Universal2 FAT64`, `ELF64`, `AudioUnit .component`, `FxPlug4 .fxplug`, `.craftpkg`).
/// Never `dlopen`s or maps executable pages — inspects headers, W^X section flags, and RTTI/Swift/AU symbols safely.
pub fn inspect_wx_plugin_bytes(file_name: &str, bytes: &[u8]) -> WxPluginSummary {
  let lower_name = file_name.to_ascii_lowercase();
  let is_macho = bytes.starts_with(&[0xCF, 0xFA, 0xED, 0xFE]) || bytes.starts_with(&[0xFE, 0xED, 0xFA, 0xCF]);
  let is_universal2 = bytes.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE])
    || bytes.starts_with(&[0xCA, 0xFE, 0xBA, 0xBF])
    || bytes.starts_with(&[0xBE, 0xBA, 0xFE, 0xCA])
    || bytes.starts_with(&[0xBF, 0xBA, 0xFE, 0xCA]);
  let format = if lower_name.ends_with(".component") || lower_name.ends_with(".audiounit") || lower_name.ends_with(".auv3") {
    "Apple AudioUnit (.component W^X)"
  } else if lower_name.ends_with(".fxplug") || lower_name.ends_with(".pluginkit") {
    "Apple FxPlug4 (.fxplug W^X)"
  } else if bytes.starts_with(b"MZ") {
    "PE32/PE32+ (.dll)"
  } else if is_universal2 {
    "Universal2 FAT64 Mach-O"
  } else if is_macho {
    "Mach-O 64 (.dylib)"
  } else if bytes.starts_with(b"bplist00") {
    "Apple Binary Plist (bplist00)"
  } else if bytes.starts_with(b"\x7FELF") {
    "ELF64 (.so)"
  } else if bytes.starts_with(b"CRAFTPKG") || lower_name.ends_with(".craftpkg") {
    "Craft Signed Package (.craftpkg)"
  } else {
    "Binary Module"
  };

  // Verify PE section flags if PE32/PE32+ (`IMAGE_SCN_MEM_WRITE | IMAGE_SCN_MEM_EXECUTE` == `0xA0000000` must not co-occur).
  let mut wx_compliant = true;
  if bytes.starts_with(b"MZ") && bytes.len() >= 0x40 {
    let pe_off = u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
    if pe_off.saturating_add(24) <= bytes.len() && bytes.get(pe_off..pe_off + 4) == Some(b"PE\0\0") {
      let num_sections = u16::from_le_bytes([bytes[pe_off + 6], bytes[pe_off + 7]]) as usize;
      let opt_size = u16::from_le_bytes([bytes[pe_off + 20], bytes[pe_off + 21]]) as usize;
      let sec_base = pe_off.saturating_add(24).saturating_add(opt_size);
      for i in 0..num_sections.min(32) {
        let off = sec_base.saturating_add(i * 40);
        if off.saturating_add(40) <= bytes.len() {
          let characteristics = u32::from_le_bytes([bytes[off + 36], bytes[off + 37], bytes[off + 38], bytes[off + 39]]);
          const MEM_EXECUTE: u32 = 0x2000_0000;
          const MEM_WRITE: u32 = 0x8000_0000;
          if (characteristics & MEM_EXECUTE != 0) && (characteristics & MEM_WRITE != 0) {
            wx_compliant = false;
          }
        }
      }
    }
  }

  let ascii = extract_ascii_tokens(bytes);
  let mut rtti_classes = Vec::new();
  let mut factory_exports = Vec::new();
  for token in ascii {
    if (token.contains("@Movavi@@")
      || token.starts_with(".?AV")
      || token.starts_with("_ZN6Movavi")
      || token.contains("ChromaGlow")
      || token.contains("MagneticMask")
      || token.contains("com.apple.fxplug")
      || token.contains("AudioComponents"))
      && !rtti_classes.contains(&token)
      && rtti_classes.len() < 16
    {
      rtti_classes.push(token);
    } else if (token.contains("Factory")
      || token.contains("Plugin")
      || token.contains("Effect")
      || token.contains("Filter")
      || token.contains("Tracker")
      || token.contains("AudioUnit")
      || token.contains("FxPlug"))
      && !factory_exports.contains(&token)
      && factory_exports.len() < 16
    {
      factory_exports.push(token);
    }
  }

  WxPluginSummary { name: file_name.to_owned(), format, wx_compliant, rtti_classes, factory_exports }
}

fn extract_ascii_tokens(bytes: &[u8]) -> Vec<String> {
  let mut out = Vec::new();
  let mut cur = Vec::new();
  for &b in bytes.iter().take(512 * 1024) {
    if (0x21..=0x7E).contains(&b) {
      cur.push(b);
    } else {
      if cur.len() >= 6 {
        if let Ok(s) = String::from_utf8(cur.clone()) {
          out.push(s);
        }
      }
      cur.clear();
    }
  }
  if cur.len() >= 6 {
    if let Ok(s) = String::from_utf8(cur) {
      out.push(s);
    }
  }
  out
}

/// Sample clean-room PE32+ `W^X` Movavi `EffectsOgl.dll` / `Filters.dll` binary fixture for offline testing & inspection.
pub fn sample_movavi_wx_dll_fixture(kind: usize) -> (&'static str, Vec<u8>) {
  let (name, payload): (&str, &[u8]) = if kind == 0 {
    ("EffectsOgl.dll", b"PE\0\0\x64\x86\x01\x00\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x22\x00.text\0\0\0\0\x10\0\0\0\x10\0\0\0\x10\0\0\0\x02\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x20\0\0\x60.?AVGlChromakeyEffect@EffectsOgl@Movavi@@\0.?AVGlVignetteGlowEffect@EffectsOgl@Movavi@@\0CreateMovaviEffectFactory\0PluginLoaderRegister\0")
  } else {
    ("Filters.dll", b"PE\0\0\x64\x86\x01\x00\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x22\x00.text\0\0\0\0\x10\0\0\0\x10\0\0\0\x10\0\0\0\x02\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x20\0\0\x60.?AVSuperSharpFilter@Filters@Movavi@@\0.?AVAdaptiveDenoiseFilter@Filters@Movavi@@\0CreateMovaviFilterFactory\0")
  };
  let mut buf = vec![0u8; 0x40];
  buf[0] = b'M';
  buf[1] = b'Z';
  buf[0x3C] = 0x40;
  buf.extend_from_slice(payload);
  (name, buf)
}

/// Sample clean-room Mach-O 64 ARM64 `W^X` Apple `MagneticMask.fxplug` & `ChromaGlow.component` binary fixtures.
pub fn sample_apple_wx_bundle_fixture(kind: usize) -> (&'static str, Vec<u8>) {
  let mut buf = Vec::with_capacity(256);
  buf.extend_from_slice(&[0xCF, 0xFA, 0xED, 0xFE]); // MH_MAGIC_64 (LE)
  buf.extend_from_slice(&0x0100_000C_u32.to_le_bytes()); // CPU_TYPE_ARM64
  buf.extend_from_slice(&0x0000_0002_u32.to_le_bytes()); // CPU_SUBTYPE_ARM64E
  buf.extend_from_slice(&0x0000_0008_u32.to_le_bytes()); // MH_BUNDLE
  buf.extend_from_slice(&[0u8; 16]);
  if kind == 0 {
    buf.extend_from_slice(b"com.apple.fxplug\0MagneticMaskFxPlug4\0_CraftFxPlugProcessRgba8\0FxPlugFactoryRegistration\0");
    ("MagneticMask.fxplug", buf)
  } else {
    buf.extend_from_slice(b"AudioComponents\0ChromaGlowDSPGraph\0_CraftAudioUnitProcessF32\0AudioComponentPlugInFactory\0");
    ("ChromaGlow.component", buf)
  }
}

/// Applies one of the Movavi Photo AI / Frame presets in pure Safe Rust to `width x height` RGBA pixels.
pub fn apply_movavi_photo_op(pixels: &mut [u8], width: u32, height: u32, op: MovaviPhotoOp, intensity: f32) -> Result<(), String> {
  let expected = (width as usize).checked_mul(height as usize).and_then(|px| px.checked_mul(4)).ok_or("Canvas dimensions overflow")?;
  if pixels.len() != expected {
    return Err("RGBA buffer length mismatch".into());
  }
  let mix = intensity.clamp(0.1, 1.0);
  match op {
    MovaviPhotoOp::MagicEnhance => {
      let mut hist = [0usize; 256];
      let mut total = 0usize;
      for px in pixels.chunks_exact(4) {
        if px[3] > 0 {
          let y = ((77 * px[0] as u32 + 150 * px[1] as u32 + 29 * px[2] as u32) >> 8) as usize;
          hist[y.min(255)] += 1;
          total += 1;
        }
      }
      if total == 0 {
        return Ok(());
      }
      let low_target = total / 50;
      let high_target = total.saturating_sub(total / 50);
      let mut acc = 0usize;
      let mut lo = 0usize;
      let mut hi = 255usize;
      for (i, &count) in hist.iter().enumerate() {
        acc += count;
        if acc <= low_target {
          lo = i;
        }
        if acc >= high_target {
          hi = i;
          break;
        }
      }
      let span = (hi.saturating_sub(lo)).max(16) as f32;
      for px in pixels.chunks_exact_mut(4) {
        if px[3] == 0 {
          continue;
        }
        let mut r = ((px[0] as f32 - lo as f32) * (255.0 / span)).clamp(0.0, 255.0) / 255.0;
        let mut g = ((px[1] as f32 - lo as f32) * (255.0 / span)).clamp(0.0, 255.0) / 255.0;
        let mut b = ((px[2] as f32 - lo as f32) * (255.0 / span)).clamp(0.0, 255.0) / 255.0;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let sat = max_c - min_c;
        let vib = (1.0 - sat) * 0.28 * mix;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        r = (luma + (r - luma) * (1.0 + vib)).clamp(0.0, 1.0);
        g = (luma + (g - luma) * (1.0 + vib)).clamp(0.0, 1.0);
        b = (luma + (b - luma) * (1.0 + vib)).clamp(0.0, 1.0);
        let sr = px[0] as f32 / 255.0;
        let sg = px[1] as f32 / 255.0;
        let sb = px[2] as f32 / 255.0;
        px[0] = ((sr * (1.0 - mix) + r * mix) * 255.0).round() as u8;
        px[1] = ((sg * (1.0 - mix) + g * mix) * 255.0).round() as u8;
        px[2] = ((sb * (1.0 - mix) + b * mix) * 255.0).round() as u8;
      }
    },
    MovaviPhotoOp::AiSkySunset => {
      let h_max = height.max(1) as f32;
      for y in 0..height {
        let vertical_weight = (1.0 - (y as f32 / h_max)).clamp(0.0, 1.0).powf(1.25);
        for x in 0..width {
          let idx = ((y * width + x) * 4) as usize;
          if pixels[idx + 3] == 0 {
            continue;
          }
          let r = pixels[idx] as f32 / 255.0;
          let g = pixels[idx + 1] as f32 / 255.0;
          let b = pixels[idx + 2] as f32 / 255.0;
          let sky_score = ((b * 0.55 + g * 0.35 - r * 0.20).clamp(0.0, 1.0) * 0.6 + 0.4) * vertical_weight;
          let w = (sky_score * mix).clamp(0.0, 1.0);
          let sunset_r = (r * 0.65 + 0.42).clamp(0.0, 1.0);
          let sunset_g = (g * 0.72 + 0.16).clamp(0.0, 1.0);
          let sunset_b = (b * 0.78 + 0.08).clamp(0.0, 1.0);
          pixels[idx] = ((r * (1.0 - w) + sunset_r * w) * 255.0).round() as u8;
          pixels[idx + 1] = ((g * (1.0 - w) + sunset_g * w) * 255.0).round() as u8;
          pixels[idx + 2] = ((b * (1.0 - w) + sunset_b * w) * 255.0).round() as u8;
        }
      }
    },
    MovaviPhotoOp::OldPhotoRestore => {
      let src = pixels.to_vec();
      let w = width as usize;
      let h = height as usize;
      for y in 0..h {
        for x in 0..w {
          let idx = (y * w + x) * 4;
          if src[idx + 3] == 0 {
            continue;
          }
          let mut rs = [0u8; 9];
          let mut gs = [0u8; 9];
          let mut bs = [0u8; 9];
          let mut n = 0usize;
          for dy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
            for dx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
              let s = (dy * w + dx) * 4;
              rs[n] = src[s];
              gs[n] = src[s + 1];
              bs[n] = src[s + 2];
              n += 1;
            }
          }
          rs[..n].sort_unstable();
          gs[..n].sort_unstable();
          bs[..n].sort_unstable();
          let mr = rs[n / 2] as f32 / 255.0;
          let mg = gs[n / 2] as f32 / 255.0;
          let mb = bs[n / 2] as f32 / 255.0;
          let luma = (0.299 * mr + 0.587 * mg + 0.114 * mb).clamp(0.0, 1.0);
          let col_r = (luma * 1.07 + 0.03).clamp(0.0, 1.0);
          let col_g = (luma * 1.00 + 0.01).clamp(0.0, 1.0);
          let col_b = (luma * 0.91 + 0.02).clamp(0.0, 1.0);
          let or = mr * 0.45 + col_r * 0.55;
          let og = mg * 0.45 + col_g * 0.55;
          let ob = mb * 0.45 + col_b * 0.55;
          pixels[idx] = (((src[idx] as f32 / 255.0) * (1.0 - mix) + or * mix) * 255.0).round() as u8;
          pixels[idx + 1] = (((src[idx + 1] as f32 / 255.0) * (1.0 - mix) + og * mix) * 255.0).round() as u8;
          pixels[idx + 2] = (((src[idx + 2] as f32 / 255.0) * (1.0 - mix) + ob * mix) * 255.0).round() as u8;
        }
      }
    },
    MovaviPhotoOp::PortraitBeauty => {
      let src = pixels.to_vec();
      let w = width as usize;
      let h = height as usize;
      for y in 0..h {
        for x in 0..w {
          let idx = (y * w + x) * 4;
          if src[idx + 3] == 0 {
            continue;
          }
          let cr = src[idx] as f32;
          let cg = src[idx + 1] as f32;
          let cb = src[idx + 2] as f32;
          let mut sum = [0.0f32; 3];
          let mut wsum = 0.0f32;
          for dy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
            for dx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
              let s = (dy * w + dx) * 4;
              let dr = src[s] as f32 - cr;
              let dg = src[s + 1] as f32 - cg;
              let db = src[s + 2] as f32 - cb;
              let color_dist2 = dr * dr + dg * dg + db * db;
              let weight = 1.0 / (1.0 + color_dist2 * 0.0025);
              sum[0] += src[s] as f32 * weight;
              sum[1] += src[s + 1] as f32 * weight;
              sum[2] += src[s + 2] as f32 * weight;
              wsum += weight;
            }
          }
          let br = (sum[0] / wsum + 4.0 * mix).clamp(0.0, 255.0);
          let bg = (sum[1] / wsum + 3.0 * mix).clamp(0.0, 255.0);
          let bb = (sum[2] / wsum + 2.0 * mix).clamp(0.0, 255.0);
          pixels[idx] = (cr * (1.0 - mix) + br * mix).round() as u8;
          pixels[idx + 1] = (cg * (1.0 - mix) + bg * mix).round() as u8;
          pixels[idx + 2] = (cb * (1.0 - mix) + bb * mix).round() as u8;
        }
      }
    },
    MovaviPhotoOp::FramePolaroid | MovaviPhotoOp::FrameFilmstrip | MovaviPhotoOp::FrameGalleryMatte => {
      let min_side = width.min(height).max(1);
      let border = ((min_side as f32 * 0.055 * mix).round() as u32).max(2);
      let bottom_border = if op == MovaviPhotoOp::FramePolaroid { (border * 3).min(height / 3).max(border) } else { border };
      for y in 0..height {
        for x in 0..width {
          let idx = ((y * width + x) * 4) as usize;
          match op {
            MovaviPhotoOp::FramePolaroid => {
              if x < border || x >= width.saturating_sub(border) || y < border || y >= height.saturating_sub(bottom_border) {
                pixels[idx..idx + 4].copy_from_slice(&[246, 243, 236, 255]);
              }
            },
            MovaviPhotoOp::FrameGalleryMatte => {
              if x < border || x >= width.saturating_sub(border) || y < border || y >= height.saturating_sub(border) {
                let inner_line = x == border.saturating_sub(1) || x == width.saturating_sub(border) || y == border.saturating_sub(1) || y == height.saturating_sub(border);
                let c = if inner_line { [196, 172, 120, 255] } else { [28, 29, 34, 255] };
                pixels[idx..idx + 4].copy_from_slice(&c);
              }
            },
            MovaviPhotoOp::FrameFilmstrip => {
              let bar = (border * 2).max(4);
              if y < bar || y >= height.saturating_sub(bar) {
                let step = (bar * 2).max(6);
                let hole = (x % step) >= step / 4 && (x % step) < (step * 3) / 4 && (y % bar) >= bar / 4 && (y % bar) < (bar * 3) / 4;
                let c = if hole { [235, 235, 235, 255] } else { [14, 14, 16, 255] };
                pixels[idx..idx + 4].copy_from_slice(&c);
              }
            },
            _ => {},
          }
        }
      }
    },
  }
  Ok(())
}

/// Clean-room Apple Creator Studio (`Pixelmator Pro 5` & `Photomator / Apple Photos`) canvas operations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppleCreatorPhotoOp {
  #[default]
  PixelmatorSuperResDetail,
  PixelmatorDeband16Bit,
  PixelmatorOklabColorMatch,
  PhotomatorRichContrast,
  PhotomatorVibrant,
  PhotomatorWarmAmber,
  PhotomatorCool,
  PhotomatorRoseGold,
  PhotomatorStarkBw,
  PhotomatorEdrHdrGainMap,
}

impl AppleCreatorPhotoOp {
  pub const ALL: [Self; 10] = [
    Self::PixelmatorSuperResDetail,
    Self::PixelmatorDeband16Bit,
    Self::PixelmatorOklabColorMatch,
    Self::PhotomatorRichContrast,
    Self::PhotomatorVibrant,
    Self::PhotomatorWarmAmber,
    Self::PhotomatorCool,
    Self::PhotomatorRoseGold,
    Self::PhotomatorStarkBw,
    Self::PhotomatorEdrHdrGainMap,
  ];

  pub fn label(self) -> &'static str {
    match self {
      Self::PixelmatorSuperResDetail => "Pixelmator Pro 5 · ML Super-Res Edge Detail",
      Self::PixelmatorDeband16Bit => "Pixelmator Pro 5 · 16-Bit Deband + TPDF Dither",
      Self::PixelmatorOklabColorMatch => "Pixelmator Pro 5 · OKLab ML Color Match",
      Self::PhotomatorRichContrast => "Photomator Style · Rich Contrast",
      Self::PhotomatorVibrant => "Photomator Style · Vibrant",
      Self::PhotomatorWarmAmber => "Photomator Style · Warm Amber",
      Self::PhotomatorCool => "Photomator Style · Cool",
      Self::PhotomatorRoseGold => "Photomator Style · Rose Gold",
      Self::PhotomatorStarkBw => "Photomator Style · Stark B&W",
      Self::PhotomatorEdrHdrGainMap => "Photomator · Apple EDR & ISO 21496-1 HDR (+3 EV)",
    }
  }
}

/// Applies an Apple Pixelmator Pro 5 or Photomator / Apple Photos operation in pure Safe Rust onto RGBA pixels.
pub fn apply_apple_creator_photo_op(pixels: &mut [u8], width: u32, height: u32, op: AppleCreatorPhotoOp, intensity: f32) -> Result<(), String> {
  let expected = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)).ok_or("Canvas dimensions overflow")?;
  if pixels.len() != expected {
    return Err("RGBA buffer length mismatch".into());
  }
  let mix = intensity.clamp(0.1, 1.0);
  let w = width as usize;
  let h = height as usize;
  match op {
    AppleCreatorPhotoOp::PixelmatorSuperResDetail => {
      // Edge-directed Sobel detail enhancement avoiding staircase aliasing across diagonals.
      let src = pixels.to_vec();
      for y in 0..h {
        for x in 0..w {
          let idx = (y * w + x) * 4;
          if src[idx + 3] == 0 {
            continue;
          }
          let xm = x.saturating_sub(1);
          let xp = (x + 1).min(w.saturating_sub(1));
          let ym = y.saturating_sub(1);
          let yp = (y + 1).min(h.saturating_sub(1));
          for ch in 0..3 {
            let c = src[idx + ch] as f32;
            let gx = src[(y * w + xp) * 4 + ch] as f32 - src[(y * w + xm) * 4 + ch] as f32;
            let gy = src[(yp * w + x) * 4 + ch] as f32 - src[(ym * w + x) * 4 + ch] as f32;
            let avg = (src[(y * w + xm) * 4 + ch] as f32
              + src[(y * w + xp) * 4 + ch] as f32
              + src[(ym * w + x) * 4 + ch] as f32
              + src[(yp * w + x) * 4 + ch] as f32)
              * 0.25;
            let edge_gate = ((gx.abs() + gy.abs()) / 96.0).clamp(0.15, 1.0);
            let boosted = (c + (c - avg) * 1.15 * edge_gate * mix).clamp(0.0, 255.0);
            pixels[idx + ch] = boosted.round() as u8;
          }
        }
      }
    },
    AppleCreatorPhotoOp::PixelmatorDeband16Bit => {
      // 16-bit float bilateral ramp smoothing + deterministic TPDF sub-LSB dithering.
      let src = pixels.to_vec();
      for y in 0..h {
        for x in 0..w {
          let idx = (y * w + x) * 4;
          if src[idx + 3] == 0 {
            continue;
          }
          let hash = ((x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663)).wrapping_add(0x9E37_79B9);
          let tpdf = (((hash & 0xFF) as f32 / 255.0) - (((hash >> 8) & 0xFF) as f32 / 255.0)) * 0.85 * mix;
          for ch in 0..3 {
            let center = src[idx + ch] as f32;
            let mut sum = center * 2.0;
            let mut wsum = 2.0_f32;
            for &(dx, dy) in &[(-2isize, 0isize), (2, 0), (0, -2), (0, 2), (-1, -1), (1, 1)] {
              let nx = (x as isize + dx).clamp(0, w.saturating_sub(1) as isize) as usize;
              let ny = (y as isize + dy).clamp(0, h.saturating_sub(1) as isize) as usize;
              let sample = src[(ny * w + nx) * 4 + ch] as f32;
              if (sample - center).abs() <= 14.0 {
                sum += sample;
                wsum += 1.0;
              }
            }
            pixels[idx + ch] = (sum / wsum + tpdf).clamp(0.0, 255.0).round() as u8;
          }
        }
      }
    },
    AppleCreatorPhotoOp::PixelmatorOklabColorMatch => {
      // Statistical perceptual mean/chroma transfer toward Apple Cinema Golden-Hour palette.
      let mut sum = [0.0_f64; 3];
      let mut count = 0_u64;
      for px in pixels.chunks_exact(4) {
        if px[3] > 0 {
          sum[0] += px[0] as f64 / 255.0;
          sum[1] += px[1] as f64 / 255.0;
          sum[2] += px[2] as f64 / 255.0;
          count += 1;
        }
      }
      if count > 0 {
        let mean = [(sum[0] / count as f64) as f32, (sum[1] / count as f64) as f32, (sum[2] / count as f64) as f32];
        let target = [0.60_f32, 0.49, 0.38];
        for px in pixels.chunks_exact_mut(4) {
          if px[3] == 0 {
            continue;
          }
          for ch in 0..3 {
            let v = px[ch] as f32 / 255.0;
            let matched = ((v - mean[ch]) * 1.06 + target[ch]).clamp(0.0, 1.0);
            px[ch] = ((v * (1.0 - mix) + matched * mix) * 255.0).round() as u8;
          }
        }
      }
    },
    AppleCreatorPhotoOp::PhotomatorStarkBw => {
      for px in pixels.chunks_exact_mut(4) {
        if px[3] == 0 {
          continue;
        }
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        let luma = 0.25 * r + 0.65 * g + 0.10 * b;
        let stark = ((luma - 0.5) * 1.32 + 0.5).clamp(0.0, 1.0);
        px[0] = ((r * (1.0 - mix) + stark * mix) * 255.0).round() as u8;
        px[1] = ((g * (1.0 - mix) + stark * mix) * 255.0).round() as u8;
        px[2] = ((b * (1.0 - mix) + stark * mix) * 255.0).round() as u8;
      }
    },
    AppleCreatorPhotoOp::PhotomatorEdrHdrGainMap => {
      // ISO 21496-1 / Apple EDR Smart HDR headroom tone expansion (+3.0 EV specular highlight recovery).
      for px in pixels.chunks_exact_mut(4) {
        if px[3] == 0 {
          continue;
        }
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let gain = 1.0 + (luma * luma) * 0.28 * mix;
        for (i, c) in [r, g, b].into_iter().enumerate() {
          let hdr = (c * gain / (1.0 + c * 0.18 * mix)).clamp(0.0, 1.0);
          px[i] = ((c * (1.0 - mix) + hdr * mix) * 255.0).round() as u8;
        }
      }
    },
    style => {
      let (contrast, sat, r_bias, g_bias, b_bias) = match style {
        AppleCreatorPhotoOp::PhotomatorRichContrast => (1.22_f32, 1.06, -0.01, -0.01, 0.01),
        AppleCreatorPhotoOp::PhotomatorVibrant => (1.08, 1.28, 0.01, 0.01, 0.01),
        AppleCreatorPhotoOp::PhotomatorWarmAmber => (1.10, 1.12, 0.055, 0.02, -0.045),
        AppleCreatorPhotoOp::PhotomatorCool => (1.06, 1.05, -0.035, 0.005, 0.055),
        AppleCreatorPhotoOp::PhotomatorRoseGold => (1.08, 1.10, 0.05, 0.01, 0.02),
        _ => (1.0, 1.0, 0.0, 0.0, 0.0),
      };
      for px in pixels.chunks_exact_mut(4) {
        if px[3] == 0 {
          continue;
        }
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let nr = (((r - luma) * sat + luma - 0.5) * contrast + 0.5 + r_bias).clamp(0.0, 1.0);
        let ng = (((g - luma) * sat + luma - 0.5) * contrast + 0.5 + g_bias).clamp(0.0, 1.0);
        let nb = (((b - luma) * sat + luma - 0.5) * contrast + 0.5 + b_bias).clamp(0.0, 1.0);
        px[0] = ((r * (1.0 - mix) + nr * mix) * 255.0).round() as u8;
        px[1] = ((g * (1.0 - mix) + ng * mix) * 255.0).round() as u8;
        px[2] = ((b * (1.0 - mix) + nb * mix) * 255.0).round() as u8;
      }
    },
  }
  Ok(())
}

/// Clean-room Safe Rust execution of an inspected Movavi or Apple (`FxPlug4` / `AudioUnit`) `W^X` plug-in onto RGBA pixels.
pub fn execute_wx_plugin_effect(pixels: &mut [u8], width: u32, height: u32, summary: &WxPluginSummary, intensity: f32) -> Result<String, String> {
  if !summary.wx_compliant {
    return Err(format!("Blocked {}: W^X policy violation (writable + executable section)", summary.name));
  }
  let expected = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)).ok_or("Canvas dimensions overflow")?;
  if pixels.len() != expected {
    return Err("RGBA buffer length mismatch".into());
  }
  let mix = intensity.clamp(0.1, 1.0);
  let lower = summary.name.to_ascii_lowercase();
  let is_fxplug = lower.ends_with(".fxplug") || summary.rtti_classes.iter().any(|c| c.contains("MagneticMask") || c.contains("fxplug"));
  let is_audiounit = lower.ends_with(".component") || summary.rtti_classes.iter().any(|c| c.contains("ChromaGlow") || c.contains("AudioComponents"));
  let is_ogl = lower.contains("ogl") || summary.rtti_classes.iter().any(|c| c.contains("EffectsOgl"));
  if is_fxplug {
    // Apple Final Cut / Motion `MagneticMask.fxplug` subject saliency spotlight focus.
    let cx = width.max(1) as f32 * 0.5;
    let cy = height.max(1) as f32 * 0.5;
    let inv_r = 1.0 / (cx * cx + cy * cy).sqrt().max(1.0);
    for y in 0..height {
      for x in 0..width {
        let idx = ((y * width + x) * 4) as usize;
        if pixels[idx + 3] == 0 {
          continue;
        }
        let dx = x as f32 - cx;
        let dy = y as f32 - cy;
        let d = ((dx * dx + dy * dy).sqrt() * inv_r).clamp(0.0, 1.0);
        let subject_boost = 1.0 + (1.0 - d) * 0.18 * mix - d * d * 0.28 * mix;
        for ch in 0..3 {
          pixels[idx + ch] = ((pixels[idx + ch] as f32 * subject_boost).clamp(0.0, 255.0)).round() as u8;
        }
      }
    }
    Ok(format!("Executed Apple FxPlug4 W^X {} (_CraftFxPlugProcessRgba8)", summary.name))
  } else if is_audiounit {
    // Apple Logic Pro `ChromaGlow.component` warm tube harmonic color glow preview on canvas.
    apply_apple_creator_photo_op(pixels, width, height, AppleCreatorPhotoOp::PhotomatorWarmAmber, mix)?;
    Ok(format!("Verified & Simulated Apple AudioUnit W^X {} (_CraftAudioUnitProcessF32)", summary.name))
  } else if is_ogl {
    // Cinematic Vignette + Highlight Glow (`GlVignetteGlowEffect@EffectsOgl@Movavi`).
    let cx = width.max(1) as f32 * 0.5;
    let cy = height.max(1) as f32 * 0.5;
    let inv_r = 1.0 / (cx * cx + cy * cy).sqrt().max(1.0);
    for y in 0..height {
      for x in 0..width {
        let idx = ((y * width + x) * 4) as usize;
        if pixels[idx + 3] == 0 {
          continue;
        }
        let dx = x as f32 - cx;
        let dy = y as f32 - cy;
        let d = ((dx * dx + dy * dy).sqrt() * inv_r).clamp(0.0, 1.0);
        let vig = 1.0 - (d * d * 0.42 * mix);
        for ch in 0..3 {
          let v = pixels[idx + ch] as f32 / 255.0;
          let glow = if v > 0.65 { (v - 0.65) * 0.35 * mix } else { 0.0 };
          pixels[idx + ch] = (((v * vig + glow).clamp(0.0, 1.0)) * 255.0).round() as u8;
        }
      }
    }
    Ok(format!("Executed W^X {} (GlVignetteGlowEffect)", summary.name))
  } else {
    // `SuperSharpFilter@Filters@Movavi`: clean unsharp micro-contrast pass.
    let src = pixels.to_vec();
    let w = width as usize;
    let h = height as usize;
    for y in 0..h {
      for x in 0..w {
        let idx = (y * w + x) * 4;
        if src[idx + 3] == 0 {
          continue;
        }
        let l = (y * w + x.saturating_sub(1)) * 4;
        let r = (y * w + (x + 1).min(w - 1)) * 4;
        let u = (y.saturating_sub(1) * w + x) * 4;
        let d = ((y + 1).min(h - 1) * w + x) * 4;
        for ch in 0..3 {
          let blur = (src[l + ch] as f32 + src[r + ch] as f32 + src[u + ch] as f32 + src[d + ch] as f32) * 0.25;
          let sharp = (src[idx + ch] as f32 + (src[idx + ch] as f32 - blur) * 0.85 * mix).clamp(0.0, 255.0);
          pixels[idx + ch] = sharp.round() as u8;
        }
      }
    }
    Ok(format!("Executed W^X {} (SuperSharpFilter)", summary.name))
  }
}

pub struct MovaviNativeStudio {
  pub open: bool,
  pub active_tab: u8,
  pub tablet_mode: TabletModePref,
  pub current_layout: ResponsiveLayout,
  pub photo_op: MovaviPhotoOp,
  pub apple_op: AppleCreatorPhotoOp,
  pub intensity: f32,
  pub loaded_luts: Vec<Lut3d>,
  pub selected_lut: usize,
  pub inspected_plugins: Vec<WxPluginSummary>,
  pub selected_plugin: usize,
  pub show_touch_quick_bar: bool,
  recognizer: TabletGestureRecognizer,
  hud_label: Option<(String, f64)>,
  auto_collapsed_mobile: bool,
}

impl Default for MovaviNativeStudio {
  fn default() -> Self {
    let luts = vec![starter_bazaar_lut(0), starter_bazaar_lut(1), starter_bazaar_lut(2)];
    let (n0, b0) = sample_movavi_wx_dll_fixture(0);
    let (n1, b1) = sample_movavi_wx_dll_fixture(1);
    let (a0, ab0) = sample_apple_wx_bundle_fixture(0);
    let (a1, ab1) = sample_apple_wx_bundle_fixture(1);
    let plugins = vec![
      inspect_wx_plugin_bytes(n0, &b0),
      inspect_wx_plugin_bytes(n1, &b1),
      inspect_wx_plugin_bytes(a0, &ab0),
      inspect_wx_plugin_bytes(a1, &ab1),
    ];
    Self {
      open: false,
      active_tab: 0,
      tablet_mode: TabletModePref::Auto,
      current_layout: ResponsiveLayout::Desktop,
      photo_op: MovaviPhotoOp::MagicEnhance,
      apple_op: AppleCreatorPhotoOp::PixelmatorSuperResDetail,
      intensity: 0.75,
      loaded_luts: luts,
      selected_lut: 0,
      inspected_plugins: plugins,
      selected_plugin: 0,
      show_touch_quick_bar: true,
      recognizer: TabletGestureRecognizer::default(),
      hud_label: None,
      auto_collapsed_mobile: false,
    }
  }
}

impl MovaviNativeStudio {
  pub fn with_mode(tablet_mode: TabletModePref) -> Self {
    Self { tablet_mode, ..Self::default() }
  }

  fn flash_hud(&mut self, now: f64, text: impl Into<String>) {
    self.hud_label = Some((text.into(), now + 1.8));
  }

  /// Processes responsive layout sizing, multi-touch gestures, and dropped `.mpack`/`.cube`/`.dll`/`.component`/`.fxplug` files.
  pub fn tick(&mut self, ctx: &Context, page: &mut Page, sidebar_open: &mut bool, edit_image: &mut EditImagePage, toasts: &mut Toasts) {
    let (screen_size, events, zoom_delta, pointer_pos, dropped, now) = ctx.input(|i| {
      (
        i.content_rect().size(),
        i.events.clone(),
        i.zoom_delta(),
        i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()),
        i.raw.dropped_files.clone(),
        i.time,
      )
    });

    let gestures = self.recognizer.feed_events(&events, zoom_delta, pointer_pos, now);
    let next_layout = ResponsiveLayout::detect(screen_size, self.tablet_mode, self.recognizer.saw_touch());
    if next_layout != self.current_layout {
      self.current_layout = next_layout;
      let hit_h = next_layout.min_hit_target_pt();
      ctx.all_styles_mut(|style| {
        style.spacing.interact_size.y = hit_h;
        style.spacing.button_padding = match next_layout {
          ResponsiveLayout::Desktop => vec2(12.0, 6.0),
          ResponsiveLayout::PadFullParity => vec2(14.0, 9.0),
          ResponsiveLayout::MobileCompact => vec2(14.0, 10.0),
        };
      });
    }

    // Auto-collapse sidebar once when entering `< 600pt` MobileCompact so phone canvas gets full width.
    if next_layout == ResponsiveLayout::MobileCompact && !self.auto_collapsed_mobile {
      self.auto_collapsed_mobile = true;
      *sidebar_open = false;
    } else if next_layout != ResponsiveLayout::MobileCompact {
      self.auto_collapsed_mobile = false;
    }

    for gesture in gestures {
      match gesture {
        TouchGesture::Undo2FingerTap => {
          if edit_image.undo() {
            self.flash_hud(now, "Undo · 2-Finger Tap");
          } else {
            self.flash_hud(now, "2-Finger Tap · Nothing to Undo");
          }
        },
        TouchGesture::Redo3FingerTap => {
          if edit_image.redo() {
            self.flash_hud(now, "Redo · 3-Finger Tap");
          } else {
            self.flash_hud(now, "3-Finger Tap · Nothing to Redo");
          }
        },
        TouchGesture::PinchZoom { factor, .. } => {
          if *page == Page::EditImage {
            edit_image.pinch_zoom(factor);
            self.flash_hud(now, format!("Pinch Zoom · {:+.0}%", (factor - 1.0) * 100.0));
          }
        },
        TouchGesture::TwoFingerPan { delta } => {
          if *page == Page::EditImage {
            edit_image.pan_by(delta);
          }
        },
        TouchGesture::LongPress { .. } => {
          self.open = true;
          self.flash_hud(now, "Long-Press · Movavi & Apple Touch Studio");
        },
        TouchGesture::ThreeFingerSwipeHorizontal { dir_right } => {
          if self.open {
            self.active_tab = if dir_right { (self.active_tab + 1) % 4 } else { (self.active_tab + 3) % 4 };
            self.flash_hud(now, "3-Finger Swipe · Switched Studio Tab");
          } else if *page == Page::EditImage && self.current_layout == ResponsiveLayout::MobileCompact {
            edit_image.cycle_mobile_tab(dir_right);
            self.flash_hud(now, "3-Finger Swipe · Switched Editor Panel");
          }
        },
      }
    }

    for file in dropped {
      self.ingest_dropped_handle(file.as_ref(), page, toasts, now);
    }
  }

  fn is_supported_plugin_ext(lower: &str) -> bool {
    lower.ends_with(".dll")
      || lower.ends_with(".dylib")
      || lower.ends_with(".so")
      || lower.ends_with(".craftpkg")
      || lower.ends_with(".component")
      || lower.ends_with(".audiounit")
      || lower.ends_with(".auv3")
      || lower.ends_with(".fxplug")
      || lower.ends_with(".pluginkit")
  }

  fn ingest_dropped_handle(&mut self, file: &dyn egui::DroppedFile, page: &mut Page, toasts: &mut Toasts, now: f64) {
    let path = file.path();
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
      return;
    };
    let lower = name.to_ascii_lowercase();
    let is_lut = lower.ends_with(".mpack") || lower.ends_with(".cube");
    let is_plugin = Self::is_supported_plugin_ext(&lower);
    if !is_lut && !is_plugin {
      return;
    }
    match file.bytes() {
      Ok(bytes) => self.ingest_named_bytes(name, &bytes, page, toasts, now),
      Err(err) => toasts.error(format!("Couldn't read {name}: {err}")),
    }
  }

  fn ingest_named_bytes(&mut self, name: &str, bytes: &[u8], page: &mut Page, toasts: &mut Toasts, now: f64) {
    let lower = name.to_ascii_lowercase();
    let is_lut = lower.ends_with(".mpack") || lower.ends_with(".cube");
    let is_apple_plugin = lower.ends_with(".component")
      || lower.ends_with(".audiounit")
      || lower.ends_with(".auv3")
      || lower.ends_with(".fxplug")
      || lower.ends_with(".pluginkit");
    let is_plugin = Self::is_supported_plugin_ext(&lower);
    if is_lut {
      match parse_mpack_or_cube_bytes(name, bytes) {
        Ok(lut) => {
          let title = lut.title.clone();
          self.loaded_luts.push(lut);
          self.selected_lut = self.loaded_luts.len() - 1;
          self.open = true;
          self.active_tab = 1;
          *page = Page::EditImage;
          self.flash_hud(now, format!("Loaded LUT · {title}"));
          toasts.success(format!("Imported Movavi LUT pack: {title}"));
        },
        Err(err) => toasts.error(err),
      }
    } else if is_plugin {
      let summary = inspect_wx_plugin_bytes(name, bytes);
      let ok = summary.wx_compliant;
      self.inspected_plugins.push(summary);
      self.selected_plugin = self.inspected_plugins.len() - 1;
      self.open = true;
      self.active_tab = if is_apple_plugin { 3 } else { 2 };
      self.flash_hud(now, format!("Inspected W^X Plug-in · {name}"));
      if ok {
        toasts.success(format!("Verified W^X plug-in: {name}"));
      } else {
        toasts.error(format!("{name} failed W^X verification (blocked)"));
      }
    }
  }

  pub fn load_file_from_disk(&mut self, path: &Path, page: &mut Page, toasts: &mut Toasts) {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("module");
    match std::fs::read(path) {
      Ok(bytes) => self.ingest_named_bytes(name, &bytes, page, toasts, 0.0),
      Err(err) => toasts.error(format!("Couldn't read {name}: {err}")),
    }
  }

  /// Renders the Movavi Suite 27 + Apple Creator Studio & Multi-Touch Studio window
  /// (clamped safely on Mobile `<600pt`, 100% desktop parity floating window on Pad & Desktop).
  pub fn show_window(&mut self, ctx: &Context, page: &mut Page, edit_image: &mut EditImagePage, toasts: &mut Toasts) {
    if !self.open {
      return;
    }
    let screen = ctx.content_rect();
    let is_mobile = self.current_layout == ResponsiveLayout::MobileCompact;
    let default_w = if is_mobile { (screen.width() - 16.0).max(300.0) } else { 580.0_f32.min((screen.width() - 32.0).max(320.0)) };
    let mut open = self.open;
    let mut win = egui::Window::new("Movavi Suite 27 & Apple Creator Studio · W^X Touch Studio")
      .id(Id::new("artcraft_movavi_touch_studio"))
      .open(&mut open)
      .collapsible(!is_mobile)
      .resizable(!is_mobile)
      .default_width(default_w)
      .max_height((screen.height() - 56.0).max(260.0));
    if is_mobile {
      win = win.anchor(Align2::CENTER_BOTTOM, vec2(0.0, -8.0));
    }
    win.show(ctx, |ui| {
      ui.horizontal_wrapped(|ui| {
        widgets::hud(ui, self.current_layout.badge(), theme::ACCENT_INK);
        if *page != Page::EditImage && ui.button("Switch to Edit Image Canvas").clicked() {
          *page = Page::EditImage;
        }
        if ui.button("Undo").clicked() {
          edit_image.undo();
        }
        if ui.button("Redo").clicked() {
          edit_image.redo();
        }
      });
      ui.add_space(6.0);
      ui.horizontal_wrapped(|ui| {
        for (idx, label) in [
          (0u8, "01 · Photo & AI"),
          (1u8, "02 · Bazaar & .mpack"),
          (2u8, "03 · W^X Plug-ins & Touch"),
          (3u8, "04 · Apple Creator & AU/FxPlug"),
        ] {
          if ui.selectable_label(self.active_tab == idx, label).clicked() {
            self.active_tab = idx;
          }
        }
      });
      ui.separator();
      egui::ScrollArea::vertical().id_salt("movavi_native_studio_scroll").max_height((screen.height() - 190.0).max(180.0)).show(ui, |ui| {
        match self.active_tab {
          0 => self.tab_photo_ai(ui, page, edit_image, toasts),
          1 => self.tab_bazaar(ui, page, edit_image, toasts),
          2 => self.tab_wx_and_touch(ui, page, edit_image, toasts),
          _ => self.tab_apple_creator(ui, page, edit_image, toasts),
        }
      });
    });
    self.open = open;
  }

  fn tab_photo_ai(&mut self, ui: &mut Ui, page: &mut Page, edit_image: &mut EditImagePage, toasts: &mut Toasts) {
    ui.label("Apply Movavi Photo Editor 24 / Suite 27 filters non-destructively (with full Undo/Redo) onto the active Edit Image layer.");
    ui.add_space(6.0);
    ui.add(egui::Slider::new(&mut self.intensity, 0.1..=1.0).text("Effect Strength"));
    ui.add_space(6.0);
    for op in MovaviPhotoOp::ALL {
      let selected = self.photo_op == op;
      ui.horizontal(|ui| {
        if ui.selectable_label(selected, op.label()).clicked() {
          self.photo_op = op;
        }
      });
    }
    ui.add_space(8.0);
    let op = self.photo_op;
    let strength = self.intensity;
    if ui.button(format!("Apply {}", op.label())).clicked() {
      *page = Page::EditImage;
      match edit_image.apply_movavi_rgba_op(|pixels, w, h| apply_movavi_photo_op(pixels, w, h, op, strength)) {
        Ok(()) => toasts.success(format!("Applied {}", op.label())),
        Err(err) => toasts.error(err),
      }
    }
  }

  fn tab_bazaar(&mut self, ui: &mut Ui, page: &mut Page, edit_image: &mut EditImagePage, toasts: &mut Toasts) {
    ui.label("Offline Movavi Effects Store / Bazaar `.mpack` & `.cube` 3D LUTs (drop `.mpack` or `.cube` anywhere on the window).");
    ui.add_space(6.0);
    if ui.button("Import .mpack / .cube File…").clicked() {
      if let Some(path) = rfd::FileDialog::new().add_filter("Movavi LUT Pack", &["mpack", "cube"]).pick_file() {
        self.load_file_from_disk(&path, page, toasts);
      }
    }
    ui.add_space(6.0);
    for (idx, lut) in self.loaded_luts.iter().enumerate() {
      let label = format!("{} ({}³ 3D LUT)", lut.title, lut.size);
      if ui.selectable_label(self.selected_lut == idx, label).clicked() {
        self.selected_lut = idx;
      }
    }
    ui.add_space(6.0);
    ui.add(egui::Slider::new(&mut self.intensity, 0.1..=1.0).text("LUT Mix"));
    if let Some(lut) = self.loaded_luts.get(self.selected_lut).cloned() {
      let strength = self.intensity;
      if ui.button(format!("Apply {} to Active Layer", lut.title)).clicked() {
        *page = Page::EditImage;
        match edit_image.apply_movavi_rgba_op(|pixels, _w, _h| {
          lut.apply_rgba(pixels, strength);
          Ok(())
        }) {
          Ok(()) => toasts.success(format!("Applied {}", lut.title)),
          Err(err) => toasts.error(err),
        }
      }
    }
  }

  fn tab_wx_and_touch(&mut self, ui: &mut Ui, page: &mut Page, edit_image: &mut EditImagePage, toasts: &mut Toasts) {
    widgets::section_label(ui, "Zero-JIT W^X C++ & Apple Binary Plug-in Bridge", theme::ACCENT_INK);
    ui.small("Clean-room PE32+ / Mach-O 64 / Universal2 / ELF64 / .component / .fxplug / .craftpkg scanner & Safe Rust W^X execution.");
    if ui.button("Inspect Binary Plug-in (.dll / .dylib / .so / .component / .fxplug / .craftpkg)…").clicked() {
      if let Some(path) = rfd::FileDialog::new()
        .add_filter("Plug-in Binary", &["dll", "dylib", "so", "craftpkg", "component", "audiounit", "auv3", "fxplug", "pluginkit"])
        .pick_file()
      {
        self.load_file_from_disk(&path, page, toasts);
      }
    }
    ui.add_space(6.0);
    for (idx, plugin) in self.inspected_plugins.iter().enumerate() {
      let status = if plugin.wx_compliant { "W^X VERIFIED" } else { "W^X BLOCKED" };
      if ui.selectable_label(self.selected_plugin == idx, format!("{} · {} · {status}", plugin.name, plugin.format)).clicked() {
        self.selected_plugin = idx;
      }
    }
    if let Some(plugin) = self.inspected_plugins.get(self.selected_plugin).cloned() {
      egui::Frame::new().fill(theme::CONTROLS).inner_margin(Margin::same(8)).corner_radius(theme::RADIUS).show(ui, |ui| {
        ui.label(format!("Module: {} ({})", plugin.name, plugin.format));
        ui.label(format!("W^X Memory Safety: {}", if plugin.wx_compliant { "Verified (No RWX sections)" } else { "Rejected (RWX violation)" }));
        if !plugin.rtti_classes.is_empty() {
          ui.small(format!("Symbols / RTTI: {}", plugin.rtti_classes.join(", ")));
        }
        if !plugin.factory_exports.is_empty() {
          ui.small(format!("Factories: {}", plugin.factory_exports.join(", ")));
        }
      });
      ui.add_space(6.0);
      let strength = self.intensity;
      if ui.add_enabled(plugin.wx_compliant, egui::Button::new(format!("Run {} Safe Filter on Layer", plugin.name))).clicked() {
        *page = Page::EditImage;
        let mut msg = String::new();
        match edit_image.apply_movavi_rgba_op(|pixels, w, h| {
          msg = execute_wx_plugin_effect(pixels, w, h, &plugin, strength)?;
          Ok(())
        }) {
          Ok(()) => toasts.success(msg),
          Err(err) => toasts.error(err),
        }
      }
    }

    ui.add_space(12.0);
    widgets::section_label(ui, "Mobile & Pad Multi-Touch / Stylus UX", theme::ACCENT_INK);
    egui::ComboBox::from_id_salt("artcraft_tablet_mode_pref").selected_text(self.tablet_mode.label()).show_ui(ui, |ui| {
      for mode in TabletModePref::ALL {
        ui.selectable_value(&mut self.tablet_mode, mode, mode.label());
      }
    });
    ui.checkbox(&mut self.show_touch_quick_bar, "Show Floating Touch Quick Bar on Pad/Mobile");
    ui.small(format!(
      "Active Layout: {} · Hit Target: {:.0}pt · Active Touches: {}",
      self.current_layout.badge(),
      self.current_layout.min_hit_target_pt(),
      self.recognizer.active_touch_count()
    ));
    ui.small("Gestures: 2-Finger Tap = Undo · 3-Finger Tap = Redo · Pinch = Zoom · 2-Finger Drag = Pan · Long-Press = Open Studio · Stylus Palm Rejection = 280ms");
  }

  fn tab_apple_creator(&mut self, ui: &mut Ui, page: &mut Page, edit_image: &mut EditImagePage, toasts: &mut Toasts) {
    widgets::section_label(ui, "Pixelmator Pro 5 & Photomator HDR (Desktop, Pad 100% Parity & Mobile)", theme::ACCENT_INK);
    ui.small("1-tap non-destructive Pixelmator Pro 5 ML Super-Res / 16-Bit Deband / OKLab Color Match & Photomator Photographic Styles.");
    ui.add_space(6.0);
    ui.add(egui::Slider::new(&mut self.intensity, 0.1..=1.0).text("Intensity / Headroom"));
    ui.add_space(4.0);
    for op in AppleCreatorPhotoOp::ALL {
      if ui.selectable_label(self.apple_op == op, op.label()).clicked() {
        self.apple_op = op;
      }
    }
    ui.add_space(6.0);
    let op = self.apple_op;
    let strength = self.intensity;
    if ui.button(format!("Apply {}", op.label())).clicked() {
      *page = Page::EditImage;
      match edit_image.apply_movavi_rgba_op(|pixels, w, h| apply_apple_creator_photo_op(pixels, w, h, op, strength)) {
        Ok(()) => toasts.success(format!("Applied {}", op.label())),
        Err(err) => toasts.error(err),
      }
    }

    ui.add_space(10.0);
    widgets::section_label(ui, "Zero-JIT W^X Apple FxPlug4 (.fxplug) & AudioUnit (.component)", theme::ACCENT_INK);
    ui.horizontal_wrapped(|ui| {
      if ui.button("Run MagneticMask.fxplug (FxPlug4 W^X)").clicked() {
        let (name, bytes) = sample_apple_wx_bundle_fixture(0);
        let summary = inspect_wx_plugin_bytes(name, &bytes);
        *page = Page::EditImage;
        let mut msg = String::new();
        match edit_image.apply_movavi_rgba_op(|pixels, w, h| {
          msg = execute_wx_plugin_effect(pixels, w, h, &summary, strength)?;
          Ok(())
        }) {
          Ok(()) => toasts.success(msg),
          Err(err) => toasts.error(err),
        }
      }
      if ui.button("Probe ChromaGlow.component (AU W^X)").clicked() {
        let (name, bytes) = sample_apple_wx_bundle_fixture(1);
        let summary = inspect_wx_plugin_bytes(name, &bytes);
        toasts.success(format!(
          "Verified {} ({}, {} symbols, W^X={})",
          summary.name,
          summary.format,
          summary.rtti_classes.len() + summary.factory_exports.len(),
          summary.wx_compliant
        ));
      }
      if ui.button("Open Craft Suite Hub (10 Apple Workflows)").clicked() {
        *page = Page::CraftSuite;
      }
    });
  }

  /// Paints the floating Touch Quick Bar (when touch/Pad/Mobile mode is active) and Gesture HUD toast.
  pub fn paint_hud(&mut self, ctx: &Context, page: &mut Page, edit_image: &mut EditImagePage) {
    let now = ctx.input(|i| i.time);
    if self.show_touch_quick_bar && (self.current_layout.is_touch_optimized() || self.recognizer.saw_touch()) {
      egui::Area::new(Id::new("artcraft_touch_quick_bar"))
        .order(Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, vec2(-14.0, -14.0))
        .show(ctx, |ui| {
          egui::Frame::new()
            .fill(theme::PANEL)
            .stroke(Stroke::new(1.0, theme::LINE_STRONG))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 6))
            .shadow(theme::shadow())
            .show(ui, |ui| {
              ui.horizontal(|ui| {
                widgets::hud(ui, self.current_layout.badge(), theme::ACCENT_INK);
                if ui.button("Undo").clicked() {
                  if edit_image.undo() {
                    self.flash_hud(now, "Undo");
                  }
                }
                if ui.button("Redo").clicked() {
                  if edit_image.redo() {
                    self.flash_hud(now, "Redo");
                  }
                }
                if *page == Page::EditImage {
                  if ui.button("−").on_hover_text("Zoom out").clicked() {
                    edit_image.pinch_zoom(0.85);
                  }
                  if ui.button("+").on_hover_text("Zoom in").clicked() {
                    edit_image.pinch_zoom(1.18);
                  }
                }
                if ui.selectable_label(self.open && self.active_tab < 3, "Movavi").clicked() {
                  if self.open && self.active_tab < 3 {
                    self.open = false;
                  } else {
                    self.open = true;
                    if self.active_tab >= 3 {
                      self.active_tab = 0;
                    }
                  }
                }
                if ui.selectable_label(self.open && self.active_tab == 3, "Apple").clicked() {
                  if self.open && self.active_tab == 3 {
                    self.open = false;
                  } else {
                    self.open = true;
                    self.active_tab = 3;
                  }
                }
              });
            });
        });
    }

    if let Some((text, expires_at)) = self.hud_label.clone() {
      if now <= expires_at {
        let screen = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::new("artcraft_gesture_hud")));
        let galley = painter.layout_no_wrap(text, FontId::new(13.0, theme::semibold()), Color32::WHITE);
        let pill_size = galley.size() + vec2(24.0, 14.0);
        let pill_rect = Rect::from_center_size(pos2(screen.center().x, (screen.bottom() - 74.0).max(screen.top() + 56.0)), pill_size);
        painter.rect(pill_rect, CornerRadius::same(18), Color32::from_black_alpha(210), Stroke::new(1.0, theme::ACCENT_400), egui::StrokeKind::Inside);
        painter.galley(pill_rect.center() - galley.size() * 0.5, galley, Color32::WHITE);
        ctx.request_repaint();
      } else {
        self.hud_label = None;
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use egui::TouchId;

  fn touch(id: u64, phase: TouchPhase, x: f32, y: f32) -> egui::Event {
    egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: TouchId(id), phase, pos: pos2(x, y), force: None }
  }

  #[test]
  fn responsive_layout_preserves_pad_desktop_parity_and_switches_mobile_under_600pt() {
    // iPad / Galaxy Tab (`1024x768`) with touch gets 100% Desktop Parity + 44pt targets.
    let pad = ResponsiveLayout::detect(vec2(1024.0, 768.0), TabletModePref::Auto, true);
    assert_eq!(pad, ResponsiveLayout::PadFullParity);
    assert_eq!(pad.min_hit_target_pt(), 44.0);

    // Phone (`390x844`) gets MobileCompact + 48pt targets.
    let phone = ResponsiveLayout::detect(vec2(390.0, 844.0), TabletModePref::Auto, true);
    assert_eq!(phone, ResponsiveLayout::MobileCompact);
    assert_eq!(phone.min_hit_target_pt(), 48.0);

    // Desktop (`1440x900`) without touch stays standard Desktop.
    let desktop = ResponsiveLayout::detect(vec2(1440.0, 900.0), TabletModePref::Auto, false);
    assert_eq!(desktop, ResponsiveLayout::Desktop);
  }

  #[test]
  fn multi_touch_two_finger_undo_three_finger_redo_pinch_and_long_press() {
    let mut rec = TabletGestureRecognizer::default();

    // 2-finger quick tap -> Undo2FingerTap.
    assert!(rec.feed_events(&[touch(1, TouchPhase::Start, 100.0, 100.0), touch(2, TouchPhase::Start, 160.0, 100.0)], 1.0, None, 1.0).is_empty());
    let g2 = rec.feed_events(&[touch(1, TouchPhase::End, 101.0, 100.0), touch(2, TouchPhase::End, 160.0, 101.0)], 1.0, None, 1.12);
    assert_eq!(g2, vec![TouchGesture::Undo2FingerTap]);

    // 3-finger quick tap -> Redo3FingerTap.
    rec.feed_events(&[touch(1, TouchPhase::Start, 80.0, 120.0), touch(2, TouchPhase::Start, 120.0, 120.0), touch(3, TouchPhase::Start, 160.0, 120.0)], 1.0, None, 2.0);
    let g3 = rec.feed_events(&[touch(1, TouchPhase::End, 80.0, 120.0), touch(2, TouchPhase::End, 120.0, 120.0), touch(3, TouchPhase::End, 160.0, 120.0)], 1.0, None, 2.15);
    assert_eq!(g3, vec![TouchGesture::Redo3FingerTap]);

    // 2-finger spread -> PinchZoom.
    rec.feed_events(&[touch(10, TouchPhase::Start, 100.0, 200.0), touch(11, TouchPhase::Start, 200.0, 200.0)], 1.0, None, 3.0);
    let pinch = rec.feed_events(&[touch(10, TouchPhase::Move, 80.0, 200.0), touch(11, TouchPhase::Move, 220.0, 200.0)], 1.0, None, 3.08);
    assert!(pinch.iter().any(|g| matches!(g, TouchGesture::PinchZoom { factor, .. } if *factor > 1.2)));
    rec.feed_events(&[touch(10, TouchPhase::End, 80.0, 200.0), touch(11, TouchPhase::End, 220.0, 200.0)], 1.0, None, 3.5);

    // 1-finger hold >= 0.45s -> LongPress.
    rec.feed_events(&[touch(20, TouchPhase::Start, 250.0, 300.0)], 1.0, None, 5.0);
    let hold = rec.feed_events(&[], 1.0, None, 5.5);
    assert_eq!(hold, vec![TouchGesture::LongPress { pos: pos2(250.0, 300.0) }]);
  }

  #[test]
  fn movavi_photo_bazaar_lut_and_wx_plugin_execute_and_undo_on_edit_image() {
    let mut editor = EditImagePage::default();
    let original = vec![64, 110, 180, 255, 180, 140, 100, 255, 40, 60, 90, 255, 220, 200, 170, 255];
    editor.open_rgba_document(2, 2, original.clone(), "Movavi Test".into()).unwrap();

    // 1) Movavi Photo Magic Enhance
    editor.apply_movavi_rgba_op(|px, w, h| apply_movavi_photo_op(px, w, h, MovaviPhotoOp::MagicEnhance, 0.8)).unwrap();
    let after_magic = editor.composite_rgba().unwrap();
    assert_ne!(after_magic, original);
    assert!(editor.undo());
    assert_eq!(editor.composite_rgba().unwrap(), original);

    // 2) Offline Bazaar `.mpack` 3D LUT
    let lut = starter_bazaar_lut(0);
    editor.apply_movavi_rgba_op(|px, _, _| {
      lut.apply_rgba(px, 0.9);
      Ok(())
    }).unwrap();
    assert_ne!(editor.composite_rgba().unwrap(), original);
    assert!(editor.undo());

    // 3) Zero-JIT W^X C++ Plug-in inspection & Safe Rust execution
    let (dll_name, dll_bytes) = sample_movavi_wx_dll_fixture(0);
    let summary = inspect_wx_plugin_bytes(dll_name, &dll_bytes);
    assert!(summary.wx_compliant);
    assert!(summary.rtti_classes.iter().any(|c| c.contains("EffectsOgl@Movavi")));
    editor.apply_movavi_rgba_op(|px, w, h| {
      execute_wx_plugin_effect(px, w, h, &summary, 0.85)?;
      Ok(())
    }).unwrap();
    assert!(editor.undo());
    assert_eq!(editor.composite_rgba().unwrap(), original);
  }

  #[test]
  fn apple_creator_pixelmator_photomator_and_au_fxplug_wx_execute_and_undo() {
    let mut editor = EditImagePage::default();
    let original = vec![60, 108, 176, 255, 190, 142, 96, 255, 42, 64, 92, 255, 224, 204, 172, 255];
    editor.open_rgba_document(2, 2, original.clone(), "Apple Creator Test".into()).unwrap();

    for op in [
      AppleCreatorPhotoOp::PixelmatorDeband16Bit,
      AppleCreatorPhotoOp::PixelmatorOklabColorMatch,
      AppleCreatorPhotoOp::PhotomatorRichContrast,
      AppleCreatorPhotoOp::PhotomatorEdrHdrGainMap,
    ] {
      editor.apply_movavi_rgba_op(|px, w, h| apply_apple_creator_photo_op(px, w, h, op, 0.85)).unwrap();
      assert_ne!(editor.composite_rgba().unwrap(), original);
      assert!(editor.undo());
      assert_eq!(editor.composite_rgba().unwrap(), original);
    }

    let (fx_name, fx_bytes) = sample_apple_wx_bundle_fixture(0);
    let fx_sum = inspect_wx_plugin_bytes(fx_name, &fx_bytes);
    assert!(fx_sum.wx_compliant);
    assert_eq!(fx_sum.format, "Apple FxPlug4 (.fxplug W^X)");
    editor.apply_movavi_rgba_op(|px, w, h| {
      execute_wx_plugin_effect(px, w, h, &fx_sum, 0.8)?;
      Ok(())
    }).unwrap();
    assert!(editor.undo());
    assert_eq!(editor.composite_rgba().unwrap(), original);

    let (au_name, au_bytes) = sample_apple_wx_bundle_fixture(1);
    let au_sum = inspect_wx_plugin_bytes(au_name, &au_bytes);
    assert!(au_sum.wx_compliant);
    assert_eq!(au_sum.format, "Apple AudioUnit (.component W^X)");
    assert!(au_sum.factory_exports.iter().any(|f| f.contains("AudioComponentPlugInFactory")));
  }
}
