//! Settings persistence: JSON file in the platform config directory.
//!
//! - Windows: `%APPDATA%\catcursor\settings.json`
//! - Linux:   `$XDG_CONFIG_HOME/catcursor/settings.json` (or `~/.config/catcursor/`)

use std::path::PathBuf;

use catcore::settings::AppSettings;

pub fn config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("catcursor")
    }
    #[cfg(target_os = "linux")]
    {
        std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                std::env::var("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| PathBuf::from("."))
                    .join(".config")
            })
            .join("catcursor")
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        PathBuf::from(".")
    }
}

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

/// Loads settings from disk, falling back to defaults on any error.
pub fn load() -> AppSettings {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| AppSettings::from_json(&s))
        .unwrap_or_default()
}

/// Saves settings to disk (creates the config directory if needed).
pub fn save(settings: &AppSettings) -> std::io::Result<()> {
    std::fs::create_dir_all(config_dir())?;
    std::fs::write(settings_path(), settings.to_json())
}
