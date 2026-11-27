//! Platform locations for settings, the queue and default download folders.

use std::path::PathBuf;

pub const APP_NAME: &str = "NZBsweeper";

/// Where settings and the queue live:
/// macOS `~/Library/Application Support/NZBsweeper`, Linux `~/.local/share/NZBsweeper`,
/// Windows `%APPDATA%\NZBsweeper`. `NZBSWEEPER_SUPPORT_DIR` overrides it (tests, portable setups).
pub fn support_directory() -> PathBuf {
    if let Some(dir) = std::env::var_os("NZBSWEEPER_SUPPORT_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    directories::BaseDirs::new()
        .map(|d| d.data_dir().join(APP_NAME))
        .unwrap_or_else(|| PathBuf::from(".").join(APP_NAME))
}

/// `~/Downloads/<name>`, falling back to the home folder.
pub fn default_folder(name: &str) -> PathBuf {
    let base = directories::UserDirs::new()
        .and_then(|d| d.download_dir().map(PathBuf::from).or_else(|| Some(d.home_dir().join("Downloads"))))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(name)
}
