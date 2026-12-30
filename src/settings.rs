//! Settings persisted to `%APPDATA%\dropflash\settings.toml`.

use crate::cli::{ConnectMode, Port, ResetMode};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// Empty = auto-detect.
    pub cli_path: String,
    pub port: Port,
    pub mode: ConnectMode,
    pub reset: ResetMode,
    pub freq_khz: u32,
    pub last_serial: String,
    pub last_file: String,
    pub bin_address: String,
    pub mass_erase: bool,
    pub verify: bool,
    pub reset_after: bool,
    /// A file dropped on the exe icon (passed as argv[1]) flashes right away.
    pub flash_on_launch: bool,
    /// A file dropped on the open window flashes right away.
    pub flash_on_drop: bool,
    pub read_dir: String,
    /// Write one CSV row per flash attempt (LOG_FORMAT.md).
    pub log_enabled: bool,
    /// Folder for the programming log. Empty = next to the exe (see `log_folder`).
    pub log_dir: String,
    /// Optional fields copied into each log row. The board serial is not
    /// saved: it changes with every board.
    pub log_board: String,
    pub log_mcu: String,
    pub log_operator: String,
    pub log_notes: String,
    /// Written to the `hw_setup` column, e.g. `probes` or `fixture`.
    pub log_hw_setup: String,
    /// Window size in points (logical pixels), saved on exit.
    pub window_size: [f32; 2],
    pub window_maximized: bool,
    /// Clicking the tray icon (or dragging a file onto it) shows the Drop Pad,
    /// a small always-on-top drop target. Off: it opens the main window.
    pub drop_pad: bool,
    /// Closing the main window keeps dropflash running in the tray.
    pub close_to_tray: bool,
    /// Look for a newer release on GitHub at startup and once a day.
    pub check_updates: bool,
    /// While the window or the Drop Pad is showing and nothing runs: list the
    /// ST-LINKs every 2 s and read their targets every 10 s.
    pub live_status: bool,
    /// Firmware files flashed or loaded lately, newest first.
    pub recent_files: Vec<String>,
    /// Height of the tab content above the log (dragged by the divider),
    /// and of the Settings tab above About.
    pub split: f32,
    pub settings_split: f32,
    /// Per-device corrections for when the detected values are wrong.
    pub overrides: Vec<DeviceOverride>,
}

pub const DEFAULT_WINDOW: [f32; 2] = [950.0, 1140.0];
/// How many recent firmware files the Flash tab remembers.
pub const MAX_RECENT: usize = 10;
pub const MIN_WINDOW: [f32; 2] = [560.0, 520.0];
/// The Drop Pad's size in points.
pub const PAD_SIZE: [f32; 2] = [300.0, 150.0];

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct DeviceOverride {
    /// e.g. "0x410"
    pub device_id: String,
    /// e.g. "128K" or "0x20000"
    pub flash_size: String,
    /// e.g. "0x08000000"
    pub flash_base: String,
    /// Address of the 96-bit unique ID, for parts the built-in table lacks,
    /// e.g. "0x1FFF7590".
    pub uid_addr: String,
    pub note: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cli_path: String::new(),
            port: Port::Swd,
            mode: ConnectMode::Normal,
            reset: ResetMode::Software,
            freq_khz: 0,
            last_serial: String::new(),
            last_file: String::new(),
            bin_address: "0x08000000".into(),
            mass_erase: true,
            verify: true,
            reset_after: true,
            flash_on_launch: true,
            flash_on_drop: false,
            read_dir: String::new(),
            log_enabled: true,
            log_dir: String::new(),
            log_board: String::new(),
            log_mcu: String::new(),
            log_operator: String::new(),
            log_notes: String::new(),
            log_hw_setup: "probes".into(),
            window_size: DEFAULT_WINDOW,
            window_maximized: false,
            drop_pad: true,
            close_to_tray: true,
            check_updates: true,
            live_status: false,
            recent_files: Vec::new(),
            split: 300.0,
            settings_split: 560.0,
            overrides: Vec::new(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("dropflash")
}

pub fn path() -> PathBuf {
    config_dir().join("settings.toml")
}

impl Settings {
    pub fn load() -> Self {
        // Before the rename the folder was `stflash`: read that until the
        // first save writes the new one.
        std::fs::read_to_string(path())
            .or_else(|_| std::fs::read_to_string(config_dir().with_file_name("stflash").join("settings.toml")))
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// The saved window size, kept within sane bounds (a hand-edited or
    /// corrupt value falls back to the default).
    pub fn window_size(&self) -> [f32; 2] {
        let [w, h] = self.window_size;
        if !(w.is_finite() && h.is_finite()) || w > 10_000.0 || h > 10_000.0 {
            return DEFAULT_WINDOW;
        }
        [w.max(MIN_WINDOW[0]), h.max(MIN_WINDOW[1])]
    }

    /// The programming log's folder: the setting, else the folder holding the
    /// exe if it can be written to (not so under Program Files), else
    /// `Documents\dropflash logs`, else the settings folder.
    pub fn log_folder(&self) -> PathBuf {
        if !self.log_dir.trim().is_empty() {
            return PathBuf::from(self.log_dir.trim());
        }
        if let Some(dir) = exe_dir_writable() {
            return dir.clone();
        }
        std::env::var_os("USERPROFILE")
            .map(|h| PathBuf::from(h).join("Documents"))
            .filter(|d| d.is_dir())
            .map(|d| d.join("dropflash logs"))
            .unwrap_or_else(|| config_dir().join("logs"))
    }

}

/// The exe's folder, if a file can be created there. Checked once per run by
/// creating and deleting a probe file.
fn exe_dir_writable() -> Option<&'static PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let probe = dir.join(format!(".dropflash-write-test-{}", std::process::id()));
        std::fs::File::create(&probe).ok()?;
        let _ = std::fs::remove_file(&probe);
        Some(dir)
    })
    .as_ref()
}

