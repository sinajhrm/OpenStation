//! Path safety for every write to disk of a path that came from an archive
//! or a manifest.
//!
//! Reading archives into memory stays tolerant (real controller backups
//! must keep opening); writing their members out is where a hostile or
//! damaged name does harm. Every such write runs [`check_all`] first, on
//! every platform alike, so that an archive that extracts on one system
//! extracts on the others too.
//!
//! The Windows naming rules applied here are Microsoft's, from "Naming
//! Files, Paths, and Namespaces" (learn.microsoft.com, Win32 file I/O):
//! the reserved characters `< > : " / \ | ? *`, NUL and the characters 1
//! to 31; the reserved device names CON, PRN, AUX, NUL, COM1-COM9,
//! LPT1-LPT9 and COM/LPT followed by the ISO 8859-1 superscript digits one,
//! two and three, also when an extension follows; no name ending in a
//! space or a period; and no assumption of case sensitivity.
//!
//! [`create_staging_dir`] and [`create_staging_file`] make the unique
//! sibling folders and files that exports and restores stage into: a fresh
//! name is taken with `create_dir` / `create_new`, so a path that already
//! exists is never reused, truncated or deleted.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The caps every capped read or write takes. Tests pass small ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest archive file that is read.
    pub max_archive_bytes: u64,
    /// Most members (files and folders) an archive, folder or manifest
    /// may list.
    pub max_entries: usize,
    /// Largest single file.
    pub max_file_bytes: u64,
    /// Largest sum of file sizes.
    pub max_total_bytes: u64,
    /// Longest relative path, in UTF-8 bytes.
    pub max_path_bytes: usize,
    /// Most components (folders plus the file name) in a relative path.
    pub max_depth: usize,
}

impl Limits {
    /// The caps used everywhere outside tests: 1 GiB archives, files and
    /// totals; 50 000 entries; 240-byte paths; 32 levels.
    // ASSUMPTION: the 240-byte path and 32-level depth caps are OpenStation
    // choices (room for a destination folder under the classic 260-character
    // Windows path limit), not a documented rule; see docs/decisions.md,
    // package M7-a1.
    pub const DEFAULT: Limits = Limits {
        max_archive_bytes: 1 << 30,
        max_entries: 50_000,
        max_file_bytes: 1 << 30,
        max_total_bytes: 1 << 30,
        max_path_bytes: 240,
        max_depth: 32,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Why a relative path may not be written to disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathProblem {
    /// The path, or one of its parts, is empty (`""`, `a//b`).
    Empty,
    /// The path starts with `/`.
    Absolute,
    /// The path starts with a drive letter (`C:`).
    Drive,
    /// A part is `.` or `..`.
    Parent,
    /// A `:` elsewhere (on Windows it would open an alternate data stream).
    Colon,
    /// A part is a reserved device name (the part is given).
    Reserved(String),
    /// A part ends in a period or a space (the part is given).
    TrailingDotOrSpace(String),
    /// A character Windows does not allow in names.
    BadChar(char),
    /// The path is longer than the limit (its length in bytes is given).
    TooLong(usize),
    /// The path has more parts than the limit (the count is given).
    TooDeep(usize),
    /// Another path has the same name when case is ignored (the other
    /// path is given; exact duplicates included).
    Duplicate(String),
    /// This path would have to be a file and a folder at once (the file
    /// path is given).
    FileAndFolder(String),
}

impl fmt::Display for PathProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "it has an empty part"),
            Self::Absolute => write!(f, "it starts at the root of the disk"),
            Self::Drive => write!(f, "it names a drive"),
            Self::Parent => write!(
                f,
                "it has a '.' or '..' part, which would point outside its own folder"
            ),
            Self::Colon => write!(f, "a ':' would write a hidden stream on Windows"),
            Self::Reserved(part) => write!(
                f,
                "{part:?} is a device name Windows reserves, with or without an extension"
            ),
            Self::TrailingDotOrSpace(part) => write!(
                f,
                "{part:?} ends in a period or a space, which Windows drops or refuses"
            ),
            Self::BadChar(c) => write!(
                f,
                "it holds the character {c:?}, which Windows does not allow in names"
            ),
            Self::TooLong(bytes) => write!(f, "it is {bytes} bytes long, more than allowed"),
            Self::TooDeep(parts) => write!(f, "it is {parts} folders deep, more than allowed"),
            Self::Duplicate(other) => write!(
                f,
                "it has the same name as {other:?} on a disk that ignores upper and lower case"
            ),
            Self::FileAndFolder(file) => write!(
                f,
                "{file:?} would have to be a file and a folder at the same time"
            ),
        }
    }
}

