//! Malformed-input tests for the backup readers (REL-a3a): the tar reader
//! (tolerant and strict), the controller-backup reader on top of it (from a
//! `.tar` and from a folder), `SYSPAR/*.cfg`, `BACKINFO/backinfo.txt`, the
//! transfer package's `verify` and `restore`, and the station backup
//! (`osbackup::open`).
//!
//! Every entry point is run on the empty input, on truncations of valid
//! seeds, on seeded byte and line mutations, on hostile numbers and, where
//! it takes bytes, on a 64 MiB zero buffer. The oracle: no panic, done within
//! 2 s in a debug build (fuzzkit's guard); a refusal names the format and the
//! entry (or file) at fault; the lenient readers keep a known-good field as
//! it was when the mutation did not touch it.
//!
//! Sizes are small on purpose; `examples/backup_fuzz.rs` makes the long
//! runs. A failing input is saved under the test's temporary folder and
//! named in the failure.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod malformed_inputs;

use std::path::{Path, PathBuf};
use std::time::Duration;

use backup::cfg::CfgFile;
use backup::irc5::{BackInfo, Irc5Backup, decode_text};
use backup::osbackup::{self, BackupError};
use backup::package;
use backup::safe_path::Limits;
use backup::tar::{EntryKind, StrictError, TarArchive, TarError};
use fuzzkit::bytes::{self, HOSTILE_NUMBERS};
use fuzzkit::guard::{Outcome, run_guarded};
use fuzzkit::rng::SplitMix64;
use malformed_inputs::{
    Target, check_message, check_strict_message, header_offsets, set_header_field,
};

/// The time one input may take in a debug build.
const LIMIT: Duration = Duration::from_secs(2);
/// Truncations per seed.
const TRUNCATIONS: usize = 16;
/// Mutated inputs per seed.
const MUTATIONS: usize = 32;
/// Inputs with hostile numbers per seed.
const HOSTILE: usize = 32;

fn guarded(target: Target, input: &[u8]) -> Result<(), String> {
    let owned = input.to_vec();
    match run_guarded(move || target.run(&owned), LIMIT) {
        Outcome::Done(Ok(())) => Ok(()),
        Outcome::Done(Err(why)) => Err(why),
        Outcome::Panicked(message) => Err(format!("panicked: {message}")),
        Outcome::TimedOut => Err(format!("took longer than {} s", LIMIT.as_secs())),
        Outcome::NotStarted(why) => Err(why),
    }
}

fn expect_robust(target: Target, what: &str, input: &[u8]) {
    if let Err(why) = guarded(target, input) {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("malformed")
            .join(target.name());
        let saved = fuzzkit::crash::save_as(&folder, &why, input, what, target.extension())
            .map_or_else(|e| format!("(not saved: {e})"), |p| p.display().to_string());
        panic!(
            "{} on {what} ({} bytes): {why}\ninput saved at {saved}",
            target.name(),
            input.len()
        );
    }
}

fn truncations(target: Target) {
    for (name, seed) in target.seeds() {
        expect_robust(target, &format!("seed {name}"), &seed);
        for cut in bytes::truncations(&seed, TRUNCATIONS) {
            expect_robust(
                target,
                &format!("seed {name} cut to {} bytes", cut.len()),
                cut,
            );
        }
    }
}

fn mutated(rng: &mut SplitMix64, target: Target, seed: &[u8]) -> (Vec<u8>, String) {
    let mut input = seed.to_vec();
    let max_len = seed.len() * 2 + 64;
    let mut applied = Vec::new();
    for _ in 0..1 + rng.index(4) {
        if let Some(m) = bytes::mutate(rng, &mut input, target.dictionary(), max_len) {
            applied.push(m.name());
        }
    }
    (input, applied.join(", "))
}

fn mutations(target: Target) {
    let mut rng = SplitMix64::new(0x0A3A_2000 + u64::from(target.tag()));
    for (name, seed) in target.seeds() {
        for k in 0..MUTATIONS {
            let (input, how) = mutated(&mut rng, target, &seed);
            expect_robust(target, &format!("seed {name} mutation {k} ({how})"), &input);
        }
    }
}

fn hostile_numbers(target: Target) {
    let mut rng = SplitMix64::new(0x0A3A_3000 + u64::from(target.tag()));
    for (name, seed) in target.seeds() {
        let max_len = seed.len() * 2 + 64;
        for k in 0..HOSTILE {
            let mut input = seed.clone();
            let swaps = 1 + rng.index(3);
            for _ in 0..swaps {
                bytes::replace_number(&mut rng, &mut input, HOSTILE_NUMBERS, max_len);
            }
            expect_robust(
                target,
                &format!("seed {name} with {swaps} hostile numbers, case {k}"),
                &input,
            );
        }
    }
}

/// Hostile values written into one header field of every entry in turn,
/// each time with a correct checksum so the reader gets past it.
fn hostile_header_fields(target: Target) {
    const SIZE: std::ops::Range<usize> = 124..136;
    const NAME: std::ops::Range<usize> = 0..100;
    const TYPEFLAG: std::ops::Range<usize> = 156..157;
    let seed = target.seeds()[0].1.clone();
    let offsets = header_offsets(&seed);
    assert!(offsets.len() >= 8, "the seed has {} entries", offsets.len());
    let values: [(std::ops::Range<usize>, &[u8]); 10] = [
        (SIZE, b"77777777777 "),
        (SIZE, b"777777777777"),
        (SIZE, b"00000000000 "),
        (SIZE, b"1 "),
        (SIZE, b"\x80\0\0\0\0\0\0\0\0\0\0\x01"),
        (NAME, b"../../escape.txt"),
        (NAME, b"/absolute.txt"),
        (NAME, b"C:/drive.txt"),
        (TYPEFLAG, b"L"),
        (TYPEFLAG, b"x"),
    ];
    for &at in &offsets {
        for (field, value) in &values {
            let mut input = seed.clone();
            set_header_field(&mut input, at, field.clone(), value);
            expect_robust(
                target,
                &format!(
                    "entry at byte {at}, field {field:?} = {:?}",
                    String::from_utf8_lossy(value)
                ),
                &input,
            );
        }
    }
}

