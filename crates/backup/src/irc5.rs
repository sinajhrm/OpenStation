//! Reading and re-emitting RobotWare 6 (IRC5) controller backups.
//!
//! # The layout
//!
//! As observed in RobotStudio-made RobotWare 6.10 backups (reference log in
//! `docs/decisions.md`), a backup is a folder — or a `.tar` of it — with:
//!
//! - `BACKINFO/backinfo.txt`: the index — system id, RobotWare version and
//!   options, and one `>>TASKn: (NAME,,)` section per task listing its
//!   module files (`PROGMOD\Name.mod @ `);
//! - `RAPID/TASKn/PROGMOD/*.mod` and `RAPID/TASKn/SYSMOD/*.sys`: the RAPID
//!   modules, as text;
//! - `SYSPAR/*.cfg`, `HOME/**`, `system.xml` and further `BACKINFO` files.
//!
//! # Honesty boundary
//!
//! This module never *creates* a controller backup. It re-emits one it has
//! read, with the contents of chosen files replaced and **every other byte
//! unchanged**: a folder is copied file for file, a `.tar` is patched in
//! place ([`crate::tar`]). System identity, licenses, safety configuration
//! and system parameters pass through untouched and uninterpreted.
//!
//! Whether a real controller restores an edited backup is outside what this
//! crate can verify; the app labels exports accordingly.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::Path;

use crate::restore::{self, Fault, RestoreError, Tree};
use crate::safe_path::{self, Limits, PathProblem};
use crate::tar::{EntryKind, TarArchive, TarError};

/// Why a backup could not be read or written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Irc5Error {
    /// A file-system operation failed.
    Io {
        /// The path involved.
        path: String,
        /// The operating system's message.
        message: String,
    },
    /// The `.tar` could not be read or patched.
    Tar(TarError),
    /// Neither `BACKINFO/backinfo.txt` nor a `RAPID/TASKn` folder was found.
    NotABackup {
        /// Where the search happened.
        path: String,
    },
    /// The input exceeds the size or file-count guard.
    TooLarge {
        /// Which guard tripped.
        what: &'static str,
    },
    /// The export destination already exists.
    DestinationExists {
        /// The destination.
        path: String,
    },
    /// A replacement names a file the backup does not contain.
    UnknownFile {
        /// The path asked for.
        path: String,
    },
    /// A `.tar` export was asked of a backup that was read from a folder.
    NotFromArchive,
    /// A path in the backup may not be written to disk (checked before
    /// anything is written).
    UnsafePath {
        /// The path inside the backup.
        path: String,
        /// Why.
        problem: PathProblem,
    },
    /// Writing the backup as a folder failed (the restore engine's error;
    /// the destination was left as it was unless the message says
    /// otherwise).
    Write(RestoreError),
}

impl fmt::Display for Irc5Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "{path}: {message}"),
            Self::Tar(e) => write!(f, "{e}"),
            Self::NotABackup { path } => write!(
                f,
                "{path} is not a controller backup: it has neither BACKINFO/backinfo.txt \
                 nor a RAPID/TASKn folder"
            ),
            Self::TooLarge { what } => write!(f, "the backup is too large to read ({what})"),
            Self::DestinationExists { path } => write!(
                f,
                "{path} already exists; choose a new name so that no backup is overwritten"
            ),
            Self::UnknownFile { path } => write!(f, "the backup has no file {path}"),
            Self::NotFromArchive => write!(
                f,
                "this backup was read from a folder, so it is exported as a folder"
            ),
            Self::UnsafePath { path, problem } => write!(
                f,
                "{}; nothing was written",
                safe_path::message(path, problem)
            ),
            Self::Write(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Irc5Error {}

impl From<TarError> for Irc5Error {
    fn from(e: TarError) -> Self {
        Self::Tar(e)
    }
}

fn io_error(path: &Path, e: &std::io::Error) -> Irc5Error {
    Irc5Error::Io {
        path: path.display().to_string(),
        message: e.to_string(),
    }
}

/// What the backup was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// An extracted backup folder.
    Directory,
    /// A `.tar` archive.
    Tar,
}

/// Program or system module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleKind {
    /// A program module (`.mod`).
    Program,
    /// A system module (`.sys`).
    System,
}

/// One RAPID module file of a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleRef {
    /// Path inside the backup, forward slashes
    /// (`RAPID/TASK1/PROGMOD/MainModule.mod`).
    pub path: String,
    /// The file name alone.
    pub file_name: String,
    /// Program or system module.
    pub kind: ModuleKind,
}

/// One task and its modules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInfo {
    /// The task's folder under `RAPID/` (`TASK1`).
    pub dir: String,
    /// The task's name (`T_ROB1`); the folder name when the index gives none.
    pub name: String,
    /// The task's modules: in index order when `backinfo.txt` lists them,
    /// in path order otherwise.
    pub modules: Vec<ModuleRef>,
    /// Modules the index lists but the backup does not contain.
    pub missing: Vec<String>,
}

/// What `BACKINFO/backinfo.txt` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackInfo {
    /// The controller system's id. Private to the cell: never log it.
    pub system_id: Option<String>,
    /// `RobotWare Version:` as written (`6.10.01.00`).
    pub robotware_version: Option<String>,
    /// The other product lines (options, drive system, robot type).
    pub products: Vec<String>,
    /// Task sections: folder, task name, listed module paths (as written,
    /// relative to the task folder).
    pub tasks: Vec<(String, String, Vec<String>)>,
}

impl BackInfo {
    /// Parse the index text. Unknown sections are skipped; nothing here
    /// fails — a damaged index simply yields less.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        enum Section {
            None,
            SystemId,
            Products,
            Task(usize),
        }
        let mut info = Self::default();
        let mut section = Section::None;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix(">>") {
                let (key, tail) = rest.split_once(':').unwrap_or((rest, ""));
                let key = key.trim().to_ascii_uppercase();
                section = if key == "SYSTEM_ID" {
                    Section::SystemId
                } else if key == "PRODUCTS_ID" {
                    Section::Products
                } else if key == "EOF" {
                    break;
                } else if key.starts_with("TASK") {
                    // ">>TASK1: (T_ROB1,,)"
                    let name = tail
                        .trim()
                        .trim_start_matches('(')
                        .split([',', ')'])
                        .next()
                        .unwrap_or("")
                        .trim();
                    let name = if name.is_empty() { key.as_str() } else { name };
                    info.tasks.push((key.clone(), name.to_owned(), Vec::new()));
                    Section::Task(info.tasks.len() - 1)
                } else {
                    Section::None
                };
                continue;
            }
            match section {
                Section::SystemId => {
                    if info.system_id.is_none() {
                        info.system_id = Some(line.to_owned());
                    }
                }
                Section::Products => match line.strip_prefix("RobotWare Version:") {
                    Some(v) => info.robotware_version = Some(v.trim().to_owned()),
                    None => info.products.push(line.to_owned()),
                },
                Section::Task(i) => {
                    // "PROGMOD\MainModule.mod @ " — the part before '@'.
                    let listed = line.split('@').next().unwrap_or("").trim();
                    if !listed.is_empty()
                        && let Some(task) = info.tasks.get_mut(i)
                    {
                        task.2.push(listed.to_owned());
                    }
                }
                Section::None => {}
            }
        }
        info
    }

    /// The robot type line among the products (`IRB 4600-40/2.55 Type C`),
    /// when one is listed.
    #[must_use]
    pub fn robot_type(&self) -> Option<&str> {
        self.products
            .iter()
            .map(String::as_str)
            .find(|p| p.starts_with("IRB ") && !p.contains("Drive System"))
    }
}

