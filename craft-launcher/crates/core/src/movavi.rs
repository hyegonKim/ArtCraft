//! Movavi Suite 27 (`MovaviSuite.exe` `27.0.0.0`) counterpart catalog, dark creator-hub theme
//! palette constants, Split-Category navigation, Task-First Quick Action workflow cards,
//! `MigrateFavoritesCards` usage-based auto-favorites tracker, and Universal File / 17-Format
//! C/C++ Binary Plug-in Router.
//!
//! Pure data and deterministic logic (zero filesystem or process I/O), shared unchanged across
//! desktop and `wasm32-unknown-unknown` builds.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::CraftApp;
use crate::counterpart::{route_file_extension, route_secondary_file_extensions};

// ─── Movavi Suite 27 Dark Creator Hub Palette ───────────────────────────────────────────────────

/// High-contrast dark creator hub color tokens observed in `Movavi Suite 27.0.0.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MovaviCreatorPalette {
    /// Main window canvas (`#191B23`).
    pub main_canvas: [u8; 3],
    /// Elevated card surface (`#222532`).
    pub card_surface: [u8; 3],
    /// Primary electric blue CTA accent (`#0090FF`).
    pub electric_accent: [u8; 3],
    /// Interactive link & active tab highlight (`#44ADFF`).
    pub link_highlight: [u8; 3],
    /// Secondary muted body copy (`#B4BAD0`).
    pub muted_text: [u8; 3],
}

/// Canonical `Movavi Suite 27.0.0.0` dark creator hub palette.
pub const MOVAVI_SUITE_27_PALETTE: MovaviCreatorPalette = MovaviCreatorPalette {
    main_canvas: [0x19, 0x1B, 0x23],
    card_surface: [0x22, 0x25, 0x32],
    electric_accent: [0x00, 0x90, 0xFF],
    link_highlight: [0x44, 0xAD, 0xFF],
    muted_text: [0xB4, 0xBA, 0xD0],
};

// ─── Movavi Suite 27 -> ArtCraft 1:1 Counterpart Matrix ─────────────────────────────────────────

/// Product identifier in the Movavi Suite 27 lineup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MovaviProductId {
    MovaviSuite27,
    MovaviVideoEditor,
    MovaviVideoConverter,
    MovaviScreenRecorder,
    MovaviPhotoEditor,
    MovaviSlideshowMaker,
    MovaviMediaPlayer,
    MovaviVideoCapture,
    MovaviEffectsStore,
}

/// Static 1:1 counterpart specification mapping a Movavi Suite 27 module to ArtCraft apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MovaviProductSpec {
    pub id: MovaviProductId,
    /// Canonical Movavi product name.
    pub movavi_name: &'static str,
    /// Observed Movavi Suite 27 release version.
    pub movavi_version: &'static str,
    /// Primary ArtCraft counterpart label (`"ArtCraft Launcher"`, `"FilmCraft"`, ...).
    pub primary_artcraft_name: &'static str,
    /// Primary catalog `app_id` (or `"artcraft"` / `"filmcraft"` / ... for launcher cards).
    pub primary_app_id: &'static str,
    /// Companion / secondary ArtCraft catalog `app_id`s participating in the workflow.
    pub secondary_app_ids: &'static [&'static str],
    /// Clean-room feature parity summary.
    pub parity_notes: &'static str,
    /// Project, media, effect-pack, and binary plug-in extensions handled by this counterpart.
    pub supported_extensions: &'static [&'static str],
}

impl MovaviProductSpec {
    pub fn by_id(id: MovaviProductId) -> &'static Self {
        MOVAVI_SUITE_27_PRODUCTS.iter().find(|p| p.id == id).unwrap_or(&MOVAVI_SUITE_27_PRODUCTS[0])
    }
}