// ---- tar --------------------------------------------------------------------------

#[test]
fn tar_never_panics_on_truncations() {
    truncations(Target::Tar);
}

#[test]
fn tar_never_panics_on_mutations() {
    mutations(Target::Tar);
}

#[test]
fn tar_hostile_counts_are_handled() {
    hostile_numbers(Target::Tar);
    hostile_header_fields(Target::Tar);
    // A 64 MiB zero buffer is an empty archive (its first block is the end
    // marker), read at once.
    let zeros = vec![0_u8; 64 << 20];
    expect_robust(Target::Tar, "64 MiB of zeros", &zeros);
    assert_eq!(TarArchive::parse(zeros).unwrap().entries().len(), 0);
    // A header that claims an 8 GiB file in a small archive is cut short.
    let mut huge = Target::Tar.seeds()[0].1.clone();
    let first = header_offsets(&huge)[1];
    set_header_field(&mut huge, first, 124..136, b"77777777777 ");
    assert!(matches!(
        TarArchive::parse(huge),
        Err(TarError::Truncated { entry: 1 })
    ));
}

#[test]
fn tar_errors_say_where() {
    let seed = Target::Tar.seeds()[0].1.clone();
    let offsets = header_offsets(&seed);
    // A damaged third header names entry 3 and the tar format.
    let mut damaged = seed.clone();
    damaged[offsets[2] + 3] ^= 0x01;
    let err = TarArchive::parse(damaged).unwrap_err().to_string();
    assert!(err.contains("entry 3") && err.contains("tar"), "{err}");
    // An unreadable size field, with a correct checksum.
    let mut bad_size = seed.clone();
    set_header_field(&mut bad_size, offsets[1], 124..136, b"12x4");
    let err = TarArchive::parse(bad_size).unwrap_err().to_string();
    assert_eq!(
        err,
        "tar entry 2 has an unreadable size field (the archive is damaged or not a tar file)"
    );
    // Cut inside the fourth entry's data.
    let cut = seed[..offsets[3] + 512 + 10].to_vec();
    let err = TarArchive::parse(cut).unwrap_err().to_string();
    assert!(
        err.starts_with("the tar archive ends in the middle of entry 4"),
        "{err}"
    );
    // Every refusal of a truncation or mutation says where.
    let mut rng = SplitMix64::new(7);
    for (name, seed) in Target::Tar.seeds() {
        let mut inputs: Vec<Vec<u8>> = bytes::truncations(&seed, TRUNCATIONS)
            .into_iter()
            .map(<[u8]>::to_vec)
            .collect();
        inputs.extend((0..MUTATIONS).map(|_| mutated(&mut rng, Target::Tar, &seed).0));
        for input in inputs {
            if let Err(e) = TarArchive::parse(input.clone()) {
                check_message(Target::Tar, &e.to_string())
                    .unwrap_or_else(|why| panic!("seed {name}, {} bytes: {why}", input.len()));
            }
        }
    }
}

// ---- irc5 (controller backup in a .tar) -------------------------------------------

#[test]
fn irc5_never_panics_on_truncations() {
    truncations(Target::Irc5);
}

#[test]
fn irc5_never_panics_on_mutations() {
    mutations(Target::Irc5);
}

#[test]
fn irc5_hostile_counts_are_handled() {
    hostile_numbers(Target::Irc5);
    hostile_header_fields(Target::Irc5);
    let zeros = vec![0_u8; 64 << 20];
    expect_robust(Target::Irc5, "64 MiB of zeros", &zeros);
    // An index whose task lists name files far outside the backup, and a
    // task section with no name.
    let index = b">>SYSTEM_ID:\r\nx\r\n>>TASK1: (\r\n..\\..\\..\\x.mod @ \r\n\
                  PROGMOD\\Cuts.mod @ \r\n>>TASK99999999999999999999:\r\n@\r\n";
    let tar = backup::tar::build(&[
        ("BACKINFO/backinfo.txt", Some(&index[..])),
        (
            "RAPID/TASK1/PROGMOD/Cuts.mod",
            Some(b"MODULE Cuts\r\nENDMODULE\r\n"),
        ),
    ])
    .unwrap();
    expect_robust(Target::Irc5, "a hostile index", &tar);
    let backup = Irc5Backup::from_tar_bytes(tar, Path::new("fuzz.tar")).unwrap();
    assert_eq!(backup.tasks()[0].missing, ["..\\..\\..\\x.mod"]);
}