/// What an export wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSummary {
    /// Files in the exported backup.
    pub files: usize,
    /// Paths whose content differs from the backup that was read.
    pub changed: Vec<String>,
}

/// What a backup was read from, held in memory ([`Irc5Backup::source`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source<'a> {
    /// The `.tar` file's bytes, exactly as read.
    Tar(&'a [u8]),
    /// A folder (or a copy that has no `.tar` bytes): each path relative to
    /// the folder that was opened is `prefix` followed by a key of `files`
    /// or an entry of `dirs` (folders, so that empty ones are kept). Files
    /// outside `prefix` were not read.
    Folder {
        /// The folder the backup sits in inside the opened folder (`""`,
        /// or `Name/`).
        prefix: &'a str,
        /// Every file under the prefix, by its path below the prefix.
        files: &'a BTreeMap<String, Vec<u8>>,
        /// Every folder under the prefix, by its path below the prefix.
        dirs: &'a [String],
    },
}

/// A controller backup held in memory.
#[derive(Debug, Clone)]
pub struct Irc5Backup {
    kind: SourceKind,
    /// Path prefix of the backup inside its container (`""`, or
    /// `Name/` when the archive or folder wraps the backup in one folder).
    prefix: String,
    /// Logical path → content, for every file under the prefix.
    files: BTreeMap<String, Vec<u8>>,
    /// Logical directory paths (so that empty folders survive an export).
    dirs: Vec<String>,
    archive: Option<TarArchive>,
    info: BackInfo,
    tasks: Vec<TaskInfo>,
}

impl Irc5Backup {
    /// Read a backup from an extracted folder or a `.tar` file.
    ///
    /// # Errors
    /// [`Irc5Error`] — unreadable input, a damaged archive, or something
    /// that is not a controller backup.
    pub fn open(path: &Path) -> Result<Self, Irc5Error> {
        let meta = fs::metadata(path).map_err(|e| io_error(path, &e))?;
        if meta.is_dir() {
            let (files, dirs) = read_tree_limited(path, &Limits::DEFAULT)?;
            Self::assemble(SourceKind::Directory, files, dirs, None, path)
        } else {
            if meta.len() > Limits::DEFAULT.max_archive_bytes {
                return Err(Irc5Error::TooLarge {
                    what: "archive larger than 1 GiB",
                });
            }
            let bytes = fs::read(path).map_err(|e| io_error(path, &e))?;
            Self::from_tar_bytes(bytes, path)
        }
    }

    /// Read a backup from the bytes of a `.tar` (`origin` only labels
    /// errors).
    ///
    /// # Errors
    /// As [`Irc5Backup::open`].
    pub fn from_tar_bytes(bytes: Vec<u8>, origin: &Path) -> Result<Self, Irc5Error> {
        Self::from_tar_bytes_limited(bytes, origin, &Limits::DEFAULT)
    }

    /// [`Irc5Backup::from_tar_bytes`] with explicit caps (tests pass small
    /// ones; every other caller the defaults, which the messages name).
    fn from_tar_bytes_limited(
        bytes: Vec<u8>,
        origin: &Path,
        limits: &Limits,
    ) -> Result<Self, Irc5Error> {
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limits.max_archive_bytes {
            return Err(Irc5Error::TooLarge {
                what: "archive larger than 1 GiB",
            });
        }
        let archive = TarArchive::parse_limited(bytes, limits)?;
        let mut files = BTreeMap::new();
        let mut dirs = Vec::new();
        for entry in archive.entries() {
            match entry.kind {
                EntryKind::File => {
                    files.insert(entry.path.clone(), archive.data(entry).to_vec());
                }
                EntryKind::Directory if !entry.path.is_empty() => dirs.push(entry.path.clone()),
                _ => {}
            }
        }
        Self::assemble(SourceKind::Tar, files, dirs, Some(archive), origin)
    }

    fn assemble(
        kind: SourceKind,
        stored: BTreeMap<String, Vec<u8>>,
        stored_dirs: Vec<String>,
        archive: Option<TarArchive>,
        origin: &Path,
    ) -> Result<Self, Irc5Error> {
        let prefix = find_prefix(&stored).ok_or_else(|| Irc5Error::NotABackup {
            path: origin.display().to_string(),
        })?;
        let strip = |p: &str| -> Option<String> {
            p.get(..prefix.len())
                .filter(|head| head.eq_ignore_ascii_case(&prefix))
                .map(|_| p[prefix.len()..].to_owned())
        };
        let files: BTreeMap<String, Vec<u8>> = stored
            .into_iter()
            .filter_map(|(p, data)| strip(&p).map(|logical| (logical, data)))
            .collect();
        let dirs: Vec<String> = stored_dirs
            .iter()
            .filter_map(|d| strip(d))
            .filter(|d| !d.is_empty())
            .collect();
        let info = find_ci(&files, "BACKINFO/backinfo.txt")
            .and_then(|p| files.get(&p))
            .map(|bytes| BackInfo::parse(&decode_text(bytes).0))
            .unwrap_or_default();
        let tasks = resolve_tasks(&info, &files);
        Ok(Self {
            kind,
            prefix,
            files,
            dirs,
            archive,
            info,
            tasks,
        })
    }