/// Complete 9-product Movavi Suite 27 -> ArtCraft counterpart matrix.
pub const MOVAVI_SUITE_27_PRODUCTS: [MovaviProductSpec; 9] = [
    MovaviProductSpec {
        id: MovaviProductId::MovaviSuite27,
        movavi_name: "Movavi Suite 27",
        movavi_version: "27.0.0.0",
        primary_artcraft_name: "ArtCraft Launcher (Craft-Launcher)",
        primary_app_id: crate::catalog::LAUNCHER_ID,
        secondary_app_ids: &["filmcraft", "photocraft", "soundcraft", "craft-anything"],
        parity_notes: "Unified creator hub with Split-Category left navigation, Task-First Quick Action cards, MigrateFavoritesCards auto-favorites (>= 3 launches), and Universal File Drop/Open Router.",
        supported_extensions: &[".mepx", ".mepb", ".mepj", ".mpack", ".fcproj", ".pcraft", ".scraft"],
    },
    MovaviProductSpec {
        id: MovaviProductId::MovaviVideoEditor,
        movavi_name: "Movavi Video Editor",
        movavi_version: "27.4",
        primary_artcraft_name: "FilmCraft",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["effectcraft", "soundcraft"],
        parity_notes: "Multi-track NLE timeline, .mepx/.mepb/.mepj project import, AI motion tracking, chroma key, .mpack overlays/LUTs/titles, and .prm/.aex/.ofx/.frei0r/.vpydll Zero-JIT C/C++ plug-in hosting.",
        supported_extensions: &[".mepx", ".mepb", ".mepj", ".fcproj", ".mp4", ".mov", ".mkv", ".webm", ".prm", ".ofx", ".frei0r", ".vpydll"],
    },
    MovaviProductSpec {
        id: MovaviProductId::MovaviVideoConverter,
        movavi_name: "Movavi Video Converter",
        movavi_version: "24.6",
        primary_artcraft_name: "FilmCraft",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["soundcraft"],
        parity_notes: "SuperSpeed lossless stream-copy remuxing, batch hardware-accelerated transcoding, AI upscaling, and multi-format audio extraction.",
        supported_extensions: &[".mp4", ".mkv", ".mov", ".webm", ".avi", ".ts", ".m4v", ".mp3", ".flac", ".wav", ".aac", ".opus"],
    },
    MovaviProductSpec {
        id: MovaviProductId::MovaviScreenRecorder,
        movavi_name: "Movavi Screen Recorder",
        movavi_version: "24.8.2",
        primary_artcraft_name: "FilmCraft",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["photocraft"],
        parity_notes: "Desktop region/window + webcam PiP capture, dual system/microphone audio streams, cursor/keystroke overlays, and scrolling screenshot capture.",
        supported_extensions: &[".mp4", ".mkv", ".webm", ".png", ".webp"],
    },
    MovaviProductSpec {
        id: MovaviProductId::MovaviPhotoEditor,
        movavi_name: "Movavi Photo Editor",
        movavi_version: "24.0",
        primary_artcraft_name: "PhotoCraft",
        primary_app_id: "photocraft",
        secondary_app_ids: &["lightcraft"],
        parity_notes: "1-click Magic Photo Enhance, old photo crease/scratch restoration, AI background & object removal, RAW develop handoff, and .8bf/.8bi C++ plug-ins.",
        supported_extensions: &[".pcraft", ".psd", ".png", ".jpg", ".jpeg", ".webp", ".avif", ".heic", ".tiff", ".dng", ".8bf", ".8bi"],
    },
    MovaviProductSpec {
        id: MovaviProductId::MovaviSlideshowMaker,
        movavi_name: "Movavi Slideshow Maker",
        movavi_version: "24.0",
        primary_artcraft_name: "FilmCraft",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["deckcraft", "soundcraft"],
        parity_notes: "Quick Montage Wizard with beat-synced transitions, ken-burns pan/zoom, animated title packs, and automatic music duration remix.",
        supported_extensions: &[".mepx", ".fcproj", ".mp4", ".pptx"],
    },
    MovaviProductSpec {
        id: MovaviProductId::MovaviMediaPlayer,
        movavi_name: "Movavi Media Player",
        movavi_version: "27.0",
        primary_artcraft_name: "FilmCraft",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["soundcraft"],
        parity_notes: "Instant 4K/8K container playback, frame-accurate transport scrubbing, waveform/loudness metering, and subtitle track inspection.",
        supported_extensions: &[".mp4", ".mkv", ".mov", ".webm", ".avi", ".flac", ".wav", ".mp3", ".ogg"],
    },
    MovaviProductSpec {
        id: MovaviProductId::MovaviVideoCapture,
        movavi_name: "Movavi Video Capture",
        movavi_version: "27.0",
        primary_artcraft_name: "FilmCraft",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["soundcraft"],
        parity_notes: "Live UVC webcam, HDMI capture card, and legacy VHS/DV digitization ingest with real-time 1-click denoise.",
        supported_extensions: &[".mp4", ".mov", ".mxf", ".avi", ".wav"],
    },
    MovaviProductSpec {
        id: MovaviProductId::MovaviEffectsStore,
        movavi_name: "Movavi Effects Store (.mpack)",
        movavi_version: "4.0",
        primary_artcraft_name: "Craft-Extensions & Craft-Anything",
        primary_app_id: "craft-anything",
        secondary_app_ids: &["filmcraft", "effectcraft", "photocraft", "soundcraft"],
        parity_notes: "Clean-room Package::InApp (config_V4/config.json) & ZIP .mpack bundle discovery, SHA-256 verification, and routing across Titles, Transitions, Stickers, Callouts, LUTs, Intro/Outro, Audio, and Overlays.",
        supported_extensions: &[".mpack", ".cube", ".3dl", ".zxp", ".ccx"],
    },
];

