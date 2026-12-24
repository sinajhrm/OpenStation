//! A minimal reader and in-place patcher for classic tar archives — the
//! container RobotStudio packs controller backups in.
//!
//! Scope: the 512-byte-header family, original V7 and POSIX ustar (with the
//! `prefix` field). Directories and regular files are understood; every
//! other entry type is carried through untouched, except the extension
//! entries that rename their successor (GNU long names, pax headers), which
//! are refused by name rather than half-understood.
//!
//! The archive is never re-encoded. [`TarArchive::with_replacements`] copies
//! every header byte for byte and, for a replaced file, rewrites only the
//! size and checksum fields — keeping each field's width, padding character
//! and terminator bytes — and the data blocks. An archive patched with no
//! replacements is byte-identical to its input.
//!
//! [`TarArchive::parse`] is tolerant, because it reads what RobotStudio
//! writes. [`TarArchive::parse_strict`] reads only the one form OpenStation's
//! own writer produces (the station backup, [`crate::osbackup`]): every
//! header must be byte for byte the header the writer would make for that
//! name, size and type, padding must be zero, and every refusal names the
//! entry and the byte offset. The plain tar checksum cannot see every header
//! byte (a NUL and a space in the checksum field, pad characters that read
//! as the same number); the re-rendered header can.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use crate::safe_path::{Limits, shown};

const BLOCK: usize = 512;
const NAME: Range<usize> = 0..100;
const SIZE: Range<usize> = 124..136;
const CHECKSUM: Range<usize> = 148..156;
const TYPEFLAG: usize = 156;
const MAGIC: Range<usize> = 257..262;
const PREFIX: Range<usize> = 345..500;

/// Why an archive could not be read or patched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TarError {
    /// The data ends inside a header or inside a file's data blocks.
    Truncated {
        /// Zero-based index of the entry being read.
        entry: usize,
    },
    /// A header's checksum field does not match its bytes.
    BadChecksum {
        /// Zero-based index of the entry.
        entry: usize,
    },
    /// A numeric header field is not octal text.
    BadNumber {
        /// Zero-based index of the entry.
        entry: usize,
        /// Which field.
        field: &'static str,
    },
    /// An entry type this reader refuses to guess at.
    Unsupported {
        /// Zero-based index of the entry.
        entry: usize,
        /// What it is.
        what: String,
    },
    /// An entry path that would escape the extraction root.
    UnsafePath {
        /// The offending path, as stored.
        path: String,
    },
    /// A replacement names a file the archive does not contain.
    NotInArchive {
        /// The path asked for.
        path: String,
    },
    /// A new value does not fit the header field it has to go into.
    FieldOverflow {
        /// The file whose header it is.
        path: String,
        /// Which field.
        field: &'static str,
    },
    /// The archive has more members than the limit allows.
    TooManyEntries {
        /// The limit.
        limit: usize,
    },
}

impl fmt::Display for TarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { entry } => write!(
                f,
                "the tar archive ends in the middle of entry {} (the file is cut short or damaged)",
                entry + 1
            ),
            Self::BadChecksum { entry } => write!(
                f,
                "entry {} has a wrong header checksum (the archive is damaged or not a tar file)",
                entry + 1
            ),
            Self::BadNumber { entry, field } => write!(
                f,
                "tar entry {} has an unreadable {field} field (the archive is damaged or not a tar file)",
                entry + 1
            ),
            Self::Unsupported { entry, what } => write!(
                f,
                "tar entry {} is {what}, which is not supported",
                entry + 1
            ),
            Self::UnsafePath { path } => {
                write!(f, "tar entry path {path:?} points outside the archive root")
            }
            Self::NotInArchive { path } => write!(f, "the archive has no file {path:?}"),
            Self::FieldOverflow { path, field } => write!(
                f,
                "the new {field} of {path:?} does not fit the archive's header field"
            ),
            Self::TooManyEntries { limit } => write!(
                f,
                "the archive has more than {limit} entries, more than OpenStation reads"
            ),
        }
    }
}

impl std::error::Error for TarError {}

/// What is wrong with a header block, for [`StrictError::Header`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderFault {
    /// The checksum field does not match the header's bytes.
    Checksum,
    /// A numeric field is not octal text (the field is named).
    Number(&'static str),
    /// The entry type is not a file (`'0'`) or a folder (`'5'`); the type
    /// byte is given.
    Type(u8),
    /// The header is not the one the writer makes for this name, size and
    /// type: a byte the checksum cannot see differs.
    NotCanonical,
}

/// Why [`TarArchive::parse_strict`] refused an archive. Every refusal names
/// the entry (zero-based in the fields, counted from one in the message)
/// and a byte offset in the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrictError {
    /// A header block is damaged or not in the writer's form.
    Header {
        /// Zero-based index of the entry.
        entry: usize,
        /// The path of the entry before it, if there is one.
        after: Option<String>,
        /// Where: the header's first byte, or for
        /// [`HeaderFault::NotCanonical`] the first byte that differs.
        offset: usize,
        /// What is wrong.
        fault: HeaderFault,
    },
    /// An entry name that is not a plain relative path of printable ASCII
    /// (`..`, `.`, `\`, an empty part, a leading `/`, a drive, a file name
    /// ending in `/` or a folder name not ending in `/`).
    Name {
        /// Zero-based index of the entry.
        entry: usize,
        /// The name as stored (bytes outside ASCII read as Latin-1).
        name: String,
        /// The header's first byte.
        offset: usize,
    },
    /// Bytes after a file's data, up to the end of its last block, are not
    /// zero.
    Padding {
        /// Zero-based index of the entry.
        entry: usize,
        /// The file's path.
        path: String,
        /// The first byte that is not zero.
        offset: usize,
    },
    /// The data ends inside a header or inside a file's data blocks.
    Truncated {
        /// Zero-based index of the entry.
        entry: usize,
        /// Where the entry's header starts.
        offset: usize,
    },
    /// The archive has more members than the limit allows.
    TooManyEntries {
        /// The limit.
        limit: usize,
        /// Where the first member over the limit starts.
        offset: usize,
    },
}

