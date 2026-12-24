#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::tar::testkit::{Dialect, archive};

const L: Limits = Limits::DEFAULT;

fn header() -> Header {
    Header {
        version: 1,
        created_by: "OpenStation 0.0.1".to_owned(),
        robotware: Some("6.10.01".to_owned()),
        station: "Cell.ostation".to_owned(),
    }
}

fn owned(list: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
    list.iter()
        .map(|(p, d)| ((*p).to_owned(), d.to_vec()))
        .collect()
}

const GEOMETRY: &[u8] = b"{\"positions\":[0,0,0,1,0,0,0,1,0],\"triangles\":[0,1,2]}\n";
const NON_ASCII: &str = "controller/Cell/HOME/Notiz \u{fc}ber Teile.txt";

/// The station JSON of the sample: 700 bytes, so its last block is padded.
fn station_json() -> Vec<u8> {
    let mut text = b"{\"objects\":[".to_vec();
    text.resize(698, b' ');
    text.extend_from_slice(b"]}");
    text
}

/// The sample backup's files: a station JSON whose length is not a multiple
/// of 512, a geometry file named by its hash, a file with a non-ASCII name.
fn sample_files() -> Vec<(String, Vec<u8>)> {
    vec![
        ("station/station.json".to_owned(), station_json()),
        (
            format!("geometry/{}.json", hash_hex(GEOMETRY)),
            GEOMETRY.to_vec(),
        ),
        (NON_ASCII.to_owned(), b"x\r\n".to_vec()),
    ]
}

/// A backup of about 7 KB: the sample files and one empty folder.
fn sample() -> Vec<u8> {
    create(
        &header(),
        &sample_files(),
        &["controller/Cell/HOME/empty".to_owned()],
        &L,
    )
    .unwrap()
}

/// The sample's members as the strict reader sees them.
fn members(bytes: &[u8]) -> Vec<TarEntry> {
    TarArchive::parse_strict(bytes.to_vec(), &L, Some(MANIFEST_FILE))
        .unwrap()
        .entries()
        .to_vec()
}

fn member<'a>(entries: &'a [TarEntry], path: &str) -> &'a TarEntry {
    entries
        .iter()
        .find(|e| e.path == path)
        .unwrap_or_else(|| panic!("no member {path}"))
}

/// A refusal from `open` names the station backup and a byte offset.
fn assert_says_where(e: &BackupError) {
    let msg = e.to_string();
    assert!(
        msg.contains("station backup") && msg.contains("byte"),
        "{msg}"
    );
    assert!(
        msg.chars().count() <= 400,
        "{} characters: {msg}",
        msg.len()
    );
}

fn refused(bytes: Vec<u8>) -> BackupError {
    let e = open(bytes, &L).unwrap_err();
    assert_says_where(&e);
    e
}

/// A manifest listing `(stored name, data)` with their real hashes,
/// sorted, then its own checksum line.
fn manifest_for(listed: &[(&str, &[u8])]) -> String {
    let mut lines: Vec<String> = listed
        .iter()
        .map(|(name, data)| format!("{}  {name}\n", hash_hex(data)))
        .collect();
    lines.sort_by(|a, b| a[66..].cmp(&b[66..]));
    with_own_line(&lines.concat())
}

/// `body` followed by its own checksum line.
fn with_own_line(body: &str) -> String {
    format!("{body}{}  {MANIFEST_FILE}\n", hash_hex(body.as_bytes()))
}

/// A backup assembled by hand with the crate's tar writer: `OSBACKUP.txt`
/// with `header_text`, the `payload` members as given (stored names), and
/// `manifest` as the last member.
fn craft(header_text: &str, payload: &[(&str, Option<&[u8]>)], manifest: &str) -> Vec<u8> {
    let mut members: Vec<(&str, Option<&[u8]>)> = vec![(HEADER_FILE, Some(header_text.as_bytes()))];
    members.extend_from_slice(payload);
    members.push((MANIFEST_FILE, Some(manifest.as_bytes())));
    archive(&members, Dialect::Ustar)
}

/// [`craft`] with a correct manifest over `OSBACKUP.txt` and every payload
/// file.
fn craft_listed(header_text: &str, payload: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
    let mut listed: Vec<(&str, &[u8])> = vec![(HEADER_FILE, header_text.as_bytes())];
    listed.extend(payload.iter().filter_map(|(n, d)| d.map(|d| (*n, d))));
    craft(header_text, payload, &manifest_for(&listed))
}

fn header_text() -> String {
    header().to_text()
}

#[test]
fn round_trip() {
    let bytes = sample();
    let verified = open(bytes.clone(), &L).unwrap();
    assert_eq!(verified.header(), &header());
    let want: BTreeMap<String, Vec<u8>> = sample_files().into_iter().collect();
    assert_eq!(verified.files(), &want);
    assert_eq!(verified.dirs(), ["controller/Cell/HOME/empty"]);
    // The same input gives the same bytes; a folder's trailing slash and a
    // repeated folder change nothing.
    let again = create(
        &header(),
        &sample_files(),
        &[
            "controller/Cell/HOME/empty/".to_owned(),
            "controller/Cell/HOME/empty".to_owned(),
        ],
        &L,
    )
    .unwrap();
    assert_eq!(again, bytes);
    // A header without RobotWare, from `Header::new`.
    let plain = Header::new("Plain.ostation", None);
    assert_eq!(plain.version, VERSION);
    assert!(plain.created_by.starts_with("OpenStation "));
    let bytes = create(&plain, &[], &[], &L).unwrap();
    let verified = open(bytes, &L).unwrap();
    assert_eq!(verified.header(), &plain);
    let (h, files, dirs) = verified.into_parts();
    assert_eq!((h, files.len(), dirs.len()), (plain, 0, 0));
}