// ─── Split-Category Left Navigation ─────────────────────────────────────────────────────────────

/// Split-category filter tabs modeled on Movavi Suite 27's left navigation rail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CreatorHubCategory {
    #[default]
    AllHome,
    Video,
    Photo,
    Audio,
    ScreenCapture,
    Converter,
    Favorites,
    EffectsPlugins,
}

impl CreatorHubCategory {
    pub const ALL: [Self; 8] =
        [Self::AllHome, Self::Video, Self::Photo, Self::Audio, Self::ScreenCapture, Self::Converter, Self::Favorites, Self::EffectsPlugins];

    pub const fn id(self) -> &'static str {
        match self {
            Self::AllHome => "all_home",
            Self::Video => "video",
            Self::Photo => "photo",
            Self::Audio => "audio",
            Self::ScreenCapture => "screen_capture",
            Self::Converter => "converter",
            Self::Favorites => "favorites",
            Self::EffectsPlugins => "effects_plugins",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AllHome => "All / Home",
            Self::Video => "Video",
            Self::Photo => "Photo",
            Self::Audio => "Audio",
            Self::ScreenCapture => "Screen Capture",
            Self::Converter => "Converter",
            Self::Favorites => "Favorites",
            Self::EffectsPlugins => "Effects & Plug-ins",
        }
    }
}

// ─── Task-First Quick Action Cards ──────────────────────────────────────────────────────────────

/// One Task-First Quick Action card launching directly into an ArtCraft app + workflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickActionSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub category: CreatorHubCategory,
    pub target_app_id: &'static str,
    pub workflow_args: &'static [&'static str],
    pub movavi_origin: &'static str,
}

impl QuickActionSpec {
    pub fn by_id(id: &str) -> Option<&'static Self> {
        QUICK_ACTIONS.iter().find(|a| a.id == id)
    }
}

/// Task-first creator workflow cards spanning Video, Converter, Screen Capture, Photo, Audio, and Effects.
pub const QUICK_ACTIONS: [QuickActionSpec; 10] = [
    QuickActionSpec {
        id: "create-video-project",
        title: "Create Video Project",
        subtitle: "Open multi-track timeline editor with titles, transitions, LUTs & keyframes",
        category: CreatorHubCategory::Video,
        target_app_id: "filmcraft",
        workflow_args: &["--workflow", "new-project"],
        movavi_origin: "Movavi Video Editor 27.4",
    },
    QuickActionSpec {
        id: "quick-montage-wizard",
        title: "Quick Montage Wizard",
        subtitle: "Auto-cut clips & photos to music beats with themed transitions",
        category: CreatorHubCategory::Video,
        target_app_id: "filmcraft",
        workflow_args: &["--workflow", "montage-wizard"],
        movavi_origin: "Movavi Slideshow Maker / Video Editor 27.4",
    },
    QuickActionSpec {
        id: "convert-media-superspeed",
        title: "Convert Media (SuperSpeed)",
        subtitle: "Lossless stream-copy remux & batch hardware video/audio transcode",
        category: CreatorHubCategory::Converter,
        target_app_id: "filmcraft",
        workflow_args: &["--workflow", "superspeed-convert"],
        movavi_origin: "Movavi Video Converter 24.6",
    },
    QuickActionSpec {
        id: "record-screen-webcam",
        title: "Record Screen & Webcam",
        subtitle: "Capture desktop region, webcam PiP, system audio & mic in 60 fps",
        category: CreatorHubCategory::ScreenCapture,
        target_app_id: "filmcraft",
        workflow_args: &["--workflow", "screen-webcam-capture"],
        movavi_origin: "Movavi Screen Recorder 24.8.2",
    },
    QuickActionSpec {
        id: "scrolling-screenshot",
        title: "Scrolling Screenshot",
        subtitle: "Stitch tall windows or web pages & annotate with callouts",
        category: CreatorHubCategory::ScreenCapture,
        target_app_id: "photocraft",
        workflow_args: &["--workflow", "scrolling-screenshot"],
        movavi_origin: "Movavi Screen Recorder 24.8.2",
    },
    QuickActionSpec {
        id: "magic-photo-enhance",
        title: "Magic Photo Enhance",
        subtitle: "1-click AI exposure, white-balance, contrast & detail enhancement",
        category: CreatorHubCategory::Photo,
        target_app_id: "photocraft",
        workflow_args: &["--workflow", "magic-enhance"],
        movavi_origin: "Movavi Photo Editor",
    },
    QuickActionSpec {
        id: "restore-old-photo",
        title: "Restore Old Photo",
        subtitle: "Repair creases, scratches & color cast on scanned vintage prints",
        category: CreatorHubCategory::Photo,
        target_app_id: "photocraft",
        workflow_args: &["--workflow", "restore-old-photo"],
        movavi_origin: "Movavi Photo Editor",
    },
    QuickActionSpec {
        id: "remove-audio-noise",
        title: "Remove Audio Noise",
        subtitle: "1-click Wind, Hiss, 50/60 Hz Hum, Room Echo & Speech Clarity DSP",
        category: CreatorHubCategory::Audio,
        target_app_id: "soundcraft",
        workflow_args: &["--workflow", "movavi-denoise"],
        movavi_origin: "Movavi Suite 27 Audio / FiltersSpeex",
    },
    QuickActionSpec {
        id: "voice-changer-beat-sync",
        title: "Voice Changer & Beat Sync",
        subtitle: "Robot/Chipmunk/Radio/Alien voice presets & automatic BPM beat markers",
        category: CreatorHubCategory::Audio,
        target_app_id: "soundcraft",
        workflow_args: &["--workflow", "voice-changer-beats"],
        movavi_origin: "Movavi Video Editor 27.4 Audio",
    },
    QuickActionSpec {
        id: "inspect-mpack-plugins",
        title: "Inspect .mpack & C++ Plug-ins",
        subtitle: "Browse Movavi .mpack effect packs & 17-format Zero-JIT C/C++ plug-ins",
        category: CreatorHubCategory::EffectsPlugins,
        target_app_id: "craft-anything",
        workflow_args: &["--workflow", "inspect-extensions"],
        movavi_origin: "Movavi Effects Store (.mpack)",
    },
];

