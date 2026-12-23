//! Verifiable file packages: create / verify / restore.
//!
//! A package is a directory of files plus `MANIFEST.sha256` (one
//! `<hex>  <relative path>` line per file, sorted by path) and
//! `PACKAGE.txt` (the human-readable label). Verification re-hashes every
//! listed file; a single flipped byte is reported with the file named.
//! Restore verifies first and is atomic: the destination appears complete
//! or not at all.
//!
//! Manifest paths are relative, `/`-separated, and may not contain `..`,
//! drive letters or leading separators (`docs/quality.md`, archive
//! hardening).

use crate::sha256;
use std::fs;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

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
    /// A path in the manifest (or given to create) escapes the package
    /// directory or is absolute.
    UnsafePath(String),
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
                "manifest line {line} is not '<sha256 hex>  <path>': {text:?}"
            ),
            Self::UnsafePath(p) => write!(
                f,
                "path {p:?} is not a safe relative path inside the package"
            ),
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
        }
    }
}

impl std::error::Error for PackageError {}

fn io_err(path: &Path, e: &std::io::Error) -> PackageError {
    PackageError::Io {
        path: path.to_path_buf(),
        error: e.to_string(),
    }
}

/// True for a relative, `..`-free, non-absolute path with normal
/// components only.
fn safe_rel_path(p: &str) -> bool {
    if p.is_empty() || p.contains('\\') || p.starts_with('/') {
        return false;
    }
    let path = Path::new(p);
    path.components().all(|c| matches!(c, Component::Normal(_)))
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
    for (rel, _) in files {
        if !safe_rel_path(rel) || rel == MANIFEST || rel == LABEL {
            return Err(PackageError::UnsafePath(rel.clone()));
        }
    }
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

/// Parse a manifest into `(relative path, hex hash)` pairs.
fn read_manifest(dir: &Path) -> Result<Vec<(String, String)>, PackageError> {
    let path = dir.join(MANIFEST);
    if !path.is_file() {
        return Err(PackageError::ManifestMissing(dir.to_path_buf()));
    }
    let text = fs::read_to_string(&path).map_err(|e| io_err(&path, &e))?;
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
        if !safe_rel_path(rel) {
            return Err(PackageError::UnsafePath(rel.to_owned()));
        }
        out.push((rel.to_owned(), hash.to_ascii_lowercase()));
    }
    Ok(out)
}

/// Verify every file in the package against its manifest. Returns the
/// number of files checked.
///
/// # Errors
/// [`PackageError`] naming the first missing or modified file.
pub fn verify(dir: &Path) -> Result<usize, PackageError> {
    let entries = read_manifest(dir)?;
    for (rel, expected) in &entries {
        let path = dir.join(rel);
        if !path.is_file() {
            return Err(PackageError::MissingFile(path));
        }
        let bytes = fs::read(&path).map_err(|e| io_err(&path, &e))?;
        let actual = sha256::hex_digest(&bytes);
        if actual != *expected {
            return Err(PackageError::Tampered {
                path,
                expected: expected.clone(),
                actual,
            });
        }
    }
    Ok(entries.len())
}

/// Verify `src`, then copy it to `dest` atomically: files are staged into
/// a sibling directory and moved into place with one rename, so `dest`
/// exists complete or not at all. `dest` must not exist. Returns the
/// number of files restored.
///
/// # Errors
/// [`PackageError`] from verification, or naming the path that failed.
pub fn restore(src: &Path, dest: &Path) -> Result<usize, PackageError> {
    let count = verify(src)?;
    if dest.exists() {
        return Err(PackageError::DestinationExists(dest.to_path_buf()));
    }
    let mut stage = dest.as_os_str().to_owned();
    stage.push(".partial");
    let stage = PathBuf::from(stage);
    if stage.exists() {
        fs::remove_dir_all(&stage).map_err(|e| io_err(&stage, &e))?;
    }
    let result = copy_tree(src, &stage).and_then(|()| {
        fs::rename(&stage, dest).map_err(|e| io_err(dest, &e))?;
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
        return Err(match result {
            Err(e) => e,
            Ok(()) => unreachable_io(dest),
        });
    }
    Ok(count)
}

/// An impossible branch kept total (never panic in library code).
fn unreachable_io(path: &Path) -> PackageError {
    PackageError::Io {
        path: path.to_path_buf(),
        error: "internal: restore failed without an error".to_owned(),
    }
}

/// Copy the manifest-listed files plus manifest and label into `dest`.
fn copy_tree(src: &Path, dest: &Path) -> Result<(), PackageError> {
    let entries = read_manifest(src)?;
    fs::create_dir_all(dest).map_err(|e| io_err(dest, &e))?;
    let mut names: Vec<String> = entries.into_iter().map(|(rel, _)| rel).collect();
    names.push(MANIFEST.to_owned());
    names.push(LABEL.to_owned());
    for rel in names {
        let from = src.join(&rel);
        let to = dest.join(&rel);
        if rel == LABEL && !from.is_file() {
            continue; // The label is informative, not load-bearing.
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|e| io_err(parent, &e))?;
        }
        fs::copy(&from, &to).map_err(|e| io_err(&from, &e))?;
    }
    Ok(())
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
    fn unsafe_paths_are_rejected() {
        let root = temp_dir("unsafe");
        let pkg = root.join("pkg");
        for bad in [
            "../escape.txt",
            "/abs.txt",
            "a\\b.txt",
            "a/../b.txt",
            MANIFEST,
        ] {
            let err = create(&pkg, &[(bad.to_owned(), Vec::new())], "x").unwrap_err();
            assert!(matches!(err, PackageError::UnsafePath(_)), "{bad}: {err}");
            assert!(!pkg.exists());
        }
        // A manifest smuggling a traversal path is rejected on read.
        create(&pkg, &sample_files(), "x").unwrap();
        let manifest = pkg.join(MANIFEST);
        let mut text = fs::read_to_string(&manifest).unwrap();
        text.push_str(&format!("{}  ../evil.txt\n", "0".repeat(64)));
        fs::write(&manifest, text).unwrap();
        let err = verify(&pkg).unwrap_err();
        assert!(matches!(err, PackageError::UnsafePath(_)), "{err}");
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