    /// A copy of the backup without some of its files (paths as
    /// [`Irc5Backup::file_paths`] spells them): each one's line is taken
    /// out of its task's list in `BACKINFO/backinfo.txt` too (the rest of
    /// the index is kept byte for byte). An export of the copy writes a new
    /// archive.
    ///
    /// # Errors
    /// [`Irc5Error::UnknownFile`] for a path the backup does not hold.
    pub fn without_files(&self, paths: &[String]) -> Result<Self, Irc5Error> {
        let mut files = self.files.clone();
        let mut dropped = Vec::new();
        for p in paths {
            files
                .remove(p)
                .ok_or_else(|| Irc5Error::UnknownFile { path: p.clone() })?;
            dropped.push(p.replace('\\', "/").to_ascii_lowercase());
        }
        if let Some(index) = find_ci(&files, "BACKINFO/backinfo.txt")
            && let Some(bytes) = files.get(&index)
        {
            let (text, encoding) = decode_text(bytes);
            let mut out = String::with_capacity(text.len());
            let mut task_dir: Option<String> = None;
            for line in text.split_inclusive('\n') {
                let trimmed = line.trim();
                if trimmed.starts_with(">>") {
                    // `>>TASK1: (T_ROB1,,)` opens a task's module list.
                    task_dir = trimmed
                        .strip_prefix(">>")
                        .and_then(|s| s.split(':').next())
                        .filter(|s| s.to_ascii_uppercase().starts_with("TASK"))
                        .map(str::to_owned);
                } else if let Some(dir) = &task_dir {
                    let listed = trimmed.split(" @").next().unwrap_or("").trim();
                    let full = format!("rapid/{dir}/{listed}")
                        .replace('\\', "/")
                        .to_ascii_lowercase();
                    if !listed.is_empty() && dropped.contains(&full) {
                        continue;
                    }
                }
                out.push_str(line);
            }
            if let Some(new) = encode_text(&out, encoding) {
                files.insert(index, new);
            }
        }
        let info = find_ci(&files, "BACKINFO/backinfo.txt")
            .and_then(|p| files.get(&p))
            .map(|bytes| BackInfo::parse(&decode_text(bytes).0))
            .unwrap_or_default();
        let tasks = resolve_tasks(&info, &files);
        Ok(Self {
            kind: self.kind,
            prefix: self.prefix.clone(),
            files,
            dirs: self.dirs.clone(),
            archive: None,
            info,
            tasks,
        })
    }

    /// Folder or `.tar`.
    #[must_use]
    pub fn kind(&self) -> SourceKind {
        self.kind
    }

    /// The parsed index.
    #[must_use]
    pub fn info(&self) -> &BackInfo {
        &self.info
    }

    /// The tasks with their modules.
    #[must_use]
    pub fn tasks(&self) -> &[TaskInfo] {
        &self.tasks
    }

    /// Every file path in the backup, sorted.
    pub fn file_paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    /// A file's content, by its path inside the backup (case-insensitive,
    /// as the controller's file system is).
    #[must_use]
    pub fn file(&self, path: &str) -> Option<&[u8]> {
        let key = find_ci(&self.files, path)?;
        self.files.get(&key).map(Vec::as_slice)
    }

    /// What the backup was read from, as it is held in memory: the bytes of
    /// the `.tar` exactly as read, or the folder's files and folders. Edits
    /// made in OpenStation are not in it (they are replacements given to an
    /// export). A copy without some files ([`Irc5Backup::without_files`])
    /// has no `.tar` bytes and is given as a folder.
    #[must_use]
    pub fn source(&self) -> Source<'_> {
        match &self.archive {
            Some(archive) => Source::Tar(archive.bytes()),
            None => Source::Folder {
                prefix: &self.prefix,
                files: &self.files,
                dirs: &self.dirs,
            },
        }
    }

    /// Check the replacement keys and list the ones that really change
    /// something.
    fn changed(&self, replacements: &BTreeMap<String, Vec<u8>>) -> Result<Vec<String>, Irc5Error> {
        let mut changed = Vec::new();
        for (path, data) in replacements {
            let original = self
                .files
                .get(path)
                .ok_or_else(|| Irc5Error::UnknownFile { path: path.clone() })?;
            if original != data {
                changed.push(path.clone());
            }
        }
        Ok(changed)
    }

    /// Write the backup as a folder at `dest` (which must not exist, or be
    /// an empty folder), with the given files' contents replaced (keys are
    /// paths inside the backup, spelled as [`Irc5Backup::file_paths`] gives
    /// them).
    ///
    /// Written through [`restore::create_tree`]: every path is checked
    /// ([`safe_path::check_all`]) before anything is written, the folder is
    /// staged in a fresh sibling folder (a name that already exists is
    /// skipped, never reused or deleted), every file is read back, and the
    /// folder is moved into place, so a failure leaves no half-written
    /// backup behind. No restore marker is added: the folder holds the
    /// backup's files only.
    ///
    /// # Errors
    /// [`Irc5Error::DestinationExists`], [`Irc5Error::UnknownFile`],
    /// [`Irc5Error::UnsafePath`], or [`Irc5Error::Write`].
    pub fn export_dir(
        &self,
        dest: &Path,
        replacements: &BTreeMap<String, Vec<u8>>,
    ) -> Result<ExportSummary, Irc5Error> {
        self.export_dir_with(dest, replacements, Fault::None)
    }

    /// [`Irc5Backup::export_dir`] with a test fault.
    fn export_dir_with(
        &self,
        dest: &Path,
        replacements: &BTreeMap<String, Vec<u8>>,
        fault: Fault,
    ) -> Result<ExportSummary, Irc5Error> {
        let changed = self.changed(replacements)?;
        let tree = Tree {
            replaced: Some(replacements),
            ..Tree::new(&self.files, &self.dirs)
        };
        match restore::create_tree(&tree, dest, &Limits::DEFAULT, fault) {
            Ok(_) => Ok(ExportSummary {
                files: self.files.len(),
                changed,
            }),
            Err(RestoreError::UnsafePath { path, problem }) => {
                Err(Irc5Error::UnsafePath { path, problem })
            }
            Err(RestoreError::DestNotEmpty(_) | RestoreError::DestIsFile(_)) => {
                Err(Irc5Error::DestinationExists {
                    path: dest.display().to_string(),
                })
            }
            Err(e) => Err(Irc5Error::Write(e)),
        }
    }

    /// Write the backup as a `.tar` at `dest` (which must not exist): the
    /// archive that was read, patched in place — only the replaced files'
    /// data and their size/checksum header fields differ. A backup read
    /// from a folder is written as a new archive of its tree.
    ///
    /// # Errors
    /// As [`Irc5Backup::export_dir`]; a path too long for a tar header.
    pub fn export_tar(
        &self,
        dest: &Path,
        replacements: &BTreeMap<String, Vec<u8>>,
    ) -> Result<ExportSummary, Irc5Error> {
        let changed = self.changed(replacements)?;
        refuse_existing(dest)?;
        let Some(archive) = self.archive.as_ref() else {
            // Read from a folder: a new archive of the same tree.
            let mut members: Vec<(String, Option<&[u8]>)> = Vec::new();
            for dir in &self.dirs {
                members.push((format!("{}{dir}/", self.prefix), None));
            }
            for (logical, original) in &self.files {
                let data = replacements.get(logical).unwrap_or(original);
                members.push((format!("{}{logical}", self.prefix), Some(data.as_slice())));
            }
            let borrowed: Vec<(&str, Option<&[u8]>)> =
                members.iter().map(|(p, d)| (p.as_str(), *d)).collect();
            let bytes = crate::tar::build(&borrowed)?;
            return write_atomically(dest, &bytes).map(|()| ExportSummary {
                files: self.files.len(),
                changed,
            });
        };
        // Stored path = prefix (as spelled in the archive) + logical path.
        let mut stored = BTreeMap::new();
        for (logical, data) in replacements {
            let wanted = format!("{}{logical}", self.prefix);
            let actual = archive
                .entries()
                .iter()
                .find(|e| e.kind == EntryKind::File && e.path.eq_ignore_ascii_case(&wanted))
                .ok_or_else(|| Irc5Error::UnknownFile {
                    path: logical.clone(),
                })?;
            stored.insert(actual.path.clone(), data.clone());
        }
        let bytes = archive.with_replacements(&stored)?;
        write_atomically(dest, &bytes).map(|()| ExportSummary {
            files: self.files.len(),
            changed,
        })
    }
}