/// Filter [`QUICK_ACTIONS`] for `category`, honoring `favorite_actions` when `CreatorHubCategory::Favorites` is active.
pub fn filter_quick_actions(category: CreatorHubCategory, favorite_actions: &BTreeSet<String>) -> Vec<&'static QuickActionSpec> {
    QUICK_ACTIONS
        .iter()
        .filter(|act| match category {
            CreatorHubCategory::AllHome => true,
            CreatorHubCategory::Favorites => favorite_actions.contains(act.id),
            other => act.category == other,
        })
        .collect()
}

// ─── `MigrateFavoritesCards` Usage-Based Auto-Favorites Tracker ─────────────────────────────────

/// Number of launches after which `MigrateFavoritesCards` suggests pinning an app or quick action.
pub const AUTO_FAVORITE_THRESHOLD: u32 = 3;

/// Friendly auto-favorite suggestion text modeled on Movavi Suite 27's `MigrateFavoritesCards`.
pub const AUTO_FAVORITE_PROMPT: &str = "You use this often - pin to Favorites?";

/// Persistent launch-count and favorite-star state for Quick Actions and auto-favorite prompts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FavoriteUsageState {
    /// Quick Action `id` -> number of times launched.
    pub action_launches: BTreeMap<String, u32>,
    /// Quick Action `id`s starred by the user into `Favorites`.
    pub favorite_actions: BTreeSet<String>,
    /// Dismissed auto-favorite prompt keys (`"action:<id>"` or `"app:<id>"`).
    pub dismissed_suggestions: BTreeSet<String>,
}

impl FavoriteUsageState {
    /// Increment the launch counter for `action_id` and return the updated launch count.
    pub fn record_action_launch(&mut self, action_id: &str) -> u32 {
        let count = self.action_launches.entry(action_id.to_string()).or_insert(0);
        *count = count.saturating_add(1);
        *count
    }

    /// Launch count recorded for `action_id`.
    pub fn action_launch_count(&self, action_id: &str) -> u32 {
        self.action_launches.get(action_id).copied().unwrap_or(0)
    }

    /// Whether `action_id` is starred in Favorites.
    pub fn is_favorite_action(&self, action_id: &str) -> bool {
        self.favorite_actions.contains(action_id)
    }

    /// Toggle the favorite star on `action_id`, returning `true` when now favorited.
    pub fn toggle_favorite_action(&mut self, action_id: &str) -> bool {
        if self.favorite_actions.remove(action_id) {
            false
        } else {
            self.dismissed_suggestions.remove(&format!("action:{action_id}"));
            self.favorite_actions.insert(action_id.to_string());
            true
        }
    }

    /// Whether `action_id` has reached [`AUTO_FAVORITE_THRESHOLD`] without being starred or dismissed.
    pub fn should_suggest_action(&self, action_id: &str) -> bool {
        self.action_launch_count(action_id) >= AUTO_FAVORITE_THRESHOLD
            && !self.is_favorite_action(action_id)
            && !self.dismissed_suggestions.contains(&format!("action:{action_id}"))
    }