#[test]
fn irc5_errors_say_where() {
    // Not a backup: the file is named.
    let tar = backup::tar::build(&[("notes.txt", Some(&b"hello"[..]))]).unwrap();
    let err = Irc5Backup::from_tar_bytes(tar, Path::new("fuzz.tar"))
        .unwrap_err()
        .to_string();
    assert!(
        err.starts_with("fuzz.tar is not a controller backup"),
        "{err}"
    );
    // A damaged archive: the entry is named.
    let mut seed = Target::Irc5.seeds()[0].1.clone();
    let at = header_offsets(&seed)[1];
    seed[at] ^= 0x20;
    let err = Irc5Backup::from_tar_bytes(seed, Path::new("fuzz.tar"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("entry 2"), "{err}");
    for (name, seed) in Target::Irc5.seeds() {
        for cut in bytes::truncations(&seed, TRUNCATIONS) {
            Target::Irc5
                .run(cut)
                .unwrap_or_else(|why| panic!("seed {name}, {} bytes: {why}", cut.len()));
        }
    }
}

// ---- cfg (lenient) -------------------------------------------------------------

#[test]
fn cfg_never_panics_on_truncations() {
    truncations(Target::Cfg);
}

#[test]
fn cfg_never_panics_on_mutations() {
    mutations(Target::Cfg);
    // The known-good first signal stays as it was when only the text after
    // it is mutated.
    let prefix = malformed_inputs::cfg_prefix();
    let tail = &malformed_inputs::cfg_text()[prefix.len()..];
    let mut rng = SplitMix64::new(0x0A3A_4000);
    for k in 0..MUTATIONS {
        let (mutated_tail, how) = mutated(&mut rng, Target::Cfg, tail.as_bytes());
        let mut input = prefix.as_bytes().to_vec();
        input.extend_from_slice(&mutated_tail);
        expect_robust(Target::Cfg, &format!("tail mutation {k} ({how})"), &input);
        let file = CfgFile::parse(&decode_text(&input).0);
        assert_eq!(file.domain.as_deref(), Some("EIO"), "case {k} ({how})");
        let first = file.types.first().and_then(|t| t.instances.first());
        assert_eq!(
            first,
            Some(&malformed_inputs::cfg_first_signal()),
            "case {k} ({how})"
        );
    }
}

#[test]
fn cfg_hostile_counts_are_handled() {
    hostile_numbers(Target::Cfg);
    let long_line = format!("EIO_SIGNAL:\n  -Name \"{}\"\n", "x".repeat(1 << 20));
    let continued = format!(
        "EIO_SIGNAL:\n{}  -Name \"a\"\n",
        "  -X 1\\\n".repeat(50_000)
    );
    let dashes = format!("EIO_SIGNAL:\n  {}\n", "-".repeat(100_000));
    let quotes = format!("EIO_SIGNAL:\n  -Name {}\n", "\"".repeat(100_001));
    for text in [long_line, continued, dashes, quotes] {
        expect_robust(Target::Cfg, "a hand-made hostile file", text.as_bytes());
    }
    // A thousand continued lines stay one instance.
    let file = CfgFile::parse(&format!("T:\n{}  -Last 1\n", "  -A 1\\\n".repeat(1000)));
    assert_eq!(file.instances("T").count(), 1);
    assert_eq!(file.instances("T").next().unwrap().attrs.len(), 1001);
}

// ---- backinfo (lenient) ----------------------------------------------------------

#[test]
fn backinfo_never_panics_on_truncations() {
    truncations(Target::Backinfo);
}

#[test]
fn backinfo_never_panics_on_mutations() {
    mutations(Target::Backinfo);
    // The system id stays as it was when only the text after it changes.
    let prefix = malformed_inputs::index_prefix();
    assert!(prefix.ends_with("9999-000001\r\n"));
    let tail = &malformed_inputs::INDEX[prefix.len()..];
    let mut rng = SplitMix64::new(0x0A3A_5000);
    for k in 0..MUTATIONS {
        let (mutated_tail, how) = mutated(&mut rng, Target::Backinfo, tail.as_bytes());
        let mut input = prefix.as_bytes().to_vec();
        input.extend_from_slice(&mutated_tail);
        expect_robust(
            Target::Backinfo,
            &format!("tail mutation {k} ({how})"),
            &input,
        );
        let info = BackInfo::parse(&decode_text(&input).0);
        assert_eq!(
            info.system_id.as_deref(),
            Some("9999-000001"),
            "case {k} ({how})"
        );
    }
}

#[test]
fn backinfo_hostile_counts_are_handled() {
    hostile_numbers(Target::Backinfo);
    let many_tasks: String = (0..50_000)
        .map(|i| format!(">>TASK{i}: (T{i},,)\r\nPROGMOD\\M.mod @ \r\n"))
        .collect();
    let empty_sections =
        ">>\r\n>>:\r\n>>TASK\r\n>>TASK1:\r\n>>TASK1: (\r\n>>TASK1: ()\r\n@@@\r\n".to_owned();
    let long_line = format!(">>TASK1: ({}\r\n", "x".repeat(1 << 20));
    for text in [many_tasks, empty_sections, long_line] {
        expect_robust(
            Target::Backinfo,
            "a hand-made hostile index",
            text.as_bytes(),
        );
    }
    // A task section with no name takes its key as the name.
    let info = BackInfo::parse(">>TASK7:\r\nPROGMOD\\A.mod @ \r\n");
    assert_eq!(
        info.tasks,
        [(
            "TASK7".to_owned(),
            "TASK7".to_owned(),
            vec!["PROGMOD\\A.mod".to_owned()]
        )]
    );
}

// ---- irc5 folder (an extracted backup, through Irc5Backup::open) ------------------

/// An empty folder of its own under the test's temporary folder.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("malformed-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The files of the plain (V7) seed backup: (relative path, bytes).
fn seed_files() -> Vec<(String, Vec<u8>)> {
    let archive = TarArchive::parse(malformed_inputs::backup_tar(false)).unwrap();
    archive
        .entries()
        .iter()
        .filter(|e| e.kind == EntryKind::File)
        .map(|e| (e.path.clone(), archive.data(e).to_vec()))
        .collect()
}

/// The seed backup written out as a folder, as a backup is copied off the
/// controller.
fn write_folder(dir: &Path) {
    for (rel, data) in seed_files() {
        let path = dir.join(&rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
    }
}

/// Open the folder, guarded, and judge the answer: read, with the app's
/// reads working, or refused with a message that names the folder (or a
/// file in it). With `id_kept`, the index's system id must read as in the
/// seed (the mutation did not touch the index).
fn expect_folder_robust(dir: &Path, what: &str, id_kept: bool) {
    let owned = dir.to_path_buf();
    let outcome = run_guarded(
        move || match Irc5Backup::open(&owned) {
            Ok(backup) => {
                malformed_inputs::exercise(&backup)?;
                let id = backup.info().system_id.clone();
                if id_kept && id.as_deref() != Some("9999-000001") {
                    return Err(format!("the system id read as {id:?}"));
                }
                Ok(())
            }
            Err(e) => check_folder_message(&owned, &e.to_string()),
        },
        LIMIT,
    );
    let why = match outcome {
        Outcome::Done(Ok(())) => return,
        Outcome::Done(Err(why)) => why,
        Outcome::Panicked(message) => format!("panicked: {message}"),
        Outcome::TimedOut => format!("took longer than {} s", LIMIT.as_secs()),
        Outcome::NotStarted(why) => why,
    };
    panic!(
        "irc5 folder on {what}: {why}\nthe folder is left at {}",
        dir.display()
    );
}

/// A refusal of a folder names the folder or a file in it.
fn check_folder_message(dir: &Path, message: &str) -> Result<(), String> {
    if message.trim().is_empty() {
        return Err("an empty error message".to_owned());
    }
    for artefact in ["Some(", "None", "Ok(", "Err(", "panicked", "unwrap"] {
        if message.contains(artefact) {
            return Err(format!("a debug artefact {artefact:?} in: {message:?}"));
        }
    }
    if message.contains(&dir.display().to_string()) {
        Ok(())
    } else {
        Err(format!("a folder error that names no path: {message:?}"))
    }
}

/// The member files a mutation is written into, one at a time.
const FOLDER_VICTIMS: [&str; 3] = [
    "BACKINFO/backinfo.txt",
    "SYSPAR/EIO.cfg",
    "RAPID/TASK1/PROGMOD/Cuts.mod",
];

/// Write each input from `make` into one member file in turn (the others
/// as in the seed), open the folder each time, then put the file back.
fn folder_cases(name: &str, mut make: impl FnMut(&str, &[u8]) -> Vec<(Vec<u8>, String)>) {
    let dir = scratch(name);
    write_folder(&dir);
    for victim in FOLDER_VICTIMS {
        let path = dir.join(victim);
        let original = std::fs::read(&path).unwrap();
        for (input, how) in make(victim, &original) {
            std::fs::write(&path, &input).unwrap();
            let index = victim.starts_with("BACKINFO");
            expect_folder_robust(&dir, &format!("{victim} {how}"), !index);
        }
        std::fs::write(&path, &original).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn irc5_folder_never_panics_on_truncations() {
    folder_cases("folder-cut", |_, seed| {
        let mut cases = vec![(Vec::new(), "emptied".to_owned())];
        cases.extend(
            bytes::truncations(seed, TRUNCATIONS)
                .into_iter()
                .map(|cut| (cut.to_vec(), format!("cut to {} bytes", cut.len()))),
        );
        cases
    });
}

#[test]
fn irc5_folder_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3A_6000);
    folder_cases("folder-mutated", |victim, seed| {
        let target = if victim.starts_with("BACKINFO") {
            Target::Backinfo
        } else {
            Target::Cfg
        };
        (0..MUTATIONS / 2)
            .map(|k| {
                let (input, how) = mutated(&mut rng, target, seed);
                (input, format!("mutation {k} ({how})"))
            })
            .collect()
    });
}

#[test]
fn irc5_folder_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3A_7000);
    folder_cases("folder-hostile", |_, seed| {
        (0..HOSTILE / 2)
            .map(|k| {
                let mut input = seed.to_vec();
                bytes::replace_number(&mut rng, &mut input, HOSTILE_NUMBERS, seed.len() * 2 + 64);
                (input, format!("hostile number, case {k}"))
            })
            .collect()
    });
    // Damaged layouts: each in a fresh copy of the seed folder.
    type Damage = fn(&Path);
    let layouts: [(&str, Damage); 6] = [
        ("no backinfo.txt", |d| {
            std::fs::remove_file(d.join("BACKINFO/backinfo.txt")).unwrap();
        }),
        ("no BACKINFO folder", |d| {
            std::fs::remove_dir_all(d.join("BACKINFO")).unwrap();
        }),
        ("no BACKINFO and no RAPID", |d| {
            std::fs::remove_dir_all(d.join("BACKINFO")).unwrap();
            std::fs::remove_dir_all(d.join("RAPID")).unwrap();
        }),
        ("backinfo.txt is a folder", |d| {
            std::fs::remove_file(d.join("BACKINFO/backinfo.txt")).unwrap();
            std::fs::create_dir_all(d.join("BACKINFO/backinfo.txt/x")).unwrap();
        }),
        ("a listed module is a folder", |d| {
            std::fs::remove_file(d.join("RAPID/TASK1/PROGMOD/Cuts.mod")).unwrap();
            std::fs::create_dir_all(d.join("RAPID/TASK1/PROGMOD/Cuts.mod")).unwrap();
        }),
        ("a hundred nested folders", |d| {
            let deep = (0..100).fold(d.join("HOME"), |p, _| p.join("d"));
            std::fs::create_dir_all(&deep).unwrap();
            std::fs::write(deep.join("f.txt"), b"x").unwrap();
        }),
    ];
    for (k, (what, damage)) in layouts.into_iter().enumerate() {
        let dir = scratch(&format!("folder-layout-{k}"));
        write_folder(&dir);
        damage(&dir);
        expect_folder_robust(&dir, what, false);
        let _ = std::fs::remove_dir_all(&dir);
    }
    // An empty folder, and a path that does not exist, are refused by name.
    let empty = scratch("folder-empty");
    expect_folder_robust(&empty, "an empty folder", false);
    let err = Irc5Backup::open(&empty).unwrap_err().to_string();
    assert!(err.contains("is not a controller backup"), "{err}");
    let gone = empty.join("gone");
    expect_folder_robust(&gone, "a folder that does not exist", false);
    let _ = std::fs::remove_dir_all(&empty);
}

