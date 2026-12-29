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
    /// Start as the Drop Pad (a small always-on-top drop target) and show the
    /// Pad button that shrinks the window to it.
    pub drop_pad: bool,
    /// The pad's last position in points, saved on exit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pad_pos: Option<[f32; 2]>,
    /// Per-device corrections for when the detected values are wrong.
    pub overrides: Vec<DeviceOverride>,
}

pub const DEFAULT_WINDOW: [f32; 2] = [950.0, 1140.0];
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
            drop_pad: false,
            pad_pos: None,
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
        assert!(!s.drop_pad);
        assert_eq!(s.pad_pos, None);
    }

    #[test]
    fn pad_pos_round_trips() {
        let mut s = Settings::default();
        let text = toml::to_string_pretty(&s).unwrap();
        assert!(!text.contains("pad_pos"));
        s.pad_pos = Some([-1200.0, 40.5]);
        let back: Settings = toml::from_str(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back.pad_pos, Some([-1200.0, 40.5]));
    }
}
