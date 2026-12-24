//! Verifiable file packages: create / verify / restore.
//!
//! A package is a directory of files plus `MANIFEST.sha256` (one
//! `<hex>  <relative path>` line per file, sorted by path) and
//! `PACKAGE.txt` (the human-readable label). Verification re-hashes every
//! listed file; a single flipped byte is reported with the file named.
//! Restore reads every file once, checks it against the manifest and writes
//! those same bytes through [`restore::restore_tree`]: the destination
//! appears complete or not at all.
//!
//! Manifest paths are relative, `/`-separated, and pass
//! [`safe_path::check_all`] (no `..`, drive letters, leading separators,
//! Windows-reserved names or characters, or case collisions;
//! `docs/quality.md`, archive hardening). Verification reads plain files
//! only: a link or junction anywhere on a listed path is refused, and the
//! size and count caps of [`Limits`] apply.
//!
//! [`create`] assembles the whole package in memory and writes it through
//! [`restore::create_tree`]: the folder appears complete or not at all.
//!
//! # Transfer packages
//!
//! A transfer package (what OpenStation exports for a controller) also holds
//! [`TRANSFER`]: `task: <name>`, then one `module: <path>` line per module in
//! the order the controller loads them, each module directly in
//! [`MODULE_FOLDER`] with a plain file name (letters, digits, `_`, `-`, `.`,
//! starting with a letter, a digit or `_`, at most 100 bytes; `.mod`,
//! `.modx`, `.sys` or `.pgf` in any case), because the controller's file service
//! takes a plain file name with no sub-folders. [`transfer_text`] writes the
//! list and [`transfer_list`] reads it back, after verifying the package.
//! The full story is in docs/decisions.md, package M7-a7.

use crate::restore::{self, Existing, Fault, RestoreError, Tree};
use crate::safe_path::{self, Limits, PathProblem};
use crate::sha256;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Manifest file name.
pub const MANIFEST: &str = "MANIFEST.sha256";
/// Label file name.
pub const LABEL: &str = "PACKAGE.txt";
/// A transfer package's list of what to load, and into which task.
pub const TRANSFER: &str = "TRANSFER.txt";
/// The folder a transfer package's modules sit in (no sub-folders).
pub const MODULE_FOLDER: &str = "RAPID/TASK1/PROGMOD";

/// The file name endings a module of a transfer package may have: the set
/// OpenStation's controller upload accepts for a remote file name, compared
/// without regard to case, as that upload compares them.
const MODULE_EXTENSIONS: [&str; 4] = ["mod", "modx", "sys", "pgf"];

/// The longest module file name a transfer list may give, in bytes: the
/// cap the controller upload puts on a remote file name (`MAX_FILE_NAME` in
/// the `controller-comms` crate), so a package that upload cannot send is
/// never written. An OpenStation guard, not a controller rule.
const MAX_MODULE_FILE_BYTES: usize = 100;

/// The longest task name a transfer list may give.
// ASSUMPTION: an OpenStation guard (the same limit the controller client
// puts on task names), not a RAPID rule; see docs/decisions.md, package
// M7-a7.
const MAX_TASK_CHARS: usize = 64;

/// Why a package operation failed.
#[derive(Debug)]
pub enum PackageError {
    /// An OS-level file operation failed.
    Io {
        /// The path involved.
        path: PathBuf,
        /// The underlying error text.
        error: String,
    },
    /// The destination is a file or a folder with content (create and
    /// restore write only into a new or empty folder, never over anything).
    DestinationExists(PathBuf),
    /// The manifest is missing.
    ManifestMissing(PathBuf),
    /// A manifest line is not `<64-hex>  <path>`.
    BadManifestLine {
        /// 1-based line number.
        line: usize,
        /// The offending text.
        text: String,
    },
    /// A path given to create, or listed in the manifest, is one of the
    /// package's own file names ([`MANIFEST`], [`LABEL`]), or the restore
    /// marker ([`restore::MARKER`]) or a path under a folder of that name.
    UnsafePath(String),
    /// A path in the manifest (or given to create) may not be written to
    /// disk.
    PathRefused {
        /// The path as written.
        path: String,
        /// Why.
        problem: PathProblem,
    },
    /// A link (symbolic link or junction) where the package must hold a
    /// plain file or folder.
    Link(PathBuf),
    /// The package exceeds a size or count cap.
    TooLarge {
        /// Which cap, in words.
        what: String,
    },
    /// A listed file is missing from the package.
    MissingFile(PathBuf),
    /// A file's content does not match its manifest hash.
    Tampered {
        /// The file that failed verification.
        path: PathBuf,
        /// Hash recorded in the manifest.
        expected: String,
        /// Hash of the bytes on disk.
        actual: String,
    },
    /// The verified files could not be written to the destination (the
    /// restore engine's error; the destination was left as it was unless
    /// the message says otherwise).
    Restore(RestoreError),
    /// The package (this folder) has no [`TRANSFER`] that its manifest
    /// lists: not a transfer package.
    NoTransferList(PathBuf),
    /// A line of [`TRANSFER`] is not what the format allows.
    BadTransferLine {
        /// 1-based line number.
        line: usize,
        /// The line as written.
        text: String,
        /// What is wrong, as a verb phrase after "line N".
        why: &'static str,
    },
    /// A task or module named for a transfer cannot be loaded onto a
    /// controller as named.
    TransferName {
        /// The name or path as written.
        name: String,
        /// The line of [`TRANSFER`] it is on, when it was read from one.
        line: Option<usize>,
        /// Why.
        why: &'static str,
    },
    /// A transfer list names no task, or no module.
    TransferIncomplete {
        /// The list ([`TRANSFER`] in its package, or the file name alone
        /// when the list is being written).
        file: PathBuf,
        /// What it lacks: `task` or `module`.
        missing: &'static str,
    },
}

impl std::fmt::Display for PackageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::DestinationExists(p) => write!(
                f,
                "{} is a file, or a folder that is not empty — give a new or empty folder \
                 (nothing was touched)",
                p.display()
            ),
            Self::ManifestMissing(p) => write!(
                f,
                "{} has no {MANIFEST} — not a package, or an incomplete copy",
                p.display()
            ),
            Self::BadManifestLine { line, text } => write!(
                f,
                "manifest line {line} is not '<sha256 hex>  <path>': {}",
                quoted(text)
            ),
            Self::UnsafePath(p) => write!(
                f,
                "path {} is not a safe relative path inside the package",
                quoted(p)
            ),
            Self::PathRefused { path, problem } => {
                write!(f, "{}", safe_path::message(path, problem))
            }
            Self::Link(p) => write!(
                f,
                "{} is a link; packages hold plain files only",
                p.display()
            ),
            Self::TooLarge { what } => write!(f, "the package is too large to check ({what})"),
            Self::MissingFile(p) => write!(f, "{} is listed but missing", p.display()),
            Self::Tampered {
                path,
                expected,
                actual,
            } => write!(
                f,
                "{} does not match the manifest (expected sha256 {expected}, found \
                 {actual}) — the package was modified or corrupted",
                path.display()
            ),
            Self::Restore(e) => write!(f, "{e}"),
            Self::NoTransferList(dir) => write!(
                f,
                "{} has no {TRANSFER} listed in its manifest, so it says nothing to load: not a \
                 transfer package, or one written before OpenStation added that list",
                dir.display()
            ),
            Self::BadTransferLine { line, text, why } => {
                write!(f, "{TRANSFER} line {line} {why}: {}", quoted(text))
            }
            Self::TransferName { name, line, why } => {
                let at = line.map_or_else(String::new, |n| format!(" ({TRANSFER} line {n})"));
                write!(
                    f,
                    "entry {}{at} cannot be loaded onto a controller ({why})",
                    safe_path::shown(name)
                )
            }
            Self::TransferIncomplete { file, missing } => write!(
                f,
                "{} names no {missing}: a transfer list gives one task, then at least one module",
                file.display()
            ),
        }
    }
}

impl std::error::Error for PackageError {}

/// A piece of a file quoted for a message: whole when it is short,
/// otherwise its first 96 characters and its length. A damaged manifest
/// can hold a line of any length, and a sentence that long helps nobody.
fn quoted(text: &str) -> String {
    const SHOWN_CHARS: usize = 96;
    if text.chars().count() <= SHOWN_CHARS {
        return format!("{text:?}");
    }
    let start: String = text.chars().take(SHOWN_CHARS).collect();
    format!("{start:?}... ({} bytes long)", text.len())
}

