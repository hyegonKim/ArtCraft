//! Cross-platform **Mobile (`iOS` / `Android Phone`)**, **Pad (`iPadOS` / `Samsung Galaxy Tab` / `Android Tablet`)**,
//! **Mac (`macOS`)**, **Desktop (`Windows` / `Linux`)**, and **Web (`wasm32`)** touch metrics,
//! responsive layout engine (`PadFullParity` 100% desktop parity vs `MobileCompact` phone sheet),
//! Apple Pencil & S-Pen stylus/palm-rejection state, multi-finger gesture recognizer
//! (**2-finger tap Undo**, **3-finger tap Redo**, **2-finger pan & pinch zoom**, **1-finger long-press**,
//! **3-finger horizontal swipe**), floating Touch Gesture HUD, reusable Touch UI/UX widgets, and
//! zero-filesystem byte-buffer document/plugin ingestion router (`DroppedFile::bytes()`).
//!
//! 100% pure Safe Rust (`#![forbid(unsafe_code)]`), compiling identically across `aarch64-apple-darwin`,
//! `aarch64-apple-ios`, `aarch64-linux-android`, `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`,
//! and `wasm32-unknown-unknown`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

use std::collections::BTreeMap;

use egui::{Align2, Color32, CornerRadius, FontId, Id, Margin, Order, Pos2, Rect, RichText, ScrollArea, Stroke, TouchId, TouchPhase, Vec2, vec2};
use serde::{Deserialize, Serialize};

/// Maximum duration (seconds) for a 2-finger Undo or 3-finger Redo quick tap.
const MULTI_TAP_MAX_DURATION_SEC: f64 = 0.34;
/// Maximum finger travel (logical points) before a multi-touch sequence becomes a pan/pinch/swipe instead of a tap.
const MULTI_TAP_MAX_TRAVEL_PT: f32 = 18.0;
/// Hold duration (seconds) for a stationary single-finger touch to trigger a touch Long-Press (context/secondary action).
const LONG_PRESS_MIN_DURATION_SEC: f64 = 0.45;
/// Maximum finger drift (logical points) allowed during a single-finger Long-Press.
const LONG_PRESS_MAX_TRAVEL_PT: f32 = 10.0;
/// Minimum horizontal travel (logical points) for a 3-finger horizontal tab/page/slide swipe.
const THREE_FINGER_SWIPE_MIN_PT: f32 = 54.0;
/// Grace window (seconds) after an Apple Pencil / S-Pen contact during which stray single-finger palm touches are ignored.
const PALM_REJECT_WINDOW_SEC: f64 = 0.28;
/// Breakpoint (logical points) separating compact smartphone sheets (`< 600pt`) from full-parity Pad workspaces (`>= 600pt`).
pub const MOBILE_COMPACT_MAX_WIDTH_PT: f32 = 600.0;
/// Duration (seconds) that the non-intrusive Touch Gesture HUD badge remains visible.
const GESTURE_HUD_DURATION_SEC: f64 = 0.95;

/// Target device form factor for adaptive density, hit targets, and gesture defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceFormFactor {
    /// Apple Silicon / Intel Mac (`macOS` — Trackpad pinch/pan, Sidecar Apple Pencil, CFBundle plugins).
    MacDesktop,
    /// Apple iPad (`iPadOS` — Apple HIG `44pt` hit targets, 100% desktop parity layout, Apple Pencil Pro).
    IPadOs,
    /// Apple iPhone (`iOS` compact — `44pt`–`48pt` thumb targets, adaptive sheet layout).
    IPhoneIos,
    /// Android tablet / Samsung Galaxy Tab (`Android` — Material 3 `48dp` hit targets, 100% desktop parity layout, S-Pen EMR).
    AndroidTablet,
    /// Android smartphone (`Android` compact — Material 3 `48dp` thumb targets, adaptive sheet layout).
    AndroidPhone,
    /// Desktop Windows / Linux workstation.
    DesktopOther,
    /// Browser (`wasm32-unknown-unknown` — iPad Safari / Galaxy Tab Chrome / mobile & desktop web).
    Web,
}

impl DeviceFormFactor {
    /// Detects the compiled host form factor at runtime/compile-time without OS FFI.
    pub const fn detect_host() -> Self {
        if cfg!(target_os = "ios") {
            Self::IPadOs
        } else if cfg!(target_os = "android") {
            Self::AndroidTablet
        } else if cfg!(target_os = "macos") {
            Self::MacDesktop
        } else if cfg!(target_arch = "wasm32") {
            Self::Web
        } else {
            Self::DesktopOther
        }
    }

    /// Refines `iOS` (`iPhone` vs `iPad`) and `Android` (`Phone` vs `Galaxy Tab / Tablet`) using the live viewport size.
    pub fn resolve_for_viewport(self, viewport_size: Vec2) -> Self {
        let shortest = viewport_size.x.min(viewport_size.y);
        let compact = viewport_size.x > 0.0 && (viewport_size.x < MOBILE_COMPACT_MAX_WIDTH_PT || shortest < 460.0);
        match self {
            Self::IPadOs | Self::IPhoneIos => {
                if compact {
                    Self::IPhoneIos
                } else {
                    Self::IPadOs
                }
            }
            Self::AndroidTablet | Self::AndroidPhone => {
                if compact {
                    Self::AndroidPhone
                } else {
                    Self::AndroidTablet
                }
            }
            other => other,
        }
    }

    /// Returns `true` when the primary OS interaction model is finger/stylus touch (`iOS`, `iPadOS`, `Android`).
    pub const fn is_touch_first(self) -> bool {
        matches!(self, Self::IPadOs | Self::IPhoneIos | Self::AndroidTablet | Self::AndroidPhone)
    }

    /// Returns `true` when this device is a smartphone form factor.
    pub const fn is_phone(self) -> bool {
        matches!(self, Self::IPhoneIos | Self::AndroidPhone)
    }

    /// Human-readable badge shown in Preferences / Touch Quick Bar (`"iPadOS"`, `"Galaxy Tab / Android"`, `"iPhone / iOS"`, …).
    pub const fn label(self) -> &'static str {
        match self {
            Self::MacDesktop => "macOS",
            Self::IPadOs => "iPadOS",
            Self::IPhoneIos => "iPhone / iOS",
            Self::AndroidTablet => "Galaxy Tab / Android",
            Self::AndroidPhone => "Android Mobile",
            Self::DesktopOther => "Desktop",
            Self::Web => "Web",
        }
    }
}