impl fmt::Display for StrictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header {
                entry,
                after,
                offset,
                fault,
            } => {
                let place = match after {
                    Some(path) => format!("the entry after {}", shown(path)),
                    None => "the first entry".to_owned(),
                };
                let n = entry + 1;
                match fault {
                    HeaderFault::Checksum => write!(
                        f,
                        "tar entry {n}'s header at byte {offset} does not match its checksum ({place})"
                    ),
                    HeaderFault::Number(field) => write!(
                        f,
                        "tar entry {n}'s header at byte {offset} has an unreadable {field} field ({place})"
                    ),
                    HeaderFault::Type(t) => write!(
                        f,
                        "tar entry {n} at byte {offset} is {}, not a file or a folder ({place})",
                        type_name(*t)
                    ),
                    HeaderFault::NotCanonical => write!(
                        f,
                        "tar entry {n}'s header differs at byte {offset} from the one form this archive allows ({place})"
                    ),
                }
            }
            Self::Name {
                entry,
                name,
                offset,
            } => write!(
                f,
                "tar entry {} at byte {offset} has the name {}, which is not a plain relative path",
                entry + 1,
                shown(name)
            ),
            Self::Padding {
                entry,
                path,
                offset,
            } => write!(
                f,
                "tar entry {}: the bytes after the end of {} at byte {offset} are not zero",
                entry + 1,
                shown(path)
            ),
            Self::Truncated { entry, offset } => write!(
                f,
                "the tar archive ends in the middle of entry {}, which starts at byte {offset}",
                entry + 1
            ),
            Self::TooManyEntries { limit, offset } => write!(
                f,
                "the tar archive has more than {limit} entries (entry {} starts at byte {offset}), \
                 more than OpenStation reads",
                limit + 1
            ),
        }
    }
}

impl std::error::Error for StrictError {}

/// An entry type byte in words.
fn type_name(t: u8) -> String {
    match t {
        0 => "a file in the old format (type NUL)".to_owned(),
        b'1' => "a hard link".to_owned(),
        b'2' => "a symbolic link".to_owned(),
        b'L' | b'K' => "a GNU long-name record".to_owned(),
        b'x' | b'g' | b'X' => "a pax extended header".to_owned(),
        t if t.is_ascii_graphic() => format!("an entry of type '{}'", char::from(t)),
        t => format!("an entry of type byte 0x{t:02X}"),
    }
}

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// Anything else (links, devices, …): carried through, never interpreted.
    Other(u8),
}

/// One archive member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TarEntry {
    /// The normalized path: forward slashes, no leading `./`, no trailing
    /// slash; empty for the archive's own root directory entry.
    pub path: String,
    /// File, directory or other.
    pub kind: EntryKind,
    header: usize,
    data: Range<usize>,
    /// End of the entry including block padding.
    end: usize,
}

impl TarEntry {
    /// Where the entry's header block starts in the archive.
    #[must_use]
    pub fn header_offset(&self) -> usize {
        self.header
    }

    /// Where the entry's data starts in the archive (the byte after its
    /// header).
    #[must_use]
    pub fn data_offset(&self) -> usize {
        self.data.start
    }
}

/// The previous entry's path, for messages.
fn after(entries: &[TarEntry]) -> Option<String> {
    entries.last().map(|e| e.path.clone())
}

/// A parsed archive that still owns its original bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TarArchive {
    bytes: Vec<u8>,
    entries: Vec<TarEntry>,
    /// Where the end-of-archive blocks (and anything after them) start.
    tail: usize,
}

impl TarArchive {
    /// Parse `bytes`, checking every header checksum and every path, with
    /// the default caps ([`Limits::DEFAULT`]).
    ///
    /// # Errors
    /// [`TarError`] naming the entry at fault.
    pub fn parse(bytes: Vec<u8>) -> Result<Self, TarError> {
        Self::parse_limited(bytes, &Limits::DEFAULT)
    }

    /// [`TarArchive::parse`] with explicit caps: more than
    /// `limits.max_entries` members is refused.
    ///
    /// # Errors
    /// [`TarError`] naming the entry at fault; [`TarError::TooManyEntries`].
    pub fn parse_limited(bytes: Vec<u8>, limits: &Limits) -> Result<Self, TarError> {
        let mut entries = Vec::new();
        let mut at = 0usize;
        loop {
            let index = entries.len();
            if at == bytes.len() {
                break; // no end-of-archive blocks: tolerated
            }
            let Some(header) = bytes.get(at..at + BLOCK) else {
                return Err(TarError::Truncated { entry: index });
            };
            if header.iter().all(|&b| b == 0) {
                break; // end-of-archive marker
            }
            if index >= limits.max_entries {
                return Err(TarError::TooManyEntries {
                    limit: limits.max_entries,
                });
            }
            let stored = parse_octal(&header[CHECKSUM]).ok_or(TarError::BadNumber {
                entry: index,
                field: "checksum",
            })?;
            if stored != checksum(header) {
                return Err(TarError::BadChecksum { entry: index });
            }
            let size = parse_octal(&header[SIZE]).ok_or(TarError::BadNumber {
                entry: index,
                field: "size",
            })?;
            let size = usize::try_from(size).map_err(|_| TarError::Truncated { entry: index })?;
            let kind = match header[TYPEFLAG] {
                0 | b'0' | b'7' => EntryKind::File,
                b'5' => EntryKind::Directory,
                b'L' | b'K' => {
                    return Err(TarError::Unsupported {
                        entry: index,
                        what: "a GNU long-name record".to_owned(),
                    });
                }
                b'x' | b'g' | b'X' => {
                    return Err(TarError::Unsupported {
                        entry: index,
                        what: "a pax extended header".to_owned(),
                    });
                }
                other => EntryKind::Other(other),
            };
            let raw = stored_path(header);
            // A V7 directory is a zero-size file whose name ends in '/'.
            let kind = if kind == EntryKind::File && raw.ends_with('/') {
                EntryKind::Directory
            } else {
                kind
            };
            let path = normalize(&raw)?;
            let data_start = at + BLOCK;
            let data_len = if kind == EntryKind::File { size } else { 0 };
            // Non-file entries may still carry data blocks (their size
            // field says so); they are skipped, not read.
            let padded = size.div_ceil(BLOCK) * BLOCK;
            let end = data_start
                .checked_add(padded)
                .filter(|&e| e <= bytes.len())
                .ok_or(TarError::Truncated { entry: index })?;
            entries.push(TarEntry {
                path,
                kind,
                header: at,
                data: data_start..data_start + data_len,
                end,
            });
            at = end;
        }
        Ok(Self {
            bytes,
            entries,
            tail: at,
        })
    }