fn io_err(path: &Path, e: &std::io::Error) -> PackageError {
    PackageError::Io {
        path: path.to_path_buf(),
        error: e.to_string(),
    }
}

/// True for the package's own file names, and for the restore marker or
/// any path under a folder of that name (a restore refuses both), compared
/// as a disk that ignores case would.
fn is_own_name(rel: &str) -> bool {
    let top = rel.split('/').next().unwrap_or(rel);
    rel.eq_ignore_ascii_case(MANIFEST)
        || rel.eq_ignore_ascii_case(LABEL)
        || top.eq_ignore_ascii_case(restore::MARKER)
}

/// Every path through [`safe_path::check_all`].
fn check_paths<'a>(
    paths: impl Iterator<Item = &'a str>,
    limits: &Limits,
) -> Result<(), PackageError> {
    safe_path::check_all(paths, limits)
        .map_err(|(path, problem)| PackageError::PathRefused { path, problem })
}

/// Create a package at `dest` (missing, or an empty folder; its parent
/// folders are created) from `(relative path, bytes)` pairs: every file,
/// the label and the manifest are assembled in memory and written through
/// [`restore::create_tree`], so the folder appears complete or not at all.
/// It holds exactly these files (no restore marker).
///
/// # Errors
/// [`PackageError`] naming the first path that failed;
/// [`PackageError::DestinationExists`] for a file or a folder with content
/// at `dest`; [`PackageError::Restore`] naming the step that failed. On any
/// error nothing is left at `dest`.
pub fn create(dest: &Path, files: &[(String, Vec<u8>)], label: &str) -> Result<(), PackageError> {
    if let Some((rel, _)) = files.iter().find(|(rel, _)| is_own_name(rel)) {
        return Err(PackageError::UnsafePath(rel.clone()));
    }
    check_paths(files.iter().map(|(rel, _)| rel.as_str()), &Limits::DEFAULT)?;
    // Sorted by path (no path twice: `check_paths` refused that).
    let mut tree: BTreeMap<String, Vec<u8>> = files.iter().cloned().collect();
    let mut manifest = String::new();
    for (rel, bytes) in &tree {
        manifest.push_str(&sha256::hex_digest(bytes));
        manifest.push_str("  ");
        manifest.push_str(rel);
        manifest.push('\n');
    }
    let label = format!("{label}\n");
    // The default caps hold for the listed files; the manifest and the
    // label come on top of them, as when a package is restored.
    let own = u64::try_from(manifest.len().saturating_add(label.len())).unwrap_or(u64::MAX);
    let limits = Limits {
        max_entries: Limits::DEFAULT.max_entries.saturating_add(2),
        max_total_bytes: Limits::DEFAULT.max_total_bytes.saturating_add(own),
        ..Limits::DEFAULT
    };
    tree.insert(MANIFEST.to_owned(), manifest.into_bytes());
    tree.insert(LABEL.to_owned(), label.into_bytes());
    match restore::create_tree(&Tree::new(&tree, &[]), dest, &limits, Fault::None) {
        Ok(_) => Ok(()),
        Err(RestoreError::DestNotEmpty(_) | RestoreError::DestIsFile(_)) => {
            Err(PackageError::DestinationExists(dest.to_path_buf()))
        }
        Err(e) => Err(PackageError::Restore(e)),
    }
}

/// Read at most `cap` bytes of the plain file `path`; `None` when it holds
/// more. Counts what is really read, not what the file system reports.
fn read_capped(path: &Path, cap: u64) -> Result<Option<Vec<u8>>, PackageError> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(cap.saturating_add(1)).read_to_end(&mut bytes))
        .map_err(|e| io_err(path, &e))?;
    let read = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    Ok((read <= cap).then_some(bytes))
}

/// What sits at `path`, without following a link: `Ok(None)` when nothing
/// does.
fn lstat(path: &Path) -> Result<Option<fs::Metadata>, PackageError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(path, &e)),
    }
}

/// True for a symbolic link, a junction, or any other entry that is
/// neither a plain file nor a plain folder (std reports junctions as links
/// and other name-surrogate reparse points as neither).
fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink() || !(meta.is_file() || meta.is_dir())
}

/// `dir/rel` when it is a plain file reached through plain folders only.
/// `checked` remembers folders already found plain.
fn plain_file(
    dir: &Path,
    rel: &str,
    checked: &mut BTreeSet<String>,
) -> Result<PathBuf, PackageError> {
    let full = dir.join(rel);
    let mut end = 0usize;
    while let Some(slash) = rel[end..].find('/') {
        let folder = &rel[..end + slash];
        end += slash + 1;
        if checked.contains(folder) {
            continue;
        }
        let path = dir.join(folder);
        match lstat(&path)? {
            None => return Err(PackageError::MissingFile(full)),
            Some(meta) if is_link(&meta) => return Err(PackageError::Link(path)),
            Some(meta) if !meta.is_dir() => return Err(PackageError::MissingFile(full)),
            Some(_) => {
                checked.insert(folder.to_owned());
            }
        }
    }
    match lstat(&full)? {
        None => Err(PackageError::MissingFile(full)),
        Some(meta) if is_link(&meta) => Err(PackageError::Link(full)),
        Some(meta) if !meta.is_file() => Err(PackageError::MissingFile(full)),
        Some(_) => Ok(full),
    }
}

/// A parsed manifest: `(relative path, hex hash)` pairs, and the bytes read.
type Manifest = (Vec<(String, String)>, Vec<u8>);

/// Read the manifest once and parse it into `(relative path, hex hash)`
/// pairs; the bytes read are returned too, so a restore writes exactly the
/// manifest that was checked.
fn read_manifest(dir: &Path, limits: &Limits) -> Result<Manifest, PackageError> {
    let path = dir.join(MANIFEST);
    match lstat(&path)? {
        Some(meta) if is_link(&meta) => return Err(PackageError::Link(path)),
        Some(meta) if meta.is_file() => {}
        _ => return Err(PackageError::ManifestMissing(dir.to_path_buf())),
    }
    // A line is a hash, two spaces, a path and a line break (CR LF at most).
    let line_bytes = 64 + 2 + limits.max_path_bytes + 2;
    let cap = u64::try_from(limits.max_entries.saturating_mul(line_bytes)).unwrap_or(u64::MAX);
    let bytes = read_capped(&path, cap)?.ok_or_else(|| PackageError::TooLarge {
        what: format!("{MANIFEST} is longer than {cap} bytes"),
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|_| PackageError::Io {
        path: path.clone(),
        error: "the manifest is not UTF-8 text".to_owned(),
    })?;
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let bad = || PackageError::BadManifestLine {
            line: i + 1,
            text: line.to_owned(),
        };
        let (hash, rel) = line.split_once("  ").ok_or_else(bad)?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || rel.is_empty() {
            return Err(bad());
        }
        if is_own_name(rel) {
            return Err(PackageError::UnsafePath(rel.to_owned()));
        }
        if out.len() >= limits.max_entries {
            return Err(PackageError::TooLarge {
                what: format!("the manifest lists more than {} files", limits.max_entries),
            });
        }
        out.push((rel.to_owned(), hash.to_ascii_lowercase()));
    }
    check_paths(out.iter().map(|(rel, _)| rel.as_str()), limits)?;
    Ok((out, bytes))
}

/// Verify every file in the package against its manifest. Returns the
/// number of files checked.
///
/// Only plain files are read: a link or junction on any listed path, the
/// manifest or the label is refused, and the caps of [`Limits::DEFAULT`]
/// apply.
///
/// # Errors
/// [`PackageError`] naming the first missing, linked, oversized or
/// modified file.
pub fn verify(dir: &Path) -> Result<usize, PackageError> {
    verify_limited(dir, &Limits::DEFAULT)
}

/// [`verify`] with explicit caps.
fn verify_limited(dir: &Path, limits: &Limits) -> Result<usize, PackageError> {
    read_verified(dir, limits, &mut |_, _| {})
}