/// Active responsive layout tier ensuring **100% identical full desktop parity on Pad** and
/// ergonomic thumb-reachable sheet adaptation on compact smartphones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponsiveLayout {
    /// Traditional mouse & keyboard workstation density (`24pt` controls).
    Desktop,
    /// **Pad Full-Parity Mode (`iPadOS` / `Galaxy Tab` / Touch Tablet >= 600pt)**:
    /// Keeps 100% of desktop panels, timelines, layers, mixers, multi-tab Movavi Studios, and
    /// Zero-JIT binary/pack plugins active with `44pt`/`48dp` touch ergonomics and stylus gestures.
    PadFullParity,
    /// **Mobile Compact Mode (`iPhone` / `Android Phone` / viewport < 600pt)**:
    /// Keeps 100% of Movavi features & plugins accessible via safe-area-fitted bottom/center sheets,
    /// horizontally scrollable pill tabs, and `48pt` thumb-friendly controls.
    MobileCompact,
}

impl ResponsiveLayout {
    pub const fn is_touch(self) -> bool {
        !matches!(self, Self::Desktop)
    }

    pub const fn is_pad_parity(self) -> bool {
        matches!(self, Self::PadFullParity)
    }

    pub const fn is_mobile_compact(self) -> bool {
        matches!(self, Self::MobileCompact)
    }

    pub const fn badge(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::PadFullParity => "Pad Full-Parity",
            Self::MobileCompact => "Mobile Touch",
        }
    }
}

/// User preference for **Mobile / Pad Touch Mode** (`Auto`, `Desktop`, `TabletTouch`, or `MobileCompact`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabletModePref {
    /// Automatically enables `PadFullParity` or `MobileCompact` on `iOS`/`iPadOS`/`Android` (or once touch input arrives).
    #[default]
    Auto,
    /// Compact desktop layout (e.g. Mac, Windows, iPad with Magic Keyboard, or Galaxy Tab in Samsung DeX).
    Desktop,
    /// Forces **Pad 100% Desktop-Parity Touch Mode** (`44pt`/`48dp` hit targets, enlarged faders/scrubbers, Touch Quick Bar) on any OS.
    TabletTouch,
    /// Forces **Mobile Compact Touch Sheet Mode** (clamped phone sheet width, scrollable tab pills, `48pt` thumb targets) on any OS.
    MobileCompact,
}

impl TabletModePref {
    pub const fn resolve(self, form: DeviceFormFactor, saw_touch: bool) -> bool {
        match self {
            Self::Auto => form.is_touch_first() || saw_touch,
            Self::Desktop => false,
            Self::TabletTouch | Self::MobileCompact => true,
        }
    }

    pub fn resolve_layout(self, form: DeviceFormFactor, saw_touch: bool, viewport_size: Vec2) -> ResponsiveLayout {
        match self {
            Self::Desktop => ResponsiveLayout::Desktop,
            Self::TabletTouch => ResponsiveLayout::PadFullParity,
            Self::MobileCompact => ResponsiveLayout::MobileCompact,
            Self::Auto => {
                if !self.resolve(form, saw_touch) {
                    return ResponsiveLayout::Desktop;
                }
                let eff = form.resolve_for_viewport(viewport_size);
                let narrow = viewport_size.x > 0.0 && viewport_size.x < MOBILE_COMPACT_MAX_WIDTH_PT;
                if eff.is_phone() || narrow {
                    ResponsiveLayout::MobileCompact
                } else {
                    ResponsiveLayout::PadFullParity
                }
            }
        }
    }
}

/// Logical safe-area margins (iPadOS/iOS status bar + Home indicator, Android camera cutout + gesture bar).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeAreaInsets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

impl SafeAreaInsets {
    pub const fn default_for(form: DeviceFormFactor) -> Self {
        match form {
            DeviceFormFactor::IPadOs => Self { top: 24.0, bottom: 20.0, left: 0.0, right: 0.0 },
            DeviceFormFactor::IPhoneIos => Self { top: 44.0, bottom: 28.0, left: 8.0, right: 8.0 },
            DeviceFormFactor::AndroidTablet => Self { top: 24.0, bottom: 16.0, left: 0.0, right: 0.0 },
            DeviceFormFactor::AndroidPhone => Self { top: 32.0, bottom: 20.0, left: 6.0, right: 6.0 },
            DeviceFormFactor::MacDesktop | DeviceFormFactor::DesktopOther | DeviceFormFactor::Web => {
                Self { top: 0.0, bottom: 0.0, left: 0.0, right: 0.0 }
            }
        }
    }
}

/// Ergonomic spacing and hit-target metrics for desktop vs. iPad (`44pt` Apple HIG) vs. Galaxy Tab / Mobile (`48dp` Material 3).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchMetrics {
    pub min_hit_target_pt: f32,
    pub interact_height_pt: f32,
    pub button_padding: [f32; 2],
    pub item_spacing: [f32; 2],
    pub slider_rail_height: f32,
    pub scroll_bar_width: f32,
    pub safe_area: SafeAreaInsets,
}

impl TouchMetrics {
    pub const fn for_device(form: DeviceFormFactor, touch_enabled: bool) -> Self {
        if !touch_enabled {
            return Self {
                min_hit_target_pt: 24.0,
                interact_height_pt: 24.0,
                button_padding: [8.0, 3.0],
                item_spacing: [6.0, 4.0],
                slider_rail_height: 4.0,
                scroll_bar_width: 8.0,
                safe_area: SafeAreaInsets { top: 0.0, bottom: 0.0, left: 0.0, right: 0.0 },
            };
        }
        let min_hit = match form {
            DeviceFormFactor::AndroidTablet | DeviceFormFactor::AndroidPhone | DeviceFormFactor::IPhoneIos => 48.0,
            _ => 44.0,
        };
        Self {
            min_hit_target_pt: min_hit,
            interact_height_pt: min_hit * 0.86,
            button_padding: [12.0, 8.0],
            item_spacing: [8.0, 6.0],
            slider_rail_height: 9.0,
            scroll_bar_width: 12.0,
            safe_area: SafeAreaInsets::default_for(form),
        }
    }
}

