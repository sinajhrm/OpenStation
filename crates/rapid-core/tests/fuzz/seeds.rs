//! The RAPID fuzzer's starting corpus.
//!
//! Every `.mod` file of `tests/corpus/valid`, `tests/corpus/invalid`,
//! `tests/corpus/fuzz` (the fuzzer's regressions) and `tests/golden`, read
//! the way OpenStation's tools read files: UTF-8, or byte for byte as
//! ISO-8859-1 when the bytes are not UTF-8.

use std::fs;
use std::path::{Path, PathBuf};

use fuzzkit::bytes::decode_lossy_latin1;

/// One starting input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seed {
    /// Where it came from, relative to `tests/` (`corpus/valid/04-….mod`).
    pub name: String,
    /// Its text.
    pub text: String,
}

/// The folders under `tests/` the seeds come from, in this order.
pub const SEED_DIRS: &[&str] = &["corpus/valid", "corpus/invalid", "corpus/fuzz", "golden"];

/// `rapid-core`'s `tests/` folder.
pub fn tests_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

/// The fuzzer's regression folder, `tests/corpus/fuzz`.
pub fn regressions_dir() -> PathBuf {
    tests_dir().join("corpus").join("fuzz")
}

/// Every seed, folder by folder, sorted by name within a folder.
///
/// # Errors
/// When a folder other than `corpus/fuzz` is missing, or a file cannot be
/// read: the message names the path.
pub fn load() -> Result<Vec<Seed>, String> {
    let root = tests_dir();
    let mut seeds = Vec::new();
    for dir in SEED_DIRS {
        let path = root.join(dir);
        if *dir == "corpus/fuzz" && !path.exists() {
            continue;
        }
        for file in mod_files(&path)? {
            let name = format!(
                "{dir}/{}",
                file.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            );
            seeds.push(Seed {
                name,
                text: read_text(&file)?,
            });
        }
    }
    Ok(seeds)
}

/// The `.mod` files directly inside `dir`, sorted.
///
/// # Errors
/// When `dir` cannot be read.
pub fn mod_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("cannot read the folder {}: {e}", dir.display()))?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "mod"))
        .collect();
    files.sort();
    Ok(files)
}

/// A file's text, decoded as the seeds are.
///
/// # Errors
/// When the file cannot be read.
pub fn read_text(path: &Path) -> Result<String, String> {
    fs::read(path)
        .map(|bytes| decode_lossy_latin1(&bytes))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
}