    /// Read an archive in the one form OpenStation's writer produces (the
    /// ustar dialect of `testkit::archive`), refusing everything else with
    /// the entry and the byte offset:
    ///
    /// - every header's checksum, then the header byte for byte against the
    ///   header the writer makes for its name, size and type
    ///   ([`HeaderFault::NotCanonical`] names the first byte that differs);
    /// - only files (`'0'`) and folders (`'5'`, size zero, name ending in
    ///   `/`); names of printable ASCII that are plain relative paths;
    /// - the bytes after each file's data, up to the end of its block, zero;
    /// - at most `limits.max_entries` members.
    ///
    /// Reading stops at the first all-zero block, at the end of the data,
    /// or right after the file member whose path is `last` (so that the
    /// end-of-archive blocks after it are never read as headers). Whatever
    /// follows the stop point is [`TarArchive::tail`]; checking it is the
    /// caller's business.
    ///
    /// # Errors
    /// [`StrictError`], naming the entry and the byte offset.
    pub fn parse_strict(
        bytes: Vec<u8>,
        limits: &Limits,
        last: Option<&str>,
    ) -> Result<Self, StrictError> {
        let mut entries: Vec<TarEntry> = Vec::new();
        let mut at = 0usize;
        loop {
            let entry = entries.len();
            if at == bytes.len() {
                break;
            }
            let Some(header) = bytes.get(at..at + BLOCK) else {
                return Err(StrictError::Truncated { entry, offset: at });
            };
            if header.iter().all(|&b| b == 0) {
                break;
            }
            if entry >= limits.max_entries {
                return Err(StrictError::TooManyEntries {
                    limit: limits.max_entries,
                    offset: at,
                });
            }
            let damaged = |offset: usize, fault: HeaderFault| StrictError::Header {
                entry,
                after: after(&entries),
                offset,
                fault,
            };
            let stored = parse_octal(&header[CHECKSUM])
                .ok_or_else(|| damaged(at, HeaderFault::Number("checksum")))?;
            if stored != checksum(header) {
                return Err(damaged(at, HeaderFault::Checksum));
            }
            let size = parse_octal(&header[SIZE])
                .ok_or_else(|| damaged(at, HeaderFault::Number("size")))?;
            let size =
                usize::try_from(size).map_err(|_| StrictError::Truncated { entry, offset: at })?;
            let typeflag = header[TYPEFLAG];
            let kind = match typeflag {
                b'0' => EntryKind::File,
                b'5' => EntryKind::Directory,
                other => return Err(damaged(at, HeaderFault::Type(other))),
            };
            let raw = stored_path(header);
            let path = match kind {
                EntryKind::Directory => raw.strip_suffix('/'),
                _ => (!raw.ends_with('/')).then_some(raw.as_str()),
            };
            let Some(path) = path.filter(|p| is_plain(p)) else {
                return Err(StrictError::Name {
                    entry,
                    name: raw.clone(),
                    offset: at,
                });
            };
            // The one header the writer makes for this name, size and type.
            let canonical_size = if kind == EntryKind::File { size } else { 0 };
            let differs = match ustar_split(&raw) {
                Some(_) => {
                    let expected =
                        testkit::header(&raw, canonical_size, typeflag, testkit::Dialect::Ustar);
                    (0..BLOCK).find(|&i| expected[i] != header[i])
                }
                None => Some(NAME.start),
            };
            if let Some(i) = differs {
                return Err(damaged(at + i, HeaderFault::NotCanonical));
            }
            let data_start = at + BLOCK;
            let end = size
                .div_ceil(BLOCK)
                .checked_mul(BLOCK)
                .and_then(|padded| data_start.checked_add(padded))
                .filter(|&e| e <= bytes.len())
                .ok_or(StrictError::Truncated { entry, offset: at })?;
            let data_end = data_start + canonical_size;
            if let Some(i) = bytes[data_end..end].iter().position(|&b| b != 0) {
                return Err(StrictError::Padding {
                    entry,
                    path: path.to_owned(),
                    offset: data_end + i,
                });
            }
            let is_last = kind == EntryKind::File && last == Some(path);
            entries.push(TarEntry {
                path: path.to_owned(),
                kind,
                header: at,
                data: data_start..data_end,
                end,
            });
            at = end;
            if is_last {
                break;
            }
        }
        Ok(Self {
            bytes,
            entries,
            tail: at,
        })
    }

    /// Every member, in archive order.
    #[must_use]
    pub fn entries(&self) -> &[TarEntry] {
        &self.entries
    }

    /// Everything after the last member read: the end-of-archive blocks and
    /// anything after them.
    #[must_use]
    pub fn tail(&self) -> &[u8] {
        self.bytes.get(self.tail..).unwrap_or(&[])
    }