// ---- package (verify / restore of a transfer package) --------------------------

/// A package of the seed backup's files, as `package::create` writes it.
fn write_package(dir: &Path) -> PathBuf {
    let pkg = dir.join("pkg");
    package::create(&pkg, &seed_files(), "OpenStation transfer package v1").unwrap();
    pkg
}

/// Verify the package and restore it, guarded, and judge both: a refusal
/// names where (the manifest line, the path or the file); restore agrees
/// with verify and leaves the destination complete or absent.
fn expect_package_robust(pkg: &Path, what: &str) {
    let (src, dest) = (pkg.to_path_buf(), pkg.with_file_name("restored"));
    let outcome = run_guarded(move || judge_package(&src, &dest), LIMIT);
    let why = match outcome {
        Outcome::Done(Ok(())) => return,
        Outcome::Done(Err(why)) => why,
        Outcome::Panicked(message) => format!("panicked: {message}"),
        Outcome::TimedOut => format!("took longer than {} s", LIMIT.as_secs()),
        Outcome::NotStarted(why) => why,
    };
    panic!(
        "package on {what}: {why}\nthe package is left at {}",
        pkg.display()
    );
}

fn judge_package(src: &Path, dest: &Path) -> Result<(), String> {
    let partial = dest.with_file_name("restored.partial");
    let verified = package::verify(src);
    if let Err(e) = &verified {
        check_package_message(src, &e.to_string())?;
    }
    let restored = package::restore(src, dest);
    let result = match (&verified, &restored) {
        (Ok(n), Ok(m)) if n == m => match package::verify(dest) {
            Ok(k) if k == *n => Ok(()),
            other => Err(format!("the restored copy does not verify: {other:?}")),
        },
        (Ok(n), Ok(m)) => Err(format!("verify counted {n} files, restore {m}")),
        (Err(_), Ok(_)) => Err("restore accepted a package that verify refused".to_owned()),
        (Ok(_), Err(e)) => Err(format!(
            "restore refused a package that verify accepted: {e}"
        )),
        (Err(_), Err(e)) => {
            check_package_message(src, &e.to_string())?;
            if dest.exists() || partial.exists() {
                Err("a refused restore left a destination behind".to_owned())
            } else {
                Ok(())
            }
        }
    };
    let _ = std::fs::remove_dir_all(dest);
    result
}