/// Read the package once and check it: the manifest, every listed file
/// (its hash) and the label. `keep` receives each checked file's path and
/// bytes (the listed files, then the label when there is one, then the
/// manifest), so a restore writes exactly the bytes that were checked.
/// Returns the number of listed files.
fn read_verified(
    dir: &Path,
    limits: &Limits,
    keep: &mut dyn FnMut(&str, Vec<u8>),
) -> Result<usize, PackageError> {
    let (entries, manifest) = read_manifest(dir, limits)?;
    let mut checked = BTreeSet::new();
    let mut total: u64 = 0;
    for (rel, expected) in &entries {
        let path = plain_file(dir, rel, &mut checked)?;
        let remaining = limits.max_total_bytes.saturating_sub(total);
        let cap = remaining.min(limits.max_file_bytes);
        let Some(bytes) = read_capped(&path, cap)? else {
            let what = if cap < remaining {
                format!("{rel} is larger than {} bytes", limits.max_file_bytes)
            } else {
                format!(
                    "the files add up to more than {} bytes",
                    limits.max_total_bytes
                )
            };
            return Err(PackageError::TooLarge { what });
        };
        total = total.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        let actual = sha256::hex_digest(&bytes);
        if actual != *expected {
            return Err(PackageError::Tampered {
                path,
                expected: expected.clone(),
                actual,
            });
        }
        keep(rel, bytes);
    }
    if let Some(path) = label(dir)? {
        // The label is not hashed; it is capped like one file and does not
        // count toward the listed files' total.
        let bytes =
            read_capped(&path, limits.max_file_bytes)?.ok_or_else(|| PackageError::TooLarge {
                what: format!("{LABEL} is larger than {} bytes", limits.max_file_bytes),
            })?;
        keep(LABEL, bytes);
    }
    keep(MANIFEST, manifest);
    Ok(entries.len())
}

/// The package's label when it is a plain file, `None` when there is none
/// (or something other than a file sits there: the label is informative,
/// not load-bearing). A label that is a link or junction is refused, so a
/// restore never copies what it points at.
fn label(dir: &Path) -> Result<Option<PathBuf>, PackageError> {
    let path = dir.join(LABEL);
    match lstat(&path)? {
        Some(meta) if is_link(&meta) => Err(PackageError::Link(path)),
        Some(meta) if meta.is_file() => Ok(Some(path)),
        _ => Ok(None),
    }
}

/// Restore the package `src` to `dest`: every file is read once, checked
/// against the manifest, and those same bytes (with the manifest and the
/// label) are written through [`restore::restore_tree`], so `dest` appears
/// complete or not at all, and a file changed after it was checked is never
/// restored. `dest` must not exist or be an empty folder (its parent
/// folders are created); the restored folder carries the restore marker.
/// Returns the number of files restored (the listed files).
///
/// # Errors
/// [`PackageError`] from verification (the same errors [`verify`] gives),
/// [`PackageError::DestinationExists`] for a file or a folder with content
/// at `dest`, or [`PackageError::Restore`] naming the step that failed.
pub fn restore(src: &Path, dest: &Path) -> Result<usize, PackageError> {
    restore_limited(src, dest, &Limits::DEFAULT, Fault::None)
}

/// [`restore`] with explicit caps and a test fault.
fn restore_limited(
    src: &Path,
    dest: &Path,
    limits: &Limits,
    fault: Fault,
) -> Result<usize, PackageError> {
    let mut files = BTreeMap::new();
    let count = read_verified(src, limits, &mut |rel, bytes| {
        files.insert(rel.to_owned(), bytes);
    })?;
    let tree = Tree::new(&files, &[]);
    // `read_verified` applied the caps to the listed files only; the label
    // and the manifest it read too are allowed for on top, so the restore
    // refuses nothing that verification accepted.
    let own: Vec<u64> = [LABEL, MANIFEST]
        .iter()
        .filter_map(|name| files.get(*name))
        .map(|bytes| u64::try_from(bytes.len()).unwrap_or(u64::MAX))
        .collect();
    let write_limits = Limits {
        max_entries: limits.max_entries.saturating_add(own.len()),
        max_total_bytes: own
            .iter()
            .fold(limits.max_total_bytes, |sum, len| sum.saturating_add(*len)),
        max_file_bytes: own.iter().copied().fold(limits.max_file_bytes, u64::max),
        ..*limits
    };
    match restore::restore_tree(&tree, dest, Existing::Refuse, &write_limits, fault) {
        Ok(_) => Ok(count),
        Err(RestoreError::DestNotEmpty(_) | RestoreError::DestIsFile(_)) => {
            Err(PackageError::DestinationExists(dest.to_path_buf()))
        }
        Err(e) => Err(PackageError::Restore(e)),
    }
}

/// Why `name` cannot be a task name in a transfer list, if it cannot:
/// ASCII letters, digits and `_`, starting with a letter, at most
/// [`MAX_TASK_CHARS`] characters (so it is safe in a request to the
/// controller).
fn task_problem(name: &str) -> Option<&'static str> {
    let starts_with_letter = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !starts_with_letter || !plain || name.chars().count() > MAX_TASK_CHARS {
        Some(
            "a task name is ASCII letters, digits and '_', starting with a letter, at most 64 \
             characters",
        )
    } else {
        None
    }
}

/// Why the module path `rel` cannot be in a transfer list, if it cannot:
/// it must sit directly in [`MODULE_FOLDER`], with a file name the
/// controller upload's remote file name rule accepts (`RemotePath::home` in
/// the `controller-comms` crate): ASCII letters, digits, `_`, `-` and `.`,
/// starting with a letter, a digit or `_`, at most [`MAX_MODULE_FILE_BYTES`]
/// bytes, ending in one of [`MODULE_EXTENSIONS`] in any case.
fn module_problem(rel: &str) -> Option<&'static str> {
    let Some((folder, file)) = rel.rsplit_once('/') else {
        return Some("a module must sit in RAPID/TASK1/PROGMOD");
    };
    if folder != MODULE_FOLDER {
        return Some(
            "a module must sit directly in RAPID/TASK1/PROGMOD: the controller's file service \
             takes a plain file name, no sub-folders",
        );
    }
    if !file
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Some("a module's file name may hold only ASCII letters, digits, '_', '-' and '.'");
    }
    if !file
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Some("a module's file name must start with an ASCII letter, a digit or '_'");
    }
    if file.len() > MAX_MODULE_FILE_BYTES {
        return Some("a module's file name may be at most 100 characters long");
    }
    // The first character is not '.', so the stem before the ending is
    // never empty.
    match file.rsplit_once('.') {
        Some((_, ext))
            if MODULE_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known)) =>
        {
            None
        }
        _ => Some("a module's file name must end in .mod, .modx, .sys or .pgf"),
    }
}

/// The text of a transfer list ([`TRANSFER`]): `task: <task>`, then one
/// `module: <path>` line per module in `modules`' order (the order the
/// controller loads them). Each path is relative to the package, directly
/// in [`MODULE_FOLDER`].
///
/// # Errors
/// [`PackageError::TransferName`] naming a task or module that cannot be
/// loaded onto a controller as named (or a module given twice), or
/// [`PackageError::TransferIncomplete`] when there is no module.
pub fn transfer_text(task: &str, modules: &[String]) -> Result<String, PackageError> {
    if let Some(why) = task_problem(task) {
        return Err(PackageError::TransferName {
            name: task.to_owned(),
            line: None,
            why,
        });
    }
    if modules.is_empty() {
        return Err(PackageError::TransferIncomplete {
            file: PathBuf::from(TRANSFER),
            missing: "module",
        });
    }
    let mut text = format!("task: {task}\n");
    let mut seen = BTreeSet::new();
    for rel in modules {
        if let Some(why) = module_problem(rel) {
            return Err(PackageError::TransferName {
                name: rel.clone(),
                line: None,
                why,
            });
        }
        if !seen.insert(rel.to_ascii_lowercase()) {
            return Err(PackageError::TransferName {
                name: rel.clone(),
                line: None,
                why: "it is given twice",
            });
        }
        text.push_str("module: ");
        text.push_str(rel);
        text.push('\n');
    }
    Ok(text)
}

