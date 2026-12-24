//! Station backup format 1 (`.osbackup`): one uncompressed tar file holding a
//! station and everything it needs to reopen and run, with a SHA-256
//! manifest over its files, so that any changed byte is found and named.
//!
//! This module is pure: no app types, nothing written to disk ([`open_file`]
//! only reads). What goes into a backup (station JSON, geometry, RAPID,
//! controller files, run settings) is the caller's choice; this module
//! fixes the container, checks it, and refuses anything it cannot vouch for.
//!
//! # The format, byte by byte
//!
//! - **Container.** A tar archive in the ustar dialect, written by this
//!   crate's one tar writer, in one canonical header form: mode `0000644`,
//!   owner and group `0000000`, the fixed time field `15304621247` (no real
//!   time stamp anywhere, so the same content always gives the same bytes),
//!   magic `ustar\0` version `00`, checksum `%06o\0 `, no user or group
//!   names, numbers zero-padded and NUL-terminated. Only files (type `'0'`)
//!   and folders (type `'5'`, size zero, name ending in `/`). Data is padded
//!   with zero bytes to the 512-byte block.
//! - **Members, in order.** `OSBACKUP.txt` first; then the payload's files
//!   and folders, sorted by stored name in byte order; `MANIFEST.sha256`
//!   last; then exactly two 512-byte zero blocks and the end of the file.
//! - **Names.** A stored name holds only bytes 0x20 to 0x7E. Every byte of
//!   the UTF-8 path outside that range, and `%` itself, is written `%XX` in
//!   upper-case hex; no other byte is escaped, so every path has exactly one
//!   stored form. (The tar reader reads name bytes as Latin-1; escaping
//!   keeps non-ASCII paths intact across writing and reading.) A path whose
//!   stored form does not fit the ustar prefix (155 bytes) and name
//!   (100 bytes) fields is refused when the backup is made.
//! - **`OSBACKUP.txt`.** UTF-8 `key: value` lines, each ended by LF:
//!   `format: openstation-station-backup`, `version: 1`,
//!   `created-by: <program and version>`, `robotware: <version>` (only when
//!   given), `station: <file name of the station>`, and a `note:` line saying
//!   that this is not a RobotWare backup. A reader ignores keys it does not
//!   know.
//! - **`MANIFEST.sha256`.** One line `<64 lower-case hex digits>  <stored
//!   name>` + LF for every file member (including `OSBACKUP.txt`, not the
//!   folders), sorted by stored name in byte order, each name once; then a
//!   last line `<hex>  MANIFEST.sha256` + LF whose hex is the SHA-256 of
//!   every manifest byte before it. No blank lines, no other whitespace,
//!   upper-case hex refused.
//! - **Geometry.** A file under `geometry/` is named
//!   `geometry/<SHA-256 of its bytes>.json`: content-addressed.
//!
//! # Version rule
//!
//! The format version (`version:` in `OSBACKUP.txt`) is its own sequence,
//! starting at 1; it is not the `.ostation` version. **Frozen for every
//! future version**: the container rules above (canonical ustar headers,
//! files and folders only, zero padding, the two end blocks), the name
//! escaping, `OSBACKUP.txt` as the first member with its `format:` and
//! `version:` lines, and the manifest's syntax and its place as the last
//! member. So any reader can check a backup's integrity before it reads
//! the version. A new version may add members and `OSBACKUP.txt` keys and
//! change what the payload holds; it raises the number. A reader refuses a
//! higher version than it knows ([`BackupError::NewerFormat`]), after the
//! integrity checks, and reads every version up to its own.
//!
//! # How a backup is checked
//!
//! [`open`] is the one way to read a backup, and runs the checks in this
//! order, so that a flipped byte gets the message of the region it is in:
//!
//! 1. size cap; the file starts with the name `OSBACKUP.txt` (at most one
//!    byte off, which a damaged header explains); the strict tar reading
//!    (each header: checksum, then byte for byte the canonical form;
//!    padding zero; entry cap);
//! 2. the last member is `MANIFEST.sha256`, followed by exactly 1024 zero
//!    bytes and the end of the file;
//! 3. the manifest's syntax and its own checksum;
//! 4. every listed file's hash, then nothing listed is missing and nothing
//!    present is unlisted;
//! 5. `OSBACKUP.txt` is the first member and names this format, at a
//!    version this program reads;
//! 6. the decoded names pass [`safe_path::check_all`], and geometry files
//!    are named by their hash.
//!
//! The full story of the format's decisions: docs/plan/notes/M7-a2.md
//! (section "Decisions and assumptions"), which goes into docs/decisions.md
//! as the entry "Station backup format 1 (`backup::osbackup`)".

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::Path;