impl Settings {
    /// Put `path` at the top of the recent files (once; Windows paths
    /// compare without case), keeping the newest `MAX_RECENT`.
    pub fn add_recent(&mut self, path: &str) {
        let path = path.trim().trim_matches('"');
        if path.is_empty() {
            return;
        }
        self.recent_files.retain(|p| !p.eq_ignore_ascii_case(path));
        self.recent_files.insert(0, path.to_string());
        self.recent_files.truncate(MAX_RECENT);
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(config_dir());
        if let Ok(s) = toml::to_string_pretty(self) {
            let _ = std::fs::write(path(), s);
        }
    }

    pub fn override_for(&self, device_id: u32) -> Option<&DeviceOverride> {
        self.overrides
            .iter()
            .find(|o| crate::parse::parse_hex(&o.device_id) == Some(device_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_size_bounds() {
        let mut s = Settings::default();
        assert_eq!(s.window_size(), DEFAULT_WINDOW);
        s.window_size = [100.0, 100.0];
        assert_eq!(s.window_size(), MIN_WINDOW);
        s.window_size = [f32::NAN, 800.0];
        assert_eq!(s.window_size(), DEFAULT_WINDOW);
    }

    #[test]
    fn old_file_without_window_fields_loads() {
        let s: Settings = toml::from_str("verify = false\n").unwrap();
        assert!(!s.verify);
        assert_eq!(s.window_size, DEFAULT_WINDOW);
        assert!(s.drop_pad && s.close_to_tray && s.check_updates);
    }

    #[test]
    fn recent_files_newest_first_without_repeats() {
        let mut s = Settings::default();
        for i in 0..MAX_RECENT + 3 {
            s.add_recent(&format!("C:\\fw\\{i}.hex"));
        }
        assert_eq!(s.recent_files.len(), MAX_RECENT);
        s.add_recent("\"c:\\FW\\5.hex\"");
        assert_eq!(s.recent_files[0], "c:\\FW\\5.hex");
        assert_eq!(s.recent_files.iter().filter(|p| p.eq_ignore_ascii_case("C:\\fw\\5.hex")).count(), 1);
        // Saved and loaded back with the overrides table after it.
        s.overrides.push(DeviceOverride::default());
        let back: Settings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.recent_files, s.recent_files);
    }

    #[test]
    fn retired_pad_pos_still_loads() {
        // 0.2 development builds saved pad_pos; it is ignored now.
        let s: Settings = toml::from_str("drop_pad = false\npad_pos = [-590.0, 852.0]\n").unwrap();
        assert!(!s.drop_pad);
    }
}