/// How many characters of a refused name a message shows. A name can be
/// tens of thousands of characters long (that is one way to be refused),
/// and a sentence that long helps nobody.
const SHOWN_NAME_CHARS: usize = 96;

/// The sentence for a refused path, naming the path and the reason, for
/// example `entry "RAPID/x.mod:hidden" is not a safe file name here (a ':'
/// would write a hidden stream on Windows)`. A name longer than
/// 96 characters is shown by its start and its length.
#[must_use]
pub fn message(path: &str, problem: &PathProblem) -> String {
    format!(
        "entry {} is not a safe file name here ({problem})",
        shown(path)
    )
}

/// A name as an error message shows it: quoted, and when it is longer than
/// 96 characters, its first 96 characters quoted followed by
/// `... (<n> bytes long)`.
#[must_use]
pub fn shown(name: &str) -> String {
    if name.chars().count() <= SHOWN_NAME_CHARS {
        return format!("{name:?}");
    }
    let start: String = name.chars().take(SHOWN_NAME_CHARS).collect();
    format!("{start:?}... ({} bytes long)", name.len())
}

/// The superscript digits one, two and three of ISO 8859-1, which Windows
/// reads as digits in COM and LPT device names.
const SUPERSCRIPT_DIGITS: [char; 3] = ['\u{b9}', '\u{b2}', '\u{b3}'];

/// True when `stem` (the part before the first `.`) is a reserved device
/// name, compared without regard to case.
fn is_reserved_stem(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    else {
        return false;
    };
    let mut chars = rest.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => ('1'..='9').contains(&c) || SUPERSCRIPT_DIGITS.contains(&c),
        _ => false,
    }
}

/// Check one part (a folder or file name).
fn check_part(part: &str) -> Result<(), PathProblem> {
    match part {
        "" => return Err(PathProblem::Empty),
        "." | ".." => return Err(PathProblem::Parent),
        _ => {}
    }
    for c in part.chars() {
        match c {
            ':' => return Err(PathProblem::Colon),
            '\\' | '<' | '>' | '"' | '|' | '?' | '*' | '\0'..='\u{1f}' => {
                return Err(PathProblem::BadChar(c));
            }
            _ => {}
        }
    }
    if part.ends_with('.') || part.ends_with(' ') {
        return Err(PathProblem::TrailingDotOrSpace(part.to_owned()));
    }
    let stem = part.split('.').next().unwrap_or(part);
    if is_reserved_stem(stem) {
        return Err(PathProblem::Reserved(part.to_owned()));
    }
    Ok(())
}

/// Check one `/`-separated relative path. A single trailing `/` (the way
/// archives mark a folder) is allowed.
///
/// # Errors
/// The first [`PathProblem`] found.
pub fn check(rel: &str, limits: &Limits) -> Result<(), PathProblem> {
    let rel = rel.strip_suffix('/').unwrap_or(rel);
    if rel.is_empty() {
        return Err(PathProblem::Empty);
    }
    if rel.starts_with('/') {
        return Err(PathProblem::Absolute);
    }
    let bytes = rel.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(PathProblem::Drive);
    }
    if rel.len() > limits.max_path_bytes {
        return Err(PathProblem::TooLong(rel.len()));
    }
    let mut depth = 0usize;
    for part in rel.split('/') {
        check_part(part)?;
        depth += 1;
    }
    if depth > limits.max_depth {
        return Err(PathProblem::TooDeep(depth));
    }
    Ok(())
}

