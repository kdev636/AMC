//! Remembers recently used images between runs, in a plain text file (one path per line).

use std::fs;
use std::path::{Path, PathBuf};

/// How many recent images are kept.
pub const MAX_RECENT: usize = 5;

/// Where the list is stored: `$XDG_CONFIG_HOME/isoflash/recent.txt` or `~/.config/isoflash/recent.txt`.
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("isoflash").join("recent.txt"))
}

/// Reads the list. Missing or unreadable files give an empty list; entries that no longer exist are dropped.
pub fn load(file: &Path) -> Vec<PathBuf> {
    fs::read_to_string(file)
        .map(|text| {
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_file())
                .take(MAX_RECENT)
                .collect()
        })
        .unwrap_or_default()
}

/// Puts `path` at the top of the list, removing any older copy, and writes the file.
pub fn remember(file: &Path, path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut list = load(file);
    list.retain(|p| p != path);
    list.insert(0, path.to_path_buf());
    list.truncate(MAX_RECENT);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let text: String = list.iter().map(|p| format!("{}\n", p.display())).collect();
    fs::write(file, text)?;
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_most_recent_first_without_duplicates() {
        let dir = std::env::temp_dir().join(format!("isoflash-recent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("recent.txt");
        let a = dir.join("a.iso");
        let b = dir.join("b.iso");
        fs::write(&a, vec![0u8; 2_000_000]).unwrap();
        fs::write(&b, vec![0u8; 2_000_000]).unwrap();

        remember(&file, &a).unwrap();
        let list = remember(&file, &b).unwrap();
        assert_eq!(list, vec![b.clone(), a.clone()]);
        let list = remember(&file, &a).unwrap();
        assert_eq!(list, vec![a.clone(), b.clone()]);

        fs::remove_file(&b).unwrap();
        assert_eq!(load(&file), vec![a.clone()], "missing files are dropped");
        fs::remove_dir_all(&dir).unwrap();
    }
}
