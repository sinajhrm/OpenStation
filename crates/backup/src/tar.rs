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

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use crate::safe_path::Limits;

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

    /// Every member, in archive order.
    #[must_use]
    pub fn entries(&self) -> &[TarEntry] {
        &self.entries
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
        let (prefix, name) = match path.len() {
            0..=100 => ("", *path),
            _ => path.split_at(path[..path.len() - 1].rfind('/').unwrap_or(0)),
        };
        if prefix.len() > 155 || name.trim_start_matches('/').len() > 100 {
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

    use super::{BLOCK, CHECKSUM, MAGIC, PREFIX, SIZE, TYPEFLAG, checksum};

    /// The dialect to imitate.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Dialect {
        /// Space-padded numbers, NUL type flag for files, no magic — the
        /// layout observed in RobotStudio's backup archives.
        V7Spaces,
        /// Zero-padded numbers, `'0'` type flag, `ustar` magic.
        Ustar,
    }

    fn put(header: &mut [u8], at: usize, text: &[u8]) {
        header[at..at + text.len()].copy_from_slice(text);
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
                let (prefix, name) = match path.len() {
                    0..=100 => ("", path),
                    _ => path.split_at(path[..path.len() - 1].rfind('/').unwrap_or(0)),
                };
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
}