#[test]
fn header_first_manifest_last() {
    let bytes = sample();
    let entries = members(&bytes);
    let names: Vec<(&str, EntryKind)> = entries.iter().map(|e| (e.path.as_str(), e.kind)).collect();
    let geo = format!("geometry/{}.json", hash_hex(GEOMETRY));
    assert_eq!(
        names,
        vec![
            (HEADER_FILE, EntryKind::File),
            (
                "controller/Cell/HOME/Notiz %C3%BCber Teile.txt",
                EntryKind::File
            ),
            ("controller/Cell/HOME/empty", EntryKind::Directory),
            (geo.as_str(), EntryKind::File),
            ("station/station.json", EntryKind::File),
            (MANIFEST_FILE, EntryKind::File),
        ]
    );
    // After the manifest's data: exactly two zero blocks, then the end.
    let tar = TarArchive::parse_strict(bytes.clone(), &L, Some(MANIFEST_FILE)).unwrap();
    assert_eq!(tar.tail(), &[0u8; 1024][..]);
    assert_eq!(tar.tail_offset() + 1024, bytes.len());
    // The manifest lists every file, the description included, sorted, and
    // ends with its own line.
    let manifest = std::str::from_utf8(tar.data(entries.last().unwrap())).unwrap();
    let listed: Vec<&str> = manifest.lines().map(|l| &l[66..]).collect();
    assert_eq!(
        listed,
        vec![
            HEADER_FILE,
            "controller/Cell/HOME/Notiz %C3%BCber Teile.txt",
            geo.as_str(),
            "station/station.json",
            MANIFEST_FILE,
        ]
    );
    // A description that is not the first member is refused, even with a
    // correct manifest (the first name is one byte off, so the file is
    // read as a damaged backup until then).
    let text = header_text();
    let moved = {
        let manifest = manifest_for(&[
            ("OSBACKUP.txu", b"u"),
            ("a.txt", b"a"),
            (HEADER_FILE, text.as_bytes()),
        ]);
        let members: Vec<(&str, Option<&[u8]>)> = vec![
            ("OSBACKUP.txu", Some(b"u")),
            ("a.txt", Some(b"a")),
            (HEADER_FILE, Some(text.as_bytes())),
            (MANIFEST_FILE, Some(manifest.as_bytes())),
        ];
        archive(&members, Dialect::Ustar)
    };
    assert!(matches!(
        refused(moved),
        BackupError::NotABackup { offset: 0, .. }
    ));
}

#[test]
fn always_ustar() {
    // Short paths too: `tar::build` would pick the V7 layout for them.
    let bytes = create(&header(), &owned(&[("a", b"1")]), &["d".to_owned()], &L).unwrap();
    let entries = members(&bytes);
    assert_eq!(entries.len(), 4);
    for e in &entries {
        let h = &bytes[e.header_offset()..e.header_offset() + 512];
        assert_eq!(&h[257..265], b"ustar\x0000", "{}", e.path);
        assert_eq!(&h[100..108], b"0000644\0", "{}", e.path);
        assert_eq!(&h[136..148], b"15304621247\0", "{}", e.path);
        let flag = if e.kind == EntryKind::Directory {
            b'5'
        } else {
            b'0'
        };
        assert_eq!(h[156], flag, "{}", e.path);
    }
    // A V7 archive with the right first name is refused at its first header.
    let v7 = crate::tar::build(&[(HEADER_FILE, Some(header_text().as_bytes()))]).unwrap();
    assert!(matches!(
        refused(v7),
        BackupError::HeaderDamaged {
            entry: 0,
            after: None,
            ..
        }
    ));
}

#[test]
fn newer_format_refused() {
    let text = header_text().replace("version: 1\n", "version: 2\n");
    let bytes = craft_listed(&text, &[("a.txt", Some(b"a"))]);
    let e = refused(bytes);
    assert_eq!(
        e,
        BackupError::NewerFormat {
            found: 2,
            supported: 1
        }
    );
    assert_eq!(
        e.to_string(),
        "the station backup is format version 2 (OSBACKUP.txt, the member at byte 0, says so); \
         this OpenStation reads versions up to 1: open it with a newer OpenStation"
    );
    // Integrity comes first: a damaged newer backup is reported as damaged.
    let mut bytes = craft_listed(&text, &[("a.txt", Some(b"a"))]);
    let at = member(&members(&bytes), "a.txt").data_offset();
    bytes[at] = b'b';
    assert!(matches!(refused(bytes), BackupError::Tampered { .. }));
    // Version 0 and a version that is not a number are not backups.
    for bad in [
        "version: 0\n",
        "version: one\n",
        "version: 99999999999\n",
        "version: \n",
    ] {
        let text = header_text().replace("version: 1\n", bad);
        let e = refused(craft_listed(&text, &[]));
        assert!(
            matches!(e, BackupError::NotABackup { offset: 512, .. }),
            "{bad}: {e}"
        );
    }
}