/// What a transfer package says to load: `(task, module path)` pairs in
/// load order, each path relative to `dir`.
///
/// The package is verified first, exactly as [`verify`] does (manifest,
/// every listed file's hash, links refused, size and count caps), and the
/// list is read from the bytes that were checked. [`TRANSFER`] must be
/// listed in the manifest. The list gives one task, then at least one
/// module; every module must be a file the manifest lists, directly in
/// [`MODULE_FOLDER`], with a plain file name the controller accepts, and
/// listed once. Blank lines are allowed, and line ends may be LF or CR LF.
///
/// # Errors
/// [`PackageError`] from verification, or
/// [`PackageError::NoTransferList`], [`PackageError::BadTransferLine`],
/// [`PackageError::TransferName`] or [`PackageError::TransferIncomplete`]
/// naming what is wrong.
pub fn transfer_list(dir: &Path) -> Result<Vec<(String, String)>, PackageError> {
    transfer_list_limited(dir, &Limits::DEFAULT)
}

/// [`transfer_list`] with explicit caps.
fn transfer_list_limited(
    dir: &Path,
    limits: &Limits,
) -> Result<Vec<(String, String)>, PackageError> {
    let mut read: Vec<(String, Vec<u8>)> = Vec::new();
    let count = read_verified(dir, limits, &mut |rel, bytes| {
        read.push((rel.to_owned(), bytes));
    })?;
    // The listed files come first, then the label and the manifest.
    read.truncate(count);
    let mut listed = BTreeSet::new();
    let mut list = None;
    for (rel, bytes) in read {
        if rel == TRANSFER {
            list = Some(bytes);
        }
        listed.insert(rel);
    }
    let bytes = list.ok_or_else(|| PackageError::NoTransferList(dir.to_path_buf()))?;
    parse_transfer(&bytes, &listed, &dir.join(TRANSFER))
}