/// Applies touch-ergonomic widget sizing (`44pt` iPadOS / `48dp` Galaxy Tab & Mobile) or restores desktop sizing on `ctx`.
pub fn apply_touch_style(ctx: &egui::Context, form: DeviceFormFactor, touch_enabled: bool) -> TouchMetrics {
    let m = TouchMetrics::for_device(form, touch_enabled);
    ctx.global_style_mut(|s| {
        s.spacing.interact_size = vec2(m.min_hit_target_pt, m.interact_height_pt);
        s.spacing.button_padding = vec2(m.button_padding[0], m.button_padding[1]);
        s.spacing.item_spacing = vec2(m.item_spacing[0], m.item_spacing[1]);
        s.spacing.slider_rail_height = m.slider_rail_height;
        s.spacing.scroll.bar_width = m.scroll_bar_width;
    });
    m
}

/// Active stylus hardware family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StylusVendor {
    ApplePencil,
    SamsungSPen,
    GenericPen,
}

impl StylusVendor {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ApplePencil => "Apple Pencil",
            Self::SamsungSPen => "Samsung S-Pen",
            Self::GenericPen => "Stylus Pen",
        }
    }
}

/// Normalized Apple Pencil / Samsung S-Pen sample for pressure-sensitive brushes, masks, and timeline trim.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StylusSample {
    pub pos: Pos2,
    pub pressure: f32,
    pub tilt_deg: [f32; 2],
    pub barrel_button: bool,
    pub eraser: bool,
    pub vendor: StylusVendor,
}

impl StylusSample {
    pub fn default_vendor_for(form: DeviceFormFactor) -> StylusVendor {
        match form {
            DeviceFormFactor::IPadOs | DeviceFormFactor::IPhoneIos | DeviceFormFactor::MacDesktop => StylusVendor::ApplePencil,
            DeviceFormFactor::AndroidTablet | DeviceFormFactor::AndroidPhone => StylusVendor::SamsungSPen,
            DeviceFormFactor::DesktopOther | DeviceFormFactor::Web => StylusVendor::GenericPen,
        }
    }
}

/// Horizontal direction of a 3-finger touch swipe gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwipeDirection {
    Left,
    Right,
}

/// High-level semantic gesture recognized from multi-touch / trackpad / stylus input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabletGestureAction {
    /// **2-finger quick tap** -> Undo (`edit.undo`).
    Undo,
    /// **3-finger quick tap** -> Redo (`edit.redo`).
    Redo,
    /// Two-finger pinch or trackpad magnify (`factor > 1.0` zooms in, `< 1.0` zooms out).
    PinchZoom { factor: f32, center: Option<Pos2> },
    /// Two-finger canvas / timeline pan delta in logical points.
    TwoFingerPan { delta: Vec2 },
    /// Single-finger stationary hold (`>= 0.45s`, palm-rejected) -> context menu / secondary action.
    LongPress { pos: Pos2 },
    /// Three-finger horizontal swipe -> cycle Studio tabs, slides, or PDF pages.
    ThreeFingerSwipe { dir: SwipeDirection, delta_x: f32 },
}

#[derive(Clone, Copy, Debug)]
struct TouchPointTrack {
    start_pos: Pos2,
    curr_pos: Pos2,
}

/// Stateful multi-touch & stylus gesture recognizer shared across all 9 ArtCraft GUI workspaces.
#[derive(Clone, Debug)]
pub struct TabletGestureRecognizer {
    form_factor: DeviceFormFactor,
    pref: TabletModePref,
    active_touches: BTreeMap<u64, TouchPointTrack>,
    seq_start_time: f64,
    seq_max_fingers: usize,
    seq_max_travel: f32,
    long_press_fired: bool,
    three_finger_swipe_fired: bool,
    prev_two_finger_span: Option<f32>,
    prev_two_finger_mid: Option<Pos2>,
    last_stylus_time: f64,
    last_stylus: Option<StylusSample>,
    saw_touch_input: bool,
    last_toast: Option<(String, f64)>,
}

impl Default for TabletGestureRecognizer {
    fn default() -> Self {
        Self::new(DeviceFormFactor::detect_host())
    }
}

impl TabletGestureRecognizer {
    pub fn new(form_factor: DeviceFormFactor) -> Self {
        Self {
            form_factor,
            pref: TabletModePref::Auto,
            active_touches: BTreeMap::new(),
            seq_start_time: 0.0,
            seq_max_fingers: 0,
            seq_max_travel: 0.0,
            long_press_fired: false,
            three_finger_swipe_fired: false,
            prev_two_finger_span: None,
            prev_two_finger_mid: None,
            last_stylus_time: f64::NEG_INFINITY,
            last_stylus: None,
            saw_touch_input: false,
            last_toast: None,
        }
    }

    pub const fn form_factor(&self) -> DeviceFormFactor {
        self.form_factor
    }

    pub fn effective_form_factor(&self, viewport_size: Vec2) -> DeviceFormFactor {
        self.form_factor.resolve_for_viewport(viewport_size)
    }

    pub const fn mode_pref(&self) -> TabletModePref {
        self.pref
    }

    pub fn set_mode_pref(&mut self, pref: TabletModePref) {
        self.pref = pref;
    }

    /// Returns `true` when touch-first metrics & gesture affordances should be active.
    pub const fn is_touch_mode_active(&self) -> bool {
        self.pref.resolve(self.form_factor, self.saw_touch_input)
    }

    /// Resolves the live responsive layout tier (`Desktop`, `PadFullParity`, or `MobileCompact`).
    pub fn responsive_layout(&self, viewport_size: Vec2) -> ResponsiveLayout {
        self.pref.resolve_layout(self.form_factor, self.saw_touch_input, viewport_size)
    }

    pub const fn last_stylus(&self) -> Option<StylusSample> {
        self.last_stylus
    }

    /// Records a transient Touch Gesture HUD badge shown for [`GESTURE_HUD_DURATION_SEC`].
    pub fn record_toast(&mut self, label: impl Into<String>, time_sec: f64) {
        self.last_toast = Some((label.into(), time_sec));
    }

    /// Returns `(label, opacity_0_to_1)` if a gesture HUD badge is currently active at `time_sec`.
    pub fn active_toast(&self, time_sec: f64) -> Option<(&str, f32)> {
        let (msg, start) = self.last_toast.as_ref()?;
        let elapsed = time_sec - *start;
        if !(0.0..=GESTURE_HUD_DURATION_SEC).contains(&elapsed) {
            return None;
        }
        let fade = (1.0 - (elapsed / GESTURE_HUD_DURATION_SEC) as f32).clamp(0.0, 1.0);
        Some((msg.as_str(), (fade * 1.35).min(1.0)))
    }

