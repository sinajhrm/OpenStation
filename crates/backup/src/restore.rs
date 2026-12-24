//! Atomic folder restore: a folder appears complete, or stays as it was.
//!
//! [`restore_tree`] writes a tree of files and folders held in memory to a
//! destination folder so that a failure at any step leaves the destination
//! exactly as it was, and success leaves exactly the new tree (plus the
//! restore [`MARKER`]). [`create_tree`] does the same for a new folder that
//! must hold only its own files (a controller backup is copied file for
//! file, so it gets no marker).
//!
//! # Steps
//!
//! 1. Every path goes through [`safe_path::check_all`], and the size and
//!    count caps of [`Limits`] apply, before anything is written.
//! 2. An interrupted earlier restore into the same destination is undone or
//!    finished first ([`recover`]).
//! 3. The destination is classified: missing, an empty folder, or a folder
//!    OpenStation restored before (it holds [`MARKER`]). Any other folder is
//!    refused, so Replace can never move away and delete a folder chosen by
//!    mistake. A file or a link at the destination is refused.
//! 4. The tree is written into a fresh sibling stage
//!    `.<name>.osrestore-<pid>-<n>` (created with `create_dir`; a name that
//!    exists is skipped, never reused or deleted). Every file is created
//!    with `create_new`, written and synced; then every written file is read
//!    back and compared.
//! 5. A missing destination: one rename of the stage. An existing one (empty
//!    or marked): a journal `.<name>.osrestore.journal` is written, the old
//!    folder is moved into a fresh holder folder `.<name>.osold-<pid>-<n>`,
//!    the stage is renamed into place, the journal is removed and then the
//!    holder. A failed second rename moves the old folder back. An empty
//!    destination is looked at again just before it is moved aside (a
//!    program may have saved into it while the stage was written: the
//!    restore is then refused), and afterwards it is removed only while it
//!    is still empty (`remove_dir`); only a marked folder is removed with
//!    its content.
//!
//! The destination is never the target of a rename while it exists: on
//! Unix a rename replaces an empty folder, while on Windows it does so only
//! where the file system supports the newer rename and fails otherwise
//! (`std::fs::rename` documentation). Moving the old folder (even an empty
//! one) aside first makes every system behave alike.
//!
//! Nothing is deleted that this run did not create, except what the journal
//! of an interrupted earlier restore lists (its own stage and holder, by
//! their exact names). Stage folders left by a crash before a journal was
//! written stay where they are and are named in the report's notes.
//!
//! One restore into a folder at a time: two programs restoring into the same
//! folder at once are not coordinated.
//!
//! The full story is in docs/decisions.md, package M7-a3.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::safe_path::{self, Limits, PathProblem};

/// The file written into every folder [`restore_tree`] restores. Replace
/// only works on a folder that holds it.
pub const MARKER: &str = ".openstation-restore";

/// The marker's content: what wrote it and the marker's version.
const MARKER_TEXT: &str = "openstation-restore 1\n";

/// The journal's first line.
const JOURNAL_HEAD: &str = "openstation-restore-journal 1";

/// The tag in stage folder names.
const STAGE_TAG: &str = "osrestore";

/// The tag in the names of the folders that hold the old destination
/// during a swap.
const OLD_TAG: &str = "osold";

/// How many fresh names are tried for a stage or a holder.
const NAME_TRIES: u32 = 1000;

/// The largest journal that is read.
const JOURNAL_CAP: u64 = 4096;

/// The waits before each retry of a rename that failed.
// ASSUMPTION (A-rename): on Windows a folder rename can fail for a moment
// with "access denied" or a sharing violation while a virus scanner,
// indexer or sync client holds a handle; five retries over about 1.5 s
// before giving up and rolling back are a defensive choice, not a
// documented rule. See docs/decisions.md, package M7-a3.
const RENAME_WAITS_MS: [u64; 5] = [50, 100, 200, 400, 800];

/// What to do when the destination folder exists and is not empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    /// Refuse: only a missing destination or an empty folder is written.
    Refuse,
    /// Replace the folder, but only when it holds [`MARKER`] (OpenStation
    /// restored it before).
    Replace,
}

/// A tree of files and folders to write. Paths are relative and
/// `/`-separated; folder paths may end in `/` or not.
#[derive(Debug, Clone, Copy)]
pub struct Tree<'a> {
    /// Every file, by path.
    pub files: &'a BTreeMap<String, Vec<u8>>,
    /// Folders to create even when empty.
    pub dirs: &'a [String],
    /// Contents written in place of some files' (keys must be paths in
    /// `files`), so a caller with a few edited files need not copy the rest.
    pub replaced: Option<&'a BTreeMap<String, Vec<u8>>>,
}

impl<'a> Tree<'a> {
    /// A tree of these files and folders, nothing replaced.
    #[must_use]
    pub fn new(files: &'a BTreeMap<String, Vec<u8>>, dirs: &'a [String]) -> Self {
        Self {
            files,
            dirs,
            replaced: None,
        }
    }

    /// The bytes written for `path`.
    fn bytes<'b>(&'b self, path: &str, original: &'b [u8]) -> &'b [u8] {
        self.replaced
            .and_then(|r| r.get(path))
            .map_or(original, Vec::as_slice)
    }
}

/// A test hook: makes one step of a restore fail ("error": the step returns
/// an error and the restore cleans up as it would for a real failure) or
/// stops the restore at that point as a crash or power loss would ("crash":
/// nothing is cleaned up; [`recover`] deals with what is left).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// No fault.
    None,
    /// Error after this many files were written into the stage.
    AfterFiles(usize),
    /// A staged file changes after it was written (as a disk fault or
    /// another program could), so the read-back comparison fails.
    AlterStagedFile,
    /// Crash after the stage is complete, before anything else (a stage is
    /// left behind with no journal).
    CrashAfterStaging,
    /// Error just before the destination is touched: after the journal is
    /// written when the destination exists, before the one rename when it
    /// does not.
    BeforeSwap,
    /// Crash between moving the old folder aside and moving the stage into
    /// place (the destination is missing; the journal says where both are).
    BetweenRenames,
    /// The rename of the stage into place fails (the old folder is moved
    /// back when there is one).
    SecondRename,
    /// Crash after the stage is in place, before the journal and the old
    /// folder are removed.
    AfterSwap,
    /// Removing the old folder after a successful swap fails.
    RemoveOld,
    /// Not a failing step but another program: a file is saved into the
    /// destination after the stage is written, just before the swap looks
    /// at it again. Not in [`Fault::every`].
    DestGainsFile,
    /// Not a failing step but another program: a file is saved into the
    /// old folder in the instant it is moved aside (after the last look,
    /// before the move). Not in [`Fault::every`].
    OldGainsFile,
}

/// The file the faults [`Fault::DestGainsFile`] and [`Fault::OldGainsFile`]
/// write.
#[doc(hidden)]
pub const SAVED_MEANWHILE: &str = "saved-meanwhile.txt";

impl Fault {
    /// Every fault, with [`Fault::AfterFiles`] for each count from 0 to
    /// `files`, so a test can walk all of them.
    #[must_use]
    pub fn every(files: usize) -> Vec<Fault> {
        let mut all: Vec<Fault> = (0..=files).map(Fault::AfterFiles).collect();
        all.extend([
            Fault::AlterStagedFile,
            Fault::CrashAfterStaging,
            Fault::BeforeSwap,
            Fault::BetweenRenames,
            Fault::SecondRename,
            Fault::AfterSwap,
            Fault::RemoveOld,
        ]);
        all
    }

    /// True for the faults that stop like a crash (nothing is cleaned up).
    #[must_use]
    pub fn is_crash(self) -> bool {
        matches!(
            self,
            Fault::CrashAfterStaging | Fault::BetweenRenames | Fault::AfterSwap
        )
    }
}

/// What a successful restore did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    /// Files written (the marker not counted).
    pub files: usize,
    /// True when a folder with content was replaced.
    pub replaced: bool,
    /// The folder holding the old destination, when it could not be
    /// removed after the swap. The restore is complete; this folder can be
    /// deleted.
    pub leftover: Option<PathBuf>,
    /// Sentences for the user: an interrupted earlier restore that was
    /// undone or finished, folders left by a crash, a journal that could
    /// not be removed.
    pub notes: Vec<String>,
}

