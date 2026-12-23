//! Autosave and recovery: while a station has unsaved work, a copy of it
//! is written now and then into a folder next to the settings; saving it
//! (or leaving without saving, on purpose) removes the copy. A copy left
//! behind by an OpenStation that did not end normally is offered back at
//! the next start.
//!
//! Each running OpenStation writes its own copy (`<id>.ostation`) and
//! holds `<id>.lock` open for as long as it runs. On Windows the lock is
//! opened without sharing, so a second OpenStation can tell a running
//! one's copy (the lock cannot be opened) from one left behind (it can).
//! Elsewhere a copy counts as left behind once it is an hour old
//! **[UNVERIFIED]** (no Linux or macOS machine here).

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How often unsaved work is copied.
pub const INTERVAL: Duration = Duration::from_secs(120);

/// Without lock detection: a copy this old belongs to no running app.
#[cfg(not(windows))]
const STALE_AFTER: Duration = Duration::from_secs(3600);

/// The folder copies go to: `autosave` next to the settings file.
#[must_use]
pub fn default_dir() -> Option<PathBuf> {
    crate::recent::default_store().and_then(|p| p.parent().map(|d| d.join("autosave")))
}

/// This run's copy and lock.
#[derive(Debug)]
pub struct Recovery {
    dir: PathBuf,
    id: String,
    _lock: Option<File>,
}

/// Open the lock without sharing (Windows), so a second app cannot.
fn open_lock(path: &Path) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    o.open(path)
}

impl Recovery {
    /// Start this run's autosave in `dir` under `id` (the process id in
    /// normal runs).
    #[must_use]
    pub fn start(dir: PathBuf, id: &str) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let lock = open_lock(&dir.join(format!("{id}.lock"))).ok();
        Self {
            dir,
            id: id.to_owned(),
            _lock: lock,
        }
    }

    /// This run's copy.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.dir.join(format!("{}.ostation", self.id))
    }

    /// Write the copy (to a temporary file first, so a crash mid-write
    /// leaves the last copy whole).
    ///
    /// # Errors
    /// The file system's reason.
    pub fn save(&self, text: &str) -> Result<(), String> {
        let tmp = self.dir.join(format!("{}.tmp", self.id));
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, self.path()).map_err(|e| format!("{}: {e}", self.path().display()))
    }

    /// Remove the copy (the work was saved, or left on purpose).
    pub fn clear(&self) {
        let _ = std::fs::remove_file(self.path());
    }

    /// Copies left behind by runs that are no longer going, newest first.
    #[must_use]
    pub fn left_behind(&self) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut found: Vec<(SystemTime, PathBuf)> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.extension().is_some_and(|x| x == "ostation")
                    && p.file_stem()
                        .is_some_and(|s| s.to_string_lossy() != self.id)
            })
            .filter(|p| !Self::running(p))
            .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
            .collect();
        found.sort_by_key(|a| std::cmp::Reverse(a.0));
        found.into_iter().map(|(_, p)| p).collect()
    }

    /// Whether the run that wrote `copy` is still going.
    fn running(copy: &Path) -> bool {
        #[cfg(windows)]
        {
            let lock = copy.with_extension("lock");
            // Held without sharing by a running app: it cannot be opened.
            lock.exists() && open_lock(&lock).is_err()
        }
        #[cfg(not(windows))]
        {
            std::fs::metadata(copy)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age < STALE_AFTER)
        }
    }

    /// Forget a left-behind copy (after it was recovered, or on request).
    pub fn discard(copy: &Path) {
        let _ = std::fs::remove_file(copy);
        let _ = std::fs::remove_file(copy.with_extension("lock"));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("openstation-recovery-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_copy_left_behind_is_offered_and_a_running_ones_is_not() {
        let d = dir("offer");
        let state = crate::state::AppState::demo();
        let text = crate::archive::save_text(&state).unwrap();
        // A run that ended without clearing its copy.
        let gone = Recovery::start(d.clone(), "1001");
        gone.save(&text).unwrap();
        drop(gone);
        // A run still going.
        let other = Recovery::start(d.clone(), "1002");
        other.save(&text).unwrap();
        // This run.
        let me = Recovery::start(d.clone(), "1003");
        me.save(&text).unwrap();
        let offered = me.left_behind();
        if cfg!(windows) {
            assert_eq!(offered, vec![d.join("1001.ostation")]);
        } else {
            // Without locks a fresh copy counts as running.
            assert!(offered.is_empty());
        }
        // The copy loads back as the station it was.
        let back = crate::archive::load_file(&me.path()).unwrap();
        assert_eq!(back.station.objects().len(), state.station.objects().len());
        Recovery::discard(&d.join("1001.ostation"));
        assert!(me.left_behind().is_empty());
        me.clear();
        assert!(!me.path().exists());
        drop(other);
        let _ = std::fs::remove_dir_all(&d);
    }
}