#[test]
fn not_a_backup_refused() {
    // A controller backup in RobotStudio's layout.
    let rs = crate::tar::build(&[
        ("BACKINFO/", None),
        ("BACKINFO/backinfo.txt", Some(b">>SYSTEM_ID:\r\n")),
    ])
    .unwrap();
    let e = refused(rs);
    assert_eq!(
        e.to_string(),
        "this file is not an OpenStation station backup: it does not start with OSBACKUP.txt \
         (at byte 0)"
    );
    // Empty, short, and text.
    assert!(matches!(
        refused(Vec::new()),
        BackupError::NotABackup { .. }
    ));
    assert!(matches!(
        refused(b"OSBACKUP".to_vec()),
        BackupError::NotABackup { .. }
    ));
    assert!(matches!(
        refused(b"hello, this is not an archive at all".to_vec()),
        BackupError::NotABackup { .. }
    ));
    // The right container, the wrong description.
    for (from, to) in [
        (
            "format: openstation-station-backup\n",
            "format: something-else\n",
        ),
        ("format: openstation-station-backup\n", ""),
        ("station: Cell.ostation\n", ""),
        ("created-by: OpenStation 0.0.1\n", ""),
        ("version: 1\n", ""),
        ("version: 1\n", "version: 1\nversion: 1\n"),
    ] {
        let text = header_text().replace(from, to);
        let e = refused(craft_listed(&text, &[]));
        assert!(
            matches!(e, BackupError::NotABackup { offset: 512, .. }),
            "{from:?} -> {to:?}: {e}"
        );
    }
    // Bytes that are not UTF-8 in the description.
    let bytes = {
        let text: &[u8] = b"\xff\xfe";
        let manifest = manifest_for(&[(HEADER_FILE, text)]);
        archive(
            &[
                (HEADER_FILE, Some(text)),
                (MANIFEST_FILE, Some(manifest.as_bytes())),
            ],
            Dialect::Ustar,
        )
    };
    assert!(refused(bytes).to_string().contains("is not UTF-8 text"));
    // Unknown keys and lines without a key are ignored.
    let text = format!("{}future-key: anything\nfree text\n", header_text());
    let verified = open(craft_listed(&text, &[]), &L).unwrap();
    assert_eq!(verified.header(), &header());
}

#[test]
fn unlisted_and_missing_named() {
    let text = header_text();
    // b.txt is in the archive but not in the manifest.
    let manifest = manifest_for(&[(HEADER_FILE, text.as_bytes()), ("a.txt", b"a")]);
    let bytes = craft(
        &text,
        &[("a.txt", Some(b"a")), ("b.txt", Some(b"b"))],
        &manifest,
    );
    let at = member(&members(&bytes), "b.txt").header_offset();
    let e = refused(bytes);
    assert_eq!(
        e,
        BackupError::Unlisted {
            path: "b.txt".to_owned(),
            offset: at
        }
    );
    assert_eq!(
        e.to_string(),
        format!(
            "\"b.txt\" in the station backup (at byte {at}) is not listed in its manifest: \
             something was added"
        )
    );
    // c.txt is listed but absent.
    let manifest = manifest_for(&[
        (HEADER_FILE, text.as_bytes()),
        ("a.txt", b"a"),
        ("c.txt", b"c"),
    ]);
    let bytes = craft(&text, &[("a.txt", Some(b"a"))], &manifest);
    let manifest_at = members(&bytes).last().unwrap().data_offset();
    let e = refused(bytes);
    assert_eq!(
        e,
        BackupError::Missing {
            path: "c.txt".to_owned(),
            line: 3,
            // Line 1 (OSBACKUP.txt) is 79 bytes, line 2 (a.txt) 72.
            offset: manifest_at + 79 + 72
        }
    );
    assert!(e.to_string().contains("lists \"c.txt\" (line 3"), "{e}");
    // The description must be listed too.
    let manifest = manifest_for(&[("a.txt", b"a")]);
    let e = refused(craft(&text, &[("a.txt", Some(b"a"))], &manifest));
    assert!(
        matches!(&e, BackupError::Unlisted { path, offset: 0 } if path == HEADER_FILE),
        "{e}"
    );
    // A folder is not a file: listing it is listing something missing.
    let manifest = manifest_for(&[(HEADER_FILE, text.as_bytes()), ("d/", b"")]);
    let e = refused(craft(&text, &[("d/", None)], &manifest));
    assert!(matches!(e, BackupError::Missing { .. }), "{e}");
    // The same file twice in the archive, listed once.
    let manifest = manifest_for(&[(HEADER_FILE, text.as_bytes()), ("a.txt", b"a")]);
    let bytes = craft(
        &text,
        &[("a.txt", Some(b"a")), ("a.txt", Some(b"a"))],
        &manifest,
    );
    assert!(matches!(
        refused(bytes),
        BackupError::UnsafePath {
            problem: PathProblem::Duplicate(_),
            offset: Some(_),
            ..
        }
    ));
}

