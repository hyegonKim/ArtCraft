//! Entry point for opening separately installed Craft Suite desktop tools.

use std::path::PathBuf;

use egui::Ui;

use crate::pages::common::{AppRequest, Env};
use crate::pages::express_studio::ExpressStudioState;
use crate::pages::suite_registry::{self, SUITE_APPS};
use crate::theme;
use crate::ui::widgets;

struct MovaviWorkflow {
  title: &'static str,
  app_id: &'static str,
  app_label: &'static str,
  subtitle: &'static str,
  args: &'static [&'static str],
}

const MOVAVI_SUITE_WORKFLOWS: [MovaviWorkflow; 10] = [
  MovaviWorkflow { title: "Movavi Video Editor 26 & Effects Store", app_id: "filmcraft", app_label: "FilmCraft", subtitle: "Timeline NLE, AI Background/Motion Tracking, .mpack Bazaar & W^X C++ Plug-ins", args: &["--workflow", "video-editor"] },
  MovaviWorkflow { title: "Movavi SuperSpeed Video Converter", app_id: "filmcraft", app_label: "FilmCraft", subtitle: "Zero-reencode remux, batch transcode, subtitle & audio stream extractor", args: &["--workflow", "video-converter"] },
  MovaviWorkflow { title: "Movavi Screen Recorder & Gecata 6", app_id: "filmcraft", app_label: "FilmCraft", subtitle: "Scheduled capture, webcam/keystroke HUD overlay & game highlight recorder", args: &["--workflow", "screen-recorder"] },
  MovaviWorkflow { title: "Movavi Photo Editor 24 & AI Retouch", app_id: "photocraft", app_label: "PhotoCraft", subtitle: "Magic Enhance, AI Sky Replacement, Old Photo Restore, Frames & Batch Studio", args: &["--workflow", "photo-editor"] },
  MovaviWorkflow { title: "Movavi Photo Manager & Duplicate Finder", app_id: "lightcraft", app_label: "LightCraft", subtitle: "dHash visual duplicate cleanup, smart date/GPS albums & RAW LUT Bazaar", args: &["--workflow", "photo-manager"] },
  MovaviWorkflow { title: "Movavi Audio Suite & W^X DSP Plug-ins", app_id: "soundcraft", app_label: "SoundCraft", subtitle: "AI Speech Denoise, Room Reverb Removal, Auto-Ducking & C++ DSP Plug-ins", args: &["--workflow", "audio-converter"] },
  MovaviWorkflow { title: "Movavi Effects Store & .mpack Bazaar", app_id: "effectcraft", app_label: "EffectCraft", subtitle: "Offline .mpack 3D LUTs, Glslang shaders, motion titles & W^X EffectsOgl", args: &["--workflow", "effects-store"] },
  MovaviWorkflow { title: "Movavi Slideshow Maker Wizard", app_id: "deckcraft", app_label: "DeckCraft", subtitle: "3-step beat-synced photo/video montage, Ken Burns & animated themes", args: &["--workflow", "slideshow-maker"] },
  MovaviWorkflow { title: "Movavi PDFChef Studio", app_id: "pdfcraft", app_label: "PdfCraft", subtitle: "Merge, split, rotate, extract pages, image->PDF & cryptographic signing", args: &["--workflow", "pdfchef-edit"] },
  MovaviWorkflow { title: "Movavi PDFChef -> Word Reflow", app_id: "wordcraft", app_label: "WordCraft", subtitle: "Convert PDF documents into editable WordCraft layouts & export PDF/A", args: &["--workflow", "pdfchef-word"] },
];

pub fn ui(ui: &mut Ui, env: &mut Env<'_>, express: &mut ExpressStudioState) {
  let current_exe = match std::env::current_exe() {
    Ok(path) => path,
    Err(err) => {
      ui.label(format!("Couldn't locate Craft Suite apps: {err}"));
      return;
    },
  };
  let override_dir = std::env::var_os("ARTCRAFT_SUITE_BIN_DIR").map(PathBuf::from);
  egui::ScrollArea::vertical().id_salt("craft_suite_apps").show(ui, |ui| {
    ui.add_space(20.0);
    ui.label(widgets::heading("Craft Suite", 28.0));
    ui.label("Open creative tools in a separate window, launch Movavi Suite 27 workflows, or hand off Brand Kit & Social presets.");
    ui.add_space(12.0);
    egui::Frame::new().fill(theme::CONTROLS).inner_margin(egui::Margin::same(12)).corner_radius(theme::RADIUS).show(ui, |ui| {
      ui.set_min_width(ui.available_width());
      ui.horizontal_wrapped(|ui| {
        ui.strong("Movavi Suite 27 · Photo, Bazaar & W^X Touch Studio");
        if ui.button("Open Native Movavi & Touch Studio").clicked() {
          env.requests.push(AppRequest::OpenMovaviStudio);
        }
      });
      ui.small("Pad (>=600pt) runs with 100% desktop layout parity + 44pt targets; Mobile (<600pt) uses compact touch sheets + 2-finger Undo / 3-finger Redo.");
    });
    ui.add_space(12.0);
    express.ui(ui, env);
    ui.add_space(16.0);
    widgets::section_label(ui, "Movavi Suite 27 Quick Workflows", theme::ACCENT_INK);
    for wf in MOVAVI_SUITE_WORKFLOWS {
      let available = suite_registry::resolve_binary(wf.app_id, override_dir.as_deref(), &current_exe);
      egui::Frame::new().fill(theme::CONTROLS).inner_margin(egui::Margin::same(12)).corner_radius(theme::RADIUS).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
          ui.vertical(|ui| {
            ui.strong(format!("{} ({})", wf.title, wf.app_label));
            ui.label(egui::RichText::new(wf.subtitle).color(theme::MUTED));
          });
          ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let response = ui.add_enabled(available.is_ok(), egui::Button::new("Launch Workflow"));
            if response.clicked() {
              match suite_registry::launch_with_args(wf.app_id, wf.args, override_dir.as_deref(), &current_exe) {
                Ok(()) => env.toasts.success(format!("Starting {} · {}", wf.app_label, wf.title)),
                Err(err) => env.toasts.error(err),
              }
            }
            if let Err(reason) = available {
              response.on_hover_text(&reason);
              ui.label(egui::RichText::new("Unavailable").color(theme::MUTED)).on_hover_text(reason);
            }
          });
        });
      });
      ui.add_space(6.0);
    }
    ui.add_space(12.0);
    widgets::section_label(ui, "All Craft Suite Applications", theme::ACCENT_INK);
    for app in SUITE_APPS {
      let available = suite_registry::resolve_binary(app.id, override_dir.as_deref(), &current_exe);
      egui::Frame::new().fill(theme::CONTROLS).inner_margin(egui::Margin::same(12)).corner_radius(theme::RADIUS).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
          ui.vertical(|ui| {
            ui.strong(app.name);
            ui.label(egui::RichText::new(app.domain).color(theme::MUTED));
          });
          ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let response = ui.add_enabled(available.is_ok(), egui::Button::new("Open"));
            if response.clicked() {
              match suite_registry::launch(app.id, override_dir.as_deref(), &current_exe) {
                Ok(()) => env.toasts.success(format!("Starting {}", app.name)),
                Err(err) => env.toasts.error(err),
              }
            }
            if let Err(reason) = available {
              response.on_hover_text(&reason);
              ui.label(egui::RichText::new("Unavailable").color(theme::MUTED)).on_hover_text(reason);
            }
          });
        });
      });
      ui.add_space(6.0);
    }
  });
}