use codec::hash::sha256;
use codec::hex;

use crate::safe_path::{self, Limits, PathProblem, shown};
use crate::tar::{self, EntryKind, HeaderFault, StrictError, TarArchive, TarEntry, testkit};

/// The value of `format:` in `OSBACKUP.txt`.
pub const FORMAT: &str = "openstation-station-backup";
/// The format version this program writes and the highest it reads.
pub const VERSION: u32 = 1;
/// The file name extension of a station backup.
pub const EXTENSION: &str = "osbackup";
/// The first member: the description.
pub const HEADER_FILE: &str = "OSBACKUP.txt";
/// The last member: the manifest.
pub const MANIFEST_FILE: &str = "MANIFEST.sha256";
/// The folder whose files are named by their content hash.
pub const GEOMETRY_DIR: &str = "geometry/";
/// The `note:` line of `OSBACKUP.txt`.
pub const NOTE: &str = "This is an OpenStation station backup, not a RobotWare backup. \
                        It cannot be restored on a controller.";

/// The two zero blocks that end the archive.
const END_MARKER: usize = 1024;

/// What `OSBACKUP.txt` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// The format version.
    pub version: u32,
    /// The program that made the backup, with its version.
    pub created_by: String,
    /// The RobotWare version the station targets, when it names one.
    pub robotware: Option<String>,
    /// The file name of the station.
    pub station: String,
}

impl Header {
    /// A header for a backup written now by this program.
    #[must_use]
    pub fn new(station: impl Into<String>, robotware: Option<String>) -> Self {
        Self {
            version: VERSION,
            created_by: format!("OpenStation {}", crate::crate_version()),
            robotware,
            station: station.into(),
        }
    }

    /// The text of `OSBACKUP.txt`.
    fn to_text(&self) -> String {
        let mut text = format!(
            "format: {FORMAT}\nversion: {}\ncreated-by: {}\n",
            self.version, self.created_by
        );
        if let Some(rw) = &self.robotware {
            text.push_str(&format!("robotware: {rw}\n"));
        }
        text.push_str(&format!("station: {}\nnote: {NOTE}\n", self.station));
        text
    }

    /// Read `OSBACKUP.txt` (its data starts at `offset`).
    fn parse(data: &[u8], offset: usize) -> Result<Self, BackupError> {
        let not = |why: String| BackupError::NotABackup { why, offset };
        let text = std::str::from_utf8(data)
            .map_err(|_| not(format!("{HEADER_FILE} is not UTF-8 text")))?;
        let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let Some((key, value)) = line.split_once(": ") else {
                continue;
            };
            let known = ["format", "version", "created-by", "robotware", "station"];
            if known.contains(&key) && fields.insert(key, value).is_some() {
                return Err(not(format!("{HEADER_FILE} names {key} twice")));
            }
        }
        if fields.get("format") != Some(&FORMAT) {
            return Err(not(format!(
                "{HEADER_FILE} does not name the format {FORMAT}"
            )));
        }
        let version = fields
            .get("version")
            .ok_or_else(|| not(format!("{HEADER_FILE} has no version line")))?;
        if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit()) {
            return Err(not(format!(
                "{HEADER_FILE} has a version that is not a whole number"
            )));
        }
        let version: u32 = version.parse().map_err(|_| {
            not(format!(
                "{HEADER_FILE} has a version number too large to be real"
            ))
        })?;
        if version == 0 {
            return Err(not(format!(
                "{HEADER_FILE} says version 0, which does not exist"
            )));
        }
        if version > VERSION {
            return Err(BackupError::NewerFormat {
                found: version,
                supported: VERSION,
            });
        }
        let created_by = fields
            .get("created-by")
            .ok_or_else(|| not(format!("{HEADER_FILE} has no created-by line")))?;
        let station = fields
            .get("station")
            .ok_or_else(|| not(format!("{HEADER_FILE} has no station line")))?;
        Ok(Self {
            version,
            created_by: (*created_by).to_owned(),
            robotware: fields.get("robotware").map(|s| (*s).to_owned()),
            station: (*station).to_owned(),
        })
    }
}