#[test]
fn manifest_self_check() {
    let bytes = sample();
    let entries = members(&bytes);
    let manifest = entries.last().unwrap();
    let at = manifest.data_offset();
    // A hash in line 2 changed to another valid hash: only the manifest's
    // own line can tell.
    let mut changed = bytes.clone();
    let line2 = at + 79; // line 1 is OSBACKUP.txt's, 79 bytes long
    changed[line2] = if changed[line2] == b'0' { b'1' } else { b'0' };
    let e = refused(changed);
    assert_eq!(
        e,
        BackupError::ManifestDamaged {
            line: None,
            offset: at,
            why: "its own checksum on its last line does not match the lines above it"
        }
    );
    // The same change with the own line recomputed: now the file's hash
    // disagrees, and the file is named.
    let text = std::str::from_utf8(&bytes[at..at + manifest_len(&bytes)]).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines.pop();
    let first = lines[1].remove(0);
    lines[1].insert(0, if first == '0' { '1' } else { '0' });
    let forged = with_own_line(&format!("{}\n", lines.join("\n")));
    let payload = payload_of(&bytes);
    let refs: Vec<(&str, Option<&[u8]>)> = payload
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_deref()))
        .collect();
    let e = refused(craft(&header_text(), &refs, &forged));
    assert!(
        matches!(&e, BackupError::Tampered { path, .. } if path == NON_ASCII),
        "{e}"
    );
    // The own line's name, a missing final line break, and a manifest of
    // one line only.
    let body = format!("{}  {HEADER_FILE}\n", hash_hex(header_text().as_bytes()));
    let wrong_own = format!("{body}{}  MANIFEST.sha25\n", hash_hex(body.as_bytes()));
    let e = refused(craft(&header_text(), &[], &wrong_own));
    assert!(
        matches!(e, BackupError::ManifestDamaged { line: Some(2), .. }),
        "{e}"
    );
    let unended = with_own_line(&body);
    let e = refused(craft(&header_text(), &[], unended.trim_end()));
    assert!(
        matches!(
            e,
            BackupError::ManifestDamaged {
                line: Some(2),
                why: "it does not end with a line break",
                ..
            }
        ),
        "{e}"
    );
    let e = refused(craft(&header_text(), &[], &with_own_line("")));
    assert!(matches!(e, BackupError::Unlisted { .. }), "{e}");
    // Lines out of order, a name listed twice, the manifest listed early.
    let h = hash_hex(b"a");
    for (body, line) in [
        (
            format!(
                "{}  {HEADER_FILE}\n{h}  A.txt\n",
                hash_hex(header_text().as_bytes())
            ),
            2,
        ),
        (format!("{h}  a.txt\n{h}  a.txt\n"), 2),
        (format!("{h}  {MANIFEST_FILE}\n"), 1),
    ] {
        let e = refused(craft(
            &header_text(),
            &[("a.txt", Some(b"a"))],
            &with_own_line(&body),
        ));
        assert!(
            matches!(e, BackupError::ManifestDamaged { line: Some(n), .. } if n == line),
            "{body:?}: {e}"
        );
    }
}

/// The length of the sample's manifest data.
fn manifest_len(bytes: &[u8]) -> usize {
    let tar = TarArchive::parse_strict(bytes.to_vec(), &L, Some(MANIFEST_FILE)).unwrap();
    tar.data(tar.entries().last().unwrap()).len()
}

/// The payload members of a backup (stored names), for re-crafting it.
fn payload_of(bytes: &[u8]) -> Vec<(String, Option<Vec<u8>>)> {
    let tar = TarArchive::parse_strict(bytes.to_vec(), &L, Some(MANIFEST_FILE)).unwrap();
    let entries = tar.entries();
    entries[1..entries.len() - 1]
        .iter()
        .map(|e| match e.kind {
            EntryKind::Directory => (format!("{}/", e.path), None),
            _ => (e.path.clone(), Some(tar.data(e).to_vec())),
        })
        .collect()
}

#[test]
fn manifest_uppercase_hex_refused() {
    let text = header_text();
    let body = format!(
        "{}  {HEADER_FILE}\n{}  a.txt\n",
        hash_hex(text.as_bytes()),
        hash_hex(b"a").to_uppercase()
    );
    let e = refused(craft(
        &text,
        &[("a.txt", Some(b"a"))],
        &with_own_line(&body),
    ));
    assert_eq!(
        e,
        BackupError::ManifestDamaged {
            line: Some(2),
            offset: members(&craft(
                &text,
                &[("a.txt", Some(b"a"))],
                &with_own_line(&body)
            ))
            .last()
            .unwrap()
            .data_offset()
                + 79,
            why: "the line is not '<64 lower-case hex digits>  <name>'"
        }
    );
    // Other whitespace: a tab, one space, a CR, a blank line.
    let h = hash_hex(text.as_bytes());
    for body in [
        format!("{h}\t{HEADER_FILE}\n"),
        format!("{h} {HEADER_FILE}\n"),
        format!("{h}  {HEADER_FILE}\r\n"),
        format!("\n{h}  {HEADER_FILE}\n"),
        format!("{h}  \n"),
    ] {
        let e = refused(craft(&text, &[], &with_own_line(&body)));
        assert!(
            matches!(e, BackupError::ManifestDamaged { line: Some(1), .. }),
            "{body:?}: {e}"
        );
    }
}