    /// Dismiss the auto-favorite prompt for `action_id`.
    pub fn dismiss_action_suggestion(&mut self, action_id: &str) {
        self.dismissed_suggestions.insert(format!("action:{action_id}"));
    }

    /// Whether an app card with `app_launches` and `is_pinned` should show the auto-favorite banner.
    pub fn should_suggest_app(&self, app_id: &str, app_launches: u32, is_pinned: bool) -> bool {
        app_launches >= AUTO_FAVORITE_THRESHOLD && !is_pinned && !self.dismissed_suggestions.contains(&format!("app:{app_id}"))
    }

    /// Dismiss the auto-favorite prompt for `app_id`.
    pub fn dismiss_app_suggestion(&mut self, app_id: &str) {
        self.dismissed_suggestions.insert(format!("app:{app_id}"));
    }

    /// All Quick Actions currently eligible for the `MigrateFavoritesCards` auto-favorite prompt.
    pub fn pending_action_suggestions(&self) -> Vec<&'static QuickActionSpec> {
        QUICK_ACTIONS.iter().filter(|a| self.should_suggest_action(a.id)).collect()
    }
}

// ─── 17-Format Binary C/C++ Plug-in Registry & Universal File Router ────────────────────────────

/// Specification for one of the 17 binary C/C++ plug-in formats hosted by ArtCraft's Zero-JIT VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BinaryPluginFormatSpec {
    pub extension: &'static str,
    pub format_name: &'static str,
    pub entrypoint_abi: &'static str,
    pub primary_app_id: &'static str,
    pub secondary_app_ids: &'static [&'static str],
}

/// Complete catalog of all 17 binary C/C++ plug-in formats routed across the ArtCraft Suite.
pub const BINARY_PLUGIN_FORMATS: [BinaryPluginFormatSpec; 17] = [
    BinaryPluginFormatSpec {
        extension: ".8bf",
        format_name: "Photoshop Filter Plug-in",
        entrypoint_abi: "PluginMain (FilterRecord)",
        primary_app_id: "photocraft",
        secondary_app_ids: &["lightcraft"],
    },
    BinaryPluginFormatSpec {
        extension: ".8bi",
        format_name: "Photoshop Format / Camera Raw Plug-in",
        entrypoint_abi: "PluginMain (FormatRecord)",
        primary_app_id: "photocraft",
        secondary_app_ids: &["lightcraft"],
    },
    BinaryPluginFormatSpec {
        extension: ".prm",
        format_name: "Premiere Pro Video Filter / Importer",
        entrypoint_abi: "xEffectEntry / xImportEntry",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["effectcraft"],
    },
    BinaryPluginFormatSpec {
        extension: ".aex",
        format_name: "After Effects Effect Plug-in",
        entrypoint_abi: "EffectMain / EntryPointFunc",
        primary_app_id: "effectcraft",
        secondary_app_ids: &["filmcraft"],
    },
    BinaryPluginFormatSpec {
        extension: ".aip",
        format_name: "Illustrator SweetPea / PICA Plug-in",
        entrypoint_abi: "PluginMain (SPBasicSuite)",
        primary_app_id: "vectorcraft",
        secondary_app_ids: &[],
    },
    BinaryPluginFormatSpec {
        extension: ".ofx",
        format_name: "OpenFX Video Effect Plug-in",
        entrypoint_abi: "OfxGetPlugin / OfxGetNumberOfPlugins",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["effectcraft"],
    },
    BinaryPluginFormatSpec {
        extension: ".frei0r",
        format_name: "Frei0r Video Filter Plug-in",
        entrypoint_abi: "f0r_init / f0r_get_plugin_info / f0r_update2",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["effectcraft"],
    },
    BinaryPluginFormatSpec {
        extension: ".vpydll",
        format_name: "VapourSynth Video Processing Plug-in",
        entrypoint_abi: "VapourSynthPluginInit2 / VapourSynthPluginInit",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["effectcraft"],
    },
    BinaryPluginFormatSpec {
        extension: ".clap",
        format_name: "CLAP Audio Plug-in",
        entrypoint_abi: "clap_entry",
        primary_app_id: "soundcraft",
        secondary_app_ids: &[],
    },
    BinaryPluginFormatSpec {
        extension: ".vst3",
        format_name: "Steinberg VST3 Audio Plug-in",
        entrypoint_abi: "GetPluginFactory",
        primary_app_id: "soundcraft",
        secondary_app_ids: &[],
    },
    BinaryPluginFormatSpec {
        extension: ".ladspa",
        format_name: "Linux/Cross-Platform LADSPA Audio Plug-in",
        entrypoint_abi: "ladspa_descriptor",
        primary_app_id: "soundcraft",
        secondary_app_ids: &[],
    },
    BinaryPluginFormatSpec {
        extension: ".amio",
        format_name: "Adobe Audition AMIO Audio Plug-in",
        entrypoint_abi: "AmioEntryPoint",
        primary_app_id: "soundcraft",
        secondary_app_ids: &[],
    },
    BinaryPluginFormatSpec {
        extension: ".apln",
        format_name: "InDesign C++ Architecture Plug-in",
        entrypoint_abi: "GetPlugIn",
        primary_app_id: "designcraft",
        secondary_app_ids: &[],
    },
    BinaryPluginFormatSpec {
        extension: ".api",
        format_name: "Acrobat Host Function Table Plug-in",
        entrypoint_abi: "PlugInMain",
        primary_app_id: "pdfcraft",
        secondary_app_ids: &[],
    },
    BinaryPluginFormatSpec {
        extension: ".arx",
        format_name: "AutoCAD ObjectARX C++ Plug-in",
        entrypoint_abi: "acrxEntryPoint",
        primary_app_id: "cadcraft",
        secondary_app_ids: &[],
    },
    BinaryPluginFormatSpec {
        extension: ".xll",
        format_name: "Excel XLL C/C++ Worksheet UDF Add-in",
        entrypoint_abi: "xlAutoOpen / xlAddInManagerInfo12",
        primary_app_id: "gridcraft",
        secondary_app_ids: &[],
    },
    BinaryPluginFormatSpec {
        extension: ".dll",
        format_name: "Movavi Native Filter / Effect Module (Filters*.dll)",
        entrypoint_abi: "Movavi Core::IFilter / FiltersSpeex",
        primary_app_id: "filmcraft",
        secondary_app_ids: &["soundcraft", "effectcraft"],
    },
];