    /// Records a high-precision native Apple Pencil (`UITouch.type == .pencil`) or Samsung S-Pen
    /// (`MotionEvent.TOOL_TYPE_STYLUS`) sample and arms palm rejection against stray single-finger touches.
    pub fn record_stylus_sample(&mut self, mut sample: StylusSample, time_sec: f64) {
        sample.pressure = if sample.pressure.is_finite() { sample.pressure.clamp(0.0, 1.0) } else { 0.5 };
        self.last_stylus = Some(sample);
        self.last_stylus_time = time_sec;
    }

    /// Returns `true` when single-finger touch input should be rejected as resting-palm contact.
    pub fn should_reject_single_finger_palm(&self, time_sec: f64) -> bool {
        self.active_touches.len() <= 1 && (time_sec - self.last_stylus_time) >= 0.0 && (time_sec - self.last_stylus_time) <= PALM_REJECT_WINDOW_SEC
    }

    /// Processes one frame of `egui::Event`s and returns any semantic multi-finger or touch gestures
    /// (**2-finger tap -> Undo**, **3-finger tap -> Redo**, **2-finger pinch zoom**, **2-finger pan**,
    /// **1-finger hold -> LongPress**, **3-finger horizontal swipe**).
    pub fn ingest_egui_events(&mut self, events: &[egui::Event], time_sec: f64) -> Vec<TabletGestureAction> {
        let mut actions = Vec::new();
        for ev in events {
            match *ev {
                egui::Event::Touch { id, phase, pos, force, .. } => {
                    self.saw_touch_input = true;
                    if let Some(f) = force
                        && f > 0.0
                        && self.active_touches.len() <= 1
                    {
                        self.last_stylus = Some(StylusSample {
                            pos,
                            pressure: f.clamp(0.0, 1.0),
                            tilt_deg: [0.0, 0.0],
                            barrel_button: false,
                            eraser: false,
                            vendor: StylusSample::default_vendor_for(self.form_factor),
                        });
                    }
                    self.handle_touch(id, phase, pos, time_sec, &mut actions);
                }
                egui::Event::Zoom(factor) if factor.is_finite() && (factor - 1.0).abs() > 1e-3 => {
                    actions.push(TabletGestureAction::PinchZoom { factor, center: None });
                }
                _ => {}
            }
        }
        self.poll_stationary_long_press(time_sec, &mut actions);
        for act in &actions {
            match *act {
                TabletGestureAction::Undo => self.record_toast("Undo (2-Finger Tap)", time_sec),
                TabletGestureAction::Redo => self.record_toast("Redo (3-Finger Tap)", time_sec),
                TabletGestureAction::LongPress { .. } => self.record_toast("Touch Context (Long-Press)", time_sec),
                TabletGestureAction::ThreeFingerSwipe { dir: SwipeDirection::Left, .. } => {
                    self.record_toast("Next Tab / Page (3-Finger Swipe)", time_sec);
                }
                TabletGestureAction::ThreeFingerSwipe { dir: SwipeDirection::Right, .. } => {
                    self.record_toast("Previous Tab / Page (3-Finger Swipe)", time_sec);
                }
                TabletGestureAction::PinchZoom { .. } | TabletGestureAction::TwoFingerPan { .. } => {}
            }
        }
        actions
    }

    fn poll_stationary_long_press(&mut self, time_sec: f64, out: &mut Vec<TabletGestureAction>) {
        if self.active_touches.len() == 1
            && self.seq_max_fingers == 1
            && !self.long_press_fired
            && self.seq_max_travel <= LONG_PRESS_MAX_TRAVEL_PT
            && (time_sec - self.seq_start_time) >= LONG_PRESS_MIN_DURATION_SEC
            && !self.should_reject_single_finger_palm(time_sec)
            && let Some(track) = self.active_touches.values().next()
        {
            self.long_press_fired = true;
            out.push(TabletGestureAction::LongPress { pos: track.curr_pos });
        }
    }

    fn handle_touch(&mut self, id: TouchId, phase: TouchPhase, pos: Pos2, time_sec: f64, out: &mut Vec<TabletGestureAction>) {
        match phase {
            TouchPhase::Start => {
                if self.active_touches.is_empty() {
                    self.seq_start_time = time_sec;
                    self.seq_max_fingers = 0;
                    self.seq_max_travel = 0.0;
                    self.long_press_fired = false;
                    self.three_finger_swipe_fired = false;
                    self.prev_two_finger_span = None;
                    self.prev_two_finger_mid = None;
                }
                self.active_touches.insert(id.0, TouchPointTrack { start_pos: pos, curr_pos: pos });
                self.seq_max_fingers = self.seq_max_fingers.max(self.active_touches.len());
                self.refresh_two_finger_baseline();
            }
            TouchPhase::Move => {
                if let Some(t) = self.active_touches.get_mut(&id.0) {
                    t.curr_pos = pos;
                    let travel = pos.distance(t.start_pos);
                    if travel > self.seq_max_travel {
                        self.seq_max_travel = travel;
                    }
                }
                if self.active_touches.len() == 2 && self.seq_max_travel > MULTI_TAP_MAX_TRAVEL_PT {
                    self.emit_two_finger_pan_and_pinch(out);
                } else if self.active_touches.len() == 3 && !self.three_finger_swipe_fired {
                    self.emit_three_finger_swipe(out);
                }
            }
            TouchPhase::End => {
                self.poll_stationary_long_press(time_sec, out);
                self.active_touches.remove(&id.0);
                self.prev_two_finger_span = None;
                self.prev_two_finger_mid = None;
                if self.active_touches.is_empty() {
                    let dt = (time_sec - self.seq_start_time).max(0.0);
                    if !self.long_press_fired
                        && !self.three_finger_swipe_fired
                        && dt <= MULTI_TAP_MAX_DURATION_SEC
                        && self.seq_max_travel <= MULTI_TAP_MAX_TRAVEL_PT
                    {
                        if self.seq_max_fingers == 2 {
                            out.push(TabletGestureAction::Undo);
                        } else if self.seq_max_fingers == 3 {
                            out.push(TabletGestureAction::Redo);
                        }
                    }
                    self.seq_max_fingers = 0;
                    self.seq_max_travel = 0.0;
                    self.long_press_fired = false;
                    self.three_finger_swipe_fired = false;
                }
            }
            TouchPhase::Cancel => {
                self.active_touches.clear();
                self.seq_max_fingers = 0;
                self.seq_max_travel = 0.0;
                self.long_press_fired = false;
                self.three_finger_swipe_fired = false;
                self.prev_two_finger_span = None;
                self.prev_two_finger_mid = None;
            }
        }
    }