#[test]
fn non_ascii_names_round_trip() {
    let files = owned(&[
        ("HOME/\u{d6} 100%.txt", b"o"),
        ("\u{65e5}\u{672c}/\u{30c7}\u{30fc}\u{30bf}.txt", b"j"),
        ("plain.txt", b"p"),
    ]);
    let dirs = vec!["\u{dc}nter".to_owned()];
    let bytes = create(&header(), &files, &dirs, &L).unwrap();
    let verified = open(bytes.clone(), &L).unwrap();
    let want: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
    assert_eq!(verified.files(), &want);
    assert_eq!(verified.dirs(), dirs);
    // Stored names are printable ASCII, escaped as the format says.
    let stored: Vec<String> = members(&bytes).iter().map(|e| e.path.clone()).collect();
    assert!(
        stored.contains(&"HOME/%C3%96 100%25.txt".to_owned()),
        "{stored:?}"
    );
    assert!(stored.contains(&"%C3%9Cnter".to_owned()), "{stored:?}");
    for e in members(&bytes) {
        let h = &bytes[e.header_offset()..e.header_offset() + 512];
        assert!(
            h[..100]
                .iter()
                .chain(&h[345..500])
                .all(|&b| b == 0 || (0x20..=0x7e).contains(&b))
        );
    }
    // Encoding and decoding agree, and only the one form decodes.
    for path in ["a b", "%", "100%25", "\u{7f}", "x\u{1f600}y"] {
        assert_eq!(decode_name(&encode_name(path)).as_deref(), Some(path));
    }
    assert_eq!(encode_name("%\u{d6}"), "%25%C3%96");
    for bad in ["%c3%96", "%41", "%20", "%", "%4", "%GG", "%FF", "a\u{e9}"] {
        assert_eq!(decode_name(bad), None, "{bad:?}");
    }
    // A stored name not in that form is refused when read.
    let text = header_text();
    let bytes = craft_listed(&text, &[("lower%c3%96.txt", Some(b"x"))]);
    let at = member(&members(&bytes), "lower%c3%96.txt").header_offset();
    let e = refused(bytes);
    assert_eq!(
        e,
        BackupError::BadName {
            entry: 1,
            name: "lower%c3%96.txt".to_owned(),
            offset: at
        }
    );
}

#[test]
fn too_long_encoded_name_refused() {
    // 120 bytes of UTF-8 pass the path checks (240 bytes), but are stored
    // as 360 characters: more than a tar header holds.
    let path = format!("HOME/{}", "\u{e9}".repeat(60));
    assert_eq!(safe_path::check(&path, &L), Ok(()));
    let e = create(&header(), &owned(&[(path.as_str(), b"x")]), &[], &L).unwrap_err();
    assert_eq!(e, BackupError::NameTooLong { path: path.clone() });
    assert!(e.to_string().contains("does not fit a tar header"), "{e}");
    let e = create(&header(), &[], std::slice::from_ref(&path), &L).unwrap_err();
    assert_eq!(e, BackupError::NameTooLong { path });
    // The longest name that fits: 155 bytes of folders, 100 of name.
    let fits = Limits {
        max_path_bytes: 300,
        ..L
    };
    let long = format!("{}/{}", "d".repeat(155), "n".repeat(100));
    let bytes = create(&header(), &owned(&[(long.as_str(), b"x")]), &[], &fits).unwrap();
    assert!(open(bytes, &fits).unwrap().files().contains_key(&long));
}

#[test]
fn create_refuses_bad_input() {
    let bad = |header: Header, files: &[(&str, &[u8])], dirs: &[&str], limits: &Limits| {
        let dirs: Vec<String> = dirs.iter().map(|d| (*d).to_owned()).collect();
        create(&header, &owned(files), &dirs, limits).unwrap_err()
    };
    let h = header;
    let e = bad(Header { version: 2, ..h() }, &[], &[], &L);
    assert!(matches!(e, BackupError::BadInput { .. }), "{e}");
    for header in [
        Header {
            station: "a\nb".to_owned(),
            ..h()
        },
        Header {
            created_by: String::new(),
            ..h()
        },
        Header {
            robotware: Some("6.10\r".to_owned()),
            ..h()
        },
    ] {
        let e = bad(header, &[], &[], &L);
        assert!(
            e.to_string()
                .starts_with("cannot write the station backup: the "),
            "{e}"
        );
    }
    // The description's and the manifest's names, in any case.
    for name in ["OSBACKUP.txt", "osbackup.TXT", "Manifest.sha256"] {
        let e = bad(h(), &[(name, b"x")], &[], &L);
        assert!(
            matches!(
                e,
                BackupError::UnsafePath {
                    problem: PathProblem::Duplicate(_),
                    offset: None,
                    ..
                }
            ),
            "{name}: {e}"
        );
    }
    // Unsafe paths and folders.
    let e = bad(h(), &[("a/../b", b"x")], &[], &L);
    assert!(
        matches!(
            e,
            BackupError::UnsafePath {
                problem: PathProblem::Parent,
                ..
            }
        ),
        "{e}"
    );
    assert!(
        e.to_string()
            .ends_with("it cannot go into a station backup"),
        "{e}"
    );
    let e = bad(h(), &[], &["CON"], &L);
    assert!(
        matches!(
            e,
            BackupError::UnsafePath {
                problem: PathProblem::Reserved(_),
                ..
            }
        ),
        "{e}"
    );
    let e = bad(h(), &[("x", b"1")], &["x"], &L);
    assert!(
        matches!(
            e,
            BackupError::UnsafePath {
                problem: PathProblem::FileAndFolder(_),
                ..
            }
        ),
        "{e}"
    );
    // A file path that ends in '/' (safe_path takes it for a folder, and
    // open would refuse the file member it gave), alone or beside the same
    // folder.
    for (files, dirs) in [
        (&[("notes/", b"x" as &[u8])][..], &[][..]),
        (&[("x/", b"" as &[u8])][..], &["x"][..]),
    ] {
        let e = bad(h(), files, dirs, &L);
        assert_eq!(
            e.to_string(),
            format!(
                "cannot write the station backup: \"{}\" ends in '/': a file's path \
                 names a file, not a folder",
                files[0].0
            )
        );
    }
    // A geometry file not named by its hash.
    let e = bad(h(), &[("geometry/mesh.json", GEOMETRY)], &[], &L);
    assert_eq!(
        e.to_string(),
        format!(
            "cannot write the station backup: \"geometry/mesh.json\" must be named \
             geometry/{}.json, its own content hash",
            hash_hex(GEOMETRY)
        )
    );
    // The limits.
    let small = |f: fn(&mut Limits)| {
        let mut l = L;
        f(&mut l);
        l
    };
    let files: &[(&str, &[u8])] = &[("a", b"12345"), ("b", b"12345")];
    let e = bad(h(), files, &[], &small(|l| l.max_entries = 3));
    assert!(
        e.to_string()
            .contains("4 members, more than the limit of 3"),
        "{e}"
    );
    let e = bad(h(), files, &[], &small(|l| l.max_file_bytes = 4));
    assert!(e.to_string().contains("\"a\" is 5 bytes"), "{e}");
    let e = bad(h(), files, &[], &small(|l| l.max_total_bytes = 9));
    assert!(e.to_string().contains("10 bytes"), "{e}");
    let e = bad(h(), files, &[], &small(|l| l.max_archive_bytes = 4096));
    assert!(matches!(e, BackupError::TooLarge { .. }), "{e}");
}