    /// Where [`TarArchive::tail`] starts in the archive.
    #[must_use]
    pub fn tail_offset(&self) -> usize {
        self.tail
    }

    /// A file member's content (empty for directories and other entries).
    #[must_use]
    pub fn data(&self, entry: &TarEntry) -> &[u8] {
        self.bytes.get(entry.data.clone()).unwrap_or(&[])
    }

    /// The original archive bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The archive with some files' contents replaced (keys are normalized
    /// paths). Everything else — headers, order, padding, the tail — is
    /// copied byte for byte.
    ///
    /// # Errors
    /// [`TarError::NotInArchive`] for a key that names no file member;
    /// [`TarError::FieldOverflow`] when a new size does not fit its field.
    pub fn with_replacements(
        &self,
        replacements: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Vec<u8>, TarError> {
        for path in replacements.keys() {
            let known = self
                .entries
                .iter()
                .any(|e| e.kind == EntryKind::File && &e.path == path);
            if !known {
                return Err(TarError::NotInArchive { path: path.clone() });
            }
        }
        let mut out = Vec::with_capacity(self.bytes.len());
        for entry in &self.entries {
            let replacement = match entry.kind {
                EntryKind::File => replacements.get(&entry.path),
                _ => None,
            };
            let Some(new_data) = replacement else {
                out.extend_from_slice(&self.bytes[entry.header..entry.end]);
                continue;
            };
            let mut header = [0u8; BLOCK];
            header.copy_from_slice(&self.bytes[entry.header..entry.header + BLOCK]);
            let overflow = |field| TarError::FieldOverflow {
                path: entry.path.clone(),
                field,
            };
            write_octal(&mut header[SIZE], new_data.len() as u64).ok_or(overflow("size"))?;
            let sum = checksum(&header);
            write_octal(&mut header[CHECKSUM], sum).ok_or(overflow("checksum"))?;
            out.extend_from_slice(&header);
            out.extend_from_slice(new_data);
            let padding = new_data.len().div_ceil(BLOCK) * BLOCK - new_data.len();
            out.resize(out.len() + padding, 0);
        }
        out.extend_from_slice(&self.bytes[self.tail..]);
        Ok(out)
    }
}

/// The header checksum: the unsigned byte sum with the checksum field read
/// as eight spaces.
fn checksum(header: &[u8]) -> u64 {
    header
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if CHECKSUM.contains(&i) {
                u64::from(b' ')
            } else {
                u64::from(b)
            }
        })
        .sum()
}

/// Octal text with optional leading spaces/zeros, ended by NUL, space or
/// the field's end. An all-blank field reads as zero.
fn parse_octal(field: &[u8]) -> Option<u64> {
    let mut value: u64 = 0;
    let mut seen_digit = false;
    for &b in field {
        match b {
            b' ' if !seen_digit => {}
            b'0'..=b'7' => {
                seen_digit = true;
                value = value.checked_mul(8)?.checked_add(u64::from(b - b'0'))?;
            }
            0 | b' ' => break,
            _ => return None, // includes the base-256 extension (high bit set)
        }
    }
    Some(value)
}

/// Rewrite the number in `field`, keeping the field's layout: the digits
/// stay right-aligned in the same columns, padded with whatever the field
/// was padded with (spaces or zeros); terminator bytes are left alone.
/// `None` when the value needs more columns than the field has.
fn write_octal(field: &mut [u8], value: u64) -> Option<()> {
    let leading_spaces = field.iter().take_while(|&&b| b == b' ').count();
    let digits = field[leading_spaces..]
        .iter()
        .take_while(|b| (b'0'..=b'7').contains(b))
        .count();
    let width = leading_spaces + digits;
    let pad = if leading_spaces > 0 { b' ' } else { b'0' };
    let text = format!("{value:o}");
    if text.len() > width {
        return None;
    }
    let (padding, number) = field[..width].split_at_mut(width - text.len());
    padding.fill(pad);
    number.copy_from_slice(text.as_bytes());
    Some(())
}

/// The path as stored: `prefix/name` for ustar headers, `name` otherwise.
/// Bytes outside ASCII are read as Latin-1 so that reading never fails.
fn stored_path(header: &[u8]) -> String {
    let text = |field: &[u8]| -> String {
        field
            .iter()
            .take_while(|&&b| b != 0)
            .map(|&b| char::from(b))
            .collect()
    };
    let name = text(&header[NAME]);
    let prefix = if &header[MAGIC] == b"ustar" {
        text(&header[PREFIX])
    } else {
        String::new()
    };
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

/// Forward slashes, no `.` components, no leading or trailing slash.
/// Absolute paths, drive letters and `..` are refused.
fn normalize(raw: &str) -> Result<String, TarError> {
    let unsafe_path = || TarError::UnsafePath {
        path: raw.to_owned(),
    };
    let unified = raw.replace('\\', "/");
    if unified.starts_with('/') || unified.as_bytes().get(1) == Some(&b':') {
        return Err(unsafe_path());
    }
    let mut parts = Vec::new();
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(unsafe_path()),
            other => parts.push(other),
        }
    }
    Ok(parts.join("/"))
}

/// A name stored in strict form: not empty, printable ASCII only, and
/// already normalized (no `\`, `.`, `..`, empty part, leading `/` or drive).
fn is_plain(path: &str) -> bool {
    !path.is_empty()
        && path.bytes().all(|b| (0x20..=0x7e).contains(&b))
        && matches!(normalize(path), Ok(n) if n == path)
}