/// Why a station backup could not be made or read. Every refusal of
/// [`open`] names the region and the byte offset (or the file) at fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupError {
    /// A member header is damaged or not in the canonical form.
    HeaderDamaged {
        /// Zero-based index of the member.
        entry: usize,
        /// The path of the member before it, if there is one.
        after: Option<String>,
        /// The header's first byte, or the first byte that differs from
        /// the canonical form.
        offset: usize,
        /// What is wrong.
        fault: HeaderFault,
    },
    /// A member name that is not a name this format writes (not a plain
    /// path, or not in the escaped form).
    BadName {
        /// Zero-based index of the member.
        entry: usize,
        /// The name as stored.
        name: String,
        /// The member header's first byte.
        offset: usize,
    },
    /// Bytes after a file's data are not zero.
    Padding {
        /// The file.
        path: String,
        /// The first byte that is not zero.
        offset: usize,
    },
    /// The file ends inside a member.
    Truncated {
        /// Zero-based index of the member.
        entry: usize,
        /// Where its header starts.
        offset: usize,
    },
    /// The file does not end with the manifest, two zero blocks and
    /// nothing else.
    EndMarker {
        /// The first byte that is wrong (or where the file ends early).
        offset: usize,
    },
    /// The manifest itself is damaged.
    ManifestDamaged {
        /// The line (counted from one), when one line is at fault.
        line: Option<usize>,
        /// Where that line starts, or where the manifest's data starts.
        offset: usize,
        /// What is wrong.
        why: &'static str,
    },
    /// A file's bytes do not match the manifest.
    Tampered {
        /// The file.
        path: String,
        /// The hash the manifest lists.
        expected: String,
        /// The hash of the bytes in the backup.
        actual: String,
        /// Where the file's data starts.
        offset: usize,
    },
    /// A geometry file not named by its own content hash.
    GeometryName {
        /// The file.
        path: String,
        /// The hash of its bytes.
        actual: String,
        /// Where its data starts.
        offset: usize,
    },
    /// A file the manifest does not list.
    Unlisted {
        /// The file.
        path: String,
        /// Where its header starts.
        offset: usize,
    },
    /// A file the manifest lists that the backup does not hold.
    Missing {
        /// The file.
        path: String,
        /// The manifest line (counted from one).
        line: usize,
        /// Where that line starts.
        offset: usize,
    },
    /// Not a station backup at all, or its description is unreadable.
    NotABackup {
        /// Why, in words.
        why: String,
        /// Where.
        offset: usize,
    },
    /// A station backup of a later format version.
    NewerFormat {
        /// The version it has.
        found: u32,
        /// The highest version this program reads.
        supported: u32,
    },
    /// Over one of the [`Limits`].
    TooLarge {
        /// What, in words, with the numbers.
        what: String,
    },
    /// A path that may not be written to disk ([`safe_path`]).
    UnsafePath {
        /// The path (decoded).
        path: String,
        /// Why.
        problem: PathProblem,
        /// The member header's first byte, when reading a backup.
        offset: Option<usize>,
    },
    /// A path whose stored form does not fit a tar header (when making a
    /// backup).
    NameTooLong {
        /// The path.
        path: String,
    },
    /// Something given to [`create`] that a backup cannot hold.
    BadInput {
        /// What, in words.
        what: String,
    },
    /// The file could not be read.
    Io {
        /// The file.
        path: String,
        /// The system's message.
        error: String,
    },
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HeaderDamaged {
                entry,
                after,
                offset,
                fault,
            } => {
                let reason = match fault {
                    HeaderFault::Checksum => "its checksum differs".to_owned(),
                    HeaderFault::Number(field) => format!("its {field} field is unreadable"),
                    HeaderFault::Type(_) => "it is not a file or a folder".to_owned(),
                    HeaderFault::NotCanonical => {
                        "it is not in the one form OpenStation writes".to_owned()
                    }
                };
                let place = match after {
                    Some(path) => format!("the entry after {}", shown(path)),
                    None => "the first entry".to_owned(),
                };
                write!(
                    f,
                    "the station backup is damaged at byte {offset}: entry {}'s header does not \
                     match ({reason}; {place})",
                    entry + 1
                )
            }
            Self::BadName {
                entry,
                name,
                offset,
            } => write!(
                f,
                "the station backup is damaged at byte {offset}: entry {} has the name {}, \
                 which is not a name OpenStation writes",
                entry + 1,
                shown(name)
            ),
            Self::Padding { path, offset } => write!(
                f,
                "the station backup was altered: the bytes after the end of {} at byte {offset} \
                 are not zero",
                shown(path)
            ),
            Self::Truncated { entry, offset } => write!(
                f,
                "the station backup is cut short: it ends in the middle of entry {}, which \
                 starts at byte {offset}",
                entry + 1
            ),
            Self::EndMarker { offset } => write!(
                f,
                "the station backup is damaged at byte {offset}: it must end with its manifest \
                 and two empty 512-byte blocks"
            ),
            Self::ManifestDamaged { line, offset, why } => match line {
                Some(n) => write!(
                    f,
                    "the station backup's manifest itself is damaged (line {n}, at byte \
                     {offset}): {why}"
                ),
                None => write!(
                    f,
                    "the station backup's manifest itself is damaged (it starts at byte \
                     {offset}): {why}"
                ),
            },
            Self::Tampered {
                path,
                expected,
                actual,
                offset,
            } => write!(
                f,
                "{} in the station backup was modified or corrupted (sha256 {actual}, the \
                 manifest says {expected}; its data starts at byte {offset})",
                shown(path)
            ),
            Self::GeometryName {
                path,
                actual,
                offset,
            } => write!(
                f,
                "{} in the station backup is not named by its own content hash (sha256 \
                 {actual}; its data starts at byte {offset})",
                shown(path)
            ),
            Self::Unlisted { path, offset } => write!(
                f,
                "{} in the station backup (at byte {offset}) is not listed in its manifest: \
                 something was added",
                shown(path)
            ),
            Self::Missing { path, line, offset } => write!(
                f,
                "the station backup's manifest lists {} (line {line}, at byte {offset}), but \
                 the backup does not hold it",
                shown(path)
            ),
            Self::NotABackup { why, offset } => write!(
                f,
                "this file is not an OpenStation station backup: {why} (at byte {offset})"
            ),
            Self::NewerFormat { found, supported } => write!(
                f,
                "the station backup is format version {found} ({HEADER_FILE}, the member at \
                 byte 0, says so); this OpenStation reads versions up to {supported}: open it \
                 with a newer OpenStation"
            ),
            Self::TooLarge { what } => write!(f, "the station backup is too large: {what}"),
            Self::UnsafePath {
                path,
                problem,
                offset,
            } => match offset {
                Some(at) => write!(
                    f,
                    "the station backup holds a member at byte {at} that cannot be written \
                     safely: {}",
                    safe_path::message(path, problem)
                ),
                None => write!(
                    f,
                    "{}: it cannot go into a station backup",
                    safe_path::message(path, problem)
                ),
            },
            Self::NameTooLong { path } => write!(
                f,
                "{} cannot go into a station backup: its stored name does not fit a tar header \
                 (a folder part of up to 155 bytes and a name of up to 100; every byte of a \
                 character outside ASCII is stored as three)",
                shown(path)
            ),
            Self::BadInput { what } => write!(f, "cannot write the station backup: {what}"),
            Self::Io { path, error } => {
                write!(f, "cannot read the station backup {path}: {error}")
            }
        }
    }
}