/// Why a restore did not happen. Every variant except
/// [`RestoreError::RollbackFailed`] and [`RestoreError::Injected`] means
/// the destination was left as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreError {
    /// A path in the tree may not be written to disk.
    UnsafePath {
        /// The path as given.
        path: String,
        /// Why.
        problem: PathProblem,
    },
    /// The tree holds a file or folder with the marker's name at its top.
    MarkerInTree {
        /// The path as given.
        path: String,
    },
    /// A replaced content names a path that is not in the tree.
    UnknownReplacement {
        /// The path as given.
        path: String,
    },
    /// The tree exceeds a size or count cap.
    TooLarge {
        /// Which cap, in words.
        what: String,
    },
    /// The destination path does not end in a usable folder name.
    BadDestination(PathBuf),
    /// The destination is a file.
    DestIsFile(PathBuf),
    /// The destination is a link (symbolic link or junction).
    DestIsLink(PathBuf),
    /// The destination is a folder with content, and the restore was told
    /// to refuse that.
    DestNotEmpty(PathBuf),
    /// Replace was asked of a folder OpenStation did not restore.
    NotRestoredHere(PathBuf),
    /// A file operation failed; the destination was left as it was.
    Io {
        /// The destination.
        dest: PathBuf,
        /// What was being done, as a verb phrase.
        action: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The operating system's message.
        error: String,
    },
    /// The existing destination could not be moved aside (on Windows: a
    /// program has a file in it open); it was left as it was.
    InUse {
        /// The destination.
        dest: PathBuf,
        /// The operating system's message.
        error: String,
    },
    /// A written file read back differs from what was written.
    Reread {
        /// The destination.
        dest: PathBuf,
        /// The file's path in the tree.
        path: String,
    },
    /// The new folder could not be moved into place, and the old one could
    /// not be moved back either. The journal is kept, so the next restore
    /// into the same folder (or [`recover`]) puts it back.
    RollbackFailed {
        /// The destination.
        dest: PathBuf,
        /// Where the old folder is now.
        old: PathBuf,
        /// The operating system's message.
        error: String,
    },
    /// An interrupted restore's journal cannot be acted on safely; nothing
    /// was changed.
    Journal {
        /// The journal file.
        journal: PathBuf,
        /// What is wrong and what to do, as a sentence.
        problem: String,
    },
    /// A test fault fired (see [`Fault`]).
    Injected(Fault),
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsafePath { path, problem } => {
                write!(
                    f,
                    "{}; nothing was written",
                    safe_path::message(path, problem)
                )
            }
            Self::MarkerInTree { path } => write!(
                f,
                "entry {path:?} has the name OpenStation gives the mark of a folder it \
                 restored; nothing was written"
            ),
            Self::UnknownReplacement { path } => write!(
                f,
                "entry {path:?} is to be replaced but is not one of the files to write; \
                 nothing was written"
            ),
            Self::TooLarge { what } => {
                write!(f, "too much to restore ({what}); nothing was written")
            }
            Self::BadDestination(p) => write!(
                f,
                "{} does not end in a folder name OpenStation can use; choose another \
                 folder (nothing was touched)",
                p.display()
            ),
            Self::DestIsFile(p) => write!(
                f,
                "{} is a file; choose a folder to restore into (nothing was touched)",
                p.display()
            ),
            Self::DestIsLink(p) => write!(
                f,
                "{} is a link; choose a plain folder to restore into (nothing was touched)",
                p.display()
            ),
            Self::DestNotEmpty(p) => write!(
                f,
                "{} already exists and is not empty; choose a new or empty folder \
                 (nothing was touched)",
                p.display()
            ),
            Self::NotRestoredHere(p) => write!(
                f,
                "{} is not empty and OpenStation did not restore it; OpenStation only \
                 replaces a folder it restored itself, so choose an empty or new folder \
                 (nothing was touched)",
                p.display()
            ),
            Self::Io {
                dest,
                action,
                path,
                error,
            } if path == dest => write!(
                f,
                "could not {action} {} ({error}); it was left as it was",
                path.display()
            ),
            Self::Io {
                dest,
                action,
                path,
                error,
            } => write!(
                f,
                "could not {action} {} ({error}); {} was left as it was",
                path.display(),
                dest.display()
            ),
            Self::InUse { dest, error } => write!(
                f,
                "{} could not be moved aside to make room for the restored folder \
                 ({error}); a program may have a file in it open: close it and try again \
                 (the folder was left as it was)",
                dest.display()
            ),
            Self::Reread { dest, path } => write!(
                f,
                "{path} read back from the disk differs from what was written (a disk \
                 fault, or another program changed it); {} was left as it was",
                dest.display()
            ),
            Self::RollbackFailed { dest, old, error } => write!(
                f,
                "the restored folder could not be moved into {} and the earlier folder \
                 could not be moved back ({error}); it is kept at {}: OpenStation moves it \
                 back the next time it restores into this folder, or move it back by hand",
                dest.display(),
                old.display()
            ),
            Self::Journal { journal, problem } => write!(
                f,
                "an interrupted restore left {}: {problem}",
                journal.display()
            ),
            Self::Injected(fault) => write!(f, "test fault {fault:?} fired"),
        }
    }
}

impl std::error::Error for RestoreError {}

/// Write `tree` into `dest` so that `dest` ends up holding exactly the
/// tree plus [`MARKER`], or stays as it was. See the module documentation
/// for the steps.
///
/// `dest` may be missing (its parent folders are created), an empty folder,
/// or, with [`Existing::Replace`], a folder that holds [`MARKER`].
///
/// # Errors
/// [`RestoreError`]; every variant except
/// [`RestoreError::RollbackFailed`] and [`RestoreError::Injected`] leaves
/// `dest` as it was.
pub fn restore_tree(
    tree: &Tree<'_>,
    dest: &Path,
    existing: Existing,
    limits: &Limits,
    fault: Fault,
) -> Result<RestoreReport, RestoreError> {
    run(tree, dest, existing, true, limits, fault)
}

/// As [`restore_tree`] with [`Existing::Refuse`], but without writing
/// [`MARKER`]: for a folder that must hold its own files only (a controller
/// backup is copied file for file). Such a folder cannot be replaced later.
///
/// # Errors
/// As [`restore_tree`].
pub fn create_tree(
    tree: &Tree<'_>,
    dest: &Path,
    limits: &Limits,
    fault: Fault,
) -> Result<RestoreReport, RestoreError> {
    run(tree, dest, Existing::Refuse, false, limits, fault)
}

/// The names a restore into `dest` uses beside it.
struct Names {
    /// The destination.
    dest: PathBuf,
    /// Its parent folder (`.` for a bare name).
    parent: PathBuf,
    /// Its last part.
    name: String,
}

impl Names {
    fn of(dest: &Path) -> Result<Self, RestoreError> {
        let bad = || RestoreError::BadDestination(dest.to_path_buf());
        let name = dest
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(bad)?
            .to_owned();
        if name == "." || name == ".." {
            return Err(bad());
        }
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        Ok(Self {
            dest: dest.to_path_buf(),
            parent,
            name,
        })
    }

    fn journal(&self) -> PathBuf {
        self.parent
            .join(format!(".{}.{STAGE_TAG}.journal", self.name))
    }

    /// `.<name>.<tag>-<pid>-<n>`.
    fn sibling(&self, tag: &str, n: u32) -> String {
        format!(".{}.{tag}-{}-{n}", self.name, std::process::id())
    }

    /// True when `file` is `.<name>.<tag>-<digits>-<digits>`.
    fn is_ours(&self, file: &str, tag: &str) -> bool {
        let head = format!(".{}.{tag}-", self.name);
        let Some(rest) = file.strip_prefix(&head) else {
            return false;
        };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        rest.split_once('-')
            .is_some_and(|(pid, n)| digits(pid) && digits(n))
    }

    fn io(&self, action: &'static str, path: &Path, e: &io::Error) -> RestoreError {
        RestoreError::Io {
            dest: self.dest.clone(),
            action,
            path: path.to_path_buf(),
            error: e.to_string(),
        }
    }
}

/// What is at the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DestState {
    Missing,
    Empty,
    Marked,
}

fn run(
    tree: &Tree<'_>,
    dest: &Path,
    existing: Existing,
    mark: bool,
    limits: &Limits,
    fault: Fault,
) -> Result<RestoreReport, RestoreError> {
    let dirs = check_tree(tree, limits)?;
    let names = Names::of(dest)?;
    // A file or a link is refused before anything is written.
    match lstat(dest).map_err(|e| names.io("look at", dest, &e))? {
        Some(meta) if is_link(&meta) => return Err(RestoreError::DestIsLink(dest.to_path_buf())),
        Some(meta) if !meta.is_dir() => return Err(RestoreError::DestIsFile(dest.to_path_buf())),
        _ => {}
    }
    fs::create_dir_all(&names.parent).map_err(|e| names.io("create", &names.parent, &e))?;
    let mut notes = Vec::new();
    if let Some(note) = recover(dest)? {
        notes.push(note);
    }
    notes.extend(litter_notes(&names));
    let state = classify(&names, existing)?;

    let stage = make_fresh_dir(&names, STAGE_TAG)?;
    if let Err(e) = write_stage(&names, &stage, tree, &dirs, mark, fault) {
        // The stage is the fresh folder made above, never someone else's.
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }
    if fault == Fault::CrashAfterStaging {
        return Err(RestoreError::Injected(fault));
    }
    let files = tree.files.len();
    if state == DestState::Missing {
        let moved = match fault {
            Fault::BeforeSwap | Fault::SecondRename => Err(RestoreError::Injected(fault)),
            _ => rename_retrying(&stage, dest)
                .map_err(|e| names.io("move the restored folder to", dest, &e)),
        };
        if let Err(e) = moved {
            let _ = fs::remove_dir_all(&stage);
            return Err(e);
        }
        return Ok(RestoreReport {
            files,
            replaced: false,
            leftover: None,
            notes,
        });
    }
    let (leftover, more) = swap(&names, &stage, state == DestState::Marked, fault)?;
    notes.extend(more);
    Ok(RestoreReport {
        files,
        replaced: state == DestState::Marked,
        leftover,
        notes,
    })
}