/// How the ustar writer stores `path`: `(prefix, name)` with the name
/// starting at the byte after the split slash. A path of up to 100 bytes
/// goes whole into the name field; a longer one is split at its last `/`
/// (not counting a folder's trailing one). `None` when the parts do not fit
/// the prefix (155 bytes) and name (100 bytes) fields. Works on bytes, so
/// any UTF-8 path is split at a character boundary.
pub(crate) fn ustar_split(path: &str) -> Option<(&str, &str)> {
    let bytes = path.as_bytes();
    let (prefix, name) = if bytes.len() <= 100 {
        ("", path)
    } else {
        let cut = bytes[..bytes.len() - 1]
            .iter()
            .rposition(|&b| b == b'/')
            .unwrap_or(0);
        let (prefix, rest) = path.split_at(cut);
        (prefix, rest.trim_start_matches('/'))
    };
    (prefix.len() <= 155 && name.len() <= 100).then_some((prefix, name))
}

/// A whole new archive of `members` (`(path, Some(content))` a file,
/// `(path, None)` a directory ending in `/`): in the dialect observed in
/// RobotStudio's backup archives when every path fits its 100-byte name
/// field, else in ustar.
///
/// # Errors
/// [`TarError::FieldOverflow`] for a path ustar cannot store either.
pub fn build(members: &[(&str, Option<&[u8]>)]) -> Result<Vec<u8>, TarError> {
    use testkit::Dialect;
    let fits_v7 = members.iter().all(|(p, _)| p.len() < 100);
    for (path, _) in members {
        if ustar_split(path).is_none() {
            return Err(TarError::FieldOverflow {
                path: (*path).to_owned(),
                field: "name",
            });
        }
    }
    let dialect = if fits_v7 {
        Dialect::V7Spaces
    } else {
        Dialect::Ustar
    };
    Ok(testkit::archive(members, dialect))
}

/// The tar writer: header blocks and whole archives in the two dialects
/// the reader accepts ([`build`] picks one).
pub(crate) mod testkit {

    use super::{BLOCK, CHECKSUM, MAGIC, PREFIX, SIZE, TYPEFLAG, checksum, ustar_split};

