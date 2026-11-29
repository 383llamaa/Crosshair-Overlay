//! Crosshair overlay. The settings window is a normal eframe/egui window; the
//! crosshair itself is a separate native Win32 layered window (see overlay.rs).
//! Nothing is hooked, injected or read from other processes.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod auto;
mod procs;
mod config;
mod hotkey;
mod overlay;
mod presets;
mod ui;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Crosshair Overlay - Settings")
            .with_inner_size([800.0, 720.0])
            .with_min_inner_size([620.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Crosshair Overlay - Settings",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