/// Paths, the marker name, replacements and caps. Returns the folder paths
/// without their trailing `/`.
fn check_tree<'a>(tree: &Tree<'a>, limits: &Limits) -> Result<Vec<&'a str>, RestoreError> {
    let dirs: Vec<&str> = tree
        .dirs
        .iter()
        .map(|d| d.strip_suffix('/').unwrap_or(d))
        .collect();
    let folder_entries: Vec<String> = dirs.iter().map(|d| format!("{d}/")).collect();
    safe_path::check_all(
        folder_entries
            .iter()
            .map(String::as_str)
            .chain(tree.files.keys().map(String::as_str)),
        limits,
    )
    .map_err(|(path, problem)| RestoreError::UnsafePath { path, problem })?;
    let top = |p: &str| {
        p.split('/')
            .next()
            .unwrap_or(p)
            .eq_ignore_ascii_case(MARKER)
    };
    if let Some(path) = tree
        .files
        .keys()
        .map(String::as_str)
        .chain(dirs.iter().copied())
        .find(|p| top(p))
    {
        return Err(RestoreError::MarkerInTree {
            path: path.to_owned(),
        });
    }
    if let Some(replaced) = tree.replaced
        && let Some(path) = replaced.keys().find(|k| !tree.files.contains_key(*k))
    {
        return Err(RestoreError::UnknownReplacement { path: path.clone() });
    }
    let entries = tree.files.len().saturating_add(dirs.len());
    if entries > limits.max_entries {
        return Err(RestoreError::TooLarge {
            what: format!(
                "{entries} files and folders, more than {}",
                limits.max_entries
            ),
        });
    }
    let mut total: u64 = 0;
    for (path, original) in tree.files {
        let len = u64::try_from(tree.bytes(path, original).len()).unwrap_or(u64::MAX);
        if len > limits.max_file_bytes {
            return Err(RestoreError::TooLarge {
                what: format!("{path} is larger than {} bytes", limits.max_file_bytes),
            });
        }
        total = total.saturating_add(len);
        if total > limits.max_total_bytes {
            return Err(RestoreError::TooLarge {
                what: format!(
                    "the files add up to more than {} bytes",
                    limits.max_total_bytes
                ),
            });
        }
    }
    Ok(dirs)
}

/// What sits at `path`, without following a link.
fn lstat(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// True for a symbolic link, a junction, or anything that is neither a
/// plain file nor a plain folder (std reports junctions as links and other
/// name-surrogate reparse points as neither).
fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink() || !(meta.is_file() || meta.is_dir())
}

/// True when `dir/MARKER` is a plain file.
fn has_marker(dir: &Path) -> bool {
    matches!(lstat(&dir.join(MARKER)), Ok(Some(meta)) if meta.is_file())
}

fn classify(names: &Names, existing: Existing) -> Result<DestState, RestoreError> {
    let dest = &names.dest;
    match lstat(dest).map_err(|e| names.io("look at", dest, &e))? {
        None => Ok(DestState::Missing),
        Some(meta) if is_link(&meta) => Err(RestoreError::DestIsLink(dest.clone())),
        Some(meta) if !meta.is_dir() => Err(RestoreError::DestIsFile(dest.clone())),
        Some(_) => {
            let mut entries = fs::read_dir(dest).map_err(|e| names.io("read", dest, &e))?;
            if entries.next().is_none() {
                return Ok(DestState::Empty);
            }
            match existing {
                Existing::Refuse => Err(RestoreError::DestNotEmpty(dest.clone())),
                Existing::Replace if has_marker(dest) => Ok(DestState::Marked),
                Existing::Replace => Err(RestoreError::NotRestoredHere(dest.clone())),
            }
        }
    }
}

/// True when a create failed because `path` is taken. Windows answers
/// "access denied", not "already exists", when a file is created over an
/// existing folder, so anything that exists counts as taken.
fn taken(e: &io::Error, path: &Path) -> bool {
    e.kind() == io::ErrorKind::AlreadyExists || fs::symlink_metadata(path).is_ok()
}

/// A new, empty folder `.<name>.<tag>-<pid>-<n>` beside the destination.
fn make_fresh_dir(names: &Names, tag: &str) -> Result<PathBuf, RestoreError> {
    for n in 0..NAME_TRIES {
        let path = names.parent.join(names.sibling(tag, n));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if taken(&e, &path) => {}
            Err(e) => return Err(names.io("create", &path, &e)),
        }
    }
    let path = names.parent.join(names.sibling(tag, NAME_TRIES));
    Err(names.io(
        "find a free name like",
        &path,
        &io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{NAME_TRIES} names were taken"),
        ),
    ))
}

/// Create `path` with `create_new`, write `bytes` and sync.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Write the tree (and the marker) into the fresh stage, then read every
/// written file back and compare.
fn write_stage(
    names: &Names,
    stage: &Path,
    tree: &Tree<'_>,
    dirs: &[&str],
    mark: bool,
    fault: Fault,
) -> Result<(), RestoreError> {
    for dir in dirs {
        let path = stage.join(dir);
        fs::create_dir_all(&path).map_err(|e| names.io("create", &path, &e))?;
    }
    for (k, (rel, original)) in tree.files.iter().enumerate() {
        if fault == Fault::AfterFiles(k) {
            return Err(RestoreError::Injected(fault));
        }
        let path = stage.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| names.io("create", parent, &e))?;
        }
        write_new(&path, tree.bytes(rel, original)).map_err(|e| names.io("write", &path, &e))?;
    }
    if fault == Fault::AfterFiles(tree.files.len()) {
        return Err(RestoreError::Injected(fault));
    }
    let marker = stage.join(MARKER);
    if mark {
        write_new(&marker, MARKER_TEXT.as_bytes()).map_err(|e| names.io("write", &marker, &e))?;
    }
    if fault == Fault::AlterStagedFile {
        alter_first_file(stage, tree).map_err(|e| names.io("alter", stage, &e))?;
    }
    // Read back: catches a disk fault or another program (a scanner, a sync
    // client) changing a file between the write and the swap.
    let reread = |rel: &str, path: &Path, want: &[u8]| -> Result<(), RestoreError> {
        let mut got = Vec::with_capacity(want.len());
        fs::File::open(path)
            .and_then(|f| {
                let cap = u64::try_from(want.len()).unwrap_or(u64::MAX);
                f.take(cap.saturating_add(1)).read_to_end(&mut got)
            })
            .map_err(|e| names.io("read back", path, &e))?;
        if got == want {
            Ok(())
        } else {
            Err(RestoreError::Reread {
                dest: names.dest.clone(),
                path: rel.to_owned(),
            })
        }
    };
    for (rel, original) in tree.files {
        reread(rel, &stage.join(rel), tree.bytes(rel, original))?;
    }
    if mark {
        reread(MARKER, &marker, MARKER_TEXT.as_bytes())?;
    }
    Ok(())
}

/// The test fault [`Fault::AlterStagedFile`]: flip the first byte of the
/// first non-empty staged file, or append one to the first file.
fn alter_first_file(stage: &Path, tree: &Tree<'_>) -> io::Result<()> {
    let first = tree
        .files
        .iter()
        .find(|(rel, original)| !tree.bytes(rel, original).is_empty())
        .or_else(|| tree.files.iter().next());
    let Some((rel, _)) = first else {
        return Ok(());
    };
    let path = stage.join(rel);
    let mut bytes = fs::read(&path)?;
    match bytes.first_mut() {
        Some(b) => *b ^= 0x01,
        None => bytes.push(b'x'),
    }
    fs::write(&path, bytes)
}

/// `fs::rename`, retried after the waits of [`RENAME_WAITS_MS`] when it
/// fails in a way that can be momentary.
fn rename_retrying(from: &Path, to: &Path) -> io::Result<()> {
    let mut waits = RENAME_WAITS_MS.iter();
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if momentary(&e) => match waits.next() {
                Some(ms) => std::thread::sleep(Duration::from_millis(*ms)),
                None => return Err(e),
            },
            Err(e) => return Err(e),
        }
    }
}