/// Check a whole set of paths that are to be written under one root:
/// every path through [`check`], then no two files with the same name when
/// case is ignored (exact duplicates included), no file with the name of a
/// folder, and no path that is a file and also a parent folder of another.
/// A path ending in `/` names a folder; every other path names a file.
/// Folder entries that share a name when case is ignored (or repeat) merge
/// into one folder and are not refused, like the folders implied by file
/// paths.
///
/// # Errors
/// The first refused path (as given) with its [`PathProblem`].
pub fn check_all<'a>(
    paths: impl Iterator<Item = &'a str>,
    limits: &Limits,
) -> Result<(), (String, PathProblem)> {
    // Lower-cased path (without the folder slash) -> (path as given, is a file).
    let mut seen: BTreeMap<String, (&'a str, bool)> = BTreeMap::new();
    for path in paths {
        check(path, limits).map_err(|p| (path.to_owned(), p))?;
        let is_file = !path.ends_with('/');
        let key = path.strip_suffix('/').unwrap_or(path).to_lowercase();
        if let Some((other, other_is_file)) = seen.get(&key) {
            if !is_file && !*other_is_file {
                // Two folder entries with one name when case is ignored
                // (or the same folder listed twice) merge into one folder,
                // as folders implied by file paths do: harmless, since
                // their files are still compared one by one.
                continue;
            }
            let problem = if is_file == *other_is_file {
                PathProblem::Duplicate((*other).to_owned())
            } else if is_file {
                PathProblem::FileAndFolder(path.to_owned())
            } else {
                PathProblem::FileAndFolder((*other).to_owned())
            };
            return Err((path.to_owned(), problem));
        }
        seen.insert(key, (path, is_file));
    }
    // A file may not be the parent folder of any other path.
    for (key, (path, _)) in &seen {
        let mut end = 0usize;
        while let Some(slash) = key[end..].find('/') {
            let parent = &key[..end + slash];
            if let Some((file, true)) = seen.get(parent) {
                return Err((
                    (*path).to_owned(),
                    PathProblem::FileAndFolder((*file).to_owned()),
                ));
            }
            end += slash + 1;
        }
    }
    Ok(())
}

/// How many fresh names [`create_staging_dir`] and [`create_staging_file`]
/// try before giving up.
const STAGING_TRIES: u32 = 1000;

/// True when a create failed because `path` is already taken. Windows
/// answers "access denied", not "already exists", when a file is created
/// with `create_new` over an existing folder, so anything that exists
/// counts as taken.
fn taken(e: &io::Error, path: &Path) -> bool {
    e.kind() == io::ErrorKind::AlreadyExists || fs::symlink_metadata(path).is_ok()
}

/// The sibling `.<name>.<tag>-<pid>-<n>` of `dest`.
fn staging_name(dest: &Path, tag: &str, n: u32) -> io::Result<PathBuf> {
    let name = dest.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} does not end in a file or folder name", dest.display()),
        )
    })?;
    let mut staged = std::ffi::OsString::from(".");
    staged.push(name);
    staged.push(format!(".{tag}-{}-{n}", std::process::id()));
    Ok(dest.with_file_name(staged))
}

/// Create a new, empty folder beside `dest` to stage into, named
/// `.<name>.partial-<pid>-<n>`. A name that already exists is skipped,
/// never reused or deleted.
///
/// # Errors
/// The file system's error, or `AlreadyExists` when every name is taken.
pub fn create_staging_dir(dest: &Path) -> io::Result<PathBuf> {
    for n in 0..STAGING_TRIES {
        let path = staging_name(dest, "partial", n)?;
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if taken(&e, &path) => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "no free staging name beside {} (tried {STAGING_TRIES})",
            dest.display()
        ),
    ))
}