/// Classification of a file routed by [`route_universal_file`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutedFileKind {
    MovaviProject,
    MovaviEffectPack,
    BinaryCppPlugin,
    ExtensionPackage,
    CreativeProjectOrMedia,
}

impl RoutedFileKind {
    pub const fn badge(self) -> &'static str {
        match self {
            Self::MovaviProject => "MOVAVI PROJECT",
            Self::MovaviEffectPack => "MOVAVI .MPACK",
            Self::BinaryCppPlugin => "C/C++ PLUG-IN",
            Self::ExtensionPackage => "EXTENSION PACK",
            Self::CreativeProjectOrMedia => "CREATIVE FILE",
        }
    }
}

/// Complete routing decision returned by [`route_universal_file`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UniversalFileRoute {
    pub extension: String,
    pub kind: RoutedFileKind,
    pub format_label: &'static str,
    pub primary_app: &'static CraftApp,
    pub secondary_apps: Vec<&'static CraftApp>,
    pub suggested_actions: Vec<&'static QuickActionSpec>,
}

/// Route any creative file path, Movavi `.mepx`/`.mepb`/`.mepj` project, `.mpack` effect pack,
/// media file, or binary C/C++ plug-in (all 17 formats) to its primary & secondary ArtCraft apps
/// plus suggested Quick Actions.
pub fn route_universal_file(path_or_ext: &str) -> Option<UniversalFileRoute> {
    let trimmed = path_or_ext.trim().trim_matches(['"', '\'']);
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    let file_name_lower = path.file_name().and_then(|n| n.to_str()).unwrap_or(trimmed).to_ascii_lowercase();

    // Special filename-aware routing for `.dll` / `.so` Movavi & LADSPA/Frei0r modules
    if let Some(special) = route_special_binary_filename(&file_name_lower) {
        return Some(special);
    }

    let ext_lower = extract_lower_ext(trimmed)?;
    let primary_id = route_file_extension(&ext_lower)?;
    let primary_app = CraftApp::by_id(primary_id)?;
    let secondary_apps: Vec<&'static CraftApp> = route_secondary_file_extensions(&ext_lower).iter().copied().filter_map(CraftApp::by_id).collect();

    let (kind, format_label) = classify_extension(&ext_lower);
    let suggested_actions = suggest_actions_for_extension(&ext_lower, primary_id);

    Some(UniversalFileRoute {
        extension: format!(".{}", ext_lower.to_ascii_uppercase()),
        kind,
        format_label,
        primary_app,
        secondary_apps,
        suggested_actions,
    })
}

