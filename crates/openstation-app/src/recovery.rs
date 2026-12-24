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
//!
//! The window writes the copy on a background thread, from a snapshot of
//! the station taken on its own thread. A write that finishes after the
//! work was saved, or after leaving on purpose, must not bring the copy
//! back: [`Recovery::clear`] moves a generation on, and the background
//! write goes through [`Recovery::save_if`], which puts the copy in place
//! only while the generation is still the one taken with the snapshot,
//! under the same lock as `clear`. The bytes are written and flushed
//! beside the copy before that lock is taken ([`crate::fsutil::stage`]),
//! so under it there is only the rename: a Save that lands during an
//! autosave's write waits for a rename, not for the write.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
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
    /// Moves on at every [`Recovery::clear`]; held while the copy is
    /// renamed into place or removed (not while its bytes are written).
    generation: Mutex<u64>,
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
            generation: Mutex::new(0),
        }
    }

    /// This run's copy.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.dir.join(format!("{}.ostation", self.id))
    }

    /// The generation lock. A thread that panicked while holding it left
    /// nothing half done that the number could show, so its value is used.
    fn lock(&self) -> MutexGuard<'_, u64> {
        self.generation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The generation now: take it with the snapshot a background write
    /// saves, and hand it to [`Recovery::save_if`].
    #[must_use]
    pub fn generation(&self) -> u64 {
        *self.lock()
    }

    /// Write the copy now, whole or not at all (written and flushed beside
    /// it, then renamed into place: a crash mid-write leaves the last copy
    /// as it was).
    ///
    /// # Errors
    /// The file system's reason, with the file it concerns.
    pub fn save(&self, text: &str) -> Result<(), String> {
        let staged = self.stage(text)?;
        let held = self.lock();
        let result = staged
            .commit()
            .map_err(|e| format!("{}: {e}", self.path().display()));
        drop(held);
        result
    }

    /// Write the copy only if nothing cleared it since `generation` was
    /// taken ([`Recovery::generation`]): a late background write after a
    /// save, or after leaving on purpose, writes nothing. True when it
    /// wrote.
    ///
    /// The bytes are written beside the copy without the lock; the lock
    /// is held only to check the generation and rename the file into
    /// place, so [`Recovery::clear`] on the window's thread never waits
    /// for a large write.
    ///
    /// # Errors
    /// The file system's reason, with the file it concerns.
    pub fn save_if(&self, generation: u64, text: &str) -> Result<bool, String> {
        let staged = self.stage(text)?;
        self.commit_if(generation, staged)
    }

    /// The slow half of [`Recovery::save_if`], without the lock.
    fn stage(&self, text: &str) -> Result<crate::fsutil::Staged, String> {
        let path = self.path();
        crate::fsutil::stage(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The quick half of [`Recovery::save_if`]: under the lock, put the
    /// staged copy in place if the generation is unchanged, else drop it
    /// (its temporary file goes with it).
    fn commit_if(&self, generation: u64, staged: crate::fsutil::Staged) -> Result<bool, String> {
        let held = self.lock();
        if *held != generation {
            drop(held);
            drop(staged);
            return Ok(false);
        }
        let result = staged
            .commit()
            .map(|()| true)
            .map_err(|e| format!("{}: {e}", self.path().display()));
        drop(held);
        result
    }

    /// Remove the copy (the work was saved, or left on purpose), and stop
    /// any background write started before from writing it again. Waits
    /// at most for a rename in progress, never for a write.
    pub fn clear(&self) {
        let mut held = self.lock();
        *held = held.wrapping_add(1);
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

    /// The files in `d`, sorted.
    fn listing(d: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn late_save_after_clear_writes_nothing() {
        // A temporary folder of the test's own: never the user's autosave
        // folder.
        let d = dir("late");
        let r = Recovery::start(d.clone(), "2001");
        // A background write takes its generation with its snapshot …
        let taken = r.generation();
        // … and while it serialises, the work is saved (or left).
        r.clear();
        assert_ne!(r.generation(), taken);
        assert_eq!(r.save_if(taken, "late copy"), Ok(false));
        assert!(!r.path().exists());
        // A write started after that writes.
        let now = r.generation();
        assert_eq!(r.save_if(now, "fresh copy"), Ok(true));
        assert_eq!(std::fs::read_to_string(r.path()).unwrap(), "fresh copy");
        // A clear removes it; the generation taken before still writes
        // nothing, the copy stays gone.
        r.clear();
        assert_eq!(r.save_if(now, "late again"), Ok(false));
        assert!(!r.path().exists());
        // Only the lock is left: no copy, no temporary file.
        assert_eq!(listing(&d), vec!["2001.lock".to_owned()]);
        drop(r);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_clear_during_a_background_write_waits_for_no_write() {
        let d = dir("during");
        let r = Recovery::start(d.clone(), "2003");
        r.save("an earlier copy").unwrap();
        // A background write takes its generation, and its slow half (the
        // bytes written and flushed beside the copy) holds no lock …
        let taken = r.generation();
        let staged = r.stage("late copy").unwrap();
        assert!(r.generation.try_lock().is_ok());
        // … so a Save landing now clears at once, and the copy is gone.
        r.clear();
        assert!(!r.path().exists());
        // The write's quick half then finds the generation moved on: the
        // copy stays gone and its temporary file goes with it.
        assert_eq!(r.commit_if(taken, staged), Ok(false));
        assert!(!r.path().exists());
        assert_eq!(listing(&d), vec!["2003.lock".to_owned()]);
        drop(r);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_save_replaces_the_copy_whole_and_leaves_no_temporary_file() {
        let d = dir("whole");
        let r = Recovery::start(d.clone(), "2002");
        r.save("a first copy, longer than the second").unwrap();
        r.save("second").unwrap();
        assert_eq!(std::fs::read_to_string(r.path()).unwrap(), "second");
        assert_eq!(
            listing(&d),
            vec!["2002.lock".to_owned(), "2002.ostation".to_owned()]
        );
        // A folder where the copy goes: the write fails with a message
        // naming the file, and the folder is left as it was.
        r.clear();
        std::fs::create_dir(r.path()).unwrap();
        std::fs::write(r.path().join("inside.txt"), "untouched").unwrap();
        let e = r.save_if(r.generation(), "copy").unwrap_err();
        assert!(e.contains("2002.ostation"), "{e}");
        assert_eq!(
            std::fs::read_to_string(r.path().join("inside.txt")).unwrap(),
            "untouched"
        );
        drop(r);
        let _ = std::fs::remove_dir_all(&d);
    }
}