/// Create a new, empty file beside `dest` to stage into, named
/// `.<name>.partial-<pid>-<n>`, opened for writing with `create_new`. A
/// name that already exists is skipped, never truncated or deleted.
///
/// # Errors
/// As [`create_staging_dir`].
pub fn create_staging_file(dest: &Path) -> io::Result<(PathBuf, fs::File)> {
    for n in 0..STAGING_TRIES {
        let path = staging_name(dest, "partial", n)?;
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(e) if taken(&e, &path) => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "no free staging name beside {} (tried {STAGING_TRIES})",
            dest.display()
        ),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    const L: Limits = Limits::DEFAULT;

    fn refused(path: &str) -> PathProblem {
        match check(path, &L) {
            Err(p) => p,
            Ok(()) => panic!("{path:?} was accepted"),
        }
    }

    #[test]
    fn reserved_names_refused() {
        for bad in [
            "CON",
            "con",
            "HOME/Prn",
            "aux.txt",
            "nul.tar.gz",
            "RAPID/COM1.mod",
            "lpt9",
            "Lpt5.log",
        ] {
            assert!(
                matches!(refused(bad), PathProblem::Reserved(_)),
                "{bad}: {:?}",
                check(bad, &L)
            );
        }
        // Near misses are ordinary names.
        for ok in [
            "CONSOLE", "COM10", "LPT0", "COM", "a.con", "NULL.txt", "aux_1",
        ] {
            assert_eq!(check(ok, &L), Ok(()), "{ok}");
        }
    }

    #[test]
    fn superscript_com_lpt_refused() {
        for digit in SUPERSCRIPT_DIGITS {
            for stem in ["COM", "lpt"] {
                let name = format!("HOME/{stem}{digit}.txt");
                assert!(
                    matches!(refused(&name), PathProblem::Reserved(_)),
                    "{name:?}"
                );
            }
        }
        // Other superscripts are not digits Windows reads in device names.
        assert_eq!(check("COM\u{2074}", &L), Ok(()));
    }

    #[test]
    fn colon_and_ads_refused() {
        assert_eq!(refused("RAPID/x.mod:hidden"), PathProblem::Colon);
        assert_eq!(refused("ab:c"), PathProblem::Colon);
        assert_eq!(refused("HOME/f:Zone.Identifier"), PathProblem::Colon);
        assert_eq!(refused("C:/Windows/x"), PathProblem::Drive);
        assert_eq!(refused("c:x"), PathProblem::Drive);
        let msg = message("RAPID/x.mod:hidden", &PathProblem::Colon);
        assert_eq!(
            msg,
            "entry \"RAPID/x.mod:hidden\" is not a safe file name here \
             (a ':' would write a hidden stream on Windows)"
        );
    }

    #[test]
    fn a_very_long_name_is_shown_by_its_start_and_its_length() {
        // 96 characters are shown in full, one more is cut.
        let fits = "a".repeat(96);
        let whole = message(&fits, &PathProblem::Colon);
        assert!(whole.contains(&format!("entry {fits:?} is not")), "{whole}");
        let long = "a/".repeat(10_000);
        let msg = message(&long, &PathProblem::Colon);
        let start = "a/".repeat(48);
        assert_eq!(
            msg,
            format!(
                "entry {start:?}... (20000 bytes long) is not a safe file name here \
                 (a ':' would write a hidden stream on Windows)"
            )
        );
        // Characters, not bytes, are counted, so a name is never cut inside one.
        let wide = "é".repeat(200);
        let cut = message(&wide, &PathProblem::Colon);
        assert!(
            cut.starts_with(&format!("entry {:?}... (400 bytes long)", "é".repeat(96))),
            "{cut}"
        );
        // The same rule on its own, for messages about other names.
        assert_eq!(shown("a.mod"), "\"a.mod\"");
        assert_eq!(
            shown(&"b".repeat(97)),
            format!("{:?}... (97 bytes long)", "b".repeat(96))
        );
    }

    #[test]
    fn trailing_dot_space_refused() {
        for bad in ["a.", "HOME/dir./f", "x ", "HOME/New folder /f"] {
            assert!(
                matches!(refused(bad), PathProblem::TrailingDotOrSpace(_)),
                "{bad}"
            );
        }
        assert_eq!(check(".hidden", &L), Ok(()));
        assert_eq!(check("HOME/ lead", &L), Ok(()));
    }

    #[test]
    fn nul_and_control_chars_refused() {
        assert_eq!(refused("a\0b"), PathProblem::BadChar('\0'));
        assert_eq!(refused("a\u{1}"), PathProblem::BadChar('\u{1}'));
        assert_eq!(refused("tab\there"), PathProblem::BadChar('\t'));
        assert_eq!(refused("x\u{1f}"), PathProblem::BadChar('\u{1f}'));
        for c in ['\\', '<', '>', '"', '|', '?', '*'] {
            assert_eq!(refused(&format!("a{c}b")), PathProblem::BadChar(c));
        }
        // DEL and characters past ASCII are allowed.
        assert_eq!(check("a\u{7f}", &L), Ok(()));
        assert_eq!(check("HOME/\u{d6}l.txt", &L), Ok(()));
        // The structural problems.
        assert_eq!(refused(""), PathProblem::Empty);
        assert_eq!(refused("a//b"), PathProblem::Empty);
        assert_eq!(refused("/abs"), PathProblem::Absolute);
        assert_eq!(refused("a/../b"), PathProblem::Parent);
        assert_eq!(refused("./a"), PathProblem::Parent);
    }

    #[test]
    fn case_collision_refused() {
        let err = check_all(["RAPID/a.mod", "rapid/A.MOD"].into_iter(), &L).unwrap_err();
        assert_eq!(
            err,
            (
                "rapid/A.MOD".to_owned(),
                PathProblem::Duplicate("RAPID/a.mod".to_owned())
            )
        );
        let err = check_all(["x", "x"].into_iter(), &L).unwrap_err();
        assert_eq!(err.1, PathProblem::Duplicate("x".to_owned()));
        // Non-ASCII letters fold too.
        let err = check_all(["\u{c4}.txt", "\u{e4}.txt"].into_iter(), &L).unwrap_err();
        assert!(matches!(err.1, PathProblem::Duplicate(_)));
        // Folders that differ only in case merge on such a disk: harmless
        // for their files, which differ.
        assert_eq!(
            check_all(["HOME/a.txt", "home/b.txt"].into_iter(), &L),
            Ok(())
        );
        // Explicit folder entries merge the same way, and a folder listed
        // twice is not refused either.
        assert_eq!(
            check_all(["HOME/", "Home/", "home/c.txt"].into_iter(), &L),
            Ok(())
        );
        assert_eq!(check_all(["d/", "d/"].into_iter(), &L), Ok(()));
        // Their files are still compared one by one.
        let err = check_all(["HOME/", "Home/", "HOME/x", "Home/X"].into_iter(), &L).unwrap_err();
        assert_eq!(err.1, PathProblem::Duplicate("HOME/x".to_owned()));
    }

    #[test]
    fn file_and_folder_conflict_refused() {
        let err = check_all(["a/b", "a"].into_iter(), &L).unwrap_err();
        assert_eq!(err.1, PathProblem::FileAndFolder("a".to_owned()));
        let err = check_all(["HOME/x", "home/X/y.txt"].into_iter(), &L).unwrap_err();
        assert_eq!(err.1, PathProblem::FileAndFolder("HOME/x".to_owned()));
        // A folder entry and a file of the same name.
        let err = check_all(["d/", "D"].into_iter(), &L).unwrap_err();
        assert_eq!(err.1, PathProblem::FileAndFolder("D".to_owned()));
        let err = check_all(["d", "d/"].into_iter(), &L).unwrap_err();
        assert_eq!(err.1, PathProblem::FileAndFolder("d".to_owned()));
        // A folder entry that is also the parent of files is ordinary.
        assert_eq!(check_all(["d/", "d/f.txt"].into_iter(), &L), Ok(()));
    }

    #[test]
    fn depth_and_length_limits() {
        let small = Limits {
            max_path_bytes: 10,
            max_depth: 3,
            ..L
        };
        assert_eq!(check("abcdefghij", &small), Ok(()));
        assert_eq!(check("abcdefghijk", &small), Err(PathProblem::TooLong(11)));
        assert_eq!(check("a/b/c", &small), Ok(()));
        assert_eq!(check("a/b/c/d", &small), Err(PathProblem::TooDeep(4)));
        // The folder slash does not count.
        assert_eq!(check("a/b/c/", &small), Ok(()));
        let deep = vec!["d"; 33].join("/");
        assert_eq!(check(&deep, &L), Err(PathProblem::TooDeep(33)));
        let long = "x".repeat(241);
        assert_eq!(check(&long, &L), Err(PathProblem::TooLong(241)));
        let err = check_all(["ok", "abcdefghijk"].into_iter(), &small).unwrap_err();
        assert_eq!(err.0, "abcdefghijk");
    }

    #[test]
    fn ordinary_controller_paths_accepted() {
        // The layout names of a RobotWare 6 backup (see the irc5 tests).
        let paths = [
            "BACKINFO/",
            "BACKINFO/backinfo.txt",
            "HOME/",
            "HOME/New folder/",
            "RAPID/TASK1/PROGMOD/Cuts.mod",
            "RAPID/TASK1/PROGMOD/MainModule.mod",
            "RAPID/TASK1/SYSMOD/user.sys",
            "RAPID/TASK2/SYSMOD/user.sys",
            "SYSPAR/EIO.cfg",
            "system.xml",
        ];
        assert_eq!(check_all(paths.into_iter(), &L), Ok(()));
    }

    #[test]
    fn staging_names_skip_existing_paths() {
        let root = std::env::temp_dir().join(format!(
            "openstation-safe-path-stage-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dest = root.join("out");
        // Someone else's file holds the first name.
        let taken = staging_name(&dest, "partial", 0).unwrap();
        fs::write(&taken, b"keep me").unwrap();
        let dir = create_staging_dir(&dest).unwrap();
        assert_ne!(dir, taken);
        assert!(dir.is_dir());
        let (file, _) = create_staging_file(&dest).unwrap();
        assert_ne!(file, taken);
        assert_ne!(file, dir);
        assert_eq!(fs::read(&taken).unwrap(), b"keep me");
        assert!(create_staging_dir(Path::new("/")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