    fn refresh_two_finger_baseline(&mut self) {
        if self.active_touches.len() == 2 {
            let mut it = self.active_touches.values();
            if let (Some(a), Some(b)) = (it.next(), it.next()) {
                self.prev_two_finger_span = Some(a.curr_pos.distance(b.curr_pos).max(1.0));
                self.prev_two_finger_mid = Some(Pos2::new(0.5 * (a.curr_pos.x + b.curr_pos.x), 0.5 * (a.curr_pos.y + b.curr_pos.y)));
            }
        }
    }

    fn emit_two_finger_pan_and_pinch(&mut self, out: &mut Vec<TabletGestureAction>) {
        let mut it = self.active_touches.values();
        let (Some(a), Some(b)) = (it.next(), it.next()) else { return };
        let span = a.curr_pos.distance(b.curr_pos).max(1.0);
        let mid = Pos2::new(0.5 * (a.curr_pos.x + b.curr_pos.x), 0.5 * (a.curr_pos.y + b.curr_pos.y));
        if let Some(prev_mid) = self.prev_two_finger_mid {
            let delta = mid - prev_mid;
            if delta.length_sq() > 0.25 {
                out.push(TabletGestureAction::TwoFingerPan { delta });
            }
        }
        if let Some(prev_span) = self.prev_two_finger_span
            && prev_span > 4.0
        {
            let factor = (span / prev_span).clamp(0.5, 2.0);
            if (factor - 1.0).abs() > 0.008 {
                out.push(TabletGestureAction::PinchZoom { factor, center: Some(mid) });
            }
        }
        self.prev_two_finger_span = Some(span);
        self.prev_two_finger_mid = Some(mid);
    }

    fn emit_three_finger_swipe(&mut self, out: &mut Vec<TabletGestureAction>) {
        if self.active_touches.len() != 3 {
            return;
        }
        let mut sum_dx = 0.0f32;
        let mut sum_dy = 0.0f32;
        for tr in self.active_touches.values() {
            sum_dx += tr.curr_pos.x - tr.start_pos.x;
            sum_dy += (tr.curr_pos.y - tr.start_pos.y).abs();
        }
        let avg_dx = sum_dx / 3.0;
        let avg_dy = sum_dy / 3.0;
        if avg_dx.abs() >= THREE_FINGER_SWIPE_MIN_PT && avg_dx.abs() > avg_dy * 1.35 {
            self.three_finger_swipe_fired = true;
            let dir = if avg_dx < 0.0 { SwipeDirection::Left } else { SwipeDirection::Right };
            out.push(TabletGestureAction::ThreeFingerSwipe { dir, delta_x: avg_dx });
        }
    }

    /// Paints a non-intrusive floating Touch Gesture HUD toast at the top safe-area margin when a
    /// multi-finger gesture (`Undo`, `Redo`, `LongPress`, `ThreeFingerSwipe`) fires.
    pub fn paint_gesture_hud(&self, ctx: &egui::Context, time_sec: f64) {
        let Some((msg, alpha)) = self.active_toast(time_sec) else { return };
        let content = ctx.content_rect();
        if content.width() <= 32.0 || content.height() <= 32.0 {
            return;
        }
        let safe = SafeAreaInsets::default_for(self.effective_form_factor(content.size()));
        let anchor_y = content.top() + safe.top.max(12.0) + 12.0;
        let bg_a = (alpha * 218.0).round() as u8;
        let fg_a = (alpha * 255.0).round() as u8;
        egui::Area::new(Id::unique("craft_touch_gesture_hud"))
            .order(Order::Tooltip)
            .interactable(false)
            .pivot(Align2::CENTER_TOP)
            .fixed_pos(Pos2::new(content.center().x, anchor_y))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(20, 24, 34, bg_a))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(96, 165, 250, bg_a)))
                    .corner_radius(CornerRadius::same(18))
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(msg)
                                .font(FontId::proportional(13.5))
                                .color(Color32::from_rgba_unmultiplied(242, 247, 255, fg_a))
                                .strong(),
                        );
                    });
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(40));
    }
}

/// Outcome returned by [`touch_quick_bar`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TouchBarOutcome {
    pub undo: bool,
    pub redo: bool,
    pub mode_changed: bool,
}

/// Configures an `egui::Window` so that:
/// - On **Pad (`ResponsiveLayout::PadFullParity`)**: renders a 100% desktop-equivalent movable/resizable
///   Studio window constrained to safe-area bounds with touch scrolling enabled.
/// - On **Mobile Phone (`ResponsiveLayout::MobileCompact`)**: clamps width to fit the smartphone screen
///   (`viewport_w - safe_area - 12pt`) as a bottom/center touch sheet with kinetic vertical scrolling so
///   controls never overflow off-screen.
/// - On **Desktop**: preserves standard desktop window sizing.
pub fn configure_studio_window<'a>(
    window: egui::Window<'a>,
    ctx: &egui::Context,
    rec: &TabletGestureRecognizer,
    pad_default_width: f32,
) -> egui::Window<'a> {
    let content = ctx.content_rect();
    let layout = rec.responsive_layout(content.size());
    let eff_form = rec.effective_form_factor(content.size());
    let safe = SafeAreaInsets::default_for(eff_form);
    let safe_rect = Rect::from_min_max(
        Pos2::new(content.left() + safe.left, content.top() + safe.top),
        Pos2::new((content.right() - safe.right).max(content.left() + 64.0), (content.bottom() - safe.bottom).max(content.top() + 64.0)),
    );
    match layout {
        ResponsiveLayout::MobileCompact => {
            let sheet_w = (safe_rect.width() - 12.0).clamp(240.0, pad_default_width.max(320.0));
            let sheet_h = (safe_rect.height() * 0.82).max(220.0);
            window
                .constrain_to(safe_rect)
                .default_width(sheet_w)
                .max_width(sheet_w)
                .max_height(sheet_h)
                .vscroll(true)
                .resizable(false)
                .collapsible(true)
        }
        ResponsiveLayout::PadFullParity => {
            let w = pad_default_width.min((safe_rect.width() - 16.0).max(320.0));
            window
                .constrain_to(safe_rect)
                .default_width(w)
                .max_height((safe_rect.height() - 16.0).max(260.0))
                .vscroll(true)
                .resizable(true)
                .collapsible(true)
        }
        ResponsiveLayout::Desktop => window.default_width(pad_default_width).vscroll(true),
    }
}