/// A package refusal names the manifest line, the path or entry at fault,
/// or the package (or a file in it). "entry "<name>" is not a safe file
/// name here (why)" is the wording of `safe_path::message`; a very long
/// name is shown by its start and its length.
fn check_package_message(pkg: &Path, message: &str) -> Result<(), String> {
    if message.trim().is_empty() {
        return Err("an empty error message".to_owned());
    }
    if message.contains("panicked") || message.contains("unwrap") {
        return Err(format!("a debug artefact in: {message:?}"));
    }
    if message.chars().count() > 600 {
        return Err(format!(
            "a package error of {} characters: nobody reads that",
            message.chars().count()
        ));
    }
    let says_where = message.contains("manifest line ")
        || message.starts_with("path ")
        || message.starts_with("entry \"")
        || message.contains(&pkg.display().to_string());
    if says_where {
        Ok(())
    } else {
        Err(format!(
            "a package error that does not say where: {message:?}"
        ))
    }
}

/// Write each input from `make` as the package's manifest, verify and
/// restore each time.
fn manifest_cases(name: &str, make: impl FnOnce(&[u8]) -> Vec<(Vec<u8>, String)>) {
    let dir = scratch(name);
    let pkg = write_package(&dir);
    let manifest = pkg.join(package::MANIFEST);
    let original = std::fs::read(&manifest).unwrap();
    expect_package_robust(&pkg, "the package as written");
    for (input, how) in make(&original) {
        std::fs::write(&manifest, &input).unwrap();
        expect_package_robust(&pkg, &format!("manifest {how}"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn package_never_panics_on_truncations() {
    manifest_cases("package-cut", |seed| {
        bytes::truncations(seed, TRUNCATIONS)
            .into_iter()
            .map(|cut| (cut.to_vec(), format!("cut to {} bytes", cut.len())))
            .collect()
    });
}

#[test]
fn package_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3A_8000);
    manifest_cases("package-mutated", |seed| {
        (0..MUTATIONS)
            .map(|k| {
                let (input, how) = mutated(&mut rng, Target::Backinfo, seed);
                (input, format!("mutation {k} ({how})"))
            })
            .collect()
    });
    // A mutated file in the package is refused by name, and not restored.
    let dir = scratch("package-file-mutated");
    let pkg = write_package(&dir);
    let victim = pkg.join("RAPID/TASK1/PROGMOD/Cuts.mod");
    let original = std::fs::read(&victim).unwrap();
    for k in 0..MUTATIONS / 4 {
        let (input, how) = mutated(&mut rng, Target::Cfg, &original);
        std::fs::write(&victim, &input).unwrap();
        expect_package_robust(&pkg, &format!("Cuts.mod mutation {k} ({how})"));
        if input != original {
            let err = package::verify(&pkg).unwrap_err().to_string();
            assert!(err.contains("Cuts.mod"), "{err}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn package_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3A_9000);
    manifest_cases("package-hostile", |seed| {
        let mut cases: Vec<(Vec<u8>, String)> = (0..HOSTILE)
            .map(|k| {
                let mut input = seed.to_vec();
                bytes::replace_number(&mut rng, &mut input, HOSTILE_NUMBERS, seed.len() * 2 + 64);
                (input, format!("hostile number, case {k}"))
            })
            .collect();
        let hash = "0".repeat(64);
        let line = |path: &str| format!("{hash}  {path}\n").into_bytes();
        let first = String::from_utf8_lossy(seed)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        let deep = format!("{}x", "a/".repeat(10_000));
        for (input, how) in [
            (line(&deep), "a path 10 000 folders deep"),
            (line(&"x".repeat(1 << 20)), "a 1 MiB path"),
            (line("a\0b"), "a NUL in the path"),
            (line("C:/x"), "a drive letter"),
            (line("//server/share/x"), "a network path"),
            (line(""), "an empty path"),
            (
                format!("{}  x\n", "0".repeat(63)).into_bytes(),
                "a 63-digit hash",
            ),
            (
                format!("{}é  x\n", "0".repeat(63)).into_bytes(),
                "a hash that ends in é",
            ),
            (vec![0xFF, 0xFE, 0x00, 0x41], "bytes that are not UTF-8"),
            (
                format!("{first}\n").repeat(300).into_bytes(),
                "one file listed 300 times",
            ),
        ] {
            cases.push((input, how.to_owned()));
        }
        cases
    });
}

#[test]
fn package_errors_say_where() {
    let dir = scratch("package-where");
    let pkg = write_package(&dir);
    let manifest = pkg.join(package::MANIFEST);
    let original = std::fs::read_to_string(&manifest).unwrap();
    let verify = || package::verify(&pkg).unwrap_err().to_string();
    std::fs::write(&manifest, format!("{original}not a line\n")).unwrap();
    let lines = original.lines().count();
    assert!(
        verify().starts_with(&format!("manifest line {}", lines + 1)),
        "{}",
        verify()
    );
    std::fs::write(&manifest, format!("{}  ../up.txt\n", "0".repeat(64))).unwrap();
    assert!(verify().contains("../up.txt"), "{}", verify());
    std::fs::write(&manifest, format!("{}  missing.mod\n", "0".repeat(64))).unwrap();
    assert!(verify().contains("missing.mod") && verify().contains("listed but missing"));
    std::fs::write(&manifest, format!("{}  SYSPAR/EIO.cfg\n", "0".repeat(64))).unwrap();
    assert!(verify().contains("EIO.cfg") && verify().contains("does not match"));
    std::fs::remove_file(&manifest).unwrap();
    assert!(verify().contains(package::MANIFEST), "{}", verify());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- transfer list (what a transfer package says to load) ----------------------

/// A transfer package of the seed backup's files whose list names the
/// seed's program modules.
fn write_transfer_package(dir: &Path) -> PathBuf {
    let pkg = dir.join("pkg");
    let mut files = seed_files();
    let modules: Vec<String> = files
        .iter()
        .map(|(rel, _)| rel.clone())
        .filter(|rel| rel.starts_with("RAPID/TASK1/PROGMOD/") && rel.ends_with(".mod"))
        .collect();
    assert!(!modules.is_empty(), "the seed has no program module");
    let list = package::transfer_text("T_ROB1", &modules).unwrap();
    files.push((package::TRANSFER.to_owned(), list.into_bytes()));
    package::create(&pkg, &files, "OpenStation transfer package v1").unwrap();
    pkg
}

/// Write `bytes` as the package's list and fix its manifest line, so the
/// package verifies and the list's own reader gets the bytes.
fn set_transfer(pkg: &Path, bytes: &[u8]) {
    std::fs::write(pkg.join(package::TRANSFER), bytes).unwrap();
    let manifest = pkg.join(package::MANIFEST);
    let text = std::fs::read_to_string(&manifest).unwrap();
    let tail = format!("  {}", package::TRANSFER);
    let hash = backup::sha256::hex_digest(bytes);
    let fixed: String = text
        .lines()
        .map(|l| {
            if l.ends_with(&tail) {
                format!("{hash}{tail}\n")
            } else {
                format!("{l}\n")
            }
        })
        .collect();
    std::fs::write(&manifest, fixed).unwrap();
}

/// Read the package's list, guarded, and judge the answer: a list of
/// modules that are files of the package, or a refusal that says where (a
/// line of the list, the entry at fault, or the package).
fn expect_transfer_robust(pkg: &Path, what: &str) {
    let src = pkg.to_path_buf();
    let outcome = run_guarded(move || judge_transfer(&src), LIMIT);
    let why = match outcome {
        Outcome::Done(Ok(())) => return,
        Outcome::Done(Err(why)) => why,
        Outcome::Panicked(message) => format!("panicked: {message}"),
        Outcome::TimedOut => format!("took longer than {} s", LIMIT.as_secs()),
        Outcome::NotStarted(why) => why,
    };
    panic!(
        "transfer list on {what}: {why}\nthe package is left at {}",
        pkg.display()
    );
}

fn judge_transfer(pkg: &Path) -> Result<(), String> {
    match package::transfer_list(pkg) {
        Ok(list) if list.is_empty() => Err("an empty list was accepted".to_owned()),
        Ok(list) => match list
            .iter()
            .find(|(task, rel)| task.is_empty() || !pkg.join(rel).is_file())
        {
            Some(bad) => Err(format!(
                "a listed module is not a file of the package: {bad:?}"
            )),
            None => Ok(()),
        },
        Err(e) => check_transfer_message(pkg, &e.to_string()),
    }
}

/// A refusal of a transfer list follows the package wording, and may also
/// name the line of the list ("TRANSFER.txt line N ...").
fn check_transfer_message(pkg: &Path, message: &str) -> Result<(), String> {
    match check_package_message(pkg, message) {
        Err(why)
            if why.starts_with("a package error that does not say where")
                && message.starts_with("TRANSFER.txt line ") =>
        {
            Ok(())
        }
        other => other,
    }
}

#[test]
fn transfer_list_never_panics_on_truncations_and_mutations() {
    let dir = scratch("transfer-list");
    let pkg = write_transfer_package(&dir);
    let original = std::fs::read(pkg.join(package::TRANSFER)).unwrap();
    expect_transfer_robust(&pkg, "the list as written");
    assert!(!package::transfer_list(&pkg).unwrap().is_empty());
    for cut in bytes::truncations(&original, TRUNCATIONS) {
        set_transfer(&pkg, cut);
        expect_transfer_robust(&pkg, &format!("the list cut to {} bytes", cut.len()));
    }
    let mut rng = SplitMix64::new(0x0A7A_7000);
    for k in 0..MUTATIONS {
        let (input, how) = mutated(&mut rng, Target::Backinfo, &original);
        set_transfer(&pkg, &input);
        expect_transfer_robust(&pkg, &format!("list mutation {k} ({how})"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn transfer_list_hostile_inputs_are_handled() {
    let dir = scratch("transfer-hostile");
    let pkg = write_transfer_package(&dir);
    let original = String::from_utf8(std::fs::read(pkg.join(package::TRANSFER)).unwrap()).unwrap();
    let first_module = original
        .lines()
        .find(|l| l.starts_with("module: "))
        .unwrap()
        .to_owned();
    let long_line = format!("module: {}", "x".repeat(1 << 20));
    let inputs: Vec<(String, &str)> = vec![
        (String::new(), "an empty list"),
        (
            format!("task: {}\n", "T".repeat(100_000)),
            "a 100 000 character task",
        ),
        (
            format!(
                "task: T_ROB1\n{}",
                format!("{first_module}\n").repeat(50_000)
            ),
            "one module listed 50 000 times",
        ),
        (
            format!("task: T_ROB1\n{long_line}\n"),
            "a 1 MiB module line",
        ),
        (
            format!("task: T_ROB1\nmodule: {}x.mod\n", "a/".repeat(10_000)),
            "a module 10 000 folders deep",
        ),
        ("\n".repeat(100_000), "100 000 blank lines"),
        (
            "task: T_ROB1\nmodule: RAPID/TASK1/PROGMOD/a\0b.mod\n".to_owned(),
            "a NUL in a module",
        ),
        (
            "task: T_ROB1\nmodule: C:/x.mod\n".to_owned(),
            "a drive letter",
        ),
        (
            "task: T_ROB1\nmodule: ../x.mod\n".to_owned(),
            "a parent folder",
        ),
        (
            format!("{original}task: T_ROB2\n"),
            "a second task at the end",
        ),
    ];
    for (input, what) in &inputs {
        set_transfer(&pkg, input.as_bytes());
        expect_transfer_robust(&pkg, what);
        // None of these is a list to load.
        assert!(package::transfer_list(&pkg).is_err(), "{what}");
    }
    // A long line is shown by its start and its length.
    set_transfer(&pkg, format!("task: T_ROB1\n{long_line}\n").as_bytes());
    let err = package::transfer_list(&pkg).unwrap_err().to_string();
    assert!(
        err.chars().count() < 600,
        "{} characters",
        err.chars().count()
    );
    assert!(
        err.contains(&format!("({} bytes long)", long_line.len() - 8)),
        "{err}"
    );
    // The list changed without its manifest line: refused as tampered, by
    // name, before it is read.
    set_transfer(&pkg, original.as_bytes());
    std::fs::write(pkg.join(package::TRANSFER), format!("{original}\n")).unwrap();
    let err = package::transfer_list(&pkg).unwrap_err().to_string();
    assert!(
        err.contains(package::TRANSFER) && err.contains("does not match"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- osbackup (station backup) and the strict tar reader under it ---------------

#[test]
fn osbackup_never_panics_on_truncations() {
    truncations(Target::Osbackup);
}

#[test]
fn osbackup_never_panics_on_mutations() {
    mutations(Target::Osbackup);
}

#[test]
fn osbackup_hostile_counts_are_handled() {
    hostile_numbers(Target::Osbackup);
    hostile_header_fields(Target::Osbackup);
    // A 64 MiB zero buffer is not a station backup, said at once.
    let zeros = vec![0_u8; 64 << 20];
    expect_robust(Target::Osbackup, "64 MiB of zeros", &zeros);
    assert!(matches!(
        osbackup::open(zeros, &Limits::DEFAULT),
        Err(BackupError::NotABackup { offset: 0, .. })
    ));
    // A header that claims an 8 GiB file, in the canonical form with a
    // correct checksum: cut short, never allocated.
    let mut huge = Target::Osbackup.seeds()[0].1.clone();
    let second = header_offsets(&huge)[1];
    set_header_field(&mut huge, second, 124..136, b"77777777777\0");
    let err = osbackup::open(huge, &Limits::DEFAULT).unwrap_err();
    assert_eq!(
        err,
        BackupError::Truncated {
            entry: 1,
            offset: second
        }
    );
}

/// Every refusal of `parse_strict` names the format, the entry and the byte
/// offset; a long name is shown by its start and its length.
#[test]
fn tar_strict_errors_say_where() {
    let seed = Target::Osbackup.seeds()[0].1.clone();
    let strict = |bytes: Vec<u8>| TarArchive::parse_strict(bytes, &Limits::DEFAULT, None);
    assert!(strict(seed.clone()).is_ok());
    let mut rng = SplitMix64::new(0x0A3A_B000);
    let mut inputs: Vec<Vec<u8>> = bytes::truncations(&seed, TRUNCATIONS)
        .into_iter()
        .map(<[u8]>::to_vec)
        .collect();
    inputs.extend((0..MUTATIONS).map(|_| mutated(&mut rng, Target::Osbackup, &seed).0));
    for _ in 0..HOSTILE {
        let mut input = seed.clone();
        bytes::replace_number(&mut rng, &mut input, HOSTILE_NUMBERS, seed.len() * 2 + 64);
        inputs.push(input);
    }
    let mut refused = 0;
    for input in inputs {
        let len = input.len();
        let outcome = run_guarded(move || strict(input).err().map(|e| e.to_string()), LIMIT);
        match outcome {
            Outcome::Done(Some(message)) => {
                refused += 1;
                check_strict_message(&message).unwrap_or_else(|why| panic!("{len} bytes: {why}"));
            }
            Outcome::Done(None) => {}
            other => panic!("parse_strict on {len} bytes: {other:?}"),
        }
    }
    assert!(refused > 0, "no input was refused: the test checks nothing");
    // A refused name of 193 characters is shown by its start and length.
    let long = format!("{}/./{}", "n".repeat(100), "m".repeat(90));
    let archive = backup::tar::build(&[
        (osbackup::HEADER_FILE, Some(&b"x"[..])),
        (long.as_str(), Some(&b"y"[..])),
    ])
    .unwrap();
    let err = strict(archive.clone()).unwrap_err();
    assert!(matches!(err, StrictError::Name { entry: 1, .. }), "{err:?}");
    let message = err.to_string();
    check_strict_message(&message).unwrap();
    assert!(
        message.contains(&format!("{:?}... (", "n".repeat(96))) && message.contains("bytes long)"),
        "{message}"
    );
    // The same archive through the station backup reader: the same rule.
    let message = osbackup::open(archive, &Limits::DEFAULT)
        .unwrap_err()
        .to_string();
    check_message(Target::Osbackup, &message).unwrap();
    assert!(message.contains("bytes long)"), "{message}");
}

#[test]
fn osbackup_errors_say_where() {
    let seed = Target::Osbackup.seeds()[0].1.clone();
    // One flipped byte in each 97th position, every refusal checked.
    for at in (0..seed.len()).step_by(97) {
        let mut input = seed.clone();
        input[at] ^= 0x01;
        match osbackup::open(input, &Limits::DEFAULT) {
            Ok(_) => panic!("byte {at} flipped was accepted"),
            Err(e) => check_message(Target::Osbackup, &e.to_string())
                .unwrap_or_else(|why| panic!("byte {at}: {why}")),
        }
    }
    // Every cut is refused with a message that says where.
    for cut in bytes::truncations(&seed, TRUNCATIONS) {
        if cut.len() == seed.len() {
            continue;
        }
        Target::Osbackup
            .run(cut)
            .unwrap_or_else(|why| panic!("{} bytes: {why}", cut.len()));
        assert!(osbackup::open(cut.to_vec(), &Limits::DEFAULT).is_err());
    }
    // A controller backup is not a station backup, said in those words.
    let message = osbackup::open(malformed_inputs::backup_tar(false), &Limits::DEFAULT)
        .unwrap_err()
        .to_string();
    assert!(
        message.starts_with("this file is not an OpenStation station backup"),
        "{message}"
    );
}

// ---- The harness itself ----------------------------------------------------------

#[test]
fn every_seed_is_read() {
    for target in Target::ALL {
        for (name, seed) in target.seeds() {
            assert_eq!(
                guarded(target, &seed),
                Ok(()),
                "{} seed {name}",
                target.name()
            );
        }
    }
    // The tar seeds are real backups: both open with their two tasks.
    for (name, seed) in Target::Irc5.seeds() {
        let backup = Irc5Backup::from_tar_bytes(seed, Path::new("fuzz.tar")).unwrap();
        assert_eq!(backup.tasks().len(), 2, "{name}");
        assert_eq!(
            backup.info().system_id.as_deref(),
            Some("9999-000001"),
            "{name}"
        );
    }
    let file = CfgFile::parse(&malformed_inputs::cfg_text());
    assert!(file.unreadable.is_empty(), "{:?}", file.unreadable);
    assert_eq!(file.instances("EIO_SIGNAL").count(), 3);
}

#[test]
fn the_oracle_can_fail() {
    assert!(check_message(Target::Tar, "").is_err());
    assert!(
        check_message(Target::Tar, "entry 1 is broken").is_err(),
        "no format named"
    );
    assert!(
        check_message(Target::Tar, "the tar is broken").is_err(),
        "no entry named"
    );
    assert!(check_message(Target::Tar, "tar entry 1: Some(x)").is_err());
    assert!(check_message(Target::Tar, "tar entry 1 is broken").is_ok());
    assert!(check_message(Target::Irc5, "fuzz.tar is not a controller backup").is_ok());
    // The station backup's refusals name it and a byte offset, briefly.
    assert!(check_message(Target::Osbackup, "the station backup is bad").is_err());
    assert!(check_message(Target::Osbackup, "tar entry 1 at byte 3 is bad").is_err());
    let long = format!(
        "the station backup is damaged at byte 0: {}",
        "x".repeat(400)
    );
    assert!(check_message(Target::Osbackup, &long).is_err());
    assert!(check_message(Target::Osbackup, "the station backup is damaged at byte 7").is_ok());
    assert!(check_strict_message("tar entry 2 is bad").is_err());
    assert!(check_strict_message("the archive is bad at byte 4").is_err());
    assert!(check_strict_message(&format!("tar entry 1 at byte 0: {}", "y".repeat(400))).is_err());
    assert!(check_strict_message("tar entry 1's header at byte 0 does not match").is_ok());
    // Folder and package refusals must name the path, the line or the file.
    let dir = Path::new("some/backup");
    assert!(check_folder_message(dir, "something went wrong").is_err());
    assert!(check_folder_message(dir, "some/backup: Some(x)").is_err());
    assert!(check_folder_message(dir, "some/backup is not a controller backup").is_ok());
    assert!(check_package_message(dir, "").is_err());
    assert!(check_package_message(dir, "the manifest is bad").is_err());
    assert!(check_package_message(dir, "manifest line 3 is not '<sha256 hex>  <path>'").is_ok());
    let panicked = match run_guarded(|| -> u8 { panic!("planted") }, LIMIT) {
        Outcome::Panicked(m) => m,
        other => panic!("expected a panic, got {other:?}"),
    };
    assert_eq!(panicked, "planted");
    for t in Target::ALL {
        assert_eq!(Target::from_name(t.name()), Some(t));
        assert_eq!(Target::from_tag(t.tag()), Some(t));
        assert_eq!(
            Target::from_file_name(&format!("crash-x.{}", t.extension())),
            Some(t)
        );
    }
}

/// `tests/corpus/malformed/<target>/*`: inputs that once broke a reader,
/// each kept with a note of what it broke. Each must now be handled.
#[test]
fn corpus_inputs_stay_fixed() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/malformed");
    let mut replayed = 0;
    for target in Target::ALL {
        let Ok(listing) = std::fs::read_dir(root.join(target.name())) else {
            continue;
        };
        let mut files: Vec<PathBuf> = listing.filter_map(|e| e.ok().map(|e| e.path())).collect();
        files.sort();
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.ends_with(".txt") {
                continue; // the note beside an input
            }
            expect_robust(
                target,
                &format!("corpus file {name}"),
                &std::fs::read(&path).unwrap(),
            );
            replayed += 1;
        }
    }
    assert_eq!(replayed, CORPUS_FILES, "corpus files replayed");
}

/// How many inputs `tests/corpus/malformed/` holds.
const CORPUS_FILES: usize = 0;