#[test]
fn open_applies_the_limits() {
    let bytes = sample();
    let len = bytes.len() as u64;
    let with = |f: fn(&mut Limits)| {
        let mut l = L;
        f(&mut l);
        open(bytes.clone(), &l).unwrap_err()
    };
    let e = with(|l| l.max_archive_bytes = 1000);
    assert_says_where(&e);
    assert!(
        e.to_string().contains(&format!("the file is {len} bytes")),
        "{e}"
    );
    let e = with(|l| l.max_entries = 5);
    assert_says_where(&e);
    assert!(
        e.to_string()
            .contains("more than 5 members (member 6 starts at byte"),
        "{e}"
    );
    let e = with(|l| l.max_file_bytes = 699);
    assert_says_where(&e);
    assert!(e.to_string().contains("station/station.json"), "{e}");
    let e = with(|l| l.max_total_bytes = 1000);
    assert!(matches!(e, BackupError::TooLarge { .. }), "{e}");
    let e = with(|l| l.max_path_bytes = 30);
    assert!(
        matches!(
            e,
            BackupError::UnsafePath {
                problem: PathProblem::TooLong(_),
                offset: Some(_),
                ..
            }
        ),
        "{e}"
    );
}

#[test]
fn unsafe_names_refused_on_open() {
    let text = header_text();
    for (name, check) in [
        ("dir/x:y.txt", PathProblem::Colon),
        ("CON.txt", PathProblem::Reserved("CON.txt".to_owned())),
        ("ends.", PathProblem::TrailingDotOrSpace("ends.".to_owned())),
        ("a%0Ab", PathProblem::BadChar('\n')),
    ] {
        let bytes = craft_listed(&text, &[(name, Some(b"x"))]);
        let at = member(&members(&bytes), name).header_offset();
        let e = refused(bytes);
        assert!(
            matches!(&e, BackupError::UnsafePath { problem, offset: Some(o), .. } if *problem == check && *o == at),
            "{name}: {e}"
        );
        assert!(
            e.to_string().contains("is not a safe file name here"),
            "{e}"
        );
    }
    // Two names that differ only in case.
    let bytes = craft_listed(&text, &[("A.txt", Some(b"x")), ("a.txt", Some(b"y"))]);
    assert!(matches!(
        refused(bytes),
        BackupError::UnsafePath {
            problem: PathProblem::Duplicate(_),
            ..
        }
    ));
    // A name the strict reader refuses before anything else.
    let bytes = craft_listed(&text, &[("a/./b", Some(b"x"))]);
    assert!(matches!(
        refused(bytes),
        BackupError::BadName { entry: 1, .. }
    ));
}

#[test]
fn geometry_names_are_content_hashes() {
    let text = header_text();
    let wrong = format!("geometry/{}.json", "0".repeat(64));
    let bytes = craft_listed(&text, &[(wrong.as_str(), Some(GEOMETRY))]);
    let at = member(&members(&bytes), &wrong).data_offset();
    let e = refused(bytes);
    assert_eq!(
        e,
        BackupError::GeometryName {
            path: wrong.clone(),
            actual: hash_hex(GEOMETRY),
            offset: at
        }
    );
    // Right name: accepted; a folder under geometry/ is not a geometry file.
    let right = format!("geometry/{}.json", hash_hex(GEOMETRY));
    let bytes = craft_listed(
        &text,
        &[("geometry/", None), (right.as_str(), Some(GEOMETRY))],
    );
    let verified = open(bytes, &L).unwrap();
    assert_eq!(verified.dirs(), ["geometry"]);
}

