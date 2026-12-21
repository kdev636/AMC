//! Preferences that survive between runs, kept as `key=value` lines next to the recent list.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Dark theme (the default) or light.
    pub dark: bool,
    /// Whether drives over 128 GB start visible in the drive list.
    pub show_large_drives: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { dark: true, show_large_drives: false }
    }
}

/// `$XDG_CONFIG_HOME/isoflash/settings.txt`, beside the recent list.
pub fn default_path() -> Option<PathBuf> {
    crate::recent::default_path().and_then(|p| p.parent().map(|dir| dir.join("settings.txt")))
}

/// Reads the settings text. Unknown keys and bad values are ignored, so an old or damaged file still loads.
pub fn parse(text: &str) -> Settings {
    let mut settings = Settings::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let on = match value.trim() {
            "true" => true,
            "false" => false,
            _ => continue,
        };
        match key.trim() {
            "dark" => settings.dark = on,
            "show_large_drives" => settings.show_large_drives = on,
            _ => {}
        }
    }
    settings
}

pub fn render(settings: &Settings) -> String {
    format!("dark={}\nshow_large_drives={}\n", settings.dark, settings.show_large_drives)
}

/// Missing or unreadable files give the defaults.
pub fn load(file: &Path) -> Settings {
    fs::read_to_string(file).map(|text| parse(&text)).unwrap_or_default()
}

pub fn save(file: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(file, render(settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_ignores_junk() {
        let s = Settings { dark: false, show_large_drives: true };
        assert_eq!(parse(&render(&s)), s);
        assert_eq!(
            parse("garbage\ndark=maybe\nunknown=true\nshow_large_drives=true\n"),
            Settings { dark: true, show_large_drives: true }
        );
    }

    #[test]
    fn missing_file_gives_defaults() {
        assert_eq!(load(Path::new("/nonexistent/isoflash/settings.txt")), Settings::default());
    }
}