fn route_special_binary_filename(file_name_lower: &str) -> Option<UniversalFileRoute> {
    if file_name_lower.ends_with(".dll") {
        let is_audio = file_name_lower.contains("speex")
            || file_name_lower.contains("audio")
            || file_name_lower.contains("ladspa")
            || file_name_lower.contains("sound");
        let (primary_id, secondary_ids, action_ids): (&str, &[&str], &[&str]) = if is_audio {
            ("soundcraft", &["filmcraft"], &["remove-audio-noise", "voice-changer-beat-sync"])
        } else {
            ("filmcraft", &["effectcraft", "soundcraft"], &["create-video-project", "inspect-mpack-plugins"])
        };
        let primary_app = CraftApp::by_id(primary_id)?;
        let secondary_apps = secondary_ids.iter().copied().filter_map(CraftApp::by_id).collect();
        let suggested_actions = action_ids.iter().copied().filter_map(QuickActionSpec::by_id).collect();
        return Some(UniversalFileRoute {
            extension: ".DLL".to_string(),
            kind: RoutedFileKind::BinaryCppPlugin,
            format_label: "Movavi / Native C/C++ Filter DLL",
            primary_app,
            secondary_apps,
            suggested_actions,
        });
    }
    if file_name_lower.ends_with(".so") || file_name_lower.ends_with(".dylib") {
        if file_name_lower.contains("ladspa") {
            return route_universal_file(".ladspa");
        }
        if file_name_lower.contains("frei0r") {
            return route_universal_file(".frei0r");
        }
    }
    None
}

fn extract_lower_ext(trimmed: &str) -> Option<String> {
    let token = match trimmed.rsplit_once('.') {
        Some((_, suffix)) => suffix.trim(),
        None => trimmed.trim(),
    };
    (!token.is_empty()).then(|| token.to_ascii_lowercase())
}

fn classify_extension(ext: &str) -> (RoutedFileKind, &'static str) {
    match ext {
        "mepx" | "mepb" | "mepj" => (RoutedFileKind::MovaviProject, "Movavi Video Editor Project"),
        "mpack" => (RoutedFileKind::MovaviEffectPack, "Movavi Effects Store Package (.mpack)"),
        "zxp" | "ccx" => (RoutedFileKind::ExtensionPackage, "Creative Extension Archive"),
        _ => {
            let dot_ext = match ext {
                "8ba" | "8li" | "8bx" => ".8bf",
                "rpln" | "pln" => ".apln",
                "crx" | "dbx" => ".arx",
                _ => "",
            };
            if let Some(spec) =
                BINARY_PLUGIN_FORMATS.iter().find(|s| s.extension.trim_start_matches('.') == ext || (!dot_ext.is_empty() && s.extension == dot_ext))
            {
                return (RoutedFileKind::BinaryCppPlugin, spec.format_name);
            }
            (RoutedFileKind::CreativeProjectOrMedia, "Creative Project / Media Asset")
        }
    }
}