    /// The dialect to imitate.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Dialect {
        /// Space-padded numbers, NUL type flag for files, no magic — the
        /// layout observed in RobotStudio's backup archives.
        V7Spaces,
        /// Zero-padded numbers, `'0'` type flag, `ustar` magic.
        Ustar,
    }

    /// Copy `text` into the header at `at`. Callers check that names fit
    /// first ([`ustar_split`]); text that would run past the block is cut
    /// there rather than panic.
    fn put(header: &mut [u8], at: usize, text: &[u8]) {
        let room = header.len().saturating_sub(at).min(text.len());
        if let (Some(slot), Some(src)) = (header.get_mut(at..at + room), text.get(..room)) {
            slot.copy_from_slice(src);
        }
    }

    /// One header block for `path` (directories end in `/`).
    pub fn header(path: &str, size: usize, typeflag: u8, dialect: Dialect) -> [u8; BLOCK] {
        let mut h = [0u8; BLOCK];
        match dialect {
            Dialect::V7Spaces => {
                put(&mut h, 0, path.as_bytes());
                put(&mut h, 100, b"   666 \0");
                put(&mut h, 108, b"     0 \0");
                put(&mut h, 116, b"     0 \0");
                put(&mut h, SIZE.start, format!("{size:>11o} ").as_bytes());
                put(&mut h, 136, b"15304621247 ");
                h[TYPEFLAG] = typeflag;
                let sum = checksum(&h);
                put(&mut h, CHECKSUM.start, format!("{sum:>6o}\0 ").as_bytes());
            }
            Dialect::Ustar => {
                let (prefix, name) = ustar_split(path).unwrap_or(("", path));
                put(&mut h, 0, name.trim_start_matches('/').as_bytes());
                put(&mut h, PREFIX.start, prefix.as_bytes());
                put(&mut h, 100, b"0000644\0");
                put(&mut h, 108, b"0000000\0");
                put(&mut h, 116, b"0000000\0");
                put(&mut h, SIZE.start, format!("{size:011o}\0").as_bytes());
                put(&mut h, 136, b"15304621247\0");
                h[TYPEFLAG] = typeflag;
                put(&mut h, MAGIC.start, b"ustar\x0000");
                let sum = checksum(&h);
                put(&mut h, CHECKSUM.start, format!("{sum:06o}\0 ").as_bytes());
            }
        }
        h
    }

    /// A whole archive: `(path, Some(content))` is a file, `(path, None)` a
    /// directory. Ends with the two zero blocks.
    pub fn archive(members: &[(&str, Option<&[u8]>)], dialect: Dialect) -> Vec<u8> {
        let mut out = Vec::new();
        for (path, content) in members {
            match content {
                None => out.extend_from_slice(&header(path, 0, b'5', dialect)),
                Some(data) => {
                    let flag = if dialect == Dialect::V7Spaces {
                        0
                    } else {
                        b'0'
                    };
                    out.extend_from_slice(&header(path, data.len(), flag, dialect));
                    out.extend_from_slice(data);
                    out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
                }
            }
        }
        out.resize(out.len() + 2 * BLOCK, 0);
        out
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::testkit::{Dialect, archive, header};
    use super::*;

    fn sample(dialect: Dialect) -> Vec<u8> {
        archive(
            &[
                ("./", None),
                ("BACKINFO/", None),
                ("BACKINFO/backinfo.txt", Some(b"hello\r\n")),
                ("RAPID/TASK1/PROGMOD/Demo.mod", Some(&[b'x'; 700])),
                ("HOME/empty.txt", Some(b"")),
            ],
            dialect,
        )
    }

    #[test]
    fn reads_both_dialects() {
        for dialect in [Dialect::V7Spaces, Dialect::Ustar] {
            let tar = TarArchive::parse(sample(dialect)).unwrap();
            let listing: Vec<(&str, EntryKind)> = tar
                .entries()
                .iter()
                .map(|e| (e.path.as_str(), e.kind))
                .collect();
            assert_eq!(
                listing,
                vec![
                    ("", EntryKind::Directory),
                    ("BACKINFO", EntryKind::Directory),
                    ("BACKINFO/backinfo.txt", EntryKind::File),
                    ("RAPID/TASK1/PROGMOD/Demo.mod", EntryKind::File),
                    ("HOME/empty.txt", EntryKind::File),
                ]
            );
            assert_eq!(tar.data(&tar.entries()[2]), b"hello\r\n");
            assert_eq!(tar.data(&tar.entries()[3]).len(), 700);
            assert!(tar.data(&tar.entries()[4]).is_empty());
            assert!(tar.data(&tar.entries()[1]).is_empty());
        }
    }

    #[test]
    fn ustar_prefix_is_joined() {
        let long_dir = "d".repeat(90);
        let path = format!("{long_dir}/sub/file-with-a-long-name.txt");
        assert!(path.len() > 100);
        let bytes = archive(&[(path.as_str(), Some(b"abc"))], Dialect::Ustar);
        let tar = TarArchive::parse(bytes).unwrap();
        assert_eq!(tar.entries()[0].path, path);
        assert_eq!(tar.data(&tar.entries()[0]), b"abc");
    }

    #[test]
    fn no_replacements_is_byte_identical() {
        for dialect in [Dialect::V7Spaces, Dialect::Ustar] {
            let original = sample(dialect);
            let tar = TarArchive::parse(original.clone()).unwrap();
            assert_eq!(tar.with_replacements(&BTreeMap::new()).unwrap(), original);
        }
    }

    #[test]
    fn replacement_touches_only_size_checksum_and_data() {
        for dialect in [Dialect::V7Spaces, Dialect::Ustar] {
            let original = sample(dialect);
            let tar = TarArchive::parse(original.clone()).unwrap();
            let new_content = vec![b'y'; 1300]; // grows from 2 data blocks to 3
            let mut repl = BTreeMap::new();
            repl.insert(
                "RAPID/TASK1/PROGMOD/Demo.mod".to_owned(),
                new_content.clone(),
            );
            let patched = tar.with_replacements(&repl).unwrap();

            let again = TarArchive::parse(patched.clone()).unwrap();
            assert_eq!(again.entries().len(), tar.entries().len());
            assert_eq!(again.data(&again.entries()[3]), new_content.as_slice());
            // Untouched members keep their content, the tail its zero blocks.
            assert_eq!(again.data(&again.entries()[2]), b"hello\r\n");
            assert_eq!(patched.len(), original.len() + BLOCK);
            assert!(patched[patched.len() - 2 * BLOCK..].iter().all(|&b| b == 0));

            // Everything before the patched member is identical; inside its
            // header only the size and checksum fields differ.
            let at = tar.entries()[3].header;
            assert_eq!(patched[..at], original[..at]);
            let differing: Vec<usize> = (0..BLOCK)
                .filter(|&i| patched[at + i] != original[at + i])
                .collect();
            assert!(!differing.is_empty());
            assert!(
                differing
                    .iter()
                    .all(|i| SIZE.contains(i) || CHECKSUM.contains(i)),
                "unexpected header bytes changed: {differing:?}"
            );
            // The field layout (padding and terminators) is preserved.
            let expected = header(
                "RAPID/TASK1/PROGMOD/Demo.mod",
                1300,
                original[at + TYPEFLAG],
                dialect,
            );
            assert_eq!(patched[at..at + BLOCK], expected);
        }
    }

    #[test]
    fn replacing_an_unknown_or_non_file_path_is_refused() {
        let tar = TarArchive::parse(sample(Dialect::V7Spaces)).unwrap();
        for path in ["RAPID/TASK1/PROGMOD/Missing.mod", "BACKINFO"] {
            let mut repl = BTreeMap::new();
            repl.insert(path.to_owned(), b"x".to_vec());
            assert_eq!(
                tar.with_replacements(&repl),
                Err(TarError::NotInArchive {
                    path: path.to_owned()
                })
            );
        }
    }

    #[test]
    fn damage_is_detected() {
        let good = sample(Dialect::V7Spaces);
        // A flipped header byte breaks the checksum.
        let mut flipped = good.clone();
        flipped[2 * BLOCK + 3] ^= 0x01;
        assert_eq!(
            TarArchive::parse(flipped),
            Err(TarError::BadChecksum { entry: 2 })
        );
        // Cutting the archive inside a file's data (entry 3 starts at block
        // 4: two directory headers, then a header + one data block).
        let cut = good[..5 * BLOCK + 100].to_vec();
        assert_eq!(
            TarArchive::parse(cut),
            Err(TarError::Truncated { entry: 3 })
        );
        // Not a tar file at all.
        assert!(matches!(
            TarArchive::parse(vec![b'A'; 2 * BLOCK]),
            Err(TarError::BadNumber { entry: 0, .. } | TarError::BadChecksum { entry: 0 })
        ));
    }

    #[test]
    fn escaping_paths_and_renaming_extensions_are_refused() {
        for bad in ["../evil.txt", "/abs.txt", "a/../../b.txt", "C:/x.txt"] {
            let bytes = archive(&[(bad, Some(b"x"))], Dialect::V7Spaces);
            assert!(
                matches!(TarArchive::parse(bytes), Err(TarError::UnsafePath { .. })),
                "{bad} was accepted"
            );
        }
        let mut long_name = header("././@LongLink", 0, b'L', Dialect::Ustar).to_vec();
        long_name.resize(3 * BLOCK, 0);
        assert!(matches!(
            TarArchive::parse(long_name),
            Err(TarError::Unsupported { entry: 0, .. })
        ));
    }

    #[test]
    fn octal_fields_round_trip_in_place() {
        let mut spaces = *b"       2037 ";
        write_octal(&mut spaces, 0o17).unwrap();
        assert_eq!(&spaces, b"         17 ");
        assert_eq!(parse_octal(&spaces), Some(0o17));

        let mut zeros = *b"00000002037\0";
        write_octal(&mut zeros, 0o777_777).unwrap();
        assert_eq!(&zeros, b"00000777777\0");

        let mut small = *b"  12\0 ";
        assert_eq!(write_octal(&mut small, 0o123_456), None);
        assert_eq!(parse_octal(b"            "), Some(0));
        assert_eq!(parse_octal(b"12x\0"), None);
    }

    #[test]
    fn too_many_entries_refused() {
        // The sample has five members.
        let five = Limits {
            max_entries: 5,
            ..Limits::DEFAULT
        };
        let four = Limits {
            max_entries: 4,
            ..Limits::DEFAULT
        };
        for dialect in [Dialect::V7Spaces, Dialect::Ustar] {
            let tar = TarArchive::parse_limited(sample(dialect), &five).unwrap();
            assert_eq!(tar.entries().len(), 5);
            let err = TarArchive::parse_limited(sample(dialect), &four).unwrap_err();
            assert_eq!(err, TarError::TooManyEntries { limit: 4 });
            assert!(err.to_string().contains("more than 4 entries"), "{err}");
        }
        // The default cap is the one `parse` applies.
        let many: Vec<String> = (0..6).map(|i| format!("d{i}/")).collect();
        let members: Vec<(&str, Option<&[u8]>)> = many.iter().map(|p| (p.as_str(), None)).collect();
        let bytes = archive(&members, Dialect::Ustar);
        assert_eq!(TarArchive::parse(bytes.clone()).unwrap().entries().len(), 6);
        assert!(TarArchive::parse_limited(bytes, &five).is_err());
    }

    /// A strict archive: a folder, a file of 700 bytes (so its last block is
    /// padded), a short file, and the file the reading stops after.
    fn strict_sample() -> Vec<u8> {
        archive(
            &[
                ("d/", None),
                ("d/a.txt", Some(&[b'a'; 700])),
                ("b.txt", Some(b"bee\n")),
                ("LAST", Some(b"end\n")),
            ],
            Dialect::Ustar,
        )
    }

    fn strict(bytes: Vec<u8>) -> Result<TarArchive, StrictError> {
        TarArchive::parse_strict(bytes, &Limits::DEFAULT, Some("LAST"))
    }

    #[test]
    fn strict_reads_the_writers_form() {
        let bytes = strict_sample();
        let tar = strict(bytes.clone()).unwrap();
        let listing: Vec<(&str, EntryKind, usize)> = tar
            .entries()
            .iter()
            .map(|e| (e.path.as_str(), e.kind, e.header_offset()))
            .collect();
        assert_eq!(
            listing,
            vec![
                ("d", EntryKind::Directory, 0),
                ("d/a.txt", EntryKind::File, BLOCK),
                ("b.txt", EntryKind::File, 4 * BLOCK),
                ("LAST", EntryKind::File, 6 * BLOCK),
            ]
        );
        assert_eq!(tar.entries()[1].data_offset(), 2 * BLOCK);
        assert_eq!(tar.data(&tar.entries()[1]).len(), 700);
        assert_eq!(tar.data(&tar.entries()[3]), b"end\n");
        // Reading stopped after LAST: the two end blocks are the tail.
        assert_eq!(tar.tail_offset(), 8 * BLOCK);
        assert_eq!(tar.tail(), &[0u8; 2 * BLOCK][..]);
        // Without `last`, it stops at the first zero block, as `parse` does.
        let plain = TarArchive::parse_strict(bytes, &Limits::DEFAULT, None).unwrap();
        assert_eq!(plain.entries().len(), 4);
        assert_eq!(plain.tail_offset(), 8 * BLOCK);
    }

    #[test]
    fn strict_padding_and_end_marker() {
        // A byte in the padding after d/a.txt's 700 bytes.
        let mut bytes = strict_sample();
        let at = 2 * BLOCK + 700 + 5;
        bytes[at] = 1;
        let err = strict(bytes.clone()).unwrap_err();
        assert_eq!(
            err,
            StrictError::Padding {
                entry: 1,
                path: "d/a.txt".to_owned(),
                offset: at
            }
        );
        assert_eq!(
            err.to_string(),
            format!(
                "tar entry 2: the bytes after the end of \"d/a.txt\" at byte {at} are not zero"
            )
        );
        // The plain reader does not look at padding.
        assert!(TarArchive::parse(bytes).is_ok());

        // A flipped byte in the first end block: with `last`, it is never
        // read as a header; it stays in the tail for the caller.
        let mut bytes = strict_sample();
        bytes[8 * BLOCK + 17] ^= 0x01;
        let tar = strict(bytes.clone()).unwrap();
        assert_eq!(tar.tail_offset(), 8 * BLOCK);
        assert_eq!(tar.tail()[17], 0x01);
        // Without `last` the same block is read as a damaged header.
        let err = TarArchive::parse_strict(bytes, &Limits::DEFAULT, None).unwrap_err();
        assert!(
            matches!(
                err,
                StrictError::Header {
                    entry: 4,
                    offset: 4096,
                    ..
                }
            ),
            "{err:?}"
        );

        // Cut inside a file's data, and inside a header.
        let bytes = strict_sample();
        assert_eq!(
            strict(bytes[..3 * BLOCK].to_vec()).unwrap_err(),
            StrictError::Truncated {
                entry: 1,
                offset: BLOCK
            }
        );
        let err = strict(bytes[..4 * BLOCK + 100].to_vec()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the tar archive ends in the middle of entry 3, which starts at byte 2048"
        );

        // The entry cap.
        let three = Limits {
            max_entries: 3,
            ..Limits::DEFAULT
        };
        let err = TarArchive::parse_strict(strict_sample(), &three, Some("LAST")).unwrap_err();
        assert_eq!(
            err,
            StrictError::TooManyEntries {
                limit: 3,
                offset: 6 * BLOCK
            }
        );
    }

    #[test]
    fn strict_canonical_header() {
        let good = strict_sample();
        let b_header = 4 * BLOCK;

        // Byte 155 (the checksum field's trailing space) and byte 154 (its
        // NUL) are read by neither the checksum nor the number: the plain
        // reader accepts both changes, the strict one names the byte.
        for (i, mask) in [(155, 0x01), (155, 0xFF), (154, 0x20)] {
            let mut bytes = good.clone();
            bytes[b_header + i] ^= mask;
            assert!(TarArchive::parse(bytes.clone()).is_ok(), "byte {i}");
            let err = strict(bytes).unwrap_err();
            assert_eq!(
                err,
                StrictError::Header {
                    entry: 2,
                    after: Some("d/a.txt".to_owned()),
                    offset: b_header + i,
                    fault: HeaderFault::NotCanonical
                },
                "byte {i} ^ {mask:#x}"
            );
            assert_eq!(
                err.to_string(),
                format!(
                    "tar entry 3's header differs at byte {} from the one form this archive \
                     allows (the entry after \"d/a.txt\")",
                    b_header + i
                )
            );
        }

        // A size padded with a space instead of a zero, checksum corrected:
        // the same number, not the writer's form.
        let mut bytes = good.clone();
        bytes[b_header + SIZE.start] = b' ';
        let sum = checksum(&bytes[b_header..b_header + BLOCK]);
        bytes[b_header + CHECKSUM.start..b_header + CHECKSUM.end]
            .copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        assert!(TarArchive::parse(bytes.clone()).is_ok());
        assert!(matches!(
            strict(bytes).unwrap_err(),
            StrictError::Header {
                fault: HeaderFault::NotCanonical,
                offset,
                ..
            } if offset == b_header + SIZE.start
        ));

        // A changed byte the checksum sees.
        let mut bytes = good.clone();
        bytes[b_header + 1] ^= 0x01;
        let err = strict(bytes).unwrap_err();
        assert!(
            matches!(
                err,
                StrictError::Header {
                    entry: 2,
                    fault: HeaderFault::Checksum,
                    offset: 2048,
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(
            err.to_string().contains("does not match its checksum"),
            "{err}"
        );

        // The V7 dialect, a hard link and a folder with data are refused.
        let v7 = archive(&[("LAST", Some(b"x"))], Dialect::V7Spaces);
        assert!(matches!(
            strict(v7).unwrap_err(),
            StrictError::Header {
                entry: 0,
                after: None,
                ..
            }
        ));
        let link = archive(&[("x", Some(b""))], Dialect::Ustar);
        let mut link = link;
        link[TYPEFLAG] = b'1';
        let sum = checksum(&link[..BLOCK]);
        link[CHECKSUM].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let err = strict(link).unwrap_err();
        assert_eq!(
            err.to_string(),
            "tar entry 1 at byte 0 is a hard link, not a file or a folder (the first entry)"
        );
        let mut dir = header("d/", 3, b'5', Dialect::Ustar).to_vec();
        dir.extend_from_slice(&[b'x'; BLOCK]);
        assert!(matches!(
            strict(dir).unwrap_err(),
            StrictError::Header {
                fault: HeaderFault::NotCanonical,
                ..
            }
        ));
    }

    #[test]
    fn strict_names_are_plain_ascii() {
        for bad in ["./x", "a//b", "a\\b", "../x", "C:x", "x/", "caf\u{e9}"] {
            let bytes = archive(&[(bad, Some(b"1"))], Dialect::Ustar);
            let err = strict(bytes).unwrap_err();
            assert!(
                matches!(
                    err,
                    StrictError::Name {
                        entry: 0,
                        offset: 0,
                        ..
                    }
                ),
                "{bad:?}: {err:?}"
            );
            assert!(
                err.to_string()
                    .starts_with("tar entry 1 at byte 0 has the name")
            );
        }
        // A folder entry must end in exactly one '/'.
        let bytes = archive(&[("d//", None)], Dialect::Ustar);
        assert!(matches!(
            strict(bytes).unwrap_err(),
            StrictError::Name { .. }
        ));
        // A long name split into prefix and name reads back whole.
        let long = format!("{}/{}", "p".repeat(150), "n".repeat(90));
        let bytes = archive(&[(long.as_str(), Some(b"x"))], Dialect::Ustar);
        assert_eq!(strict(bytes).unwrap().entries()[0].path, long);
    }

    #[test]
    fn ustar_split_cuts_at_a_slash_and_never_inside_a_character() {
        assert_eq!(ustar_split("a/b"), Some(("", "a/b")));
        let long = format!("{}/{}", "d".repeat(120), "f.txt");
        assert_eq!(ustar_split(&long), Some((&long[..120], "f.txt")));
        // A folder's trailing slash is not the split point.
        let dir = format!("{}/{}/", "d".repeat(120), "e");
        assert_eq!(ustar_split(&dir), Some((&dir[..120], "e/")));
        // Non-ASCII at the end of a long path: no panic, split at the slash.
        let wide = format!("{}/{}", "d".repeat(99), "\u{e9}".repeat(3));
        assert_eq!(
            ustar_split(&wide),
            Some((&wide[..99], "\u{e9}\u{e9}\u{e9}"))
        );
        assert!(build(&[(wide.as_str(), Some(b"x"))]).is_ok());
        // Too long for either field.
        assert_eq!(ustar_split(&"x".repeat(101)), None);
        assert_eq!(ustar_split(&format!("{}/f", "d".repeat(156))), None);
        assert_eq!(ustar_split(&format!("d/{}", "f".repeat(101))), None);
    }
}
