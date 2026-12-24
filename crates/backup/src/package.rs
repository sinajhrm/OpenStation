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

use crate::restore::{self, Existing, Fault, RestoreError, Tree};
use crate::safe_path::{self, Limits, PathProblem};
use crate::sha256;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

/// Manifest file name.
pub const MANIFEST: &str = "MANIFEST.sha256";
/// Label file name.
pub const LABEL: &str = "PACKAGE.txt";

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
    /// The destination already exists (create and restore refuse to
    /// overwrite anything).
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
}

impl std::fmt::Display for PackageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::DestinationExists(p) => write!(
                f,
                "{} already exists — give a fresh destination (nothing was touched)",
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

/// Create a package at `dest` (which must not exist) from `(relative
/// path, bytes)` pairs. Writes every file, the label, and the manifest.
///
/// # Errors
/// [`PackageError`] naming the first path that failed; on failure the
/// partially written directory is removed.
pub fn create(dest: &Path, files: &[(String, Vec<u8>)], label: &str) -> Result<(), PackageError> {
    if dest.exists() {
        return Err(PackageError::DestinationExists(dest.to_path_buf()));
    }
    let result = create_inner(dest, files, label);
    if result.is_err() {
        // Leave nothing half-written.
        let _ = fs::remove_dir_all(dest);
    }
    result
}

fn create_inner(dest: &Path, files: &[(String, Vec<u8>)], label: &str) -> Result<(), PackageError> {
    if let Some((rel, _)) = files.iter().find(|(rel, _)| is_own_name(rel)) {
        return Err(PackageError::UnsafePath(rel.clone()));
    }
    check_paths(files.iter().map(|(rel, _)| rel.as_str()), &Limits::DEFAULT)?;
    fs::create_dir_all(dest).map_err(|e| io_err(dest, &e))?;
    let mut entries: Vec<(String, String)> = Vec::with_capacity(files.len());
    for (rel, bytes) in files {
        let path = dest.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| io_err(parent, &e))?;
        }
        fs::write(&path, bytes).map_err(|e| io_err(&path, &e))?;
        entries.push((rel.clone(), sha256::hex_digest(bytes)));
    }
    entries.sort();
    let mut manifest = String::new();
    for (rel, hash) in &entries {
        manifest.push_str(hash);
        manifest.push_str("  ");
        manifest.push_str(rel);
        manifest.push('\n');
    }
    let manifest_path = dest.join(MANIFEST);
    let mut f = fs::File::create(&manifest_path).map_err(|e| io_err(&manifest_path, &e))?;
    f.write_all(manifest.as_bytes())
        .map_err(|e| io_err(&manifest_path, &e))?;
    let label_path = dest.join(LABEL);
    fs::write(&label_path, format!("{label}\n")).map_err(|e| io_err(&label_path, &e))?;
    Ok(())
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
}