/// Draws a horizontally touch-scrollable segmented tab bar with `44pt`/`48dp` minimum tap targets
/// when touch mode is active, ensuring 4–5 Studio tabs never clip on Mobile or Pad screens.
pub fn touch_tab_strip(ui: &mut egui::Ui, active_tab: &mut u8, labels: &[&str], touch_active: bool) -> bool {
    let mut changed = false;
    let min_h = if touch_active { 38.0 } else { 24.0 };
    ScrollArea::horizontal().id_salt("craft_touch_tab_strip").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                for (idx, label) in labels.iter().enumerate() {
                    let tab_idx = idx as u8;
                    let selected = *active_tab == tab_idx;
                    let text = if selected { RichText::new(*label).strong() } else { RichText::new(*label) };
                    let btn = egui::Button::selectable(selected, text).min_size(vec2(if touch_active { 84.0 } else { 56.0 }, min_h));
                    if ui.add(btn).clicked() && *active_tab != tab_idx {
                        *active_tab = tab_idx;
                        changed = true;
                    }
                }
            });
        },
    );
    changed
}

/// Cycles an active Studio tab index (`0..tab_count`) in response to a 3-finger horizontal swipe.
pub fn cycle_tab(active_tab: &mut u8, tab_count: u8, dir: SwipeDirection) {
    if tab_count <= 1 {
        return;
    }
    *active_tab = match dir {
        SwipeDirection::Left => (*active_tab + 1) % tab_count,
        SwipeDirection::Right => (*active_tab + tab_count - 1) % tab_count,
    };
}

/// Draws a compact, touch-ergonomic **Touch & Stylus Quick Bar** providing 1-tap Undo/Redo,
/// instant `Auto | Pad | Mobile | Desktop` layout switching, and live stylus/device status.
pub fn touch_quick_bar(ui: &mut egui::Ui, rec: &mut TabletGestureRecognizer, pref: &mut TabletModePref) -> TouchBarOutcome {
    let mut out = TouchBarOutcome::default();
    let viewport = ui.ctx().content_rect().size();
    let layout = pref.resolve_layout(rec.form_factor(), rec.is_touch_mode_active(), viewport);
    let eff_form = rec.effective_form_factor(viewport);
    let now = ui.ctx().input(|i| i.time);

    ScrollArea::horizontal().id_salt("craft_touch_quick_bar").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                if ui.button("↶ Undo").on_hover_text("Undo (2-Finger Tap)").clicked() {
                    out.undo = true;
                }
                if ui.button("↷ Redo").on_hover_text("Redo (3-Finger Tap)").clicked() {
                    out.redo = true;
                }
                ui.separator();
                for (mode, label) in [
                    (TabletModePref::Auto, "Auto"),
                    (TabletModePref::TabletTouch, "Pad"),
                    (TabletModePref::MobileCompact, "Mobile"),
                    (TabletModePref::Desktop, "Desktop"),
                ] {
                    if ui.selectable_label(*pref == mode, label).clicked() && *pref != mode {
                        *pref = mode;
                        rec.set_mode_pref(mode);
                        out.mode_changed = true;
                        let new_layout = mode.resolve_layout(rec.form_factor(), true, viewport);
                        rec.record_toast(format!("{} · {}", eff_form.label(), new_layout.badge()), now);
                    }
                }
                if let Some(st) = rec.last_stylus() {
                    ui.separator();
                    ui.label(RichText::new(format!("{} {:.0}%", st.vendor.label(), st.pressure * 100.0)).small());
                } else if layout.is_touch() {
                    ui.separator();
                    ui.label(RichText::new(format!("{} · {}", eff_form.label(), layout.badge())).small());
                }
            });
        },
    );
    out
}

/// Semantic category of an in-memory file buffer delivered by iPadOS/iOS `Files.app` / AirDrop,
/// Samsung Galaxy Tab / Android SAF (`content://`) document pickers, or Web drag-and-drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MobileDroppedPayloadKind {
    FilmCraftProject,
    MovaviEffectsPack,
    PhotoDocument,
    SoundSession,
    PortablePluginPackage,
    PdfDocument,
    WordDocument,
    MediaAsset,
}

/// One dropped or picked file normalized for both path-based desktop and byte-stream-only mobile/Pad/Web hosts.
#[derive(Clone, Debug)]
pub struct MobileDroppedPayload {
    pub name: String,
    pub path: Option<String>,
    pub bytes: Vec<u8>,
    pub kind: MobileDroppedPayloadKind,
}

/// Extracts all dropped files from `ctx`, reading in-memory bytes via `egui::DroppedFile::bytes()`
/// (with `std::fs::read` fallback when `path` exists on desktop) bounded to `max_bytes`.
pub fn extract_mobile_dropped_payloads(ctx: &egui::Context, max_bytes: usize) -> Vec<MobileDroppedPayload> {
    let handles = ctx.input(|i| i.raw.dropped_files.clone());
    if handles.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(handles.len());
    for h in handles {
        let raw_path = h.path().to_string_lossy().to_string();
        let name = h
            .path()
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| if raw_path.is_empty() { "dropped.bin".to_string() } else { raw_path.clone() });
        let bytes = match h.bytes() {
            Ok(b) if !b.is_empty() && b.len() <= max_bytes => b,
            _ => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if h.path().exists() {
                        std::fs::metadata(h.path())
                            .ok()
                            .filter(|m| m.is_file() && m.len() <= max_bytes as u64)
                            .and_then(|_| std::fs::read(h.path()).ok())
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    }
                }
                #[cfg(target_arch = "wasm32")]
                {
                    Vec::new()
                }
            }
        };
        let path_opt = (!raw_path.is_empty() && h.path().exists()).then_some(raw_path);
        if bytes.is_empty() && path_opt.is_none() {
            continue;
        }
        let kind = classify_mobile_payload(&name, &bytes);
        out.push(MobileDroppedPayload { name, path: path_opt, bytes, kind });
    }
    out
}

/// Encodes `bytes` as standard RFC 4648 Base64 so mobile byte streams can be passed directly to any Craft engine command.
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut i = 0usize;
    while i + 3 <= bytes.len() {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8) | (bytes[i + 2] as u32);
        out.push(char::from(TABLE[((n >> 18) & 0x3F) as usize]));
        out.push(char::from(TABLE[((n >> 12) & 0x3F) as usize]));
        out.push(char::from(TABLE[((n >> 6) & 0x3F) as usize]));
        out.push(char::from(TABLE[(n & 0x3F) as usize]));
        i += 3;
    }
    let rem = bytes.len() - i;
    if rem == 1 {
        let n = (bytes[i] as u32) << 16;
        out.push(char::from(TABLE[((n >> 18) & 0x3F) as usize]));
        out.push(char::from(TABLE[((n >> 12) & 0x3F) as usize]));
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8);
        out.push(char::from(TABLE[((n >> 18) & 0x3F) as usize]));
        out.push(char::from(TABLE[((n >> 12) & 0x3F) as usize]));
        out.push(char::from(TABLE[((n >> 6) & 0x3F) as usize]));
        out.push('=');
    }
    out
}