/// "Access denied", or on Windows a sharing violation (Win32 error 32):
/// what a handle held for a moment by another program gives.
fn momentary(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied || (cfg!(windows) && e.raw_os_error() == Some(32))
}

/// The journal's text.
fn journal_text(stage: &str, holder: &str) -> String {
    format!("{JOURNAL_HEAD}\nstage: {stage}\nold: {holder}\n")
}

/// The file name of a path made by [`make_fresh_dir`].
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The error for a failed move of the existing destination aside. Only on
/// Windows does an open file stop a folder from being moved, so only there,
/// and only for "access denied" or a sharing violation, is the user told
/// that a program may have a file open.
fn move_aside_error(names: &Names, e: &io::Error) -> RestoreError {
    if cfg!(windows) && momentary(e) {
        RestoreError::InUse {
            dest: names.dest.clone(),
            error: e.to_string(),
        }
    } else {
        names.io("move aside", &names.dest, e)
    }
}

/// True when `dir` holds nothing.
fn is_empty_dir(dir: &Path) -> io::Result<bool> {
    Ok(fs::read_dir(dir)?.next().is_none())
}

/// Remove the holder of the old folder after a successful swap. A folder
/// OpenStation restored (it was classified as marked and still holds
/// [`MARKER`]) goes with everything in it. Any other old folder was empty
/// when the restore began; it is removed only while it is still empty
/// (`remove_dir` refuses a folder with content), so a file a program saved
/// into it meanwhile is never deleted.
fn remove_old(holder: &Path, held: &Path, marked: bool) -> io::Result<()> {
    if marked && has_marker(held) {
        fs::remove_dir_all(holder)
    } else {
        fs::remove_dir(held)?;
        fs::remove_dir(holder)
    }
}

/// Swap the complete stage with the existing destination (empty, or marked
/// when `marked`). Returns the leftover holder (when it could not be
/// removed) and notes.
fn swap(
    names: &Names,
    stage: &Path,
    marked: bool,
    fault: Fault,
) -> Result<(Option<PathBuf>, Vec<String>), RestoreError> {
    let dest = &names.dest;
    let holder = match make_fresh_dir(names, OLD_TAG) {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_dir_all(stage);
            return Err(e);
        }
    };
    // The old folder goes into a holder this run just created, so the
    // rename's target is certain not to exist.
    let held = holder.join(&names.name);
    let journal = names.journal();
    let clean = |journal_written: bool| {
        let _ = fs::remove_dir_all(stage);
        let _ = fs::remove_dir(&holder);
        if journal_written {
            let _ = fs::remove_file(&journal);
        }
    };
    let text = journal_text(&file_name(stage), &file_name(&holder));
    let written = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&journal)
    {
        // A journal that was already there (another restore at the same
        // time) is not this run's, so it is left alone.
        Err(e) => {
            clean(false);
            return Err(names.io("write", &journal, &e));
        }
        Ok(mut file) => file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all()),
    };
    if let Err(e) = written {
        clean(true);
        return Err(names.io("write", &journal, &e));
    }
    if fault == Fault::BeforeSwap {
        clean(true);
        return Err(RestoreError::Injected(fault));
    }
    if fault == Fault::DestGainsFile {
        let _ = fs::write(dest.join(SAVED_MEANWHILE), b"saved while the restore ran");
    }
    if !marked {
        // The folder was empty when it was classified, before the stage was
        // written and read back; a program may have saved into it since.
        match is_empty_dir(dest) {
            Ok(true) => {}
            Ok(false) => {
                clean(true);
                return Err(RestoreError::DestNotEmpty(dest.clone()));
            }
            Err(e) => {
                clean(true);
                return Err(names.io("read", dest, &e));
            }
        }
    }
    if let Err(e) = rename_retrying(dest, &held) {
        clean(true);
        return Err(move_aside_error(names, &e));
    }
    if fault == Fault::OldGainsFile {
        let _ = fs::write(held.join(SAVED_MEANWHILE), b"saved while the restore ran");
    }
    if fault == Fault::BetweenRenames {
        return Err(RestoreError::Injected(fault));
    }
    let moved = if fault == Fault::SecondRename {
        Err(RestoreError::Injected(fault))
    } else {
        rename_retrying(stage, dest).map_err(|e| names.io("move the restored folder to", dest, &e))
    };
    if let Err(e) = moved {
        return match rename_retrying(&held, dest) {
            Ok(()) => {
                clean(true);
                Err(e)
            }
            Err(back) => {
                // The journal stays, so recover() moves the old folder
                // back later; the stage stays too (it is listed there).
                Err(RestoreError::RollbackFailed {
                    dest: dest.clone(),
                    old: held,
                    error: back.to_string(),
                })
            }
        };
    }
    if fault == Fault::AfterSwap {
        return Err(RestoreError::Injected(fault));
    }
    let mut notes = Vec::new();
    if let Err(e) = fs::remove_file(&journal) {
        notes.push(format!(
            "The restore is complete, but its journal {} could not be removed ({e}); \
             OpenStation removes it the next time it restores into this folder.",
            journal.display()
        ));
    }
    let removed = if fault == Fault::RemoveOld {
        Err(io::Error::other("test fault RemoveOld"))
    } else {
        remove_old(&holder, &held, marked)
    };
    let leftover = match removed {
        Ok(()) => None,
        Err(e) if marked => {
            notes.push(format!(
                "The restore is complete, but the earlier folder could not be removed \
                 ({e}); it is kept at {} and can be deleted.",
                holder.display()
            ));
            Some(holder)
        }
        Err(e) => {
            notes.push(format!(
                "The restore is complete, but the folder it replaced, empty when the \
                 restore began, could not be removed ({e}); it is kept at {} with \
                 anything saved into it while the restore ran: check it before deleting it.",
                holder.display()
            ));
            Some(holder)
        }
    };
    Ok((leftover, notes))
}

