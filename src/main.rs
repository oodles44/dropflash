// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
mod instance;
mod parse;
mod proglog;
mod settings;
mod theme;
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
    // A file that will only be loaded needs the full window, not the pad.
    let loads_only = file.is_some() && !(auto || saved.flash_on_launch);
    let start_pad = saved.drop_pad && !loads_only;

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("dropflash")
        .with_drag_and_drop(true)
        // The same image build.rs embeds in the exe, so they always match.
        .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default());
    viewport = if start_pad {
        // Placed on the first frame, once the screen's scale is known.
        viewport
            .with_inner_size(settings::PAD_SIZE)
            .with_min_inner_size(settings::PAD_SIZE)
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top()
    } else {
        viewport
            .with_inner_size(saved.window_size())
            .with_maximized(saved.window_maximized)
            .with_min_inner_size(settings::MIN_WINDOW)
    };
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "dropflash",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, file, auto, start_pad, listener)))),
    )
}