/// Encodes `bytes` as lowercase hexadecimal for engine commands accepting `hex` payloads.
pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(char::from(HEX[(b >> 4) as usize]));
        s.push(char::from(HEX[(b & 0x0F) as usize]));
    }
    s
}

/// Classifies an incoming mobile/tablet file (`file_name` + raw `bytes`) without touching `std::fs`.
pub fn classify_mobile_payload(file_name: &str, bytes: &[u8]) -> MobileDroppedPayloadKind {
    let lower = file_name.trim().rsplit(['/', '\\']).next().unwrap_or(file_name).to_ascii_lowercase();
    if lower.ends_with(".mpack") {
        return MobileDroppedPayloadKind::MovaviEffectsPack;
    }
    if lower.ends_with(".pdf") || bytes.starts_with(b"%PDF-") {
        return MobileDroppedPayloadKind::PdfDocument;
    }
    if lower.ends_with(".docx")
        || lower.ends_with(".doc")
        || lower.ends_with(".odt")
        || lower.ends_with(".rtf")
        || lower.ends_with(".md")
        || lower.ends_with(".markdown")
    {
        return MobileDroppedPayloadKind::WordDocument;
    }
    if lower.ends_with(".fcproj")
        || lower.ends_with(".mepx")
        || lower.ends_with(".mepb")
        || lower.ends_with(".mepj")
        || lower.ends_with(".prproj")
        || lower.ends_with(".fcpxml")
        || lower.ends_with(".otio")
    {
        return MobileDroppedPayloadKind::FilmCraftProject;
    }
    if lower.ends_with(".craftpkg")
        || lower.ends_with(".dll")
        || lower.ends_with(".dylib")
        || lower.ends_with(".so")
        || lower.ends_with(".8bf")
        || lower.ends_with(".8bi")
        || lower.ends_with(".prm")
        || lower.ends_with(".aex")
        || lower.ends_with(".aip")
        || lower.ends_with(".ofx")
        || lower.ends_with(".frei0r")
        || lower.ends_with(".vst3")
        || lower.ends_with(".clap")
        || lower.ends_with(".dctl")
        || lower.ends_with(".drfx")
        || lower.ends_with(".wasm")
        || lower.ends_with(".plugin.zip")
        || lower.ends_with(".vst3.zip")
        || lower.ends_with(".clap.zip")
        || lower.ends_with(".ofx.zip")
    {
        return MobileDroppedPayloadKind::PortablePluginPackage;
    }
    if bytes.starts_with(b"MZ")
        || bytes.starts_with(b"\x7fELF")
        || bytes.starts_with(&0xFEED_FACFu32.to_le_bytes())
        || bytes.starts_with(&0xFEED_FACFu32.to_be_bytes())
        || bytes.starts_with(&0xCAFE_BABEu32.to_be_bytes())
    {
        return MobileDroppedPayloadKind::PortablePluginPackage;
    }
    if bytes.starts_with(b"PK\x03\x04") && (bytes.windows(14).any(|w| w == b"Contents/MacOS") || bytes.windows(17).any(|w| w == b"Contents/Binaries"))
    {
        return MobileDroppedPayloadKind::PortablePluginPackage;
    }
    if lower.ends_with(".scraft") || lower.ends_with(".sesx") || lower.ends_with(".aaf") {
        return MobileDroppedPayloadKind::SoundSession;
    }
    if lower.ends_with(".psd")
        || lower.ends_with(".psb")
        || lower.ends_with(".xcf")
        || lower.ends_with(".kra")
        || lower.ends_with(".ora")
        || lower.ends_with(".dng")
        || lower.ends_with(".heic")
        || lower.ends_with(".avif")
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".tif")
        || lower.ends_with(".tiff")
    {
        return MobileDroppedPayloadKind::PhotoDocument;
    }
    MobileDroppedPayloadKind::MediaAsset
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch_ev(id: u64, phase: TouchPhase, x: f32, y: f32) -> egui::Event {
        egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: TouchId(id), phase, pos: egui::pos2(x, y), force: Some(0.5) }
    }

    #[test]
    fn ipad_galaxy_tab_and_mobile_phone_resolve_pad_parity_vs_mobile_compact() {
        let ipad = TouchMetrics::for_device(DeviceFormFactor::IPadOs, true);
        assert_eq!(ipad.min_hit_target_pt, 44.0);
        assert!(ipad.safe_area.bottom >= 20.0);

        let galaxy = TouchMetrics::for_device(DeviceFormFactor::AndroidTablet, true);
        assert_eq!(galaxy.min_hit_target_pt, 48.0);
        assert!(galaxy.safe_area.top >= 24.0);

        let rec_pad = TabletGestureRecognizer::new(DeviceFormFactor::IPadOs);
        assert_eq!(rec_pad.responsive_layout(vec2(1194.0, 834.0)), ResponsiveLayout::PadFullParity);
        assert_eq!(rec_pad.responsive_layout(vec2(393.0, 852.0)), ResponsiveLayout::MobileCompact);

        let mut rec_desktop = TabletGestureRecognizer::new(DeviceFormFactor::DesktopOther);
        assert_eq!(rec_desktop.responsive_layout(vec2(1440.0, 900.0)), ResponsiveLayout::Desktop);
        rec_desktop.set_mode_pref(TabletModePref::TabletTouch);
        assert_eq!(rec_desktop.responsive_layout(vec2(1440.0, 900.0)), ResponsiveLayout::PadFullParity);
        rec_desktop.set_mode_pref(TabletModePref::MobileCompact);
        assert_eq!(rec_desktop.responsive_layout(vec2(1440.0, 900.0)), ResponsiveLayout::MobileCompact);

        let ctx = egui::Context::default();
        let applied = apply_touch_style(&ctx, DeviceFormFactor::AndroidTablet, true);
        assert_eq!(applied.min_hit_target_pt, 48.0);
        assert_eq!(ctx.global_style().spacing.interact_size.x, 48.0);
    }

    #[test]
    fn two_finger_undo_three_finger_redo_long_press_and_three_finger_swipe_work() {
        let mut rec = TabletGestureRecognizer::new(DeviceFormFactor::IPadOs);
        assert!(rec.is_touch_mode_active());

        // 1. 2-finger quick tap -> Undo + HUD toast
        let start2 = [touch_ev(1, TouchPhase::Start, 120.0, 200.0), touch_ev(2, TouchPhase::Start, 180.0, 205.0)];
        assert!(rec.ingest_egui_events(&start2, 1.00).is_empty());
        let end2 = [touch_ev(1, TouchPhase::End, 121.0, 201.0), touch_ev(2, TouchPhase::End, 179.0, 204.0)];
        assert_eq!(rec.ingest_egui_events(&end2, 1.12), vec![TabletGestureAction::Undo]);
        assert!(rec.active_toast(1.20).is_some());

        // 2. 3-finger quick tap -> Redo
        let start3 = [
            touch_ev(10, TouchPhase::Start, 100.0, 300.0),
            touch_ev(11, TouchPhase::Start, 150.0, 290.0),
            touch_ev(12, TouchPhase::Start, 200.0, 305.0),
        ];
        assert!(rec.ingest_egui_events(&start3, 2.00).is_empty());
        let end3 =
            [touch_ev(10, TouchPhase::End, 102.0, 301.0), touch_ev(11, TouchPhase::End, 150.0, 292.0), touch_ev(12, TouchPhase::End, 199.0, 304.0)];
        assert_eq!(rec.ingest_egui_events(&end3, 2.15), vec![TabletGestureAction::Redo]);

        // 3. 1-finger stationary hold >= 0.45s -> LongPress
        let _ = rec.ingest_egui_events(&[touch_ev(20, TouchPhase::Start, 250.0, 260.0)], 3.00);
        let lp = rec.ingest_egui_events(&[], 3.50);
        assert_eq!(lp, vec![TabletGestureAction::LongPress { pos: egui::pos2(250.0, 260.0) }]);
        let _ = rec.ingest_egui_events(&[touch_ev(20, TouchPhase::End, 250.0, 260.0)], 3.60);

        // 4. 3-finger horizontal swipe -> ThreeFingerSwipe(Left) + cycle_tab
        let sw_s = [
            touch_ev(30, TouchPhase::Start, 300.0, 200.0),
            touch_ev(31, TouchPhase::Start, 340.0, 200.0),
            touch_ev(32, TouchPhase::Start, 380.0, 200.0),
        ];
        let _ = rec.ingest_egui_events(&sw_s, 4.00);
        let sw_m = [
            touch_ev(30, TouchPhase::Move, 220.0, 204.0),
            touch_ev(31, TouchPhase::Move, 260.0, 202.0),
            touch_ev(32, TouchPhase::Move, 300.0, 205.0),
        ];
        let sw_acts = rec.ingest_egui_events(&sw_m, 4.10);
        assert!(sw_acts.iter().any(|a| matches!(a, TabletGestureAction::ThreeFingerSwipe { dir: SwipeDirection::Left, .. })));
        let mut tab = 1u8;
        cycle_tab(&mut tab, 5, SwipeDirection::Left);
        assert_eq!(tab, 2);
    }

    #[test]
    fn two_finger_spread_emits_pinch_zoom_and_pan_without_false_undo() {
        let mut rec = TabletGestureRecognizer::new(DeviceFormFactor::AndroidTablet);
        let s = [touch_ev(1, TouchPhase::Start, 200.0, 200.0), touch_ev(2, TouchPhase::Start, 300.0, 200.0)];
        let _ = rec.ingest_egui_events(&s, 5.0);

        let mv = [touch_ev(1, TouchPhase::Move, 160.0, 220.0), touch_ev(2, TouchPhase::Move, 360.0, 220.0)];
        let acts = rec.ingest_egui_events(&mv, 5.1);
        assert!(acts.iter().any(|a| matches!(a, TabletGestureAction::PinchZoom { factor, .. } if *factor > 1.2)));
        assert!(acts.iter().any(|a| matches!(a, TabletGestureAction::TwoFingerPan { .. })));

        let end = [touch_ev(1, TouchPhase::End, 160.0, 220.0), touch_ev(2, TouchPhase::End, 360.0, 220.0)];
        let end_acts = rec.ingest_egui_events(&end, 5.2);
        assert!(!end_acts.contains(&TabletGestureAction::Undo));
    }

    #[test]
    fn apple_pencil_and_s_pen_arm_palm_rejection_and_route_all_mobile_byte_streams() {
        let mut rec = TabletGestureRecognizer::new(DeviceFormFactor::AndroidTablet);
        rec.record_stylus_sample(
            StylusSample {
                pos: egui::pos2(320.0, 240.0),
                pressure: 0.82,
                tilt_deg: [12.0, -5.0],
                barrel_button: false,
                eraser: false,
                vendor: StylusVendor::SamsungSPen,
            },
            10.0,
        );
        assert!(rec.should_reject_single_finger_palm(10.15));
        assert!(!rec.should_reject_single_finger_palm(10.50));

        assert_eq!(classify_mobile_payload("SummerEdit.mepx", b"{}"), MobileDroppedPayloadKind::FilmCraftProject);
        assert_eq!(classify_mobile_payload("VHS_Title_Pack.mpack", b"PK\x03\x04"), MobileDroppedPayloadKind::MovaviEffectsPack);
        assert_eq!(classify_mobile_payload("EffectsOgl.dll", b"MZ\x90\x00"), MobileDroppedPayloadKind::PortablePluginPackage);
        assert_eq!(classify_mobile_payload("SwapRB.8bf.craftpkg", b"PK\x03\x04"), MobileDroppedPayloadKind::PortablePluginPackage);
        assert_eq!(classify_mobile_payload("Contract.pdf", b"%PDF-1.7"), MobileDroppedPayloadKind::PdfDocument);
        assert_eq!(classify_mobile_payload("Report.docx", b"PK\x03\x04"), MobileDroppedPayloadKind::WordDocument);
        assert_eq!(classify_mobile_payload("MasterMix.scraft", b"PK\x03\x04"), MobileDroppedPayloadKind::SoundSession);
        assert_eq!(classify_mobile_payload("Portrait.dng", b"II*\0"), MobileDroppedPayloadKind::PhotoDocument);
        assert_eq!(encode_base64(b"Movavi"), "TW92YXZp");
        assert_eq!(encode_hex(&[0xCA, 0xFE]), "cafe");
    }
}