/// Undo or finish a restore into `dest` that was interrupted (a crash or a
/// power loss during the swap), going by the journal beside `dest`.
/// Returns a sentence for the user when there was something to do.
///
/// - The old folder moved aside and `dest` missing: the old folder is
///   moved back and the stage removed (undone).
/// - `dest` in place and the stage gone: the old folder is removed
///   (finished): with its content when it holds [`MARKER`], otherwise only
///   while it is empty (it was an empty folder when that restore began;
///   anything saved into it since is kept and the message says where).
/// - `dest` untouched and the stage still there: the stage is removed.
///
/// Only the stage and the holder the journal names are removed, and only
/// when their names have the form a restore into `dest` gives them. When
/// the state is ambiguous (for example `dest`, the stage and the old folder
/// all exist), nothing is changed and the error says what to do.
///
/// # Errors
/// [`RestoreError::Journal`] when the journal cannot be read or acted on
/// safely; [`RestoreError::Io`] when a step fails.
pub fn recover(dest: &Path) -> Result<Option<String>, RestoreError> {
    let names = Names::of(dest)?;
    let journal = names.journal();
    let refuse = |problem: String| RestoreError::Journal {
        journal: journal.clone(),
        problem,
    };
    match lstat(&journal).map_err(|e| names.io("look at", &journal, &e))? {
        None => return Ok(None),
        Some(meta) if !meta.is_file() || is_link(&meta) => {
            return Err(refuse(
                "it is not a plain file, so OpenStation changed nothing; remove it by hand"
                    .to_owned(),
            ));
        }
        Some(_) => {}
    }
    let mut bytes = Vec::new();
    fs::File::open(&journal)
        .and_then(|f| f.take(JOURNAL_CAP).read_to_end(&mut bytes))
        .map_err(|e| names.io("read", &journal, &e))?;
    let unreadable = || {
        refuse(
            "it is not a journal OpenStation can read, so OpenStation changed nothing; \
             check the folders beside it and remove it by hand"
                .to_owned(),
        )
    };
    let text = String::from_utf8(bytes).map_err(|_| unreadable())?;
    let mut lines = text.lines();
    if lines.next() != Some(JOURNAL_HEAD) {
        return Err(unreadable());
    }
    let stage_name = lines
        .next()
        .and_then(|l| l.strip_prefix("stage: "))
        .filter(|n| names.is_ours(n, STAGE_TAG))
        .ok_or_else(unreadable)?;
    let holder_name = lines
        .next()
        .and_then(|l| l.strip_prefix("old: "))
        .filter(|n| names.is_ours(n, OLD_TAG))
        .ok_or_else(unreadable)?;
    if lines.next().is_some() {
        return Err(unreadable());
    }
    let stage = names.parent.join(stage_name);
    let holder = names.parent.join(holder_name);
    let held = holder.join(&names.name);
    let exists = |p: &Path| {
        lstat(p)
            .map(|m| m.is_some())
            .map_err(|e| names.io("look at", p, &e))
    };
    let plain_dir = |p: &Path| matches!(lstat(p), Ok(Some(m)) if m.is_dir() && !is_link(&m));
    let (dest_there, stage_there, held_there) = (exists(dest)?, exists(&stage)?, exists(&held)?);
    for (there, path) in [(stage_there, &stage), (held_there, &held)] {
        if there && !plain_dir(path) {
            return Err(refuse(format!(
                "{} is not a plain folder, so OpenStation changed nothing; check it and \
                 remove the journal by hand",
                path.display()
            )));
        }
    }
    let remove_journal = || fs::remove_file(&journal).map_err(|e| names.io("remove", &journal, &e));
    let message = match (dest_there, stage_there, held_there) {
        (false, _, true) => {
            rename_retrying(&held, dest).map_err(|e| names.io("move back", &held, &e))?;
            if stage_there {
                let _ = fs::remove_dir_all(&stage);
            }
            let _ = fs::remove_dir(&holder);
            remove_journal()?;
            format!(
                "An interrupted restore into {} was undone: the folder is back as it was.",
                dest.display()
            )
        }
        (true, false, true) if has_marker(&held) => {
            // A folder OpenStation restored: it goes with everything in it.
            fs::remove_dir_all(&holder).map_err(|e| names.io("remove", &holder, &e))?;
            remove_journal()?;
            format!(
                "An interrupted restore into {} was finished: the earlier folder was removed.",
                dest.display()
            )
        }
        (true, false, true) => {
            // The old folder holds no restore mark, so it was an empty
            // folder when that restore began: removed only while it is still
            // empty, never with what a program saved into it since.
            let kept = fs::remove_dir(&held).err();
            if kept.is_none() {
                let _ = fs::remove_dir(&holder);
            }
            remove_journal()?;
            match kept {
                None => format!(
                    "An interrupted restore into {} was finished: the earlier folder was \
                     removed.",
                    dest.display()
                ),
                Some(e) => format!(
                    "An interrupted restore into {} was finished, but the folder it replaced \
                     could not be removed ({e}); it was empty when that restore began, so it \
                     is kept at {}: check what it holds before deleting it.",
                    dest.display(),
                    held.display()
                ),
            }
        }
        (true, true, false) => {
            let _ = fs::remove_dir_all(&stage);
            let _ = fs::remove_dir(&holder);
            remove_journal()?;
            format!(
                "An interrupted restore into {} had not changed it yet; its unfinished copy \
                 was removed.",
                dest.display()
            )
        }
        (true, false, false) => {
            // Only the journal (and perhaps an empty holder) is left.
            let _ = fs::remove_dir(&holder);
            remove_journal()?;
            format!(
                "An interrupted restore into {} had finished; its journal was removed.",
                dest.display()
            )
        }
        (true, true, true) => {
            return Err(refuse(format!(
                "{}, its unfinished copy {} and the earlier folder {} all exist, so \
                 OpenStation changed nothing; keep the one you want as {}, delete the \
                 others, then delete the journal",
                dest.display(),
                stage.display(),
                held.display(),
                dest.display()
            )));
        }
        (false, true, false) => {
            return Err(refuse(format!(
                "neither {} nor the earlier folder exists, and the restored copy is at {}, \
                 so OpenStation changed nothing; rename that folder to {} or delete it, \
                 then delete the journal",
                dest.display(),
                stage.display(),
                dest.display()
            )));
        }
        (false, false, false) => {
            let _ = fs::remove_dir(&holder);
            remove_journal()?;
            format!(
                "An interrupted restore into {} left only its journal, which was removed.",
                dest.display()
            )
        }
    };
    Ok(Some(message))
}