/// Write `bytes` to a fresh file beside `dest`, then rename: a failure
/// leaves no file, and only that fresh file is ever removed.
fn write_atomically(dest: &Path, bytes: &[u8]) -> Result<(), Irc5Error> {
    create_parent(dest)?;
    let (staging, mut file) =
        safe_path::create_staging_file(dest).map_err(|e| io_error(dest, &e))?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written
        .map_err(|e| io_error(&staging, &e))
        .and_then(|()| fs::rename(&staging, dest).map_err(|e| io_error(dest, &e)));
    if result.is_err() {
        let _ = fs::remove_file(&staging);
    }
    result
}

/// Create the folders above `dest` that do not exist yet: an export may
/// name a destination in a new folder (the staging name sits beside it).
fn create_parent(dest: &Path) -> Result<(), Irc5Error> {
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| io_error(parent, &e))?;
    }
    Ok(())
}

fn refuse_existing(dest: &Path) -> Result<(), Irc5Error> {
    if dest.exists() {
        return Err(Irc5Error::DestinationExists {
            path: dest.display().to_string(),
        });
    }
    Ok(())
}

/// The path prefix under which the backup's own layout starts: `""` when
/// the container *is* the backup, `Folder/` when it wraps it once.
fn find_prefix(files: &BTreeMap<String, Vec<u8>>) -> Option<String> {
    const INDEX: &str = "backinfo/backinfo.txt";
    let by_index = files.keys().find_map(|p| {
        let lower = p.to_ascii_lowercase();
        let head = lower.strip_suffix(INDEX)?;
        (head.is_empty() || head.ends_with('/')).then(|| p[..head.len()].to_owned())
    });
    by_index.or_else(|| {
        // No index: accept a RAPID/TASKn/ folder as evidence.
        files.keys().find_map(|p| {
            let lower = p.to_ascii_lowercase();
            let at = lower.find("rapid/task")?;
            (at == 0 || lower.as_bytes().get(at - 1) == Some(&b'/')).then(|| p[..at].to_owned())
        })
    })
}

/// The stored spelling of `path`, matched case-insensitively.
fn find_ci(files: &BTreeMap<String, Vec<u8>>, path: &str) -> Option<String> {
    if files.contains_key(path) {
        return Some(path.to_owned());
    }
    files.keys().find(|k| k.eq_ignore_ascii_case(path)).cloned()
}

fn module_ref(path: &str) -> ModuleRef {
    let file_name = path.rsplit('/').next().unwrap_or(path).to_owned();
    let lower = path.to_ascii_lowercase();
    let kind = if lower.ends_with(".sys") || lower.contains("/sysmod/") {
        ModuleKind::System
    } else {
        ModuleKind::Program
    };
    ModuleRef {
        path: path.to_owned(),
        file_name,
        kind,
    }
}

/// Tasks from the index, or — without a usable index — from the folders.
fn resolve_tasks(info: &BackInfo, files: &BTreeMap<String, Vec<u8>>) -> Vec<TaskInfo> {
    let mut tasks = Vec::new();
    for (dir, name, listed) in &info.tasks {
        let mut modules = Vec::new();
        let mut missing = Vec::new();
        for item in listed {
            let logical = format!("RAPID/{dir}/{}", item.replace('\\', "/"));
            match find_ci(files, &logical) {
                Some(found) => modules.push(module_ref(&found)),
                None => missing.push(item.clone()),
            }
        }
        tasks.push(TaskInfo {
            dir: dir.clone(),
            name: name.clone(),
            modules,
            missing,
        });
    }
    if tasks.iter().any(|t| !t.modules.is_empty()) {
        return tasks;
    }
    // Fallback: every *.mod / *.sys under RAPID/<TASK>/.
    let mut by_dir: BTreeMap<String, Vec<ModuleRef>> = BTreeMap::new();
    for path in files.keys() {
        let lower = path.to_ascii_lowercase();
        if !lower.starts_with("rapid/") || !(lower.ends_with(".mod") || lower.ends_with(".sys")) {
            continue;
        }
        if let Some(dir) = path.split('/').nth(1) {
            by_dir
                .entry(dir.to_owned())
                .or_default()
                .push(module_ref(path));
        }
    }
    by_dir
        .into_iter()
        .map(|(dir, modules)| TaskInfo {
            name: dir.clone(),
            dir,
            modules,
            missing: Vec::new(),
        })
        .collect()
}

/// Every file (relative path with forward slashes → content) and every
/// directory under `root`. Symbolic links are not followed.
///
/// The caps count what is really read (a file that grows after it was
/// listed cannot slip past them) and count folders as well as files. Every
/// caller but the tests passes [`Limits::DEFAULT`], which the messages name.
#[allow(clippy::type_complexity)]
fn read_tree_limited(
    root: &Path,
    limits: &Limits,
) -> Result<(BTreeMap<String, Vec<u8>>, Vec<String>), Irc5Error> {
    let mut files = BTreeMap::new();
    let mut dirs = Vec::new();
    let mut total: u64 = 0;
    let mut pending = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = pending.pop() {
        let listing = fs::read_dir(&dir).map_err(|e| io_error(&dir, &e))?;
        for item in listing {
            let item = item.map_err(|e| io_error(&dir, &e))?;
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            let rel_path = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let meta = fs::symlink_metadata(&path).map_err(|e| io_error(&path, &e))?;
            if (meta.is_dir() || meta.is_file()) && files.len() + dirs.len() >= limits.max_entries {
                return Err(Irc5Error::TooLarge {
                    what: "more than 50 000 files and folders",
                });
            }
            if meta.is_dir() {
                dirs.push(rel_path.clone());
                pending.push((path, rel_path));
            } else if meta.is_file() {
                let remaining = limits.max_total_bytes.saturating_sub(total);
                let cap = remaining.min(limits.max_file_bytes);
                let mut data = Vec::new();
                fs::File::open(&path)
                    .and_then(|f| f.take(cap.saturating_add(1)).read_to_end(&mut data))
                    .map_err(|e| io_error(&path, &e))?;
                let read = u64::try_from(data.len()).unwrap_or(u64::MAX);
                if read > cap {
                    return Err(Irc5Error::TooLarge {
                        what: if read > remaining {
                            "folder larger than 1 GiB"
                        } else {
                            "a file larger than 1 GiB"
                        },
                    });
                }
                total = total.saturating_add(read);
                files.insert(rel_path, data);
            }
        }
    }
    dirs.sort();
    Ok((files, dirs))
}