impl std::error::Error for BackupError {}

/// A backup that passed every check of [`open`]. Built only by [`open`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    header: Header,
    files: BTreeMap<String, Vec<u8>>,
    dirs: Vec<String>,
}

impl Verified {
    /// What `OSBACKUP.txt` says.
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The payload files by path (decoded, `/`-separated), without
    /// `OSBACKUP.txt` and `MANIFEST.sha256`.
    #[must_use]
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.files
    }

    /// The payload's folder members (decoded, without the trailing `/`),
    /// sorted.
    #[must_use]
    pub fn dirs(&self) -> &[String] {
        &self.dirs
    }

    /// The header, files and folders, taken apart.
    #[must_use]
    pub fn into_parts(self) -> (Header, BTreeMap<String, Vec<u8>>, Vec<String>) {
        (self.header, self.files, self.dirs)
    }
}

/// The stored form of `path`: bytes 0x20 to 0x7E kept, every other byte of
/// the UTF-8 text and `%` itself written `%XX` in upper-case hex.
fn encode_name(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if (0x20..=0x7e).contains(&b) && b != b'%' {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The path a stored name stands for, or `None` when the name is not in
/// the one stored form (a byte outside 0x20 to 0x7E, a lower-case or
/// unneeded escape, a lone `%`, or bytes that are not UTF-8).
fn decode_name(stored: &str) -> Option<String> {
    let hex_digit = |c: char| match c {
        '0'..='9' => Some(c as u8 - b'0'),
        'A'..='F' => Some(c as u8 - b'A' + 10),
        _ => None,
    };
    let mut bytes = Vec::with_capacity(stored.len());
    let mut chars = stored.chars();
    while let Some(c) = chars.next() {
        if !(' '..='~').contains(&c) {
            return None;
        }
        if c != '%' {
            bytes.push(c as u8);
            continue;
        }
        let hi = hex_digit(chars.next()?)?;
        let lo = hex_digit(chars.next()?)?;
        let b = (hi << 4) | lo;
        if (0x20..=0x7e).contains(&b) && b != b'%' {
            return None; // this byte is always written as itself
        }
        bytes.push(b);
    }
    String::from_utf8(bytes).ok()
}

/// A stored name as messages show it: decoded when it decodes.
fn display_name(stored: &str) -> String {
    decode_name(stored).unwrap_or_else(|| stored.to_owned())
}

/// SHA-256 as lower-case hex.
fn hash_hex(data: &[u8]) -> String {
    hex::encode(&sha256(data))
}

/// A header field value must be one line.
fn check_value(key: &str, value: &str) -> Result<(), BackupError> {
    if value.is_empty() || value.contains(['\n', '\r']) {
        return Err(BackupError::BadInput {
            what: format!("the {key} value must be one line of text, not empty"),
        });
    }
    Ok(())
}

/// Write a station backup: `OSBACKUP.txt` from `header`, the `files`
/// (`/`-separated relative paths with their bytes) and the folder members
/// `dirs` (for empty folders; a trailing `/` is allowed), then
/// `MANIFEST.sha256`, in format 1. The same input always gives the same
/// bytes.
///
/// # Errors
/// [`BackupError::BadInput`] for a header that is not version 1 or has a
/// value that is empty or more than one line, a file path that ends in
/// `/`, or a geometry file not named by its hash; [`BackupError::UnsafePath`] for a path [`safe_path`]
/// refuses (including a payload file named like `OSBACKUP.txt` or
/// `MANIFEST.sha256` in any case); [`BackupError::NameTooLong`];
/// [`BackupError::TooLarge`] over the limits.
pub fn create(
    header: &Header,
    files: &[(String, Vec<u8>)],
    dirs: &[String],
    limits: &Limits,
) -> Result<Vec<u8>, BackupError> {
    if header.version != VERSION {
        return Err(BackupError::BadInput {
            what: format!(
                "this OpenStation writes format version {VERSION}, not {}",
                header.version
            ),
        });
    }
    check_value("created-by", &header.created_by)?;
    check_value("station", &header.station)?;
    if let Some(rw) = &header.robotware {
        check_value("robotware", rw)?;
    }
    // safe_path reads a trailing `/` as a folder, but a file member's name
    // never ends in one ([`open`] refuses it): a file path that does is not
    // a file.
    if let Some((path, _)) = files.iter().find(|(p, _)| p.ends_with('/')) {
        return Err(BackupError::BadInput {
            what: format!(
                "{} ends in '/': a file's path names a file, not a folder",
                shown(path)
            ),
        });
    }

    let dirs: BTreeSet<&str> = dirs
        .iter()
        .map(|d| d.strip_suffix('/').unwrap_or(d))
        .collect();
    let dir_names: Vec<String> = dirs.iter().map(|d| format!("{d}/")).collect();
    let names = [HEADER_FILE, MANIFEST_FILE]
        .into_iter()
        .chain(files.iter().map(|(p, _)| p.as_str()))
        .chain(dir_names.iter().map(String::as_str));
    safe_path::check_all(names, limits).map_err(|(path, problem)| BackupError::UnsafePath {
        path,
        problem,
        offset: None,
    })?;

    let members = files.len() + dirs.len() + 2;
    if members > limits.max_entries {
        return Err(BackupError::TooLarge {
            what: format!(
                "{members} members, more than the limit of {}",
                limits.max_entries
            ),
        });
    }
    let mut total = 0u64;
    for (path, data) in files {
        let len = data.len() as u64;
        if len > limits.max_file_bytes {
            return Err(BackupError::TooLarge {
                what: format!(
                    "{} is {len} bytes, more than the limit of {}",
                    shown(path),
                    limits.max_file_bytes
                ),
            });
        }
        total = total.saturating_add(len);
    }
    if total > limits.max_total_bytes {
        return Err(BackupError::TooLarge {
            what: format!(
                "the files hold {total} bytes, more than the limit of {}",
                limits.max_total_bytes
            ),
        });
    }

    // Stored names, hashes, and the geometry naming rule.
    let mut payload: Vec<(String, Option<&[u8]>)> = Vec::with_capacity(members);
    let mut listed: Vec<(String, String)> = Vec::with_capacity(files.len() + 1);
    for (path, data) in files {
        let actual = hash_hex(data);
        if let Some(rest) = path.strip_prefix(GEOMETRY_DIR)
            && rest != format!("{actual}.json")
        {
            return Err(BackupError::BadInput {
                what: format!(
                    "{} must be named {GEOMETRY_DIR}{actual}.json, its own content hash",
                    shown(path)
                ),
            });
        }
        let stored = encode_name(path);
        if tar::ustar_split(&stored).is_none() {
            return Err(BackupError::NameTooLong { path: path.clone() });
        }
        listed.push((stored.clone(), actual));
        payload.push((stored, Some(data.as_slice())));
    }
    for dir in &dirs {
        let stored = format!("{}/", encode_name(dir));
        if tar::ustar_split(&stored).is_none() {
            return Err(BackupError::NameTooLong {
                path: (*dir).to_owned(),
            });
        }
        payload.push((stored, None));
    }
    payload.sort_by(|a, b| a.0.cmp(&b.0));

    let header_text = header.to_text();
    listed.push((HEADER_FILE.to_owned(), hash_hex(header_text.as_bytes())));
    listed.sort();
    let mut manifest = String::new();
    for (name, hash) in &listed {
        manifest.push_str(&format!("{hash}  {name}\n"));
    }
    let own = hash_hex(manifest.as_bytes());
    manifest.push_str(&format!("{own}  {MANIFEST_FILE}\n"));

    let mut tar_members: Vec<(&str, Option<&[u8]>)> = Vec::with_capacity(members);
    tar_members.push((HEADER_FILE, Some(header_text.as_bytes())));
    tar_members.extend(payload.iter().map(|(name, data)| (name.as_str(), *data)));
    tar_members.push((MANIFEST_FILE, Some(manifest.as_bytes())));
    let bytes = testkit::archive(&tar_members, testkit::Dialect::Ustar);
    if bytes.len() as u64 > limits.max_archive_bytes {
        return Err(BackupError::TooLarge {
            what: format!(
                "it would be {} bytes, more than the limit of {}",
                bytes.len(),
                limits.max_archive_bytes
            ),
        });
    }
    Ok(bytes)
}

/// The start of every station backup: the first header's name field.
const FIRST_NAME: &[u8; 13] = b"OSBACKUP.txt\0";

/// Refuse at once a file that does not start like a station backup. One
/// byte off is allowed: that is a damaged backup, for the header checks to
/// name.
fn looks_like_a_backup(bytes: &[u8]) -> Result<(), BackupError> {
    if bytes.len() < FIRST_NAME.len() {
        return Err(BackupError::NotABackup {
            why: format!("it is only {} bytes long", bytes.len()),
            offset: 0,
        });
    }
    let differing = bytes.iter().zip(FIRST_NAME).filter(|(a, b)| a != b).count();
    if differing > 1 {
        return Err(BackupError::NotABackup {
            why: format!("it does not start with {HEADER_FILE}"),
            offset: 0,
        });
    }
    Ok(())
}

/// The strict tar reader's refusal in the backup's words.
fn from_strict(e: StrictError) -> BackupError {
    match e {
        StrictError::Header {
            entry,
            after,
            offset,
            fault,
        } => BackupError::HeaderDamaged {
            entry,
            after: after.as_deref().map(display_name),
            offset,
            fault,
        },
        StrictError::Name {
            entry,
            name,
            offset,
        } => BackupError::BadName {
            entry,
            name,
            offset,
        },
        StrictError::Padding { path, offset, .. } => BackupError::Padding {
            path: display_name(&path),
            offset,
        },
        StrictError::Truncated { entry, offset } => BackupError::Truncated { entry, offset },
        StrictError::TooManyEntries { limit, offset } => BackupError::TooLarge {
            what: format!(
                "it has more than {limit} members (member {} starts at byte {offset})",
                limit + 1
            ),
        },
    }
}

/// Check that exactly 1024 zero bytes follow the manifest, then the end.
fn check_end_marker(archive: &TarArchive) -> Result<(), BackupError> {
    let start = archive.tail_offset();
    let tail = archive.tail();
    if let Some(i) = tail.iter().take(END_MARKER).position(|&b| b != 0) {
        return Err(BackupError::EndMarker { offset: start + i });
    }
    if tail.len() != END_MARKER {
        return Err(BackupError::EndMarker {
            offset: start + tail.len().min(END_MARKER),
        });
    }
    Ok(())
}

/// One manifest line.
struct Line<'a> {
    hash: &'a str,
    name: &'a str,
    number: usize,
    offset: usize,
}

/// `<64 lower-case hex>  <name>` of printable ASCII, or `None`.
fn parse_line(raw: &[u8]) -> Option<(&str, &str)> {
    if !raw.iter().all(|b| (0x20..=0x7e).contains(b)) {
        return None;
    }
    let text = std::str::from_utf8(raw).ok()?;
    let hash = text.get(..64)?;
    if !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let name = text.get(64..)?.strip_prefix("  ")?;
    (!name.is_empty()).then_some((hash, name))
}

/// Read and check the manifest (its data starts at `at`): every line's
/// syntax, sorted names each once, the manifest's own line last and its
/// checksum. Returns the lines before the manifest's own.
fn read_manifest(data: &[u8], at: usize) -> Result<Vec<Line<'_>>, BackupError> {
    let damaged = |line, offset, why| BackupError::ManifestDamaged { line, offset, why };
    let Some(body) = data.strip_suffix(b"\n") else {
        let lines = data.split(|&b| b == b'\n').count();
        return Err(damaged(
            Some(lines),
            at + data.len().saturating_sub(1),
            "it does not end with a line break",
        ));
    };
    let mut lines = Vec::new();
    let mut start = 0usize;
    for (i, raw) in body.split(|&b| b == b'\n').enumerate() {
        let offset = at + start;
        start += raw.len() + 1;
        let Some((hash, name)) = parse_line(raw) else {
            return Err(damaged(
                Some(i + 1),
                offset,
                "the line is not '<64 lower-case hex digits>  <name>'",
            ));
        };
        lines.push(Line {
            hash,
            name,
            number: i + 1,
            offset,
        });
    }
    let Some(own) = lines.pop() else {
        return Err(damaged(Some(1), at, "it has no lines"));
    };
    if own.name != MANIFEST_FILE {
        return Err(damaged(
            Some(own.number),
            own.offset,
            "its last line is not the manifest's own checksum line",
        ));
    }
    if let Some(line) = lines.iter().find(|l| l.name == MANIFEST_FILE) {
        return Err(damaged(
            Some(line.number),
            line.offset,
            "only its last line may name the manifest",
        ));
    }
    if let Some(pair) = lines.windows(2).find(|p| p[0].name >= p[1].name) {
        return Err(damaged(
            Some(pair[1].number),
            pair[1].offset,
            "its names are not each listed once in sorted order",
        ));
    }
    if hash_hex(&data[..own.offset - at]) != own.hash {
        return Err(damaged(
            None,
            at,
            "its own checksum on its last line does not match the lines above it",
        ));
    }
    Ok(lines)
}