/// Notes naming stage and holder folders a crash left beside the
/// destination (names of the form a restore into it gives). They are never
/// deleted on their own: a stage from before its journal was written cannot
/// be told from one another program is still writing.
fn litter_notes(names: &Names) -> Vec<String> {
    const SHOWN: usize = 5;
    let Ok(entries) = fs::read_dir(&names.parent) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|n| names.is_ours(n, STAGE_TAG) || names.is_ours(n, OLD_TAG))
        .collect();
    if found.is_empty() {
        return Vec::new();
    }
    found.sort();
    let more = found.len().saturating_sub(SHOWN);
    let shown: Vec<String> = found
        .iter()
        .take(SHOWN)
        .map(|n| names.parent.join(n).display().to_string())
        .collect();
    let mut note = format!(
        "Folders left by an interrupted restore are kept beside {}: {}",
        names.dest.display(),
        shown.join(", ")
    );
    if more > 0 {
        note.push_str(&format!(" and {more} more"));
    }
    note.push_str(
        ". OpenStation never deletes them on its own; delete them when they are not needed.",
    );
    vec![note]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    const L: Limits = Limits::DEFAULT;

    /// A fresh scratch folder, named by test, process and thread.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-restore-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(pairs: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
        pairs
            .iter()
            .map(|(p, b)| ((*p).to_owned(), b.to_vec()))
            .collect()
    }

    /// The tree a test restores: three files in folders and one empty
    /// folder.
    fn new_files() -> BTreeMap<String, Vec<u8>> {
        files(&[
            ("station.ostation", b"{\"station\":\"new\"}"),
            (
                "controller/RAPID/TASK1/PROGMOD/Main.mod",
                b"MODULE Main\r\nENDMODULE\r\n",
            ),
            ("geometry/0a1b.json", b"{\"positions\":[]}"),
        ])
    }

    fn new_dirs() -> Vec<String> {
        vec!["controller/HOME/empty".to_owned()]
    }

    /// The tree of an earlier restore.
    fn old_files() -> BTreeMap<String, Vec<u8>> {
        files(&[
            ("station.ostation", b"{\"station\":\"old\"}"),
            ("old-only.txt", b"only in the old folder"),
        ])
    }

    /// Every file and folder under `root`: folders as `None`, files with
    /// their bytes; `/`-separated relative paths.
    fn snapshot(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let meta = fs::symlink_metadata(&path).unwrap();
                if meta.is_dir() && !meta.file_type().is_symlink() {
                    out.insert(rel, None);
                    walk(root, &path, out);
                } else {
                    out.insert(rel, Some(fs::read(&path).unwrap_or_default()));
                }
            }
        }
        let mut out = BTreeMap::new();
        if root.exists() {
            walk(root, root, &mut out);
        }
        out
    }

    /// The names directly in `dir`, sorted.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// What a folder holds after a restore of `files` and `dirs`.
    fn expected(
        files: &BTreeMap<String, Vec<u8>>,
        dirs: &[String],
        mark: bool,
    ) -> BTreeMap<String, Option<Vec<u8>>> {
        let mut out = BTreeMap::new();
        let mut folders = |path: &str| {
            let mut end = 0;
            while let Some(slash) = path[end..].find('/') {
                out.insert(path[..end + slash].to_owned(), None);
                end += slash + 1;
            }
        };
        for p in files.keys() {
            folders(p);
        }
        for d in dirs {
            folders(&format!("{d}/"));
        }
        for (p, b) in files {
            out.insert(p.clone(), Some(b.clone()));
        }
        if mark {
            out.insert(MARKER.to_owned(), Some(MARKER_TEXT.as_bytes().to_vec()));
        }
        out
    }

    fn restore_new(
        dest: &Path,
        existing: Existing,
        fault: Fault,
    ) -> Result<RestoreReport, RestoreError> {
        let (f, d) = (new_files(), new_dirs());
        restore_tree(&Tree::new(&f, &d), dest, existing, &L, fault)
    }

    /// `root/ws` made by an earlier restore of the old tree.
    fn earlier_restore(root: &Path) -> PathBuf {
        let ws = root.join("ws");
        let f = old_files();
        restore_tree(&Tree::new(&f, &[]), &ws, Existing::Refuse, &L, Fault::None).unwrap();
        ws
    }

    #[test]
    fn fresh_destination_appears_complete() {
        let root = scratch("fresh");
        // The parent folder does not exist yet either.
        let ws = root.join("sub").join("ws");
        let report = restore_new(&ws, Existing::Refuse, Fault::None).unwrap();
        assert_eq!(
            report,
            RestoreReport {
                files: 3,
                replaced: false,
                leftover: None,
                notes: Vec::new()
            }
        );
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        // Only the destination: no stage, holder or journal beside it.
        assert_eq!(names_in(&root.join("sub")), vec!["ws"]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn empty_existing_destination_is_used() {
        let root = scratch("empty");
        let ws = root.join("ws");
        fs::create_dir(&ws).unwrap();
        let report = restore_new(&ws, Existing::Refuse, Fault::None).unwrap();
        assert!(!report.replaced);
        assert_eq!(report.leftover, None);
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        assert_eq!(names_in(&root), vec!["ws"]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn existing_destination_refused_by_default() {
        let root = scratch("refuse");
        let ws = earlier_restore(&root);
        let before = snapshot(&root);
        let err = restore_new(&ws, Existing::Refuse, Fault::None).unwrap_err();
        assert_eq!(err, RestoreError::DestNotEmpty(ws.clone()));
        assert!(err.to_string().contains("not empty"), "{err}");
        assert_eq!(snapshot(&root), before);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn replace_refused_without_marker() {
        let root = scratch("unmarked");
        let ws = root.join("ws");
        fs::create_dir_all(ws.join("Documents")).unwrap();
        fs::write(ws.join("Documents/letter.txt"), b"mine").unwrap();
        // A marker that is a folder, not a file, does not count either.
        fs::create_dir(ws.join(MARKER)).unwrap();
        let before = snapshot(&root);
        let err = restore_new(&ws, Existing::Replace, Fault::None).unwrap_err();
        assert_eq!(err, RestoreError::NotRestoredHere(ws.clone()));
        assert!(
            err.to_string()
                .contains("OpenStation only replaces a folder it restored itself"),
            "{err}"
        );
        assert_eq!(snapshot(&root), before);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn replace_swaps_and_removes_old() {
        let root = scratch("replace");
        let ws = earlier_restore(&root);
        assert!(ws.join("old-only.txt").is_file());
        let report = restore_new(&ws, Existing::Replace, Fault::None).unwrap();
        assert!(report.replaced);
        assert_eq!(report.leftover, None);
        assert!(report.notes.is_empty(), "{:?}", report.notes);
        // Exactly the new tree and the marker: nothing of the old folder.
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        assert_eq!(names_in(&root), vec!["ws"]);
        fs::remove_dir_all(&root).unwrap();
    }

    /// Breaks step 4 (writing the stage) after each number of files, for a
    /// missing, an empty and a marked destination.
    #[test]
    fn fault_after_files_leaves_dest_untouched_and_no_stage() {
        for k in 0..=new_files().len() {
            for start in ["missing", "empty", "marked"] {
                let root = scratch("after-files");
                let ws = match start {
                    "missing" => root.join("ws"),
                    "empty" => {
                        fs::create_dir(root.join("ws")).unwrap();
                        root.join("ws")
                    }
                    _ => earlier_restore(&root),
                };
                let before = snapshot(&root);
                let err = restore_new(&ws, Existing::Replace, Fault::AfterFiles(k)).unwrap_err();
                assert_eq!(err, RestoreError::Injected(Fault::AfterFiles(k)));
                assert_eq!(snapshot(&root), before, "{start}, after {k} files");
                fs::remove_dir_all(&root).unwrap();
            }
        }
    }

    /// Breaks step 5 just before the destination is touched (the journal
    /// is written when the destination exists).
    #[test]
    fn fault_before_swap_leaves_dest_untouched() {
        for start in ["missing", "marked"] {
            let root = scratch("before-swap");
            let ws = if start == "missing" {
                root.join("ws")
            } else {
                earlier_restore(&root)
            };
            let before = snapshot(&root);
            let err = restore_new(&ws, Existing::Replace, Fault::BeforeSwap).unwrap_err();
            assert_eq!(err, RestoreError::Injected(Fault::BeforeSwap));
            // No stage, holder or journal is left.
            assert_eq!(snapshot(&root), before, "{start}");
            fs::remove_dir_all(&root).unwrap();
        }
    }

    /// Breaks step 5 between its two renames, as a crash would: the
    /// destination is missing until recover() moves the old folder back.
    #[test]
    fn fault_between_renames_then_recover_restores_old() {
        let root = scratch("between");
        let ws = earlier_restore(&root);
        let before = snapshot(&root);
        let err = restore_new(&ws, Existing::Replace, Fault::BetweenRenames).unwrap_err();
        assert_eq!(err, RestoreError::Injected(Fault::BetweenRenames));
        assert!(!ws.exists());
        let pid = std::process::id();
        let mut left = vec![
            format!(".ws.osold-{pid}-0"),
            format!(".ws.osrestore-{pid}-0"),
            ".ws.osrestore.journal".to_owned(),
        ];
        left.sort();
        assert_eq!(names_in(&root), left);
        let note = recover(&ws).unwrap().unwrap();
        assert!(note.contains("was undone"), "{note}");
        assert_eq!(snapshot(&root), before);
        // Nothing more to do the second time.
        assert_eq!(recover(&ws).unwrap(), None);
        fs::remove_dir_all(&root).unwrap();
    }

    /// Breaks step 5 at the second rename (an error, not a crash): the old
    /// folder is moved back at once.
    #[test]
    fn second_rename_failure_moves_old_back() {
        let root = scratch("second-rename");
        let ws = earlier_restore(&root);
        let before = snapshot(&root);
        let err = restore_new(&ws, Existing::Replace, Fault::SecondRename).unwrap_err();
        assert_eq!(err, RestoreError::Injected(Fault::SecondRename));
        assert_eq!(snapshot(&root), before);
        fs::remove_dir_all(&root).unwrap();
    }

    /// Breaks step 5 after the swap, as a crash would: the destination is
    /// complete, and recover() removes the old folder and the journal.
    #[test]
    fn crash_after_swap_then_recover_finishes() {
        let root = scratch("after-swap");
        let ws = earlier_restore(&root);
        let err = restore_new(&ws, Existing::Replace, Fault::AfterSwap).unwrap_err();
        assert_eq!(err, RestoreError::Injected(Fault::AfterSwap));
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        let note = recover(&ws).unwrap().unwrap();
        assert!(note.contains("was finished"), "{note}");
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        assert_eq!(names_in(&root), vec!["ws"]);
        fs::remove_dir_all(&root).unwrap();
    }

    /// Breaks the last step (removing the old folder): the restore is
    /// complete and the old folder is reported, not hidden.
    #[test]
    fn old_folder_that_cannot_be_removed_is_reported() {
        let root = scratch("remove-old");
        let ws = earlier_restore(&root);
        let report = restore_new(&ws, Existing::Replace, Fault::RemoveOld).unwrap();
        let holder = root.join(format!(".ws.osold-{}-0", std::process::id()));
        assert_eq!(report.leftover.as_deref(), Some(holder.as_path()));
        assert!(report.notes.iter().any(|n| n.contains("can be deleted")));
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        // The old folder is intact in the holder.
        assert_eq!(
            snapshot(&holder.join("ws")),
            expected(&old_files(), &[], true)
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// Another program saves a file into an empty destination while the
    /// stage is written (step 4): the look just before step 5's move aside
    /// sees it and refuses; the file stays and nothing is left beside it.
    #[test]
    fn empty_dest_that_gains_a_file_before_the_swap_is_refused_and_kept() {
        let root = scratch("gains-before");
        let ws = root.join("ws");
        fs::create_dir(&ws).unwrap();
        let err = restore_new(&ws, Existing::Replace, Fault::DestGainsFile).unwrap_err();
        assert_eq!(err, RestoreError::DestNotEmpty(ws.clone()));
        assert_eq!(names_in(&ws), vec![SAVED_MEANWHILE]);
        assert_eq!(names_in(&root), vec!["ws"]);
        fs::remove_dir_all(&root).unwrap();
    }

    /// Another program saves a file into an empty destination in the
    /// instant step 5 moves it aside: the restore completes, and the old
    /// folder is removed only while empty, so the file is kept in the
    /// holder and reported. A marked folder is removed with its content
    /// (the marker rule).
    #[test]
    fn file_saved_into_the_empty_dest_as_it_moves_aside_is_kept() {
        let root = scratch("gains-during");
        let ws = root.join("ws");
        fs::create_dir(&ws).unwrap();
        let report = restore_new(&ws, Existing::Replace, Fault::OldGainsFile).unwrap();
        assert!(!report.replaced);
        let holder = root.join(format!(".ws.osold-{}-0", std::process::id()));
        assert_eq!(report.leftover.as_deref(), Some(holder.as_path()));
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains("check it before deleting it")
                    && n.contains(&holder.display().to_string())),
            "{:?}",
            report.notes
        );
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        assert_eq!(
            fs::read(holder.join("ws").join(SAVED_MEANWHILE)).unwrap(),
            b"saved while the restore ran"
        );
        fs::remove_dir_all(&root).unwrap();

        let root = scratch("gains-during-marked");
        let ws = earlier_restore(&root);
        let report = restore_new(&ws, Existing::Replace, Fault::OldGainsFile).unwrap();
        assert!(report.replaced);
        assert_eq!(report.leftover, None);
        assert_eq!(names_in(&root), vec!["ws"]);
        fs::remove_dir_all(&root).unwrap();
    }

    /// A crash after step 5's swap of an empty destination, and a file
    /// saved into the old folder before recover() runs: recover finishes
    /// the restore but keeps that folder, and says where it is.
    #[test]
    fn recover_keeps_what_was_saved_into_an_empty_dest() {
        let root = scratch("recover-keeps");
        let ws = root.join("ws");
        fs::create_dir(&ws).unwrap();
        let err = restore_new(&ws, Existing::Replace, Fault::AfterSwap).unwrap_err();
        assert_eq!(err, RestoreError::Injected(Fault::AfterSwap));
        let held = root
            .join(format!(".ws.osold-{}-0", std::process::id()))
            .join("ws");
        fs::write(held.join(SAVED_MEANWHILE), b"mine").unwrap();
        let note = recover(&ws).unwrap().unwrap();
        assert!(
            note.contains("was finished") && note.contains(&held.display().to_string()),
            "{note}"
        );
        assert_eq!(fs::read(held.join(SAVED_MEANWHILE)).unwrap(), b"mine");
        assert!(!root.join(".ws.osrestore.journal").exists());
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        fs::remove_dir_all(&root).unwrap();
    }

    /// The move aside of step 5 failing: "a program may have a file open"
    /// only for the errors an open file gives on Windows; any other error
    /// says what failed. Either way the folder is named once, so a long
    /// path keeps the message short.
    #[test]
    fn move_aside_errors_name_the_cause_and_the_folder_once() {
        let long = std::env::temp_dir().join("d".repeat(240)).join("ws");
        let names = Names::of(&long).unwrap();
        let shown = long.display().to_string();
        let other = move_aside_error(&names, &io::Error::from(io::ErrorKind::NotFound));
        assert!(
            matches!(&other, RestoreError::Io { action, .. } if *action == "move aside"),
            "{other}"
        );
        let denied = move_aside_error(&names, &io::Error::from(io::ErrorKind::PermissionDenied));
        if cfg!(windows) {
            assert!(matches!(denied, RestoreError::InUse { .. }), "{denied}");
            assert!(denied.to_string().contains("close it and try again"));
        } else {
            assert!(matches!(denied, RestoreError::Io { .. }), "{denied}");
        }
        for err in [other, denied] {
            let text = err.to_string();
            assert_eq!(text.matches(&shown).count(), 1, "{text}");
            assert!(!text.contains("a program may") || cfg!(windows), "{text}");
            assert!(text.len() <= shown.len() + 300, "{} {text}", text.len());
        }
    }

    /// Breaks step 4 after the stage is complete, as a crash would: the
    /// stage stays (no journal names it) and the next restore lists it but
    /// never deletes it.
    #[test]
    fn crash_after_staging_leaves_a_stage_that_is_listed_not_deleted() {
        let root = scratch("after-staging");
        let ws = earlier_restore(&root);
        let before = snapshot(&ws);
        let err = restore_new(&ws, Existing::Replace, Fault::CrashAfterStaging).unwrap_err();
        assert_eq!(err, RestoreError::Injected(Fault::CrashAfterStaging));
        assert_eq!(snapshot(&ws), before);
        let stage = root.join(format!(".ws.osrestore-{}-0", std::process::id()));
        assert!(stage.is_dir());
        assert_eq!(recover(&ws).unwrap(), None);
        let report = restore_new(&ws, Existing::Replace, Fault::None).unwrap();
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains(&stage.display().to_string())
                    && n.contains("never deletes them")),
            "{:?}",
            report.notes
        );
        assert_eq!(snapshot(&stage), expected(&new_files(), &new_dirs(), true));
        fs::remove_dir_all(&root).unwrap();
    }

    /// Every fault at every step, for a missing, an empty and a marked
    /// destination: after the fault (and recover() for a crash) the folder
    /// holds exactly the old content or exactly the new, and nothing else
    /// is left beside it.
    #[test]
    fn every_fault_leaves_old_or_new_never_half() {
        let new_ws = expected(&new_files(), &new_dirs(), true);
        for start in ["missing", "empty", "marked"] {
            for fault in Fault::every(new_files().len()) {
                let root = scratch("every-fault");
                let ws = match start {
                    "missing" => root.join("ws"),
                    "empty" => {
                        fs::create_dir(root.join("ws")).unwrap();
                        root.join("ws")
                    }
                    _ => earlier_restore(&root),
                };
                let before = snapshot(&root);
                let result = restore_new(&ws, Existing::Replace, fault);
                if let Ok(report) = &result
                    && let Some(holder) = &report.leftover
                {
                    fs::remove_dir_all(holder).unwrap();
                }
                if fault.is_crash() {
                    let _ = recover(&ws).unwrap();
                }
                if fault == Fault::CrashAfterStaging {
                    let stage = root.join(format!(".ws.osrestore-{}-0", std::process::id()));
                    fs::remove_dir_all(stage).unwrap();
                }
                let after = snapshot(&root);
                let is_old = after == before;
                let is_new = names_in(&root) == vec!["ws"] && snapshot(&ws) == new_ws;
                assert!(
                    is_old || is_new,
                    "{start}, {fault:?}: {result:?}\n{after:#?}"
                );
                // Which one, by fault: a fault before the second rename
                // leaves the old content. A missing destination has no
                // swap, so the swap's faults do not fire there.
                let no_swap = start == "missing"
                    && matches!(
                        fault,
                        Fault::BetweenRenames | Fault::AfterSwap | Fault::RemoveOld
                    );
                let want_new = no_swap || matches!(fault, Fault::AfterSwap | Fault::RemoveOld);
                assert_eq!(is_new, want_new, "{start}, {fault:?}: {result:?}");
                let fired_as_crash = fault.is_crash() && !no_swap;
                assert_eq!(
                    result.is_ok(),
                    want_new && !fired_as_crash,
                    "{start}, {fault:?}: {result:?}"
                );
                fs::remove_dir_all(&root).unwrap();
            }
        }
    }

    #[test]
    fn pre_existing_stage_name_is_skipped_not_deleted() {
        let root = scratch("stage-taken");
        let ws = earlier_restore(&root);
        let pid = std::process::id();
        // Someone's folder and file under the first stage and holder names.
        let stage0 = root.join(format!(".ws.osrestore-{pid}-0"));
        fs::create_dir(&stage0).unwrap();
        fs::write(stage0.join("mine.txt"), b"keep me").unwrap();
        let holder0 = root.join(format!(".ws.osold-{pid}-0"));
        fs::write(&holder0, b"keep me too").unwrap();
        let report = restore_new(&ws, Existing::Replace, Fault::None).unwrap();
        assert!(report.replaced);
        // They look like a restore's leftovers, so they are named, not
        // deleted.
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains(&stage0.display().to_string())),
            "{:?}",
            report.notes
        );
        assert_eq!(fs::read(stage0.join("mine.txt")).unwrap(), b"keep me");
        assert_eq!(fs::read(&holder0).unwrap(), b"keep me too");
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        let mut want = vec![
            format!(".ws.osold-{pid}-0"),
            format!(".ws.osrestore-{pid}-0"),
            "ws".to_owned(),
        ];
        want.sort();
        assert_eq!(names_in(&root), want);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unsafe_tree_refused_before_any_write() {
        let root = scratch("unsafe");
        let ws = root.join("missing-parent").join("ws");
        type Case = (BTreeMap<String, Vec<u8>>, Vec<String>);
        let bad: [Case; 6] = [
            (files(&[("../up.txt", b"x")]), Vec::new()),
            (files(&[("RAPID/x.mod:hidden", b"x")]), Vec::new()),
            (files(&[("a.txt", b"1"), ("A.TXT", b"2")]), Vec::new()),
            (files(&[("HOME/con", b"x")]), Vec::new()),
            (files(&[(MARKER, b"x")]), Vec::new()),
            (
                files(&[("ok.txt", b"x")]),
                vec![".OpenStation-Restore/sub".to_owned()],
            ),
        ];
        for (f, d) in &bad {
            let err =
                restore_tree(&Tree::new(f, d), &ws, Existing::Refuse, &L, Fault::None).unwrap_err();
            assert!(
                matches!(
                    err,
                    RestoreError::UnsafePath { .. } | RestoreError::MarkerInTree { .. }
                ),
                "{err}"
            );
            assert!(err.to_string().contains("nothing was written"), "{err}");
            // Not even the missing parent folder was created.
            assert!(names_in(&root).is_empty(), "{:?}", names_in(&root));
        }
        // Caps, and a replaced content for a path that is not in the tree.
        let f = new_files();
        let small = Limits {
            max_total_bytes: 10,
            ..L
        };
        let err = restore_tree(
            &Tree::new(&f, &[]),
            &ws,
            Existing::Refuse,
            &small,
            Fault::None,
        )
        .unwrap_err();
        assert!(matches!(err, RestoreError::TooLarge { .. }), "{err}");
        let few = Limits {
            max_entries: 3,
            ..L
        };
        let d = new_dirs();
        let err =
            restore_tree(&Tree::new(&f, &d), &ws, Existing::Refuse, &few, Fault::None).unwrap_err();
        assert!(matches!(err, RestoreError::TooLarge { .. }), "{err}");
        let extra = files(&[("typo.txt", b"x")]);
        let tree = Tree {
            replaced: Some(&extra),
            ..Tree::new(&f, &[])
        };
        let err = restore_tree(&tree, &ws, Existing::Refuse, &L, Fault::None).unwrap_err();
        assert_eq!(
            err,
            RestoreError::UnknownReplacement {
                path: "typo.txt".to_owned()
            }
        );
        assert!(names_in(&root).is_empty(), "{:?}", names_in(&root));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn dest_is_a_file_refused() {
        let root = scratch("dest-file");
        let ws = root.join("ws");
        fs::write(&ws, b"a file").unwrap();
        for existing in [Existing::Refuse, Existing::Replace] {
            let err = restore_new(&ws, existing, Fault::None).unwrap_err();
            assert_eq!(err, RestoreError::DestIsFile(ws.clone()));
        }
        assert_eq!(fs::read(&ws).unwrap(), b"a file");
        assert_eq!(names_in(&root), vec!["ws"]);
        let err = restore_new(Path::new("/"), Existing::Refuse, Fault::None).unwrap_err();
        assert!(matches!(err, RestoreError::BadDestination(_)), "{err}");
        fs::remove_dir_all(&root).unwrap();
    }

    /// Breaks the read-back check of step 4: a staged file changed after it
    /// was written is caught before the swap, and the old folder stays.
    #[test]
    fn written_bytes_reverified() {
        let root = scratch("reread");
        let ws = earlier_restore(&root);
        let before = snapshot(&root);
        let err = restore_new(&ws, Existing::Replace, Fault::AlterStagedFile).unwrap_err();
        assert_eq!(
            err,
            RestoreError::Reread {
                dest: ws.clone(),
                path: "controller/RAPID/TASK1/PROGMOD/Main.mod".to_owned()
            }
        );
        assert!(err.to_string().contains("read back"), "{err}");
        assert_eq!(snapshot(&root), before);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn replaced_contents_are_written_in_place_of_the_originals() {
        let root = scratch("replaced");
        let ws = root.join("ws");
        let f = new_files();
        let edit = files(&[("station.ostation", b"edited")]);
        let tree = Tree {
            replaced: Some(&edit),
            ..Tree::new(&f, &[])
        };
        let report = create_tree(&tree, &ws, &L, Fault::None).unwrap();
        assert_eq!(report.files, 3);
        let mut want = f.clone();
        want.insert("station.ostation".to_owned(), b"edited".to_vec());
        // create_tree writes no marker.
        assert_eq!(snapshot(&ws), expected(&want, &[], false));
        // So the folder cannot be replaced later.
        let err = restore_new(&ws, Existing::Replace, Fault::None).unwrap_err();
        assert_eq!(err, RestoreError::NotRestoredHere(ws.clone()));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn recover_acts_only_on_what_the_journal_names() {
        let root = scratch("journal");
        let ws = earlier_restore(&root);
        let journal = root.join(".ws.osrestore.journal");
        // A journal naming folders that are not a restore's own is refused
        // and nothing is touched.
        let victim = root.join("precious");
        fs::create_dir(&victim).unwrap();
        fs::write(victim.join("f.txt"), b"keep").unwrap();
        for text in [
            format!("{JOURNAL_HEAD}\nstage: precious\nold: .ws.osold-1-0\n"),
            format!("{JOURNAL_HEAD}\nstage: .ws.osrestore-1-0\nold: ../precious\n"),
            format!("{JOURNAL_HEAD}\nstage: .ws.osrestore-1-0\n"),
            "something else\n".to_owned(),
        ] {
            fs::write(&journal, &text).unwrap();
            let before = snapshot(&root);
            let err = recover(&ws).unwrap_err();
            assert!(matches!(err, RestoreError::Journal { .. }), "{err}");
            assert!(err.to_string().contains("changed nothing"), "{err}");
            assert_eq!(snapshot(&root), before, "{text}");
            // A restore refuses to go on while such a journal is there.
            assert!(restore_new(&ws, Existing::Replace, Fault::None).is_err());
            assert_eq!(snapshot(&root), before, "{text}");
        }
        // Ambiguous: the destination, the stage and the old folder exist.
        let stage = root.join(".ws.osrestore-1-0");
        let holder = root.join(".ws.osold-1-0");
        fs::create_dir(&stage).unwrap();
        fs::create_dir_all(holder.join("ws")).unwrap();
        fs::write(&journal, journal_text(".ws.osrestore-1-0", ".ws.osold-1-0")).unwrap();
        let before = snapshot(&root);
        let err = recover(&ws).unwrap_err();
        assert!(err.to_string().contains("all exist"), "{err}");
        assert_eq!(snapshot(&root), before);
        // Without the stage, the swap had finished: the old folder goes.
        fs::remove_dir(&stage).unwrap();
        let note = recover(&ws).unwrap().unwrap();
        assert!(note.contains("finished"), "{note}");
        assert!(!holder.exists() && !journal.exists());
        assert_eq!(fs::read(victim.join("f.txt")).unwrap(), b"keep");
        assert_eq!(snapshot(&ws), expected(&old_files(), &[], true));
        fs::remove_dir_all(&root).unwrap();
    }

    /// On Windows a folder holding a file another program has open without
    /// sharing cannot be moved; on Unix it can. Either way the destination
    /// ends complete or as it was, and no stage remains.
    #[cfg(windows)]
    #[test]
    fn locked_file_in_dest_keeps_invariant() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let root = scratch("locked");
        let ws = earlier_restore(&root);
        let before = snapshot(&root);
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(ws.join("old-only.txt"))
            .unwrap();
        let result = restore_new(&ws, Existing::Replace, Fault::None);
        drop(lock);
        let complete = snapshot(&ws) == expected(&new_files(), &new_dirs(), true);
        if let Ok(report) = &result {
            assert!(complete);
            if let Some(holder) = &report.leftover {
                fs::remove_dir_all(holder).unwrap();
            }
            assert_eq!(names_in(&root), vec!["ws"]);
        } else {
            assert_eq!(snapshot(&root), before, "{result:?}");
            // The refusal says what to do.
            let err = result.unwrap_err();
            assert!(matches!(err, RestoreError::InUse { .. }), "{err}");
            assert!(err.to_string().contains("close it and try again"), "{err}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    /// On Unix an open file does not stop a folder from being moved, so the
    /// replace completes.
    #[cfg(unix)]
    #[test]
    fn open_file_in_dest_does_not_block_replace_on_unix() {
        let root = scratch("open-unix");
        let ws = earlier_restore(&root);
        let open = fs::File::open(ws.join("old-only.txt")).unwrap();
        let report = restore_new(&ws, Existing::Replace, Fault::None).unwrap();
        drop(open);
        assert!(report.replaced);
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        assert_eq!(names_in(&root), vec!["ws"]);
        fs::remove_dir_all(&root).unwrap();
    }

    /// A link as the destination is refused; a link inside a replaced
    /// folder is removed as a link, never what it points at.
    fn links_are_never_followed(make_link: impl Fn(&Path, &Path) -> bool) -> bool {
        let root = scratch("links");
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"outside").unwrap();
        let link_dest = root.join("linked-ws");
        if !make_link(&outside, &link_dest) {
            fs::remove_dir_all(&root).unwrap();
            return false;
        }
        for existing in [Existing::Refuse, Existing::Replace] {
            let err = restore_new(&link_dest, existing, Fault::None).unwrap_err();
            assert_eq!(err, RestoreError::DestIsLink(link_dest.clone()));
        }
        let ws = earlier_restore(&root);
        assert!(make_link(&outside, &ws.join("link")));
        restore_new(&ws, Existing::Replace, Fault::None).unwrap();
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside");
        assert_eq!(snapshot(&ws), expected(&new_files(), &new_dirs(), true));
        // Remove the link itself first (never what it points at).
        let _ = fs::remove_dir(&link_dest);
        let _ = fs::remove_file(&link_dest);
        fs::remove_dir_all(&root).unwrap();
        true
    }

    #[cfg(windows)]
    #[test]
    // The skip reason is printed, so a run without junctions says why.
    #[allow(clippy::print_stdout)]
    fn junctions_are_never_followed() {
        let made = links_are_never_followed(|target, link| {
            // A junction needs no administrator rights, unlike a symbolic
            // link; `mklink` is a built-in command of cmd.
            std::process::Command::new("cmd")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(link)
                .arg(target)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        });
        if !made {
            println!("skipped: `mklink /J` could not make a junction on this system");
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_never_followed() {
        assert!(links_are_never_followed(|target, link| {
            std::os::unix::fs::symlink(target, link).is_ok()
        }));
    }
}