/// How a text file's bytes map to characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    /// UTF-8 without a byte-order mark (plain ASCII included).
    Utf8,
    /// UTF-8 with a byte-order mark.
    Utf8Bom,
    /// One byte per character (ISO 8859-1): used for bytes that are not
    /// valid UTF-8, so that every file round-trips exactly.
    Latin1,
}

/// Decode a text file, remembering how to write it back unchanged.
#[must_use]
pub fn decode_text(bytes: &[u8]) -> (String, TextEncoding) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF])
        && let Ok(text) = std::str::from_utf8(rest)
    {
        return (text.to_owned(), TextEncoding::Utf8Bom);
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_owned(), TextEncoding::Utf8),
        Err(_) => (
            bytes.iter().map(|&b| char::from(b)).collect(),
            TextEncoding::Latin1,
        ),
    }
}

/// Encode text the way it was read. `None` when the text now holds a
/// character the one-byte encoding cannot represent.
#[must_use]
pub fn encode_text(text: &str, encoding: TextEncoding) -> Option<Vec<u8>> {
    match encoding {
        TextEncoding::Utf8 => Some(text.as_bytes().to_vec()),
        TextEncoding::Utf8Bom => {
            let mut out = vec![0xEF, 0xBB, 0xBF];
            out.extend_from_slice(text.as_bytes());
            Some(out)
        }
        TextEncoding::Latin1 => text
            .chars()
            .map(|c| u8::try_from(u32::from(c)).ok())
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::tar::testkit::{Dialect, archive};
    use std::path::PathBuf;

    // A synthetic backup: invented names and values, the real layout.
    const INDEX: &str = "#\r\n# Generated backup file, do not edit.\r\n#\r\n\
        >>SYSTEM_ID:\r\n9999-000001\r\n\r\n\
        >>PRODUCTS_ID:\r\nRobotWare Version: 6.10.01.00\r\n\r\n  English\r\n  \
        Drive System IRB 460/640/660/760/4600/66xx/6700\r\n  IRB 4600-40/2.55 Type C\r\n\r\n\
        >>HOME:\r\nAll public files and directories\r\n\r\n\
        >>SYSPAR:\r\nSYS.cfg\r\nEIO.cfg\r\n\r\n\r\n\
        >>TASK1: (T_ROB1,,)\r\nPROGMOD\\Cuts.mod @ \r\nSYSMOD\\user.sys @ \r\n\
        PROGMOD\\MainModule.mod @ \r\nPROGMOD\\Gone.mod @ \r\n\r\n\
        >>TASK2: (T_AUX,,)\r\nSYSMOD\\user.sys @ \r\n\r\n\r\n>>EOF:\r\n";
    const MAIN: &[u8] =
        b"MODULE MainModule\r\n    PROC main()\r\n        Cut1;\r\n    ENDPROC\r\nENDMODULE\r\n";
    const CUTS: &[u8] = b"MODULE Cuts\r\n    PROC Cut1()\r\n    ENDPROC\r\nENDMODULE\r\n";
    const USER: &[u8] = b"\r\nMODULE user (SYSMODULE)\r\nENDMODULE\r\n";

    fn members(prefix: &str) -> Vec<(String, Option<&'static [u8]>)> {
        let p = |s: &str| format!("{prefix}{s}");
        vec![
            (p("BACKINFO/"), None),
            (p("BACKINFO/backinfo.txt"), Some(INDEX.as_bytes())),
            (p("HOME/"), None),
            (p("HOME/New folder/"), None),
            (p("RAPID/TASK1/PROGMOD/Cuts.mod"), Some(CUTS)),
            (p("RAPID/TASK1/PROGMOD/MainModule.mod"), Some(MAIN)),
            (p("RAPID/TASK1/SYSMOD/user.sys"), Some(USER)),
            (p("RAPID/TASK2/SYSMOD/user.sys"), Some(USER)),
            (p("SYSPAR/EIO.cfg"), Some(b"EIO:CFG_1.0::\r\n")),
            (p("system.xml"), Some(b"<SystemProperties/>")),
        ]
    }

    fn tar_bytes(prefix: &str) -> Vec<u8> {
        let owned = members(prefix);
        let borrowed: Vec<(&str, Option<&[u8]>)> =
            owned.iter().map(|(p, d)| (p.as_str(), *d)).collect();
        archive(&borrowed, Dialect::V7Spaces)
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-irc5-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_folder(root: &Path) {
        for (path, data) in members("") {
            let full = root.join(&path);
            match data {
                None => fs::create_dir_all(&full).unwrap(),
                Some(bytes) => {
                    fs::create_dir_all(full.parent().unwrap()).unwrap();
                    fs::write(&full, bytes).unwrap();
                }
            }
        }
    }

    fn check_structure(backup: &Irc5Backup) {
        let info = backup.info();
        assert_eq!(info.system_id.as_deref(), Some("9999-000001"));
        assert_eq!(info.robotware_version.as_deref(), Some("6.10.01.00"));
        assert_eq!(info.robot_type(), Some("IRB 4600-40/2.55 Type C"));
        let tasks = backup.tasks();
        assert_eq!(tasks.len(), 2);
        assert_eq!(
            (tasks[0].dir.as_str(), tasks[0].name.as_str()),
            ("TASK1", "T_ROB1")
        );
        let listed: Vec<(&str, ModuleKind)> = tasks[0]
            .modules
            .iter()
            .map(|m| (m.path.as_str(), m.kind))
            .collect();
        assert_eq!(
            listed,
            vec![
                ("RAPID/TASK1/PROGMOD/Cuts.mod", ModuleKind::Program),
                ("RAPID/TASK1/SYSMOD/user.sys", ModuleKind::System),
                ("RAPID/TASK1/PROGMOD/MainModule.mod", ModuleKind::Program),
            ]
        );
        assert_eq!(tasks[0].missing, vec!["PROGMOD\\Gone.mod".to_owned()]);
        assert_eq!(tasks[1].name, "T_AUX");
        assert_eq!(
            backup.file("rapid/task1/progmod/mainmodule.MOD"),
            Some(MAIN)
        );
        assert_eq!(backup.file("RAPID/TASK1/PROGMOD/Nope.mod"), None);
    }

    #[test]
    fn a_tar_backup_is_read() {
        let backup = Irc5Backup::from_tar_bytes(tar_bytes(""), Path::new("mem.tar")).unwrap();
        assert_eq!(backup.kind(), SourceKind::Tar);
        check_structure(&backup);
    }

    #[test]
    fn a_wrapping_folder_inside_the_archive_is_seen_through() {
        let backup =
            Irc5Backup::from_tar_bytes(tar_bytes("./MyCell_Backup/"), Path::new("mem.tar"))
                .unwrap();
        check_structure(&backup);
    }

    #[test]
    fn a_folder_backup_is_read() {
        let root = scratch("read-dir");
        write_folder(&root);
        let backup = Irc5Backup::open(&root).unwrap();
        assert_eq!(backup.kind(), SourceKind::Directory);
        check_structure(&backup);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn source_gives_the_tar_bytes_or_the_folder_tree() {
        // A `.tar`: its bytes exactly as read.
        let bytes = tar_bytes("./MyCell_Backup/");
        let backup = Irc5Backup::from_tar_bytes(bytes.clone(), Path::new("mem.tar")).unwrap();
        assert_eq!(backup.source(), Source::Tar(&bytes));
        // A folder: the files and folders below the opened folder.
        let root = scratch("source-dir");
        write_folder(&root);
        let backup = Irc5Backup::open(&root).unwrap();
        let Source::Folder {
            prefix,
            files,
            dirs,
        } = backup.source()
        else {
            panic!("a folder backup gave its source as a .tar");
        };
        assert_eq!(prefix, "");
        assert_eq!(files.len(), 7);
        assert_eq!(files["RAPID/TASK1/PROGMOD/MainModule.mod"], MAIN);
        assert!(dirs.iter().any(|d| d == "HOME/New folder"), "{dirs:?}");
        // A copy without some files has no `.tar` bytes: given as a folder
        // tree under the archive's wrapping folder.
        let copy = Irc5Backup::from_tar_bytes(bytes, Path::new("mem.tar"))
            .unwrap()
            .without_files(&["RAPID/TASK1/PROGMOD/Cuts.mod".to_owned()])
            .unwrap();
        let Source::Folder { prefix, files, .. } = copy.source() else {
            panic!("a copy gave .tar bytes");
        };
        assert_eq!(prefix, "MyCell_Backup/");
        assert!(!files.contains_key("RAPID/TASK1/PROGMOD/Cuts.mod"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn without_an_index_the_task_folders_are_scanned() {
        let owned: Vec<(String, Option<&[u8]>)> = members("")
            .into_iter()
            .filter(|(p, _)| !p.starts_with("BACKINFO"))
            .collect();
        let borrowed: Vec<(&str, Option<&[u8]>)> =
            owned.iter().map(|(p, d)| (p.as_str(), *d)).collect();
        let backup =
            Irc5Backup::from_tar_bytes(archive(&borrowed, Dialect::Ustar), Path::new("m.tar"))
                .unwrap();
        assert_eq!(backup.info(), &BackInfo::default());
        let tasks = backup.tasks();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].name, "TASK1");
        assert_eq!(tasks[0].modules.len(), 3);
    }

    #[test]
    fn something_else_is_not_a_backup() {
        let bytes = archive(&[("notes/readme.txt", Some(b"hi"))], Dialect::Ustar);
        assert!(matches!(
            Irc5Backup::from_tar_bytes(bytes, Path::new("x.tar")),
            Err(Irc5Error::NotABackup { .. })
        ));
        assert!(matches!(
            Irc5Backup::from_tar_bytes(vec![1, 2, 3], Path::new("x.tar")),
            Err(Irc5Error::Tar(_))
        ));
    }

    #[test]
    fn tar_export_changes_only_the_edited_module() {
        let root = scratch("tar-export");
        let original = tar_bytes("");
        let backup = Irc5Backup::from_tar_bytes(original.clone(), Path::new("mem.tar")).unwrap();
        let edited =
            b"MODULE Cuts\r\n    PROC Cut1()\r\n        Stop;\r\n    ENDPROC\r\nENDMODULE\r\n";
        let mut repl = BTreeMap::new();
        repl.insert("RAPID/TASK1/PROGMOD/Cuts.mod".to_owned(), edited.to_vec());
        // An identical "replacement" is not reported as a change.
        repl.insert(
            "RAPID/TASK1/PROGMOD/MainModule.mod".to_owned(),
            MAIN.to_vec(),
        );
        let dest = root.join("out.tar");
        let summary = backup.export_tar(&dest, &repl).unwrap();
        assert_eq!(
            summary.changed,
            vec!["RAPID/TASK1/PROGMOD/Cuts.mod".to_owned()]
        );
        assert_eq!(summary.files, 7);

        let again = Irc5Backup::open(&dest).unwrap();
        check_structure(&again);
        assert_eq!(
            again.file("RAPID/TASK1/PROGMOD/Cuts.mod"),
            Some(&edited[..])
        );
        for path in backup.file_paths().filter(|p| !p.ends_with("Cuts.mod")) {
            assert_eq!(again.file(path), backup.file(path), "{path} changed");
        }
        // No leftovers, and a second export refuses to overwrite.
        assert!(!root.join("out.tar.partial").exists());
        assert!(matches!(
            backup.export_tar(&dest, &repl),
            Err(Irc5Error::DestinationExists { .. })
        ));
        // With nothing replaced the archive is reproduced bit for bit.
        let same = root.join("same.tar");
        backup.export_tar(&same, &BTreeMap::new()).unwrap();
        assert_eq!(fs::read(&same).unwrap(), original);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn folder_export_copies_everything_and_keeps_empty_folders() {
        let root = scratch("dir-export");
        let src = root.join("src");
        write_folder(&src);
        let backup = Irc5Backup::open(&src).unwrap();
        let mut repl = BTreeMap::new();
        repl.insert(
            "RAPID/TASK1/PROGMOD/Cuts.mod".to_owned(),
            b"MODULE Cuts\r\nENDMODULE\r\n".to_vec(),
        );
        let dest = root.join("exported");
        let summary = backup.export_dir(&dest, &repl).unwrap();
        assert_eq!(summary.changed.len(), 1);
        assert!(dest.join("HOME/New folder").is_dir());
        assert_eq!(
            fs::read(dest.join("RAPID/TASK1/PROGMOD/Cuts.mod")).unwrap(),
            b"MODULE Cuts\r\nENDMODULE\r\n"
        );
        assert_eq!(
            fs::read(dest.join("BACKINFO/backinfo.txt")).unwrap(),
            INDEX.as_bytes()
        );
        let again = Irc5Backup::open(&dest).unwrap();
        check_structure(&again);
        assert!(!root.join("exported.partial").exists());
        assert!(matches!(
            backup.export_dir(&dest, &repl),
            Err(Irc5Error::DestinationExists { .. })
        ));
        // A folder-sourced backup is written as a new archive of its tree,
        // which opens again with the same files and empty folders.
        let tar = root.join("x.tar");
        let summary = backup.export_tar(&tar, &repl).unwrap();
        assert_eq!(summary.changed.len(), 1);
        let from_tar = Irc5Backup::open(&tar).unwrap();
        check_structure(&from_tar);
        assert_eq!(
            from_tar.file("RAPID/TASK1/PROGMOD/Cuts.mod"),
            Some(&b"MODULE Cuts\r\nENDMODULE\r\n"[..])
        );
        assert_eq!(
            from_tar.file("BACKINFO/backinfo.txt"),
            Some(INDEX.as_bytes())
        );
        assert!(from_tar.dirs.iter().any(|d| d == "HOME/New folder"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_tar_backup_can_also_be_exported_as_a_folder() {
        let root = scratch("tar-to-dir");
        let backup =
            Irc5Backup::from_tar_bytes(tar_bytes("Wrapped/"), Path::new("mem.tar")).unwrap();
        let dest = root.join("as-folder");
        backup.export_dir(&dest, &BTreeMap::new()).unwrap();
        assert_eq!(
            fs::read(dest.join("RAPID/TASK1/PROGMOD/MainModule.mod")).unwrap(),
            MAIN
        );
        assert!(dest.join("HOME/New folder").is_dir());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unknown_replacements_are_refused_before_anything_is_written() {
        let root = scratch("unknown");
        let backup = Irc5Backup::from_tar_bytes(tar_bytes(""), Path::new("mem.tar")).unwrap();
        let mut repl = BTreeMap::new();
        repl.insert("RAPID/TASK1/PROGMOD/Typo.mod".to_owned(), Vec::new());
        let dest = root.join("never");
        assert!(matches!(
            backup.export_dir(&dest, &repl),
            Err(Irc5Error::UnknownFile { .. })
        ));
        assert!(!dest.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn text_round_trips_in_every_encoding() {
        for (bytes, encoding) in [
            (&b"MODULE a\r\nENDMODULE\r\n"[..], TextEncoding::Utf8),
            (
                &[0xEF, 0xBB, 0xBF, b'a', 0xC3, 0xA9][..],
                TextEncoding::Utf8Bom,
            ),
            (&[b'a', 0xE9, b'\r', b'\n'][..], TextEncoding::Latin1),
        ] {
            let (text, found) = decode_text(bytes);
            assert_eq!(found, encoding);
            assert_eq!(encode_text(&text, found).as_deref(), Some(bytes));
        }
        assert_eq!(encode_text("\u{4e2d}", TextEncoding::Latin1), None);
    }

    /// The names in `dir`, sorted (to see what an export left behind).
    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The synthetic backup with extra file members, as a `.tar` in memory.
    fn backup_with(extra: &[(&str, &'static [u8])]) -> Irc5Backup {
        let mut owned = members("");
        owned.extend(extra.iter().map(|(p, d)| ((*p).to_owned(), Some(*d))));
        let borrowed: Vec<(&str, Option<&[u8]>)> =
            owned.iter().map(|(p, d)| (p.as_str(), *d)).collect();
        Irc5Backup::from_tar_bytes(archive(&borrowed, Dialect::Ustar), Path::new("m.tar")).unwrap()
    }

    #[test]
    fn export_refuses_unsafe_names_before_writing() {
        let root = scratch("unsafe-names");
        for (extra, want) in [
            (
                &[("HOME/aux.txt", &b"x"[..])][..],
                PathProblem::Reserved("aux.txt".to_owned()),
            ),
            (
                &[("HOME/notes.txt:hidden", &b"x"[..])][..],
                PathProblem::Colon,
            ),
            (
                &[("HOME/a.txt", &b"1"[..]), ("HOME/A.TXT", &b"2"[..])][..],
                PathProblem::Duplicate("HOME/A.TXT".to_owned()),
            ),
        ] {
            // Reading stays tolerant: the backup opens.
            let backup = backup_with(extra);
            let dest = root.join("out");
            let err = backup.export_dir(&dest, &BTreeMap::new()).unwrap_err();
            match &err {
                Irc5Error::UnsafePath { problem, .. } => assert_eq!(problem, &want),
                other => panic!("{other}"),
            }
            assert!(err.to_string().contains("nothing was written"), "{err}");
            // Nothing at all was written: no destination, no staging folder.
            assert!(listing(&root).is_empty(), "{:?}", listing(&root));
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_never_deletes_existing_partial() {
        let root = scratch("existing-partial");
        let backup = Irc5Backup::from_tar_bytes(tar_bytes(""), Path::new("mem.tar")).unwrap();
        // Paths that look like staging names but belong to someone else:
        // the old fixed name and the first unique name of each kind.
        let pid = std::process::id();
        let keep = |p: &Path| {
            fs::create_dir_all(p).unwrap();
            fs::write(p.join("mine.txt"), b"keep me").unwrap();
        };
        let old_dir = root.join("out.partial");
        let first_dir = root.join(format!(".out.partial-{pid}-0"));
        keep(&old_dir);
        keep(&first_dir);
        let old_file = root.join("out.tar.partial");
        let first_file = root.join(format!(".out.tar.partial-{pid}-0"));
        fs::write(&old_file, b"keep me").unwrap();
        fs::write(&first_file, b"keep me").unwrap();

        backup
            .export_dir(&root.join("out"), &BTreeMap::new())
            .unwrap();
        backup
            .export_tar(&root.join("out.tar"), &BTreeMap::new())
            .unwrap();
        // A failed export leaves them too.
        let bad = backup_with(&[("HOME/con", b"x")]);
        assert!(
            bad.export_dir(&root.join("out2"), &BTreeMap::new())
                .is_err()
        );

        assert_eq!(fs::read(old_dir.join("mine.txt")).unwrap(), b"keep me");
        assert_eq!(fs::read(first_dir.join("mine.txt")).unwrap(), b"keep me");
        assert_eq!(fs::read(&old_file).unwrap(), b"keep me");
        assert_eq!(fs::read(&first_file).unwrap(), b"keep me");
        // The exports are complete and no staging of theirs is left.
        check_structure(&Irc5Backup::open(&root.join("out")).unwrap());
        assert_eq!(fs::read(root.join("out.tar")).unwrap(), tar_bytes(""));
        let mut want = vec![
            format!(".out.partial-{pid}-0"),
            format!(".out.tar.partial-{pid}-0"),
            "out".to_owned(),
            "out.partial".to_owned(),
            "out.tar".to_owned(),
            "out.tar.partial".to_owned(),
        ];
        want.sort();
        assert_eq!(listing(&root), want);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_into_missing_parent_folder() {
        let root = scratch("missing-parent");
        let backup = Irc5Backup::from_tar_bytes(tar_bytes(""), Path::new("mem.tar")).unwrap();
        // Neither `new_sub` nor `deeper` exists yet.
        let dest = root.join("new_sub").join("deeper").join("out");
        backup.export_dir(&dest, &BTreeMap::new()).unwrap();
        check_structure(&Irc5Backup::open(&dest).unwrap());
        let tar = root.join("tar_sub").join("out.tar");
        backup.export_tar(&tar, &BTreeMap::new()).unwrap();
        assert_eq!(fs::read(&tar).unwrap(), tar_bytes(""));
        // Only the destinations: no staging of theirs is left.
        assert_eq!(listing(&root.join("new_sub").join("deeper")), vec!["out"]);
        assert_eq!(listing(&root.join("tar_sub")), vec!["out.tar"]);
        fs::remove_dir_all(&root).unwrap();
    }

    /// A folder export goes through the restore engine: every fault leaves
    /// the destination complete or absent, an empty folder is used, and the
    /// backup gets no restore marker (it holds its own files only).
    #[test]
    fn export_dir_is_all_or_nothing_and_unmarked() {
        let root = scratch("export-faults");
        let backup = Irc5Backup::from_tar_bytes(tar_bytes(""), Path::new("mem.tar")).unwrap();
        let pid = std::process::id();
        for fault in Fault::every(backup.files.len()) {
            let dest = root.join("out");
            let result = backup.export_dir_with(&dest, &BTreeMap::new(), fault);
            if fault == Fault::CrashAfterStaging {
                fs::remove_dir_all(root.join(format!(".out.osrestore-{pid}-0"))).unwrap();
            }
            match result {
                Ok(summary) => {
                    assert_eq!(summary.files, 7, "{fault:?}");
                    check_structure(&Irc5Backup::open(&dest).unwrap());
                    assert_eq!(listing(&root), vec!["out"], "{fault:?}");
                    fs::remove_dir_all(&dest).unwrap();
                }
                Err(e) => {
                    // A staged file altered after it was written is caught
                    // by the read-back, which names it.
                    let want = if fault == Fault::AlterStagedFile {
                        RestoreError::Reread {
                            dest: dest.clone(),
                            path: "BACKINFO/backinfo.txt".to_owned(),
                        }
                    } else {
                        RestoreError::Injected(fault)
                    };
                    assert_eq!(e, Irc5Error::Write(want));
                    assert!(listing(&root).is_empty(), "{fault:?}: {:?}", listing(&root));
                }
            }
        }
        let dest = root.join("empty");
        fs::create_dir(&dest).unwrap();
        backup.export_dir(&dest, &BTreeMap::new()).unwrap();
        let again = Irc5Backup::open(&dest).unwrap();
        check_structure(&again);
        assert_eq!(again.files, backup.files);
        assert!(!dest.join(restore::MARKER).exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_merges_folders_differing_in_case() {
        let root = scratch("folder-case");
        let mut owned = members("");
        // A second spelling of HOME/ and the same folder listed twice.
        owned.push(("Home/".to_owned(), None));
        owned.push(("HOME/".to_owned(), None));
        let borrowed: Vec<(&str, Option<&[u8]>)> =
            owned.iter().map(|(p, d)| (p.as_str(), *d)).collect();
        let backup =
            Irc5Backup::from_tar_bytes(archive(&borrowed, Dialect::Ustar), Path::new("m.tar"))
                .unwrap();
        let dest = root.join("out");
        backup.export_dir(&dest, &BTreeMap::new()).unwrap();
        check_structure(&Irc5Backup::open(&dest).unwrap());
        fs::remove_dir_all(&root).unwrap();
    }

    /// The byte caps are checked against what is read. A file that grows
    /// between the folder listing and the read (the case where that differs
    /// from the size on disk) cannot be simulated portably, so here every
    /// file's size on disk equals what is read: these assertions pin the
    /// cap boundaries and the folder count, not the source of the byte
    /// count.
    #[test]
    fn folder_caps_count_bytes_and_folders() {
        let root = scratch("folder-cap");
        // 2 folders, 3 files, 4 + 5 + 6 = 15 bytes.
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("one.txt"), b"1234").unwrap();
        fs::write(root.join("a/two.txt"), b"12345").unwrap();
        fs::write(root.join("a/b/three.txt"), b"123456").unwrap();
        let caps = |total: u64, file: u64, entries: usize| Limits {
            max_total_bytes: total,
            max_file_bytes: file,
            max_entries: entries,
            ..Limits::DEFAULT
        };
        let (files, dirs) = read_tree_limited(&root, &caps(15, 6, 5)).unwrap();
        assert_eq!((files.len(), dirs.len()), (3, 2));
        assert_eq!(files.values().map(Vec::len).sum::<usize>(), 15);
        // One byte under the total: refused as a folder too large.
        assert_eq!(
            read_tree_limited(&root, &caps(14, 6, 5)),
            Err(Irc5Error::TooLarge {
                what: "folder larger than 1 GiB"
            })
        );
        // One byte under the largest file: refused as a file too large.
        assert_eq!(
            read_tree_limited(&root, &caps(100, 5, 5)),
            Err(Irc5Error::TooLarge {
                what: "a file larger than 1 GiB"
            })
        );
        // Folders count toward the entry cap.
        assert_eq!(
            read_tree_limited(&root, &caps(100, 100, 4)),
            Err(Irc5Error::TooLarge {
                what: "more than 50 000 files and folders"
            })
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn archive_caps_apply_to_tar_bytes() {
        let bytes = tar_bytes("");
        let len = bytes.len() as u64;
        let caps = |archive: u64, entries: usize| Limits {
            max_archive_bytes: archive,
            max_entries: entries,
            ..Limits::DEFAULT
        };
        assert!(
            Irc5Backup::from_tar_bytes_limited(bytes.clone(), Path::new("m"), &caps(len, 10))
                .is_ok()
        );
        assert_eq!(
            Irc5Backup::from_tar_bytes_limited(bytes.clone(), Path::new("m"), &caps(len - 1, 10))
                .unwrap_err(),
            Irc5Error::TooLarge {
                what: "archive larger than 1 GiB"
            }
        );
        assert_eq!(
            Irc5Backup::from_tar_bytes_limited(bytes, Path::new("m"), &caps(len, 9)).unwrap_err(),
            Irc5Error::Tar(TarError::TooManyEntries { limit: 9 })
        );
    }
}
