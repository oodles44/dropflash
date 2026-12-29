// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
mod instance;
mod parse;
mod proglog;
mod settings;
mod theme;
mod tray;
mod update;
#[cfg(windows)]
mod win;

use std::path::PathBuf;

fn main() -> eframe::Result {
    // Usage: dropflash.exe [--auto] [firmware.hex]
    // Dropping a file on the exe icon passes it as the first argument.
    let mut file = None;
    let mut auto = false;
    for a in std::env::args_os().skip(1) {
        match a.to_str() {
            Some("--auto") => auto = true,
            _ => file = file.or(Some(PathBuf::from(a))),
        }
    }

    // If dropflash is already open, hand it the file and stop here.
    let request = instance::Request { file: file.clone(), auto };
    let listener = match instance::claim() {
        instance::Role::Running if instance::forward(&request) => return Ok(()),
        instance::Role::First(l) => Some(l),
        _ => None,
    };

    let saved = settings::Settings::load();
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title(app::title_base())
        .with_drag_and_drop(true)
        // The same image build.rs embeds in the exe, so they always match.
        .with_icon(app::icon())
        .with_inner_size(saved.window_size())
        .with_maximized(saved.window_maximized)
        .with_min_inner_size(settings::MIN_WINDOW);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "dropflash",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, file, auto, listener)))),
    )
}