#[test]
fn open_file_reads_and_caps() {
    let dir = std::env::temp_dir().join(format!(
        "openstation-osbackup-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cell.osbackup");
    fs::write(&path, sample()).unwrap();
    let verified = open_file(&path, &L).unwrap();
    assert_eq!(verified.files().len(), 3);
    let tiny = Limits {
        max_archive_bytes: 1024,
        ..L
    };
    let e = open_file(&path, &tiny).unwrap_err();
    assert!(e.to_string().contains("more than the limit of 1024"), "{e}");
    let e = open_file(&dir.join("gone.osbackup"), &L).unwrap_err();
    assert!(matches!(e, BackupError::Io { .. }), "{e}");
    assert!(
        e.to_string().starts_with("cannot read the station backup "),
        "{e}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_single_flipped_byte_is_rejected() {
    let good = sample();
    assert!(open(good.clone(), &L).is_ok());
    assert!(good.len() >= 6 * 1024, "{} bytes", good.len());
    // XOR 0x20 turns a space into a NUL and back: the change the plain tar
    // checksum cannot see in the checksum field.
    std::thread::scope(|s| {
        for mask in [0x01u8, 0x20, 0xFF] {
            let good = &good;
            s.spawn(move || {
                let mut bytes = good.clone();
                for at in 0..good.len() {
                    bytes[at] ^= mask;
                    let result = open(bytes.clone(), &L);
                    bytes[at] ^= mask;
                    match result {
                        Ok(_) => panic!("byte {at} ^ {mask:#04x} was accepted"),
                        Err(e) => assert_says_where(&e),
                    }
                }
            });
        }
    });
}

#[test]
fn each_region_gives_its_message() {
    let good = sample();
    let entries = members(&good);
    let geo_name = format!("geometry/{}.json", hash_hex(GEOMETRY));
    let geo = member(&entries, &geo_name);
    let station = member(&entries, "station/station.json");
    let manifest = entries.last().unwrap();
    let flip = |at: usize, mask: u8| {
        let mut bytes = good.clone();
        bytes[at] ^= mask;
        refused(bytes)
    };

    // A member header: a name byte (the checksum sees it), and bytes 155
    // and 154 of the checksum field (only the canonical form sees them).
    let h = geo.header_offset();
    let after = Some("controller/Cell/HOME/empty".to_owned());
    let e = flip(h + 3, 0x01);
    assert_eq!(
        e,
        BackupError::HeaderDamaged {
            entry: 3,
            after: after.clone(),
            offset: h,
            fault: HeaderFault::Checksum
        }
    );
    assert_eq!(
        e.to_string(),
        format!(
            "the station backup is damaged at byte {h}: entry 4's header does not match (its \
             checksum differs; the entry after \"controller/Cell/HOME/empty\")"
        )
    );
    for (i, mask) in [(155, 0x01), (154, 0x20)] {
        let e = flip(h + i, mask);
        assert_eq!(
            e,
            BackupError::HeaderDamaged {
                entry: 3,
                after: after.clone(),
                offset: h + i,
                fault: HeaderFault::NotCanonical
            },
            "byte {i}"
        );
        assert!(
            e.to_string()
                .contains("not in the one form OpenStation writes")
        );
    }
    // The first header names no entry before it; the entry after the
    // non-ASCII file is shown decoded.
    assert!(matches!(
        flip(100, 0x01),
        BackupError::HeaderDamaged {
            entry: 0,
            after: None,
            offset: 0,
            ..
        }
    ));
    let dir = member(&entries, "controller/Cell/HOME/empty");
    let e = flip(dir.header_offset() + 1, 0x01);
    assert!(
        matches!(&e, BackupError::HeaderDamaged { after: Some(p), .. } if p == NON_ASCII),
        "{e}"
    );

    // A payload file's data, and the description's data.
    let e = flip(station.data_offset() + 10, 0x01);
    assert!(
        matches!(&e, BackupError::Tampered { path, offset, expected, actual }
            if path == "station/station.json" && *offset == station.data_offset() && expected != actual),
        "{e}"
    );
    assert!(e.to_string().starts_with(
        "\"station/station.json\" in the station backup was modified or corrupted (sha256 "
    ));
    let e = flip(512 + 3, 0x01);
    assert!(
        matches!(&e, BackupError::Tampered { path, offset: 512, .. } if path == HEADER_FILE),
        "{e}"
    );

    // The manifest: a hash letter made upper case names its line.
    let line1 = manifest.data_offset();
    let e = flip(line1, 0x20);
    assert!(
        matches!(e, BackupError::ManifestDamaged { line: Some(1), offset, .. } if offset == line1),
        "{e}"
    );
    assert!(e.to_string().starts_with(&format!(
        "the station backup's manifest itself is damaged (line 1, at byte {line1}): "
    )));

    // The padding after the station JSON's 700 bytes.
    let pad = station.data_offset() + 700 + 11;
    let e = flip(pad, 0x01);
    assert_eq!(
        e,
        BackupError::Padding {
            path: "station/station.json".to_owned(),
            offset: pad
        }
    );
    assert_eq!(
        e.to_string(),
        format!(
            "the station backup was altered: the bytes after the end of \
             \"station/station.json\" at byte {pad} are not zero"
        )
    );
    // Padding after a non-ASCII name: the path is shown decoded.
    let odd = member(&entries, "controller/Cell/HOME/Notiz %C3%BCber Teile.txt");
    let e = flip(odd.data_offset() + 3, 0x01);
    assert!(
        matches!(&e, BackupError::Padding { path, .. } if path == NON_ASCII),
        "{e}"
    );

    // The end-of-archive blocks: the first and the last byte.
    let end = good.len() - 1024;
    for at in [end, good.len() - 1] {
        assert_eq!(flip(at, 0xFF), BackupError::EndMarker { offset: at });
    }
    // Something after them, or one of them missing.
    let mut longer = good.clone();
    longer.push(0);
    assert_eq!(
        refused(longer),
        BackupError::EndMarker { offset: good.len() }
    );
    let shorter = good[..good.len() - 512].to_vec();
    assert_eq!(
        refused(shorter),
        BackupError::EndMarker {
            offset: good.len() - 512
        }
    );

    // Cut inside a member.
    let cut = good[..station.data_offset() + 100].to_vec();
    let e = refused(cut);
    assert_eq!(
        e,
        BackupError::Truncated {
            entry: 4,
            offset: station.header_offset()
        }
    );
    assert_eq!(
        e.to_string(),
        format!(
            "the station backup is cut short: it ends in the middle of entry 5, which starts \
             at byte {}",
            station.header_offset()
        )
    );
    // Cut right after a member: no manifest at the end.
    let e = refused(good[..station.header_offset()].to_vec());
    assert_eq!(
        e,
        BackupError::EndMarker {
            offset: station.header_offset()
        }
    );
}

/// One ustar header written out field by field, the way format 1 freezes
/// it (written by hand here, not with the crate's tar writer, so that a
/// change to the writer cannot change what this test expects).
fn hand_header(name: &str, size: &[u8; 12], typeflag: u8, checksum: &[u8; 8]) -> Vec<u8> {
    fn put(h: &mut [u8], at: usize, text: &[u8]) {
        h[at..at + text.len()].copy_from_slice(text);
    }
    let mut h = vec![0u8; 512];
    put(&mut h, 0, name.as_bytes());
    put(&mut h, 100, b"0000644\0");
    put(&mut h, 108, b"0000000\0");
    put(&mut h, 116, b"0000000\0");
    put(&mut h, 124, size);
    put(&mut h, 136, b"15304621247\0");
    put(&mut h, 148, checksum);
    h[156] = typeflag;
    put(&mut h, 257, b"ustar\0");
    put(&mut h, 263, b"00");
    h
}

/// `data` padded with zeros to whole 512-byte blocks.
fn blocks(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    out.resize(data.len().div_ceil(512) * 512, 0);
    out
}

/// Every byte of a small format-1 backup, written by hand. The SHA-256
/// values and the header checksums were computed with .NET's SHA256 class
/// and a separate sum of the header bytes, not with this crate.
#[test]
fn format_1_bytes_are_frozen() {
    let description = "format: openstation-station-backup\n\
                       version: 1\n\
                       created-by: OpenStation 0.0.1\n\
                       robotware: 6.10.01\n\
                       station: Cell.ostation\n\
                       note: This is an OpenStation station backup, not a RobotWare backup. \
                       It cannot be restored on a controller.\n";
    let manifest = "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03  HOME/%C3%96 100%25.txt\n\
                    ea6b0455199b5fa9124b71934d93696d86d68d113bc1cf0ffbc44667f451540d  OSBACKUP.txt\n\
                    ca3d163bab055381827226140568f3bef7eaac187cebd76878e0b63e9e442356  station/station.json\n\
                    fb904c1a1aa2edfc254a0036180c1704441e269de5526847e98d0d406108cc36  MANIFEST.sha256\n";
    assert_eq!((description.len(), manifest.len()), (0o342, 0o521));
    let mut expected = Vec::new();
    expected.extend(hand_header(
        "OSBACKUP.txt",
        b"00000000342\0",
        b'0',
        b"007757\0 ",
    ));
    expected.extend(blocks(description.as_bytes()));
    expected.extend(hand_header(
        "HOME/%C3%96 100%25.txt",
        b"00000000006\0",
        b'0',
        b"010530\0 ",
    ));
    expected.extend(blocks(b"hello\n"));
    expected.extend(hand_header("empty/", b"00000000000\0", b'5', b"007143\0 "));
    expected.extend(hand_header(
        "station/station.json",
        b"00000000003\0",
        b'0',
        b"012036\0 ",
    ));
    expected.extend(blocks(b"{}\n"));
    expected.extend(hand_header(
        "MANIFEST.sha256",
        b"00000000521\0",
        b'0',
        b"010146\0 ",
    ));
    expected.extend(blocks(manifest.as_bytes()));
    expected.extend([0u8; 1024]);
    assert_eq!(expected.len(), 5632);

    let made = create(
        &header(),
        &owned(&[
            ("station/station.json", b"{}\n"),
            ("HOME/\u{d6} 100%.txt", b"hello\n"),
        ]),
        &["empty".to_owned()],
        &L,
    )
    .unwrap();
    if let Some(at) = (0..expected.len().min(made.len())).find(|&i| made[i] != expected[i]) {
        panic!(
            "byte {at} differs: made {:#04x}, the frozen format has {:#04x}",
            made[at], expected[at]
        );
    }
    assert_eq!(made.len(), expected.len());

    let verified = open(expected, &L).unwrap();
    assert_eq!(verified.header(), &header());
    assert_eq!(verified.files().len(), 2);
    assert_eq!(verified.files()["HOME/\u{d6} 100%.txt"], b"hello\n");
    assert_eq!(verified.dirs(), ["empty"]);

    // A path over 100 bytes is split at its last '/': folders in the
    // prefix field (byte 345), the rest in the name field (byte 0).
    let long = format!("controller/{}/x.txt", "c".repeat(95));
    let made = create(&header(), &owned(&[(long.as_str(), b"1")]), &[], &L).unwrap();
    let e = member(&members(&made), &long).header_offset();
    let field = |range: std::ops::Range<usize>| {
        let raw = &made[e + range.start..e + range.end];
        raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())].to_vec()
    };
    assert_eq!(field(0..100), b"x.txt");
    assert_eq!(
        field(345..500),
        format!("controller/{}", "c".repeat(95)).into_bytes()
    );
}
