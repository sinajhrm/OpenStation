//! The recently opened files (File ▸ Open recent): controller backups,
//! stations and parts, newest first, kept between runs.
//!
//! The list is a plain text file, one absolute path per line, in the
//! user's settings folder ([`default_store`]). Nothing else is stored. A
//! missing or unreadable file is an empty list, and a failed save leaves
//! the list in memory: the menu must never stop the app.
//!
//! The list belongs to [`crate::hook::AppAutomation::recent`], so the
//! File menu, the engine's `recent.*` commands and `open` / `save` /
//! `import` share it. Only the window, run normally, keeps it in the
//! user's file; everywhere else (scripts, the local API, MCP headless,
//! tests, trial copies) it is in memory.

use std::path::{Path, PathBuf};

/// How many files the menu keeps.
pub const MAX: usize = 10;

/// The recent-files list and where it is kept (`None`: memory only).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentFiles {
    paths: Vec<PathBuf>,
    store: Option<PathBuf>,
}

/// The settings file of the list: `%APPDATA%\OpenStation\recent.txt` on
/// Windows, `~/Library/Application Support/OpenStation/recent.txt` on
/// macOS, `$XDG_CONFIG_HOME/openstation/recent.txt` (else
/// `~/.config/openstation/recent.txt`) elsewhere. `None` when the
/// environment names no such folder.
#[must_use]
pub fn default_store() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let dir = if cfg!(windows) {
        var("APPDATA")?.join("OpenStation")
    } else if cfg!(target_os = "macos") {
        var("HOME")?
            .join("Library")
            .join("Application Support")
            .join("OpenStation")
    } else {
        var("XDG_CONFIG_HOME")
            .or_else(|| var("HOME").map(|h| h.join(".config")))?
            .join("openstation")
    };
    Some(dir.join("recent.txt"))
}

/// Two paths name the same file for the list (letter case ignored on
/// Windows, where the file system ignores it).
fn same(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

impl RecentFiles {
    /// A list kept in memory only (verification runs, tests).
    #[must_use]
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The list stored at `store` (an empty one if the file is missing or
    /// unreadable); later changes are saved there.
    #[must_use]
    pub fn load(store: PathBuf) -> Self {
        let mut paths: Vec<PathBuf> = Vec::new();
        // A byte that is not UTF-8 spoils only its own line (that line
        // cannot name the file it meant), and reading stops at the
        // [`MAX`]th path: a damaged or huge file neither empties the list
        // nor takes minutes (both found by the malformed-input harness;
        // docs/decisions.md, package REL-a3b).
        if let Ok(bytes) = std::fs::read(&store) {
            let text = String::from_utf8_lossy(&bytes);
            for line in text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.contains('\u{fffd}'))
            {
                if paths.len() == MAX {
                    break;
                }
                let p = PathBuf::from(line);
                if p.is_absolute() && !paths.iter().any(|q| same(q, &p)) {
                    paths.push(p);
                }
            }
        }
        Self {
            paths,
            store: Some(store),
        }
    }

    /// Newest first.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// The file the list is kept in (`None`: in memory only).
    #[must_use]
    pub fn store(&self) -> Option<&Path> {
        self.store.as_deref()
    }

    /// Put `path` first (made absolute; an older entry for it moves up).
    ///
    /// # Errors
    /// Why the list could not be saved; it is updated in memory anyway.
    pub fn add(&mut self, path: &Path) -> Result<(), String> {
        let Ok(p) = std::path::absolute(path) else {
            return Ok(());
        };
        // A path the one-per-line file cannot hold is not listed.
        if p.to_str().is_none_or(|s| s.contains(['\n', '\r'])) {
            return Ok(());
        }
        self.paths.retain(|q| !same(q, &p));
        self.paths.insert(0, p);
        self.paths.truncate(MAX);
        self.save()
    }

    /// Take `path` off the list (it no longer opens).
    ///
    /// # Errors
    /// Why the list could not be saved.
    pub fn remove(&mut self, path: &Path) -> Result<(), String> {
        self.paths.retain(|q| !same(q, path));
        self.save()
    }

    /// Empty the list.
    ///
    /// # Errors
    /// Why the list could not be saved.
    pub fn clear(&mut self) -> Result<(), String> {
        self.paths.clear();
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        let mut text = String::new();
        for p in &self.paths {
            if let Some(s) = p.to_str() {
                text.push_str(s);
                text.push('\n');
            }
        }
        if let Some(dir) = store.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        // Write beside it, then replace: a crash never leaves half a list.
        let tmp = store.with_extension("txt.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, store).map_err(|e| format!("{}: {e}", store.display()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openstation-recent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn newest_first_without_duplicates_capped_and_kept_between_runs() {
        let dir = scratch("keep");
        let store = dir.join("settings").join("recent.txt");
        let mut list = RecentFiles::load(store.clone());
        assert!(list.paths().is_empty());
        assert_eq!(list.store(), Some(store.as_path()));
        assert_eq!(RecentFiles::in_memory().store(), None);
        let file = |i: usize| dir.join(format!("part{i}.step"));
        for i in 0..12 {
            list.add(&file(i)).unwrap();
        }
        list.add(&file(5)).unwrap();
        assert_eq!(list.paths().len(), MAX);
        assert_eq!(list.paths()[0], file(5));
        assert_eq!(list.paths()[1], file(11));
        assert!(!list.paths().contains(&file(0)), "the oldest fell off");
        assert_eq!(list.paths().iter().filter(|p| **p == file(5)).count(), 1);

        // A new run reads the same list.
        let again = RecentFiles::load(store.clone());
        assert_eq!(again.paths(), list.paths());

        list.remove(&file(5)).unwrap();
        assert_eq!(RecentFiles::load(store.clone()).paths()[0], file(11));
        list.clear().unwrap();
        assert!(RecentFiles::load(store).paths().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_paths_become_absolute_and_junk_lines_are_ignored() {
        let dir = scratch("junk");
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("recent.txt");
        let abs = dir.join("cell.tar");
        std::fs::write(
            &store,
            format!(
                "\n  relative/part.stl\n{}\n{}\n",
                abs.display(),
                abs.display()
            ),
        )
        .unwrap();
        let mut list = RecentFiles::load(store);
        assert_eq!(list.paths(), [abs]);
        list.add(Path::new("station.ostation")).unwrap();
        assert!(list.paths()[0].is_absolute());
        assert!(list.paths()[0].ends_with("station.ostation"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unwritable_store_keeps_the_list_in_memory() {
        let dir = scratch("blocked");
        std::fs::create_dir_all(&dir).unwrap();
        // The store's folder is a file: saving fails, nothing panics.
        let blocker = dir.join("settings");
        std::fs::write(&blocker, "not a folder").unwrap();
        let mut list = RecentFiles::load(blocker.join("recent.txt"));
        assert!(list.add(&dir.join("a.sat")).is_err());
        assert_eq!(list.paths().len(), 1);
        let mut memory = RecentFiles::in_memory();
        memory.add(&dir.join("b.sat")).unwrap();
        assert_eq!(memory.paths().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_default_store_is_a_recent_txt_in_a_settings_folder() {
        if let Some(p) = default_store() {
            assert!(p.is_absolute() || p.components().count() > 1);
            assert_eq!(p.file_name().unwrap(), "recent.txt");
        }
    }
}