/// Read a transfer list's lines; `listed` holds the paths the package's
/// manifest lists, `file` is the list's path (for messages).
fn parse_transfer(
    bytes: &[u8],
    listed: &BTreeSet<String>,
    file: &Path,
) -> Result<Vec<(String, String)>, PackageError> {
    let mut task: Option<String> = None;
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for (i, raw) in bytes.split(|&b| b == b'\n').enumerate() {
        let line = i + 1;
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        let bad =
            |text: String, why: &'static str| PackageError::BadTransferLine { line, text, why };
        let Ok(text) = std::str::from_utf8(raw) else {
            return Err(bad(
                String::from_utf8_lossy(raw).into_owned(),
                "is not UTF-8 text",
            ));
        };
        if text.trim().is_empty() {
            continue;
        }
        let name = |name: &str, why: &'static str| PackageError::TransferName {
            name: name.to_owned(),
            line: Some(line),
            why,
        };
        match text.split_once(':').map(|(k, v)| (k.trim(), v.trim())) {
            Some(("task", value)) => {
                if task.is_some() {
                    return Err(bad(
                        text.to_owned(),
                        "names a second task (a package loads into one task)",
                    ));
                }
                if let Some(why) = task_problem(value) {
                    return Err(name(value, why));
                }
                task = Some(value.to_owned());
            }
            Some(("module", value)) => {
                let Some(task) = task.as_ref() else {
                    return Err(bad(
                        text.to_owned(),
                        "comes before the task line (the list starts with 'task: <name>')",
                    ));
                };
                if let Some(why) = module_problem(value) {
                    return Err(name(value, why));
                }
                if !listed.contains(value) {
                    return Err(name(
                        value,
                        "the package's manifest does not list it, so it is not verified",
                    ));
                }
                if !seen.insert(value) {
                    return Err(name(value, "it is listed twice"));
                }
                out.push((task.clone(), value.to_owned()));
            }
            _ => {
                return Err(bad(
                    text.to_owned(),
                    "is not 'task: <name>' or 'module: <path>'",
                ));
            }
        }
    }
    if task.is_none() {
        return Err(PackageError::TransferIncomplete {
            file: file.to_path_buf(),
            missing: "task",
        });
    }
    if out.is_empty() {
        return Err(PackageError::TransferIncomplete {
            file: file.to_path_buf(),
            missing: "module",
        });
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-backup-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn sample_files() -> Vec<(String, Vec<u8>)> {
        vec![
            (
                "RAPID/TASK1/PROGMOD/MainModule.mod".to_owned(),
                b"MODULE MainModule\nENDMODULE\n".to_vec(),
            ),
            (
                "station.ostation".to_owned(),
                b"{\"format\":\"x\"}".to_vec(),
            ),
        ]
    }

    #[test]
    fn create_verify_restore_round_trip() {
        let root = temp_dir("round");
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "OpenStation transfer package v1").unwrap();
        assert_eq!(verify(&pkg).unwrap(), 2);
        let restored = root.join("restored");
        assert_eq!(restore(&pkg, &restored).unwrap(), 2);
        assert_eq!(verify(&restored).unwrap(), 2);
        let label = fs::read_to_string(restored.join(LABEL)).unwrap();
        assert!(label.contains("transfer package"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn one_flipped_byte_is_detected_and_named() {
        let root = temp_dir("tamper");
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        let victim = pkg.join("RAPID/TASK1/PROGMOD/MainModule.mod");
        let mut bytes = fs::read(&victim).unwrap();
        bytes[0] ^= 0x01;
        fs::write(&victim, &bytes).unwrap();
        let err = verify(&pkg).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("MainModule.mod"), "{msg}");
        assert!(msg.contains("modified or corrupted"), "{msg}");
        // Restore refuses the tampered source and leaves no destination.
        let dest = root.join("restored");
        assert!(restore(&pkg, &dest).is_err());
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn destinations_are_never_overwritten() {
        let root = temp_dir("exists");
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        let err = create(&pkg, &sample_files(), "x").unwrap_err();
        assert!(matches!(err, PackageError::DestinationExists(_)));
        let err = restore(&pkg, &pkg).unwrap_err();
        assert!(matches!(err, PackageError::DestinationExists(_)));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_long_manifest_line_is_quoted_by_its_start_and_its_length() {
        let short = PackageError::BadManifestLine {
            line: 3,
            text: "not a manifest line".to_owned(),
        };
        assert_eq!(
            short.to_string(),
            "manifest line 3 is not '<sha256 hex>  <path>': \"not a manifest line\""
        );
        let long = PackageError::BadManifestLine {
            line: 7,
            text: "x".repeat(50_000),
        };
        assert_eq!(
            long.to_string(),
            format!(
                "manifest line 7 is not '<sha256 hex>  <path>': {:?}... (50000 bytes long)",
                "x".repeat(96)
            )
        );
        let own = PackageError::UnsafePath("y".repeat(300));
        assert_eq!(
            own.to_string(),
            format!(
                "path {:?}... (300 bytes long) is not a safe relative path inside the package",
                "y".repeat(96)
            )
        );
    }

    #[test]
    fn unsafe_paths_are_rejected() {
        let root = temp_dir("unsafe");
        let pkg = root.join("pkg");
        for bad in [
            "../escape.txt",
            "/abs.txt",
            "a\\b.txt",
            "a/../b.txt",
            "RAPID/CON.mod",
            "x.mod:stream",
        ] {
            let err = create(&pkg, &[(bad.to_owned(), Vec::new())], "x").unwrap_err();
            assert!(
                matches!(err, PackageError::PathRefused { .. }),
                "{bad}: {err}"
            );
            assert!(!pkg.exists());
        }
        for own in [MANIFEST, "package.TXT"] {
            let err = create(&pkg, &[(own.to_owned(), Vec::new())], "x").unwrap_err();
            assert!(matches!(err, PackageError::UnsafePath(_)), "{own}: {err}");
            assert!(!pkg.exists());
        }
        // A manifest smuggling a traversal path is rejected on read.
        create(&pkg, &sample_files(), "x").unwrap();
        let manifest = pkg.join(MANIFEST);
        let mut text = fs::read_to_string(&manifest).unwrap();
        text.push_str(&format!("{}  ../evil.txt\n", "0".repeat(64)));
        fs::write(&manifest, text).unwrap();
        let err = verify(&pkg).unwrap_err();
        assert_eq!(
            err.to_string(),
            "entry \"../evil.txt\" is not a safe file name here (it has a '.' or '..' \
             part, which would point outside its own folder)"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn manifest_case_collision_refused() {
        let root = temp_dir("case");
        let pkg = root.join("pkg");
        // Two names for one file on a disk that ignores case.
        let files = vec![
            ("RAPID/Main.mod".to_owned(), b"a".to_vec()),
            ("rapid/MAIN.MOD".to_owned(), b"b".to_vec()),
        ];
        let err = create(&pkg, &files, "x").unwrap_err();
        assert!(matches!(err, PackageError::PathRefused { .. }), "{err}");
        assert!(!pkg.exists());
        // The same collision written into a manifest by hand.
        create(&pkg, &sample_files(), "x").unwrap();
        let manifest = pkg.join(MANIFEST);
        let mut text = fs::read_to_string(&manifest).unwrap();
        let first = text.lines().next().unwrap().to_owned();
        text.push_str(&first.replace("MainModule.mod", "MAINMODULE.MOD"));
        text.push('\n');
        fs::write(&manifest, text).unwrap();
        match verify(&pkg).unwrap_err() {
            PackageError::PathRefused { path, problem } => {
                assert_eq!(path, "RAPID/TASK1/PROGMOD/MAINMODULE.MOD");
                assert!(matches!(problem, PathProblem::Duplicate(_)), "{problem:?}");
            }
            other => panic!("{other}"),
        }
        // The manifest may not list the package's own files either.
        let text = format!("{}  {MANIFEST}\n", "0".repeat(64));
        fs::write(&manifest, text).unwrap();
        assert!(matches!(
            verify(&pkg).unwrap_err(),
            PackageError::UnsafePath(_)
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_applies_size_and_count_limits() {
        let root = temp_dir("limits");
        let pkg = root.join("pkg");
        // Two files: 28 bytes and 14 bytes.
        create(&pkg, &sample_files(), "x").unwrap();
        let caps = |file: u64, total: u64, entries: usize| Limits {
            max_file_bytes: file,
            max_total_bytes: total,
            max_entries: entries,
            ..Limits::DEFAULT
        };
        assert_eq!(verify_limited(&pkg, &caps(28, 42, 2)).unwrap(), 2);
        let too_large = |l: Limits| match verify_limited(&pkg, &l) {
            Err(PackageError::TooLarge { what }) => what,
            other => panic!("{other:?}"),
        };
        assert!(too_large(caps(27, 1000, 2)).contains("MainModule.mod is larger than 27"));
        assert!(too_large(caps(1000, 41, 2)).contains("add up to more than 41"));
        assert!(too_large(caps(1000, 1000, 1)).contains("lists more than 1 files"));
        let _ = fs::remove_dir_all(&root);
    }

    /// Restore refuses nothing verify accepts: at exactly the caps of the
    /// listed files (the label and the manifest come on top, and the
    /// manifest alone is larger than the file cap here), and for a path
    /// under a folder with the restore marker's name, which both refuse.
    #[test]
    fn restore_and_verify_agree_at_the_edges() {
        let root = temp_dir("agree");
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        let exact = Limits {
            max_file_bytes: 28,
            max_total_bytes: 42,
            max_entries: 2,
            ..Limits::DEFAULT
        };
        assert!(fs::metadata(pkg.join(MANIFEST)).unwrap().len() > 28);
        assert_eq!(verify_limited(&pkg, &exact).unwrap(), 2);
        let dest = root.join("restored");
        assert_eq!(
            restore_limited(&pkg, &dest, &exact, Fault::None).unwrap(),
            2
        );
        assert_eq!(verify(&dest).unwrap(), 2);
        // One byte or one file fewer allowed: both refuse.
        for tight in [
            Limits {
                max_total_bytes: 41,
                ..exact
            },
            Limits {
                max_entries: 1,
                ..exact
            },
        ] {
            assert!(matches!(
                verify_limited(&pkg, &tight),
                Err(PackageError::TooLarge { .. })
            ));
            let again = root.join("again");
            assert!(matches!(
                restore_limited(&pkg, &again, &tight, Fault::None),
                Err(PackageError::TooLarge { .. })
            ));
            assert!(!again.exists());
        }
        // A listed file under a folder named like the restore marker.
        let marked = root.join("marked");
        create(&marked, &sample_files(), "x").unwrap();
        fs::create_dir(marked.join(".OpenStation-Restore")).unwrap();
        fs::write(marked.join(".OpenStation-Restore/readme.txt"), b"hi").unwrap();
        let manifest = marked.join(MANIFEST);
        let mut text = fs::read_to_string(&manifest).unwrap();
        text.push_str(&format!(
            "{}  .OpenStation-Restore/readme.txt\n",
            sha256::hex_digest(b"hi")
        ));
        fs::write(&manifest, text).unwrap();
        let err = verify(&marked).unwrap_err();
        assert!(matches!(err, PackageError::UnsafePath(_)), "{err}");
        let err = restore(&marked, &root.join("from-marked")).unwrap_err();
        assert!(matches!(err, PackageError::UnsafePath(_)), "{err}");
        assert!(!root.join("from-marked").exists());
        let err = create(
            &root.join("other"),
            &[(".openstation-restore/a.txt".to_owned(), Vec::new())],
            "x",
        )
        .unwrap_err();
        assert!(matches!(err, PackageError::UnsafePath(_)), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_never_deletes_existing_partial() {
        let root = temp_dir("partial");
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        // Someone's folders under the old fixed staging name and the first
        // unique one.
        let dest = root.join("restored");
        let old = root.join("restored.partial");
        let first = root.join(format!(".restored.partial-{}-0", std::process::id()));
        for dir in [&old, &first] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("mine.txt"), b"keep me").unwrap();
        }
        assert_eq!(restore(&pkg, &dest).unwrap(), 2);
        assert_eq!(verify(&dest).unwrap(), 2);
        for dir in [&old, &first] {
            assert_eq!(fs::read(dir.join("mine.txt")).unwrap(), b"keep me");
        }
        // A failed restore (tampered source) leaves them as well.
        let victim = pkg.join("station.ostation");
        fs::write(&victim, b"changed").unwrap();
        assert!(restore(&pkg, &root.join("again")).is_err());
        for dir in [&old, &first] {
            assert_eq!(fs::read(dir.join("mine.txt")).unwrap(), b"keep me");
        }
        let mut names: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let mut want = vec![
            format!(".restored.partial-{}-0", std::process::id()),
            "pkg".to_owned(),
            "restored".to_owned(),
            "restored.partial".to_owned(),
        ];
        want.sort();
        assert_eq!(names, want);
        let _ = fs::remove_dir_all(&root);
    }

    /// Every restore fault (see `restore::Fault`) on a package restore into
    /// a new folder: the destination is either complete and verifies, or
    /// absent, and nothing else is left beside it once a crash's stage is
    /// removed.
    #[test]
    fn restore_faults_leave_the_package_complete_or_absent() {
        let root = temp_dir("faults");
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        // Two listed files, the label and the manifest.
        for fault in Fault::every(4) {
            let dest = root.join("restored");
            let result = restore_limited(&pkg, &dest, &Limits::DEFAULT, fault);
            let pid = std::process::id();
            if fault == Fault::CrashAfterStaging {
                fs::remove_dir_all(root.join(format!(".restored.osrestore-{pid}-0"))).unwrap();
            }
            let mut names: Vec<String> = fs::read_dir(&root)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            match result {
                Ok(n) => {
                    assert_eq!(n, 2, "{fault:?}");
                    assert_eq!(verify(&dest).unwrap(), 2, "{fault:?}");
                    assert_eq!(names, vec!["pkg", "restored"], "{fault:?}");
                    fs::remove_dir_all(&dest).unwrap();
                }
                Err(e) => {
                    // A staged file altered after it was written is caught
                    // by the read-back, which names it.
                    let caught = match &e {
                        PackageError::Restore(RestoreError::Injected(f)) => *f == fault,
                        PackageError::Restore(RestoreError::Reread { path, .. }) => {
                            fault == Fault::AlterStagedFile && path == MANIFEST
                        }
                        _ => false,
                    };
                    assert!(caught, "{fault:?}: {e}");
                    assert_eq!(names, vec!["pkg"], "{fault:?}");
                }
            }
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_into_an_empty_folder_and_marker_name_refused() {
        let root = temp_dir("empty-dest");
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        let dest = root.join("restored");
        fs::create_dir(&dest).unwrap();
        assert_eq!(restore(&pkg, &dest).unwrap(), 2);
        assert_eq!(verify(&dest).unwrap(), 2);
        // The restored folder carries the marker, unlisted, which verify
        // does not mind.
        assert!(dest.join(restore::MARKER).is_file());
        // A package may not list the marker's name.
        let err = create(
            &root.join("other"),
            &[(".OpenStation-Restore".to_owned(), Vec::new())],
            "x",
        )
        .unwrap_err();
        assert!(matches!(err, PackageError::UnsafePath(_)), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    /// A package whose listed file `linked/outside.txt` is reached through
    /// a link to a folder outside it; the hashes match, so only the link
    /// check can refuse it.
    fn package_through_link(
        root: &Path,
        make_link: impl Fn(&Path, &Path) -> bool,
    ) -> Option<PathBuf> {
        let outside = root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("outside.txt"), b"secret").unwrap();
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        if !make_link(&outside, &pkg.join("linked")) {
            return None;
        }
        let manifest = pkg.join(MANIFEST);
        let mut text = fs::read_to_string(&manifest).unwrap();
        text.push_str(&format!(
            "{}  linked/outside.txt\n",
            sha256::hex_digest(b"secret")
        ));
        fs::write(&manifest, text).unwrap();
        Some(pkg)
    }

    #[cfg(windows)]
    #[test]
    // The skip reason is printed, so a run without junctions says why.
    #[allow(clippy::print_stdout)]
    fn verify_refuses_link_inside_package() {
        let root = temp_dir("junction");
        let made = package_through_link(&root, |target, link| {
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
        let Some(pkg) = made else {
            println!("skipped: `mklink /J` could not make a junction on this system");
            let _ = fs::remove_dir_all(&root);
            return;
        };
        let err = verify(&pkg).unwrap_err();
        assert!(
            matches!(&err, PackageError::Link(p) if p.ends_with("linked")),
            "{err}"
        );
        assert!(
            err.to_string().contains("packages hold plain files only"),
            "{err}"
        );
        assert!(restore(&pkg, &root.join("restored")).is_err());
        assert!(!root.join("restored").exists());
        // Remove the junction itself first (never what it points at).
        fs::remove_dir(pkg.join("linked")).unwrap();
        assert_eq!(
            fs::read(root.join("outside/outside.txt")).unwrap(),
            b"secret"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// A linked label is refused by verify and restore, and nothing is
    /// restored.
    fn assert_label_link_refused(root: &Path, pkg: &Path) {
        let err = verify(pkg).unwrap_err();
        assert!(
            matches!(&err, PackageError::Link(p) if p.ends_with(LABEL)),
            "{err}"
        );
        let restored = root.join("restored");
        let err = restore(pkg, &restored).unwrap_err();
        assert!(matches!(&err, PackageError::Link(_)), "{err}");
        assert!(!restored.exists());
    }

    #[cfg(windows)]
    #[test]
    // The skip reason is printed, so a run without junctions says why.
    #[allow(clippy::print_stdout)]
    fn verify_refuses_linked_label() {
        let root = temp_dir("label-junction");
        let outside = root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), b"secret").unwrap();
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        fs::remove_file(pkg.join(LABEL)).unwrap();
        // A junction (no administrator rights needed) where the label was;
        // the old `is_file` test followed it, found a folder and skipped it.
        let made = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(pkg.join(LABEL))
            .arg(&outside)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !made {
            println!("skipped: `mklink /J` could not make a junction on this system");
            let _ = fs::remove_dir_all(&root);
            return;
        }
        assert_label_link_refused(&root, &pkg);
        // Remove the junction itself first (never what it points at).
        fs::remove_dir(pkg.join(LABEL)).unwrap();
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"secret");
        // A label that is a plain folder is still only skipped.
        fs::create_dir(pkg.join(LABEL)).unwrap();
        assert_eq!(restore(&pkg, &root.join("restored")).unwrap(), 2);
        assert!(!root.join("restored").join(LABEL).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn verify_refuses_symlinked_label() {
        let root = temp_dir("label-symlink");
        let outside = root.join("secret.txt");
        fs::create_dir_all(&root).unwrap();
        fs::write(&outside, b"secret").unwrap();
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        fs::remove_file(pkg.join(LABEL)).unwrap();
        std::os::unix::fs::symlink(&outside, pkg.join(LABEL)).unwrap();
        assert_label_link_refused(&root, &pkg);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn verify_refuses_symlink_inside_package() {
        let root = temp_dir("symlink");
        let pkg = package_through_link(&root, |target, link| {
            std::os::unix::fs::symlink(target, link).is_ok()
        })
        .unwrap();
        let err = verify(&pkg).unwrap_err();
        assert!(
            matches!(&err, PackageError::Link(p) if p.ends_with("linked")),
            "{err}"
        );
        // A listed file that is itself a link is refused too.
        fs::remove_file(pkg.join("linked")).unwrap();
        let module = pkg.join("RAPID/TASK1/PROGMOD/MainModule.mod");
        let copy = root.join("copy.mod");
        fs::rename(&module, &copy).unwrap();
        std::os::unix::fs::symlink(&copy, &module).unwrap();
        let manifest = pkg.join(MANIFEST);
        let text = fs::read_to_string(&manifest).unwrap();
        let kept: String = text
            .lines()
            .filter(|l| !l.contains("linked/"))
            .map(|l| format!("{l}\n"))
            .collect();
        fs::write(&manifest, kept).unwrap();
        let err = verify(&pkg).unwrap_err();
        assert!(
            matches!(&err, PackageError::Link(p) if p.ends_with("MainModule.mod")),
            "{err}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_files_and_bad_lines_are_named() {
        let root = temp_dir("missing");
        let pkg = root.join("pkg");
        create(&pkg, &sample_files(), "x").unwrap();
        fs::remove_file(pkg.join("station.ostation")).unwrap();
        let err = verify(&pkg).unwrap_err();
        assert!(matches!(err, PackageError::MissingFile(_)), "{err}");

        fs::write(pkg.join(MANIFEST), "not a manifest line\n").unwrap();
        let err = verify(&pkg).unwrap_err();
        assert!(matches!(err, PackageError::BadManifestLine { .. }), "{err}");

        let err = verify(&root.join("nowhere")).unwrap_err();
        assert!(matches!(err, PackageError::ManifestMissing(_)), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn create_is_atomic_and_takes_an_empty_folder() {
        let root = temp_dir("create-atomic");
        // An empty folder is used; the package holds exactly its own files.
        let pkg = root.join("pkg");
        fs::create_dir_all(&pkg).unwrap();
        create(&pkg, &sample_files(), "x").unwrap();
        let mut names = Vec::new();
        let mut stack = vec![pkg.clone()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    let rel = p.strip_prefix(&pkg).unwrap().to_string_lossy();
                    names.push(rel.replace('\\', "/"));
                }
            }
        }
        names.sort();
        assert_eq!(
            names,
            [
                MANIFEST,
                LABEL,
                "RAPID/TASK1/PROGMOD/MainModule.mod",
                "station.ostation"
            ]
        );
        // The manifest is sorted by path, one line per listed file.
        let manifest = fs::read_to_string(pkg.join(MANIFEST)).unwrap();
        assert_eq!(
            manifest,
            format!(
                "{}  RAPID/TASK1/PROGMOD/MainModule.mod\n{}  station.ostation\n",
                sha256::hex_digest(b"MODULE MainModule\nENDMODULE\n"),
                sha256::hex_digest(b"{\"format\":\"x\"}")
            )
        );
        // A refused path leaves no folder and nothing beside it.
        let other = root.join("other");
        let mut files = sample_files();
        files.push(("RAPID/AUX.mod".to_owned(), Vec::new()));
        assert!(matches!(
            create(&other, &files, "x"),
            Err(PackageError::PathRefused { .. })
        ));
        let mut left: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["pkg"]);
        let _ = fs::remove_dir_all(&root);
    }

    /// The files of a transfer package: two modules, the program file,
    /// the list and a station file.
    fn transfer_files(list: &str) -> Vec<(String, Vec<u8>)> {
        vec![
            (
                "RAPID/TASK1/PROGMOD/Main.mod".to_owned(),
                b"MODULE Main\r\nENDMODULE\r\n".to_vec(),
            ),
            (
                "RAPID/TASK1/PROGMOD/Seams.mod".to_owned(),
                b"MODULE Seams\r\nENDMODULE\r\n".to_vec(),
            ),
            (
                "RAPID/TASK1/PROGMOD/Main.pgf".to_owned(),
                b"<Program/>\r\n".to_vec(),
            ),
            (TRANSFER.to_owned(), list.as_bytes().to_vec()),
            ("station.ostation".to_owned(), b"{}".to_vec()),
        ]
    }

    fn transfer_package(root: &Path, name: &str, list: &str) -> PathBuf {
        let pkg = root.join(name);
        create(&pkg, &transfer_files(list), "x").unwrap();
        pkg
    }

    #[test]
    fn transfer_list_reads_order_after_verify() {
        let root = temp_dir("transfer-order");
        // Not in sorted order, CR LF line ends and a blank line: the list's
        // order is the load order.
        let list = "task: T_ROB1\r\nmodule: RAPID/TASK1/PROGMOD/Seams.mod\r\n\r\n\
                    module: RAPID/TASK1/PROGMOD/Main.mod\r\n";
        let pkg = transfer_package(&root, "pkg", list);
        assert_eq!(
            transfer_list(&pkg).unwrap(),
            [
                (
                    "T_ROB1".to_owned(),
                    "RAPID/TASK1/PROGMOD/Seams.mod".to_owned()
                ),
                (
                    "T_ROB1".to_owned(),
                    "RAPID/TASK1/PROGMOD/Main.mod".to_owned()
                ),
            ]
        );
        // The writer gives the same list back.
        let modules = [
            "RAPID/TASK1/PROGMOD/Seams.mod".to_owned(),
            "RAPID/TASK1/PROGMOD/Main.mod".to_owned(),
        ];
        let text = transfer_text("T_ROB1", &modules).unwrap();
        assert_eq!(
            text,
            "task: T_ROB1\nmodule: RAPID/TASK1/PROGMOD/Seams.mod\n\
             module: RAPID/TASK1/PROGMOD/Main.mod\n"
        );
        let again = transfer_package(&root, "again", &text);
        assert_eq!(transfer_list(&again).unwrap(), transfer_list(&pkg).unwrap());
        // The package is verified first: a file the list does not name is
        // missing, and the list is refused for it.
        fs::remove_file(pkg.join("station.ostation")).unwrap();
        assert!(matches!(
            transfer_list(&pkg),
            Err(PackageError::MissingFile(p)) if p.ends_with("station.ostation")
        ));
        // A cap the package exceeds refuses it too.
        let tight = Limits {
            max_entries: 4,
            ..Limits::DEFAULT
        };
        assert!(matches!(
            transfer_list_limited(&again, &tight),
            Err(PackageError::TooLarge { .. })
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn transfer_list_refuses_subfolder_or_bad_name() {
        let root = temp_dir("transfer-bad");
        let head = "task: T_ROB1\n";
        // A sub-folder again, with a name too long to show whole.
        let long = format!("RAPID/TASK1/PROGMOD/sub/{}.mod", "m".repeat(120));
        // A file name of 101 bytes, one more than the upload sends.
        let long_file = format!("RAPID/TASK1/PROGMOD/{}.mod", "m".repeat(97));
        // (the list after the task line, the file the package also holds,
        // the start of the message)
        let cases: Vec<(String, Option<String>, String)> = vec![
            (
                "module: RAPID/TASK1/PROGMOD/sub/Main.mod\n".to_owned(),
                Some("RAPID/TASK1/PROGMOD/sub/Main.mod".to_owned()),
                "entry \"RAPID/TASK1/PROGMOD/sub/Main.mod\" (TRANSFER.txt line 2) cannot be \
                 loaded onto a controller (a module must sit directly in RAPID/TASK1/PROGMOD"
                    .to_owned(),
            ),
            (
                "module: RAPID/TASK2/PROGMOD/Main.mod\n".to_owned(),
                Some("RAPID/TASK2/PROGMOD/Main.mod".to_owned()),
                "entry \"RAPID/TASK2/PROGMOD/Main.mod\" (TRANSFER.txt line 2)".to_owned(),
            ),
            (
                "module: Main.mod\n".to_owned(),
                Some("Main.mod".to_owned()),
                "entry \"Main.mod\" (TRANSFER.txt line 2) cannot be loaded onto a controller \
                 (a module must sit in RAPID/TASK1/PROGMOD)"
                    .to_owned(),
            ),
            (
                "module: RAPID/TASK1/PROGMOD/My Main.mod\n".to_owned(),
                Some("RAPID/TASK1/PROGMOD/My Main.mod".to_owned()),
                "entry \"RAPID/TASK1/PROGMOD/My Main.mod\" (TRANSFER.txt line 2) cannot be \
                 loaded onto a controller (a module's file name may hold only"
                    .to_owned(),
            ),
            (
                "module: RAPID/TASK1/PROGMOD/Other.MOD.txt\n".to_owned(),
                Some("RAPID/TASK1/PROGMOD/Other.MOD.txt".to_owned()),
                "entry \"RAPID/TASK1/PROGMOD/Other.MOD.txt\" (TRANSFER.txt line 2) cannot be \
                 loaded onto a controller (a module's file name must end in .mod, .modx, .sys or \
                 .pgf)"
                    .to_owned(),
            ),
            // The controller upload's remote file name rule: the first
            // character is a letter, a digit or '_', and the name is at most
            // 100 bytes.
            (
                "module: RAPID/TASK1/PROGMOD/-Old.mod\n".to_owned(),
                Some("RAPID/TASK1/PROGMOD/-Old.mod".to_owned()),
                "entry \"RAPID/TASK1/PROGMOD/-Old.mod\" (TRANSFER.txt line 2) cannot be loaded \
                 onto a controller (a module's file name must start with an ASCII letter, a digit \
                 or '_')"
                    .to_owned(),
            ),
            (
                "module: RAPID/TASK1/PROGMOD/.x.mod\n".to_owned(),
                Some("RAPID/TASK1/PROGMOD/.x.mod".to_owned()),
                "entry \"RAPID/TASK1/PROGMOD/.x.mod\" (TRANSFER.txt line 2) cannot be loaded \
                 onto a controller (a module's file name must start with"
                    .to_owned(),
            ),
            (
                format!("module: {long_file}\n"),
                Some(long_file.clone()),
                format!(
                    "entry {:?}... ({} bytes long) (TRANSFER.txt line 2) cannot be loaded onto a \
                     controller (a module's file name may be at most 100 characters long)",
                    &long_file[..96],
                    long_file.len()
                ),
            ),
            (
                "module: RAPID/TASK1/PROGMOD/notes.txt\n".to_owned(),
                Some("RAPID/TASK1/PROGMOD/notes.txt".to_owned()),
                "entry \"RAPID/TASK1/PROGMOD/notes.txt\"".to_owned(),
            ),
            (
                "module: RAPID/TASK1/PROGMOD/.mod\n".to_owned(),
                Some("RAPID/TASK1/PROGMOD/.mod".to_owned()),
                "entry \"RAPID/TASK1/PROGMOD/.mod\"".to_owned(),
            ),
            (
                "module: RAPID/TASK1/PROGMOD/Gone.mod\n".to_owned(),
                None,
                "entry \"RAPID/TASK1/PROGMOD/Gone.mod\" (TRANSFER.txt line 2) cannot be loaded \
                 onto a controller (the package's manifest does not list it"
                    .to_owned(),
            ),
            (
                "module: RAPID/TASK1/PROGMOD/Main.mod\nmodule: RAPID/TASK1/PROGMOD/Main.mod\n"
                    .to_owned(),
                None,
                "entry \"RAPID/TASK1/PROGMOD/Main.mod\" (TRANSFER.txt line 3) cannot be loaded \
                 onto a controller (it is listed twice)"
                    .to_owned(),
            ),
            (
                format!("module: {long}\n"),
                Some(long.clone()),
                format!(
                    "entry {:?}... ({} bytes long) (TRANSFER.txt line 2)",
                    &long[..96],
                    long.len()
                ),
            ),
        ];
        for (k, (tail, extra, want)) in cases.iter().enumerate() {
            let mut files = transfer_files(&format!("{head}{tail}"));
            if let Some(extra) = extra {
                files.push((extra.clone(), b"MODULE X\r\nENDMODULE\r\n".to_vec()));
            }
            let pkg = root.join(format!("case-{k}"));
            create(&pkg, &files, "x").unwrap();
            let err = transfer_list(&pkg).unwrap_err();
            assert!(
                matches!(err, PackageError::TransferName { .. }),
                "case {k}: {err}"
            );
            assert!(err.to_string().starts_with(want), "case {k}: {err}");
            // The writer refuses the same module (but for the two that are
            // about the package's own files).
            let module = tail
                .lines()
                .next()
                .and_then(|l| l.strip_prefix("module: "))
                .unwrap()
                .to_owned();
            let written = transfer_text("T_ROB1", std::slice::from_ref(&module));
            if extra.is_some() {
                assert!(
                    matches!(written, Err(PackageError::TransferName { line: None, .. })),
                    "case {k}: {written:?}"
                );
            }
        }
        // Lines that are not the format, by line number.
        let lines: [(&str, &str); 6] = [
            (
                "modul: RAPID/TASK1/PROGMOD/Main.mod\n",
                "TRANSFER.txt line 2 is not 'task: <name>' or 'module: <path>': \"modul: \
                 RAPID/TASK1/PROGMOD/Main.mod\"",
            ),
            (
                "task: T_ROB2\n",
                "TRANSFER.txt line 2 names a second task (a package loads into one task): \
                 \"task: T_ROB2\"",
            ),
            (
                "just words\n",
                "TRANSFER.txt line 2 is not 'task: <name>' or 'module: <path>': \"just words\"",
            ),
            (
                "Module: RAPID/TASK1/PROGMOD/Main.mod\n",
                "TRANSFER.txt line 2 is not 'task: <name>' or 'module: <path>'",
            ),
            ("\u{0}\u{ff}\n", "TRANSFER.txt line 2 is not 'task: <name>'"),
            ("\n\n", "TRANSFER.txt line 2"),
        ];
        for (k, (tail, want)) in lines.iter().enumerate() {
            let pkg = transfer_package(&root, &format!("line-{k}"), &format!("{head}{tail}"));
            let err = transfer_list(&pkg).unwrap_err().to_string();
            // The last case is a list with no module at all.
            if k == lines.len() - 1 {
                assert!(
                    err.ends_with(
                        "names no module: a transfer list gives one task, then at least one module"
                    ),
                    "{err}"
                );
                assert!(
                    err.contains(&pkg.join(TRANSFER).display().to_string()),
                    "{err}"
                );
            } else {
                assert!(err.starts_with(want), "line case {k}: {err}");
            }
        }
        // Bytes that are not UTF-8, the module line before the task, a bad
        // task name, no task.
        let mut files = transfer_files("");
        files[3].1 = b"task: T_ROB1\nmodule: \xff\xfe\n".to_vec();
        let pkg = root.join("utf8");
        create(&pkg, &files, "x").unwrap();
        assert!(
            transfer_list(&pkg)
                .unwrap_err()
                .to_string()
                .starts_with("TRANSFER.txt line 2 is not UTF-8 text: ")
        );
        let pkg = transfer_package(
            &root,
            "order",
            "module: RAPID/TASK1/PROGMOD/Main.mod\ntask: T_ROB1\n",
        );
        assert!(
            transfer_list(&pkg)
                .unwrap_err()
                .to_string()
                .starts_with("TRANSFER.txt line 1 comes before the task line")
        );
        for task in ["1T", "T ROB", "T-ROB", ""] {
            let pkg = transfer_package(
                &root,
                &format!("task-{}", task.len()),
                &format!("task: {task}\nmodule: RAPID/TASK1/PROGMOD/Main.mod\n"),
            );
            let err = transfer_list(&pkg).unwrap_err().to_string();
            assert!(
                err.starts_with(&format!(
                    "entry {task:?} (TRANSFER.txt line 1) cannot be loaded onto a controller \
                     (a task name is ASCII letters"
                )),
                "{task:?}: {err}"
            );
            assert!(transfer_text(task, &["RAPID/TASK1/PROGMOD/Main.mod".to_owned()]).is_err());
            let _ = fs::remove_dir_all(&pkg);
        }
        let pkg = transfer_package(&root, "no-task", "\n");
        let err = transfer_list(&pkg).unwrap_err().to_string();
        assert!(err.contains("names no task"), "{err}");
        assert!(matches!(
            transfer_text("T_ROB1", &[]),
            Err(PackageError::TransferIncomplete {
                missing: "module",
                ..
            })
        ));
        // Two names for one file on a disk that ignores case.
        let twice = [
            "RAPID/TASK1/PROGMOD/a.mod".to_owned(),
            "RAPID/TASK1/PROGMOD/A.mod".to_owned(),
        ];
        assert!(matches!(
            transfer_text("T", &twice),
            Err(PackageError::TransferName {
                why: "it is given twice",
                ..
            })
        ));
        assert!(transfer_text(&"T".repeat(64), &["RAPID/TASK1/PROGMOD/a.modx".to_owned()]).is_ok());
        assert!(transfer_text(&"T".repeat(65), &["RAPID/TASK1/PROGMOD/a.mod".to_owned()]).is_err());
        // What the upload's rule accepts is accepted: an ending in any case,
        // a name starting with a digit or '_', exactly 100 bytes.
        let hundred = format!("RAPID/TASK1/PROGMOD/{}.mod", "m".repeat(96));
        let accepted = [
            "RAPID/TASK1/PROGMOD/OTHER.MOD".to_owned(),
            "RAPID/TASK1/PROGMOD/Base.Sys".to_owned(),
            "RAPID/TASK1/PROGMOD/_a-1.ModX".to_owned(),
            "RAPID/TASK1/PROGMOD/1.pgf".to_owned(),
            hundred,
        ];
        for (k, module) in accepted.iter().enumerate() {
            let list = format!("task: T_ROB1\nmodule: {module}\n");
            assert_eq!(
                transfer_text("T_ROB1", std::slice::from_ref(module)).ok(),
                Some(list.clone()),
                "{module}"
            );
            let mut files = transfer_files(&list);
            files.push((module.clone(), b"MODULE X\r\nENDMODULE\r\n".to_vec()));
            let pkg = root.join(format!("accepted-{k}"));
            create(&pkg, &files, "x").unwrap();
            assert_eq!(
                transfer_list(&pkg).unwrap(),
                [("T_ROB1".to_owned(), module.clone())],
                "{module}"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn transfer_list_refuses_tampered_package() {
        let root = temp_dir("transfer-tamper");
        let list = "task: T_ROB1\nmodule: RAPID/TASK1/PROGMOD/Main.mod\n";
        let pkg = transfer_package(&root, "pkg", list);
        assert_eq!(transfer_list(&pkg).unwrap().len(), 1);
        // One flipped byte in the list: refused by the manifest, by name.
        let path = pkg.join(TRANSFER);
        let mut bytes = fs::read(&path).unwrap();
        bytes[0] ^= 0x01;
        fs::write(&path, &bytes).unwrap();
        let err = transfer_list(&pkg).unwrap_err();
        assert!(
            matches!(&err, PackageError::Tampered { path, .. } if path.ends_with(TRANSFER)),
            "{err}"
        );
        assert!(err.to_string().contains("modified or corrupted"), "{err}");
        bytes[0] ^= 0x01;
        fs::write(&path, &bytes).unwrap();
        // One flipped byte in a module: refused by name.
        let module = pkg.join("RAPID/TASK1/PROGMOD/Main.mod");
        let mut bytes = fs::read(&module).unwrap();
        bytes[3] ^= 0x20;
        fs::write(&module, &bytes).unwrap();
        let err = transfer_list(&pkg).unwrap_err();
        assert!(
            matches!(&err, PackageError::Tampered { path, .. } if path.ends_with("Main.mod")),
            "{err}"
        );
        // A list the manifest does not list is not read, nor is a package
        // without one.
        let plain = root.join("plain");
        let mut files = transfer_files(list);
        files.remove(3);
        create(&plain, &files, "x").unwrap();
        let err = transfer_list(&plain).unwrap_err();
        assert!(matches!(&err, PackageError::NoTransferList(_)), "{err}");
        assert!(
            err.to_string()
                .starts_with(&format!("{} has no TRANSFER.txt", plain.display())),
            "{err}"
        );
        fs::write(plain.join(TRANSFER), list).unwrap();
        assert!(matches!(
            transfer_list(&plain),
            Err(PackageError::NoTransferList(_))
        ));
        let _ = fs::remove_dir_all(&root);
    }
}