fn suggest_actions_for_extension(ext: &str, primary_id: &str) -> Vec<&'static QuickActionSpec> {
    let ids: &[&str] = match ext {
        "mepx" | "mepb" | "mepj" => &["create-video-project", "quick-montage-wizard", "convert-media-superspeed"],
        "mpack" | "zxp" | "ccx" => &["inspect-mpack-plugins", "create-video-project"],
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "mxf" | "ts" | "m4v" => {
            &["create-video-project", "convert-media-superspeed", "quick-montage-wizard"]
        }
        "png" | "jpg" | "jpeg" | "webp" | "avif" | "heic" | "tiff" | "tif" | "bmp" | "psd" | "psb" | "pcraft" => {
            &["magic-photo-enhance", "restore-old-photo"]
        }
        "wav" | "flac" | "mp3" | "ogg" | "m4a" | "aac" | "opus" | "wma" | "sesx" | "scraft" => &["remove-audio-noise", "voice-changer-beat-sync"],
        "clap" | "vst3" | "ladspa" | "amio" => &["remove-audio-noise", "inspect-mpack-plugins"],
        "prm" | "aex" | "ofx" | "frei0r" | "vpydll" => &["create-video-project", "inspect-mpack-plugins"],
        _ => match primary_id {
            "filmcraft" | "effectcraft" => &["create-video-project"],
            "photocraft" | "lightcraft" => &["magic-photo-enhance"],
            "soundcraft" => &["remove-audio-noise"],
            _ => &[],
        },
    };
    ids.iter().copied().filter_map(QuickActionSpec::by_id).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn movavi_suite_27_counterpart_matrix_maps_all_9_products_to_valid_catalog_apps() {
        assert_eq!(MOVAVI_SUITE_27_PRODUCTS.len(), 9);
        assert_eq!(MOVAVI_SUITE_27_PALETTE.main_canvas, [0x19, 0x1B, 0x23]);
        assert_eq!(MOVAVI_SUITE_27_PALETTE.card_surface, [0x22, 0x25, 0x32]);
        assert_eq!(MOVAVI_SUITE_27_PALETTE.electric_accent, [0x00, 0x90, 0xFF]);

        for spec in &MOVAVI_SUITE_27_PRODUCTS {
            assert_eq!(MovaviProductSpec::by_id(spec.id), spec);
            assert!(
                spec.primary_app_id == crate::catalog::LAUNCHER_ID || CraftApp::by_id(spec.primary_app_id).is_some(),
                "missing primary {}",
                spec.primary_app_id
            );
            for &sec in spec.secondary_app_ids {
                assert!(CraftApp::by_id(sec).is_some(), "missing secondary {sec}");
            }
            assert!(!spec.parity_notes.is_empty());
            assert!(!spec.supported_extensions.is_empty());
        }
    }

    #[test]
    fn quick_actions_and_migrate_favorites_tracker_trigger_at_three_launches() {
        assert_eq!(CreatorHubCategory::ALL.len(), 8);
        for action in &QUICK_ACTIONS {
            assert!(CraftApp::by_id(action.target_app_id).is_some(), "missing {}", action.target_app_id);
            assert!(!action.workflow_args.is_empty());
        }

        let mut tracker = FavoriteUsageState::default();
        assert_eq!(tracker.record_action_launch("remove-audio-noise"), 1);
        assert!(!tracker.should_suggest_action("remove-audio-noise"));
        assert_eq!(tracker.record_action_launch("remove-audio-noise"), 2);
        assert!(!tracker.should_suggest_action("remove-audio-noise"));
        assert_eq!(tracker.record_action_launch("remove-audio-noise"), 3);
        assert!(tracker.should_suggest_action("remove-audio-noise"));
        assert_eq!(tracker.pending_action_suggestions().len(), 1);

        // Starring clears the suggestion and includes the card under Favorites
        assert!(tracker.toggle_favorite_action("remove-audio-noise"));
        assert!(!tracker.should_suggest_action("remove-audio-noise"));
        let favs = filter_quick_actions(CreatorHubCategory::Favorites, &tracker.favorite_actions);
        assert_eq!(favs.len(), 1);
        assert_eq!(favs[0].id, "remove-audio-noise");

        // App suggestion threshold & dismissal
        assert!(!tracker.should_suggest_app("filmcraft", 2, false));
        assert!(tracker.should_suggest_app("filmcraft", 3, false));
        assert!(!tracker.should_suggest_app("filmcraft", 5, true));
        tracker.dismiss_app_suggestion("filmcraft");
        assert!(!tracker.should_suggest_app("filmcraft", 5, false));
    }

    #[test]
    fn universal_router_handles_movavi_projects_mpack_media_and_all_17_binary_plugin_formats() {
        assert_eq!(BINARY_PLUGIN_FORMATS.len(), 17);
        for fmt_spec in &BINARY_PLUGIN_FORMATS {
            let sample = if fmt_spec.extension == ".dll" { "FiltersDenoise.dll".to_string() } else { format!("SamplePlugin{}", fmt_spec.extension) };
            let route = route_universal_file(&sample).unwrap_or_else(|| panic!("unrouted {sample}"));
            assert_eq!(route.kind, RoutedFileKind::BinaryCppPlugin, "{sample}");
            assert_eq!(route.primary_app.id, fmt_spec.primary_app_id, "{sample}");
        }

        let speex = route_universal_file(r"C:\Program Files\Movavi\FiltersSpeex.dll").unwrap();
        assert_eq!(speex.primary_app.id, "soundcraft");
        assert_eq!(speex.kind, RoutedFileKind::BinaryCppPlugin);

        for proj_ext in ["vacation.mepx", "intro.mepb", "legacy.mepj"] {
            let r = route_universal_file(proj_ext).unwrap();
            assert_eq!(r.kind, RoutedFileKind::MovaviProject);
            assert_eq!(r.primary_app.id, "filmcraft");
            assert!(r.secondary_apps.iter().any(|a| a.id == "effectcraft"));
            assert!(!r.suggested_actions.is_empty());
        }

        let mpack = route_universal_file("cyberpunk_titles.mpack").unwrap();
        assert_eq!(mpack.kind, RoutedFileKind::MovaviEffectPack);
        assert_eq!(mpack.primary_app.id, "filmcraft");
        assert!(mpack.secondary_apps.iter().any(|a| a.id == "craft-anything"));
        assert!(mpack.secondary_apps.iter().any(|a| a.id == "photocraft"));
        assert!(mpack.secondary_apps.iter().any(|a| a.id == "soundcraft"));
    }
}