/// Check a station backup and take it apart: the one verification path
/// (the checks and their order are in the module documentation).
///
/// # Errors
/// [`BackupError`] naming the region and the byte offset or file at fault.
pub fn open(bytes: Vec<u8>, limits: &Limits) -> Result<Verified, BackupError> {
    // 1. Size, the first name, the strict tar reading.
    if bytes.len() as u64 > limits.max_archive_bytes {
        return Err(BackupError::TooLarge {
            what: format!(
                "the file is {} bytes, more than the limit of {}",
                bytes.len(),
                limits.max_archive_bytes
            ),
        });
    }
    looks_like_a_backup(&bytes)?;
    let archive =
        TarArchive::parse_strict(bytes, limits, Some(MANIFEST_FILE)).map_err(from_strict)?;
    let entries = archive.entries();
    let mut total = 0u64;
    for e in entries.iter().filter(|e| e.kind == EntryKind::File) {
        let len = archive.data(e).len() as u64;
        total = total.saturating_add(len);
        if len > limits.max_file_bytes || total > limits.max_total_bytes {
            return Err(BackupError::TooLarge {
                what: format!(
                    "{} (at byte {}) takes the files past the limit of {} bytes per file and {} \
                     in all",
                    shown(&display_name(&e.path)),
                    e.header_offset(),
                    limits.max_file_bytes,
                    limits.max_total_bytes
                ),
            });
        }
    }

    // 2. The manifest last, then exactly the two end blocks.
    let Some((manifest, members)) = entries
        .split_last()
        .filter(|(m, _)| m.kind == EntryKind::File && m.path == MANIFEST_FILE)
    else {
        return Err(BackupError::EndMarker {
            offset: archive.tail_offset(),
        });
    };
    check_end_marker(&archive)?;

    // 3. The manifest itself.
    let lines = read_manifest(archive.data(manifest), manifest.data_offset())?;

    // 4. Every listed file's hash, then nothing missing, nothing unlisted.
    let mut by_name: BTreeMap<&str, &TarEntry> = BTreeMap::new();
    for e in members.iter().filter(|e| e.kind == EntryKind::File) {
        if by_name.insert(e.path.as_str(), e).is_some() {
            let path = display_name(&e.path);
            return Err(BackupError::UnsafePath {
                problem: PathProblem::Duplicate(path.clone()),
                path,
                offset: Some(e.header_offset()),
            });
        }
    }
    let mut hashes: BTreeMap<&str, &str> = BTreeMap::new();
    let mut missing = None;
    for line in &lines {
        let Some(e) = by_name.get(line.name) else {
            missing = missing.or(Some(line));
            continue;
        };
        let actual = hash_hex(archive.data(e));
        if actual != line.hash {
            return Err(BackupError::Tampered {
                path: display_name(line.name),
                expected: line.hash.to_owned(),
                actual,
                offset: e.data_offset(),
            });
        }
        hashes.insert(line.name, line.hash);
    }
    if let Some(line) = missing {
        return Err(BackupError::Missing {
            path: display_name(line.name),
            line: line.number,
            offset: line.offset,
        });
    }
    if let Some(e) = by_name
        .values()
        .find(|e| !hashes.contains_key(e.path.as_str()))
    {
        return Err(BackupError::Unlisted {
            path: display_name(&e.path),
            offset: e.header_offset(),
        });
    }

    // 5. The description: first, this format, a version this program reads.
    let Some(first) = members
        .first()
        .filter(|e| e.kind == EntryKind::File && e.path == HEADER_FILE)
    else {
        return Err(BackupError::NotABackup {
            why: format!("its first member is not {HEADER_FILE}"),
            offset: 0,
        });
    };
    let header = Header::parse(archive.data(first), first.data_offset())?;

    // 6. Decoded names safe to write; geometry named by its hash.
    let mut decoded: Vec<(String, &TarEntry)> = Vec::with_capacity(entries.len());
    for (i, e) in entries.iter().enumerate() {
        let Some(path) = decode_name(&e.path) else {
            return Err(BackupError::BadName {
                entry: i,
                name: e.path.clone(),
                offset: e.header_offset(),
            });
        };
        let name = match e.kind {
            EntryKind::Directory => format!("{path}/"),
            _ => path,
        };
        decoded.push((name, e));
    }
    safe_path::check_all(decoded.iter().map(|(n, _)| n.as_str()), limits).map_err(
        |(path, problem)| {
            let offset = decoded
                .iter()
                .find(|(n, _)| *n == path)
                .map(|(_, e)| e.header_offset());
            BackupError::UnsafePath {
                path,
                problem,
                offset,
            }
        },
    )?;
    for (path, e) in &decoded {
        let Some(rest) = path.strip_prefix(GEOMETRY_DIR) else {
            continue;
        };
        if e.kind != EntryKind::File {
            continue;
        }
        let actual = hashes.get(e.path.as_str()).copied().unwrap_or_default();
        if rest != format!("{actual}.json") {
            return Err(BackupError::GeometryName {
                path: path.clone(),
                actual: actual.to_owned(),
                offset: e.data_offset(),
            });
        }
    }

    let mut files = BTreeMap::new();
    let mut dirs = Vec::new();
    let last = decoded.len().saturating_sub(1);
    for (i, (path, e)) in decoded.into_iter().enumerate() {
        if i == 0 || i == last {
            continue; // OSBACKUP.txt and MANIFEST.sha256
        }
        match e.kind {
            EntryKind::Directory => dirs.push(path.trim_end_matches('/').to_owned()),
            _ => {
                files.insert(path, archive.data(e).to_vec());
            }
        }
    }
    dirs.sort();
    Ok(Verified {
        header,
        files,
        dirs,
    })
}

/// [`open`] a station backup file: its size is checked against
/// `limits.max_archive_bytes` before it is read, and no more than that is
/// read even if the file grows meanwhile.
///
/// # Errors
/// [`BackupError::Io`] when the file cannot be read; otherwise as [`open`].
pub fn open_file(path: &Path, limits: &Limits) -> Result<Verified, BackupError> {
    let io = |e: std::io::Error| BackupError::Io {
        path: path.display().to_string(),
        error: e.to_string(),
    };
    let len = fs::metadata(path).map_err(io)?.len();
    if len > limits.max_archive_bytes {
        return Err(BackupError::TooLarge {
            what: format!(
                "the file is {len} bytes, more than the limit of {}",
                limits.max_archive_bytes
            ),
        });
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(io)?
        .take(limits.max_archive_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io)?;
    open(bytes, limits)
}

#[cfg(test)]
mod tests;
