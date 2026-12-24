//! Malformed-input tests for the app's readers (REL-a3b): the `.ostation`
//! station file, the JSON reader under it, the settings file, the recent
//! files list, the process library, saved chats, typed commands and
//! scripts, the assistant's settings (`ai.json`) and its rate-limits file,
//! and a controller backup folder opened as a cell.
//!
//! Every reader is run on the empty input, on truncations of valid seeds, on
//! seeded byte and line mutations, on hostile numbers and on hand-made
//! hostile inputs (10 000 nested brackets, a megabyte line). The oracle: no
//! panic, done within 2 s in a debug build (fuzzkit's guard); a refusal is a
//! short sentence that says where (fuzzkit's oracle plus each reader's own
//! words: a byte offset, a member of the station file, a line of a script);
//! what a reader accepts it writes back and reads again the same; a lenient
//! reader keeps a known-good part as it was when the mutation did not touch
//! it.
//!
//! No test touches the user's settings, recent files, chats, usage ledger
//! or key store (decision D16): every reader is fed bytes, or files in the
//! test's own temporary folder.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ai_core::secrets::MemoryStore;
use ai_core::usage::{Budget, Ledger};
use ai_core::{Limit, RateLimits};
use fuzzkit::bytes::{self, HOSTILE_NUMBERS};
use fuzzkit::guard::{Outcome, run_guarded};
use fuzzkit::oracle::check_quoting_sentence;
use fuzzkit::rng::SplitMix64;
use openstation_app::api::{self, Call};
use openstation_app::archive::{self, ArchiveError};
use openstation_app::assistant::{self, AiSettings, Chat};
use openstation_app::imported::{self, ImportedCell};
use openstation_app::jsonio;
use openstation_app::process::{self, ProcessLibrary};
use openstation_app::recent::{self, RecentFiles};
use openstation_app::settings::{PermissionMode, Settings};
use openstation_app::state::AppState;
use serde_json::{Value, json};

/// The time one input may take in a debug build.
const LIMIT: Duration = Duration::from_secs(2);
/// Truncations per seed.
const TRUNCATIONS: usize = 16;
/// Mutated inputs per seed.
const MUTATIONS: usize = 32;
/// Inputs with hostile numbers per seed.
const HOSTILE: usize = 32;

// ---- The harness -------------------------------------------------------------------

/// Run `judge` under the guard; on a panic, a time-out or a broken rule,
/// save the input under the test's temporary folder and fail naming both.
fn expect_robust<F>(target: &str, what: &str, input: &[u8], judge: F)
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    let why = match run_guarded(judge, LIMIT) {
        Outcome::Done(Ok(())) => return,
        Outcome::Done(Err(why)) => why,
        Outcome::Panicked(message) => format!("panicked: {message}"),
        Outcome::TimedOut => format!("took longer than {} s", LIMIT.as_secs()),
        Outcome::NotStarted(why) => why,
    };
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("malformed")
        .join(target);
    let saved = fuzzkit::crash::save_as(&folder, &why, input, what, "bin")
        .map_or_else(|e| format!("(not saved: {e})"), |p| p.display().to_string());
    panic!(
        "{target} on {what} ({} bytes): {why}\ninput saved at {saved}",
        input.len()
    );
}

/// The seed and its truncations.
fn truncation_cases(name: &str, seed: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut cases = vec![(format!("seed {name}"), seed.to_vec())];
    cases.extend(
        bytes::truncations(seed, TRUNCATIONS)
            .into_iter()
            .map(|cut| {
                (
                    format!("seed {name} cut to {} bytes", cut.len()),
                    cut.to_vec(),
                )
            }),
    );
    cases
}

fn mutated(rng: &mut SplitMix64, seed: &[u8], dict: &[&str]) -> (Vec<u8>, String) {
    let mut input = seed.to_vec();
    let max_len = seed.len() * 2 + 64;
    let mut applied = Vec::new();
    for _ in 0..1 + rng.index(4) {
        if let Some(m) = bytes::mutate(rng, &mut input, dict, max_len) {
            applied.push(m.name());
        }
    }
    (input, applied.join(", "))
}

fn mutation_cases(
    rng: &mut SplitMix64,
    name: &str,
    seed: &[u8],
    dict: &[&str],
) -> Vec<(String, Vec<u8>)> {
    (0..MUTATIONS)
        .map(|k| {
            let (input, how) = mutated(rng, seed, dict);
            (format!("seed {name} mutation {k} ({how})"), input)
        })
        .collect()
}

fn hostile_cases(rng: &mut SplitMix64, name: &str, seed: &[u8]) -> Vec<(String, Vec<u8>)> {
    (0..HOSTILE)
        .map(|k| {
            let mut input = seed.to_vec();
            let swaps = 1 + rng.index(3);
            for _ in 0..swaps {
                bytes::replace_number(rng, &mut input, HOSTILE_NUMBERS, seed.len() * 2 + 64);
            }
            (
                format!("seed {name} with {swaps} hostile numbers, case {k}"),
                input,
            )
        })
        .collect()
}

/// Hand-made inputs every text reader gets: deep nesting, a megabyte
/// without a line end, many short lines, bytes that are not UTF-8.
fn hostile_texts() -> Vec<(String, Vec<u8>)> {
    vec![
        (
            "10 000 nested brackets".to_owned(),
            bytes::deep_nesting("[", "", "]", 10_000).into_bytes(),
        ),
        (
            "10 000 nested objects".to_owned(),
            bytes::deep_nesting("{\"a\":", "1", "}", 10_000).into_bytes(),
        ),
        ("a megabyte line".to_owned(), vec![b'x'; 1 << 20]),
        (
            "100 000 lines".to_owned(),
            "a = 1\n".repeat(100_000).into_bytes(),
        ),
        (
            "bytes that are not UTF-8".to_owned(),
            [0xFF, 0xFE, b'\n', 0xC3, b'=', b'\n'].repeat(1000),
        ),
    ]
}

/// A folder of its own under the test's temporary folder, empty.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("malformed-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Lossy text, as a reader of a file with damaged bytes would see it.
fn text_of(input: &[u8]) -> String {
    String::from_utf8_lossy(input).into_owned()
}

// ---- ostation -------------------------------------------------------------------------

/// The demo station as File > Save writes it.
fn station_text() -> String {
    archive::save_text(&AppState::demo()).unwrap()
}

/// Where a refusal of a station file points: a member of the file (its
/// path, as `objects[2].pose.q`), or a fact about the whole file.
const STATION_WHERE: &[&str] = &[
    "meshes[",
    "objects[",
    "targets[",
    "robot.",
    "robot ",
    "program.",
    "rapid.",
    "global_mode",
    "not an OpenStation station file",
    "station format version",
];

/// A station file refusal: a sentence; a JSON error names the byte, a
/// station error the member at fault (or the whole file's format).
fn check_station_error(e: &ArchiveError) -> Result<(), String> {
    let message = e.to_string();
    check_quoting_sentence(&message)?;
    match e {
        ArchiveError::Json(_) if message.contains("JSON") && message.contains("at byte ") => Ok(()),
        ArchiveError::Json(_) => Err(format!("a JSON error that does not say where: {message:?}")),
        ArchiveError::Schema(_) if STATION_WHERE.iter().any(|w| message.contains(w)) => Ok(()),
        ArchiveError::Schema(_) => Err(format!(
            "a station file error that names no member of the file: {message:?}"
        )),
        ArchiveError::Io { .. } => Err(format!("an I/O error reading text: {message:?}")),
    }
}

/// A station is read, or refused with a sentence that says where. A station
/// read is saved, read and saved again to the same text.
fn station_judge(input: &[u8]) -> Result<(), String> {
    match archive::load_text(&text_of(input)) {
        Ok(state) => {
            let Ok(saved) = archive::save_text(&state) else {
                return Ok(());
            };
            let again = archive::load_text(&saved)
                .map_err(|e| format!("a station saved from a read one is refused: {e}"))?;
            let resaved = archive::save_text(&again)
                .map_err(|e| format!("a station read back cannot be saved: {e}"))?;
            if resaved != saved {
                return Err("save, read and save again changed the station file".to_owned());
            }
            Ok(())
        }
        Err(e) => check_station_error(&e),
    }
}

fn station_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("ostation", &what, &input, move || station_judge(&owned));
    }
}

const STATION_TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"",
    "null",
    "true",
    "false",
    "-1",
    "0",
    "1e308",
    "-0",
    "\"id\"",
    "\"mesh\"",
    "\"parent\"",
    "\"pose\"",
    "\"t\"",
    "\"q\"",
    "\"kind\"",
    "\"target\"",
    "\"via\"",
    "\"movec\"",
    "\"version\"",
    "\"joints\"",
    "\"triangles\"",
    "\"positions\"",
    "\"display\"",
    "\"mode\"",
    "\"calls\"",
    "\"at\"",
    "\\u0000",
    "\\ud800",
];

#[test]
fn ostation_never_panics_on_truncations() {
    station_cases(truncation_cases("demo", station_text().as_bytes()));
}

#[test]
fn ostation_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_A000);
    station_cases(mutation_cases(
        &mut rng,
        "demo",
        station_text().as_bytes(),
        STATION_TOKENS,
    ));
}

#[test]
fn ostation_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_A100);
    station_cases(hostile_cases(&mut rng, "demo", station_text().as_bytes()));
    station_cases(hostile_texts());
    // Long and odd values of the members a refusal names.
    let seed = station_text();
    let long = "F".repeat(10_000);
    let cases = [
        (
            "a 10 000 character format",
            seed.replacen("\"ostation\"", &format!("\"{long}\""), 1),
        ),
        (
            "a format with control characters",
            seed.replacen("\"ostation\"", "\"\\u0001\\u001b[31m\"", 1),
        ),
        (
            "a 10 000 character robot model",
            seed.replacen("\"IRB4600-40/2.55\"", &format!("\"{long}\""), 1),
        ),
        (
            "a 10 000 character move kind",
            seed.replacen("\"movel\"", &format!("\"{long}\""), 1),
        ),
        (
            "version NaN as text",
            seed.replacen("\"version\":", "\"version\":\"NaN\",\"v\":", 1),
        ),
    ];
    station_cases(
        cases
            .into_iter()
            .map(|(what, text)| (what.to_owned(), text.into_bytes()))
            .collect(),
    );
}

/// The refusal of a station text (the test fails when it is read).
fn station_refusal(text: &str) -> String {
    match archive::load_text(text) {
        Ok(_) => panic!("the station was read"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn ostation_errors_say_where() {
    let seed = station_text();
    // A long format is shown by its start and its length.
    let long = "F".repeat(10_000);
    let err = station_refusal(&seed.replacen("\"ostation\"", &format!("\"{long}\""), 1));
    check_quoting_sentence(&err).unwrap();
    assert!(err.contains("not an OpenStation station file"), "{err}");
    assert!(err.contains("(10000 bytes long)"), "{err}");
    // A damaged value names its byte.
    let at = seed.find("\"version\":").unwrap() + 10;
    let mut broken = seed.clone();
    broken.replace_range(at..at + 1, "x");
    let err = station_refusal(&broken);
    assert!(err.contains(&format!("at byte {at}")), "{err}");
    // A number of 10 000 digits is shown by its start.
    let err = station_refusal(&format!("{{\"version\": {}}}", "9".repeat(10_000)));
    check_quoting_sentence(&err).unwrap();
    assert!(err.contains("bytes long"), "{err}");
    // A move kind this build does not know names the row.
    let err = station_refusal(&seed.replacen("\"movel\"", "\"moveq\"", 1));
    assert!(
        err.contains("program.paths[0].rows[") && err.contains("\"moveq\""),
        "{err}"
    );
    // A file that is not UTF-8 is refused by name.
    let dir = scratch("ostation-file");
    let path = dir.join("bad.ostation");
    std::fs::write(&path, [b'{', 0xFF, b'}']).unwrap();
    let err = match archive::load_file(&path) {
        Ok(_) => panic!("a file that is not UTF-8 was read"),
        Err(e) => e.to_string(),
    };
    check_quoting_sentence(&err).unwrap();
    assert!(err.contains("bad.ostation"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `load_file` reads what `load_text` reads; a cut file is refused by name
/// or read, as the text is.
#[test]
fn ostation_file_never_panics_on_truncations() {
    let seed = station_text();
    let dir = scratch("ostation-file-cut");
    for (k, cut) in bytes::truncations(seed.as_bytes(), 8)
        .into_iter()
        .enumerate()
    {
        let path = dir.join(format!("cut-{k}.ostation"));
        std::fs::write(&path, cut).unwrap();
        let owned = path.clone();
        expect_robust(
            "ostation-file",
            &format!("cut to {} bytes", cut.len()),
            cut,
            move || match archive::load_file(&owned) {
                Ok(_) => Ok(()),
                Err(e) => check_station_error(&e),
            },
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- json --------------------------------------------------------------------------

/// JSON is read and written back the same, or refused at a byte inside the
/// input.
fn json_judge(input: &[u8]) -> Result<(), String> {
    let text = text_of(input);
    match jsonio::parse(&text) {
        Ok(v) => {
            let written =
                jsonio::write(&v).map_err(|e| format!("cannot write what was read: {e}"))?;
            match jsonio::parse(&written) {
                Ok(back) if back == v => Ok(()),
                other => Err(format!("written JSON reads back as {other:?}")),
            }
        }
        Err(e) => {
            check_quoting_sentence(&e.to_string())?;
            if e.offset > text.len() {
                return Err(format!("an error at byte {} of {}", e.offset, text.len()));
            }
            if !e
                .to_string()
                .starts_with(&format!("at byte {}: ", e.offset))
            {
                return Err(format!("a JSON error that does not say where: {e}"));
            }
            Ok(())
        }
    }
}

fn json_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("json", &what, &input, move || json_judge(&owned));
    }
}

fn json_seeds() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("station", station_text().into_bytes()),
        (
            "processes",
            process::templates_to_json(&ProcessLibrary::in_memory().templates)
                .unwrap()
                .into_bytes(),
        ),
        (
            "escapes",
            br#"{"s":"a\"b\\c\/d\b\f\n\r\t\u00e9\ud83d\ude00","n":[-0.5,1e-300,6.02e23,0],"b":[true,false,null]}"#.to_vec(),
        ),
    ]
}

#[test]
fn json_never_panics_on_truncations() {
    for (name, seed) in json_seeds() {
        json_cases(truncation_cases(name, &seed));
    }
}

#[test]
fn json_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_B000);
    for (name, seed) in json_seeds() {
        json_cases(mutation_cases(&mut rng, name, &seed, STATION_TOKENS));
    }
}

#[test]
fn json_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_B100);
    for (name, seed) in json_seeds() {
        json_cases(hostile_cases(&mut rng, name, &seed));
    }
    json_cases(hostile_texts());
    json_cases(vec![
        (
            "a number of 10 000 digits".to_owned(),
            "9".repeat(10_000).into_bytes(),
        ),
        ("a control character".to_owned(), b"[\x01]".to_vec()),
        ("a lone continuation byte".to_owned(), b"[\x80]".to_vec()),
        (
            "a string of a million escapes".to_owned(),
            format!("\"{}\"", "\\n".repeat(500_000)).into_bytes(),
        ),
        (
            "128 levels".to_owned(),
            bytes::deep_nesting("[", "", "]", 128).into_bytes(),
        ),
        (
            "129 levels".to_owned(),
            bytes::deep_nesting("[", "", "]", 129).into_bytes(),
        ),
    ]);
}

#[test]
fn json_errors_say_where() {
    let err = jsonio::parse("[1, 2,\n x]").unwrap_err();
    assert_eq!(err.to_string(), "at byte 8: unexpected character 'x'");
    // A control character is named, not copied.
    let err = jsonio::parse("[\u{1}]").unwrap_err().to_string();
    check_quoting_sentence(&err).unwrap();
    assert!(err.contains("U+0001"), "{err}");
    // A number of 10 000 digits is shown by its start and its length.
    let err = jsonio::parse(&"9".repeat(10_000)).unwrap_err().to_string();
    check_quoting_sentence(&err).unwrap();
    assert!(
        err.starts_with("at byte ") && err.contains("(10000 bytes long)"),
        "{err}"
    );
}

// ---- settings ----------------------------------------------------------------------

/// The settings file as the program writes it, with a few values not at
/// their defaults.
fn settings_text() -> String {
    let base = Settings::in_memory().to_text();
    base.replace("theme = dark", "theme = light")
        .replace("api_port = 47815", "api_port = 50123")
        + "key.view.fit = F\n"
}

/// Lenient: any text gives settings, which are written and read back the
/// same.
fn settings_judge(input: &[u8]) -> Result<(), String> {
    let s = Settings::parse(&text_of(input));
    let back = Settings::parse(&s.to_text());
    if back != s {
        return Err("the settings written back read differently".to_owned());
    }
    Ok(())
}

fn settings_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("settings", &what, &input, move || settings_judge(&owned));
    }
}

const SETTINGS_TOKENS: &[&str] = &[
    "=", "#", " ", "\n", "\r\n", "key.", "theme", "scale", "on", "off", "\u{feff}",
];

#[test]
fn settings_never_panics_on_truncations() {
    settings_cases(truncation_cases("settings", settings_text().as_bytes()));
}

#[test]
fn settings_never_panics_on_mutations() {
    let seed = settings_text();
    let mut rng = SplitMix64::new(0x0A3B_C000);
    settings_cases(mutation_cases(
        &mut rng,
        "settings",
        seed.as_bytes(),
        SETTINGS_TOKENS,
    ));
    // The theme (the second line) stays as it was when only the lines after
    // it change.
    let cut = seed.match_indices('\n').nth(1).unwrap().0 + 1;
    let (prefix, tail) = seed.split_at(cut);
    assert!(prefix.ends_with("theme = light\n"), "{prefix}");
    let light = Settings::parse(prefix).theme();
    assert_ne!(light, Settings::in_memory().theme());
    for k in 0..MUTATIONS {
        let (mutated_tail, how) = mutated(&mut rng, tail.as_bytes(), SETTINGS_TOKENS);
        let text = format!("{prefix}{}", text_of(&mutated_tail));
        // A later `theme` line wins, as in the file's own rule; the
        // mutation may make one only by copying the line itself.
        if !text_of(&mutated_tail).contains("theme") {
            assert_eq!(
                Settings::parse(&text).theme(),
                light,
                "tail mutation {k} ({how})"
            );
        }
    }
}

#[test]
fn settings_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_C100);
    settings_cases(hostile_cases(
        &mut rng,
        "settings",
        settings_text().as_bytes(),
    ));
    settings_cases(hostile_texts());
    settings_cases(vec![
        ("NaN scale".to_owned(), b"scale = NaN\n".to_vec()),
        (
            "an infinite fade".to_owned(),
            b"trace_fade_s = inf\n".to_vec(),
        ),
        (
            "a port too large".to_owned(),
            b"api_port = 65536\n".to_vec(),
        ),
        (
            "100 000 shortcut lines".to_owned(),
            (0..100_000)
                .map(|i| format!("key.a{i} = F{i}\n"))
                .collect::<String>()
                .into_bytes(),
        ),
    ]);
    // Out-of-range numbers fall back or are clamped, never kept as given.
    let s = Settings::parse("scale = NaN\napi_port = 80\n");
    assert!(s.scale().is_finite());
    assert_eq!(s.api_port(), Settings::in_memory().api_port());
}

// ---- recent ----------------------------------------------------------------------------

/// Three absolute paths, one per line, as the list writes them (absolute on
/// the system the test runs on).
fn recent_text(dir: &Path) -> String {
    ["first.ostation", "second.tar", "third"]
        .iter()
        .map(|n| format!("{}\n", dir.join(n).display()))
        .collect()
}

/// The list read from a file holding `input`: at most `MAX` paths, each
/// absolute, none twice.
fn recent_judge(path: &Path, input: &[u8]) -> Result<(), String> {
    std::fs::write(path, input).map_err(|e| format!("cannot write the test file: {e}"))?;
    let list = RecentFiles::load(path.to_path_buf());
    let paths = list.paths();
    if paths.len() > recent::MAX {
        return Err(format!("{} paths listed", paths.len()));
    }
    if let Some(p) = paths.iter().find(|p| !p.is_absolute()) {
        return Err(format!("a relative path listed: {}", p.display()));
    }
    for (i, p) in paths.iter().enumerate() {
        if paths[..i].contains(p) {
            return Err(format!("{} listed twice", p.display()));
        }
    }
    Ok(())
}

fn recent_cases(name: &str, cases: Vec<(String, Vec<u8>)>) {
    let dir = scratch(&format!("recent-{name}"));
    for (k, (what, input)) in cases.into_iter().enumerate() {
        let path = dir.join(format!("recent-{k}.txt"));
        let owned = input.clone();
        expect_robust("recent", &what, &input, move || recent_judge(&path, &owned));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const RECENT_TOKENS: &[&str] = &["\n", "\r\n", "/", "\\", "C:\\", "..", " ", "\0", "\u{feff}"];

#[test]
fn recent_never_panics_on_truncations() {
    let home = scratch("recent-cut-home");
    let seed = recent_text(&home);
    recent_cases("cut", truncation_cases("recent", seed.as_bytes()));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn recent_never_panics_on_mutations() {
    let home = scratch("recent-home");
    let seed = recent_text(&home);
    let mut rng = SplitMix64::new(0x0A3B_D000);
    recent_cases(
        "mutated",
        mutation_cases(&mut rng, "recent", seed.as_bytes(), RECENT_TOKENS),
    );
    // The first path stays first when only the lines after it change.
    let (first, tail) = seed.split_at(seed.find('\n').unwrap() + 1);
    let dir = scratch("recent-known-good");
    let path = dir.join("recent.txt");
    for k in 0..MUTATIONS {
        let (mutated_tail, how) = mutated(&mut rng, tail.as_bytes(), RECENT_TOKENS);
        let mut input = first.as_bytes().to_vec();
        input.extend_from_slice(&mutated_tail);
        std::fs::write(&path, &input).unwrap();
        let list = RecentFiles::load(path.clone());
        assert_eq!(
            list.paths().first(),
            Some(&home.join("first.ostation")),
            "tail mutation {k} ({how})"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}

/// Regression (found by `recent_never_panics_on_mutations`):
/// one byte that is not UTF-8 emptied the whole list. Now only its line is
/// left out.
#[test]
fn recent_a_bad_byte_spoils_only_its_line() {
    let home = scratch("recent-bad-byte-home");
    let mut text = recent_text(&home).into_bytes();
    let second = text.iter().position(|&b| b == b'\n').unwrap() + 2;
    text.insert(second, 0xFF);
    let dir = scratch("recent-bad-byte");
    let path = dir.join("recent.txt");
    std::fs::write(&path, &text).unwrap();
    let list = RecentFiles::load(path);
    assert_eq!(
        list.paths(),
        [home.join("first.ostation"), home.join("third")]
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn recent_hostile_counts_are_handled() {
    let home = scratch("recent-hostile-home");
    let mut rng = SplitMix64::new(0x0A3B_D100);
    recent_cases(
        "hostile",
        hostile_cases(&mut rng, "recent", recent_text(&home).as_bytes()),
    );
    recent_cases("texts", hostile_texts());
    let many: String = (0..100_000)
        .map(|i| format!("{}\n", home.join(format!("f{i}")).display()))
        .collect();
    recent_cases(
        "many",
        vec![
            ("100 000 paths".to_owned(), many.into_bytes()),
            (
                "one path 100 000 times".to_owned(),
                format!("{}\n", home.join("x").display())
                    .repeat(100_000)
                    .into_bytes(),
            ),
        ],
    );
    let _ = std::fs::remove_dir_all(&home);
}

// ---- processes ---------------------------------------------------------------------

fn processes_text() -> String {
    process::templates_to_json(&ProcessLibrary::in_memory().templates).unwrap()
}

/// The library read from a file holding `input`: never empty (the examples
/// stand in for a file that cannot be read); text that reads as templates
/// is written and read back the same; a refusal names its byte.
fn processes_judge(path: &Path, input: &[u8]) -> Result<(), String> {
    std::fs::write(path, input).map_err(|e| format!("cannot write the test file: {e}"))?;
    if ProcessLibrary::load(path.to_path_buf())
        .templates
        .is_empty()
    {
        return Err("the library loaded empty".to_owned());
    }
    match process::templates_from_json(&text_of(input)) {
        Ok(templates) => {
            let written = process::templates_to_json(&templates)?;
            match process::templates_from_json(&written) {
                Ok(back) if back == templates => Ok(()),
                _ => Err("templates written back read differently".to_owned()),
            }
        }
        Err(e) => {
            check_quoting_sentence(&e)?;
            if e.starts_with("at byte ") {
                Ok(())
            } else {
                Err(format!(
                    "a process library error that does not say where: {e:?}"
                ))
            }
        }
    }
}

fn processes_cases(name: &str, cases: Vec<(String, Vec<u8>)>) {
    let dir = scratch(&format!("processes-{name}"));
    for (k, (what, input)) in cases.into_iter().enumerate() {
        let path = dir.join(format!("processes-{k}.json"));
        let owned = input.clone();
        expect_robust("processes", &what, &input, move || {
            processes_judge(&path, &owned)
        });
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const PROCESS_TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"",
    "null",
    "-1",
    "1e308",
    "\"name\"",
    "\"templates\"",
    "\"cut_table\"",
    "\"up_to_mm\"",
    "\"speed_mm_s\"",
    "\"lead_in\"",
    "\"size\"",
    "\"hook\"",
];

#[test]
fn processes_never_panics_on_truncations() {
    let seed = processes_text();
    processes_cases("cut", truncation_cases("library", seed.as_bytes()));
}

#[test]
fn processes_never_panics_on_mutations() {
    let seed = processes_text();
    let mut rng = SplitMix64::new(0x0A3B_E000);
    processes_cases(
        "mutated",
        mutation_cases(&mut rng, "library", seed.as_bytes(), PROCESS_TOKENS),
    );
}

#[test]
fn processes_errors_say_where() {
    // The library as it is written, with the ':' after "templates" turned
    // into '=': the refusal names that byte.
    let seed = processes_text();
    let key = seed.find("\"templates\"").unwrap() + "\"templates\"".len();
    let colon = key + seed[key..].find(':').unwrap();
    let mut damaged = seed.clone();
    damaged.replace_range(colon..=colon, "=");
    let err = process::templates_from_json(&damaged).unwrap_err();
    check_quoting_sentence(&err).unwrap();
    assert!(err.starts_with(&format!("at byte {colon}: ")), "{err}");
    // An escape byte where a template should be: named by its byte, not
    // copied into the message.
    let err = process::templates_from_json("{\"templates\": [\u{1b}]}").unwrap_err();
    check_quoting_sentence(&err).unwrap();
    assert!(err.starts_with("at byte 15: "), "{err}");
}

#[test]
fn processes_hostile_counts_are_handled() {
    let seed = processes_text();
    let mut rng = SplitMix64::new(0x0A3B_E100);
    processes_cases(
        "hostile",
        hostile_cases(&mut rng, "library", seed.as_bytes()),
    );
    processes_cases("texts", hostile_texts());
    // A template whose numbers are at the edges: its cut speeds are still
    // looked up and named without a panic.
    let doc = json!({"templates": [{"name": "edge", "lead_in": {"kind": "arc", "size": 1e308},
        "cut_table": [{"up_to_mm": 1e308, "speed_mm_s": 1e308}, {"up_to_mm": -1, "speed_mm_s": 0}]}]});
    let templates = process::templates_from_json(&doc.to_string()).unwrap();
    for t in &templates {
        for thickness in [0.0, 1.0, 1e308, -1.0] {
            if let Some(speed) = t.cut_speed_for(thickness) {
                let _ = process::speed_name_for(speed);
            }
        }
    }
}

// ---- chats -------------------------------------------------------------------------

/// A saved chat: a user request, an answer with its meta, a tool call, a
/// notice and a compaction, as `Chat::to_json` writes them.
fn chat_json() -> Value {
    let provider = ai_core::providers::presets().remove(0).provider;
    let mut chat = Chat::new(&provider);
    chat.title = "Program the plate".to_owned();
    chat.history
        .push(ai_core::Message::user("Program the plate"));
    chat.history.push(ai_core::Message::assistant("Done."));
    chat.usage = ai_core::Usage {
        input: 1200,
        cache_read: 800,
        cache_write: 100,
        output: 60,
    };
    chat.cost = 0.0123;
    let mut v = chat.to_json();
    v["transcript"] = json!([
        {"user": "Program the plate"},
        {"assistant": "Done.", "thinking": "Find the plate first.", "meta": {
            "provider": "anthropic", "model": "claude-opus-5-5", "usage": [1200, 800, 100, 60],
            "cost": 0.0123, "ms": 1500,
            "attempts": [{"provider": "anthropic", "model": "claude-opus-5-5",
                          "usage": [1200, 800, 100, 60], "cost": 0.0123, "outcome": "answered"}]}},
        {"tool": "find", "args": "text=plate", "result": "Plate", "failed": false},
        {"notice": "Retrying"},
        {"compacted": [5000, 900]}
    ]);
    v["excluded"] = json!([1]);
    v
}

/// What the Assistant panel does with a chat it read: the Markdown export,
/// its tokens, whether it waits for tool results; and the chat saved and
/// read again is the same chat.
fn use_chat(chat: &Chat) -> Result<(), String> {
    let _ = assistant::markdown(chat);
    let _ = chat.usage.total();
    let _ = chat.waiting_for_tools();
    match Chat::from_json(&chat.to_json()) {
        Some(back) if &back == chat => Ok(()),
        _ => Err("a chat saved and read again is not the same chat".to_owned()),
    }
}

/// A chat file is read whole or left out; a chat read is usable.
fn chat_judge(input: &[u8]) -> Result<(), String> {
    let Ok(v) = serde_json::from_slice::<Value>(input) else {
        return Ok(());
    };
    match Chat::from_json(&v) {
        Some(chat) => use_chat(&chat),
        None => Ok(()),
    }
}

fn chat_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("chats", &what, &input, move || chat_judge(&owned));
    }
}

const CHAT_TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"",
    "null",
    "-1",
    "1e308",
    "18446744073709551615",
    "\"usage\"",
    "\"excluded\"",
    "\"transcript\"",
    "\"history\"",
    "\"meta\"",
    "\"attempts\"",
    "\"parts\"",
    "\"tool_call\"",
    "\"compacted\"",
];

#[test]
fn chats_never_panics_on_truncations() {
    chat_cases(truncation_cases("chat", chat_json().to_string().as_bytes()));
}

#[test]
fn chats_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_F000);
    chat_cases(mutation_cases(
        &mut rng,
        "chat",
        chat_json().to_string().as_bytes(),
        CHAT_TOKENS,
    ));
}

#[test]
fn chats_hostile_counts_are_handled() {
    let seed = chat_json().to_string();
    let mut rng = SplitMix64::new(0x0A3B_F100);
    chat_cases(hostile_cases(&mut rng, "chat", seed.as_bytes()));
    chat_cases(hostile_texts());
    // Every count at the top of u64: the totals the panel shows stop there.
    let top = seed
        .replace(
            "[1200,800,100,60]",
            "[18446744073709551615,18446744073709551615,18446744073709551615,18446744073709551615]",
        )
        .replace("[5000,900]", "[18446744073709551615,0]");
    assert_ne!(top, seed, "the seed's counts were found");
    chat_cases(vec![(
        "counts at the top of u64".to_owned(),
        top.into_bytes(),
    )]);
}

/// The chats folder: a damaged chat file is left out, the others load.
#[test]
fn chats_folder_keeps_the_good_chats() {
    let good = chat_json();
    let id = good["id"].as_str().unwrap().to_owned();
    let mut rng = SplitMix64::new(0x0A3B_F200);
    let dir = scratch("chats-folder");
    std::fs::write(dir.join(format!("{id}.json")), good.to_string()).unwrap();
    let seed = good.to_string();
    let mut cases = truncation_cases("chat", seed.as_bytes());
    cases.extend(mutation_cases(
        &mut rng,
        "chat",
        seed.as_bytes(),
        CHAT_TOKENS,
    ));
    for (what, input) in cases {
        std::fs::write(dir.join("other.json"), &input).unwrap();
        let (owned_dir, owned_id) = (dir.clone(), id.clone());
        expect_robust("chats-folder", &what, &input, move || {
            let chats = assistant::load_chats(&owned_dir);
            if !chats.iter().any(|c| c.id == owned_id) {
                return Err("the intact chat was not loaded".to_owned());
            }
            chats.iter().try_for_each(use_chat)
        });
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- command (the Command line, scripts, the local API) ------------------------------

const COMMAND_SEEDS: [(&str, &str); 4] = [
    ("simulate", "simulate entry=main"),
    ("rename", "rename @sel template=\"{name}_{n:3}\" dry=true"),
    (
        "quoted",
        "path.repeat path=Path_10 rows=2 cols=3 dx=\"100 + 5\" note=\"say \"\"hi\"\"\"",
    ),
    (
        "script",
        "# a script\nselect Target_10; target.move dx=10\nsimulate entry=main # run it\n\u{feff}help\n",
    ),
];

const COMMAND_TOKENS: &[&str] = &[
    "=", "\"", "\"\"", ";", "#", " ", "\n", "@sel", "*", "\u{feff}",
];

/// A command line is read and written back the same, or refused with a
/// sentence; a script's refusal names the line.
fn command_judge(input: &[u8]) -> Result<(), String> {
    let text = text_of(input);
    let line = text.lines().next().unwrap_or_default();
    match Call::parse(line) {
        Ok(call) => match Call::parse(&call.to_text()) {
            Ok(back) if back == call => {}
            other => return Err(format!("{call:?} written back reads as {other:?}")),
        },
        Err(e) => check_quoting_sentence(&e.message)?,
    }
    match api::parse_script(&text) {
        Ok(_) => Ok(()),
        Err(e) => {
            check_quoting_sentence(&e.message)?;
            let named = e
                .message
                .strip_prefix("line ")
                .and_then(|rest| rest.split(':').next())
                .and_then(|n| n.parse::<usize>().ok());
            match named {
                Some(n) if n >= 1 && n <= text.lines().count() => Ok(()),
                _ => Err(format!(
                    "a script error that names no line of it: {:?}",
                    e.message
                )),
            }
        }
    }
}

fn command_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("command", &what, &input, move || command_judge(&owned));
    }
}

#[test]
fn command_never_panics_on_truncations() {
    for (name, seed) in COMMAND_SEEDS {
        command_cases(truncation_cases(name, seed.as_bytes()));
    }
}

#[test]
fn command_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_1A00);
    for (name, seed) in COMMAND_SEEDS {
        command_cases(mutation_cases(
            &mut rng,
            name,
            seed.as_bytes(),
            COMMAND_TOKENS,
        ));
    }
}

#[test]
fn command_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_1B00);
    for (name, seed) in COMMAND_SEEDS {
        command_cases(hostile_cases(&mut rng, name, seed.as_bytes()));
    }
    command_cases(hostile_texts());
    command_cases(vec![
        (
            "a 100 000 character name before =".to_owned(),
            format!("help ={}", "v".repeat(100_000)).into_bytes(),
        ),
        (
            "a 100 000 character key".to_owned(),
            format!("help {}=1 =2", "k".repeat(100_000)).into_bytes(),
        ),
        (
            "an unclosed quote at 1 MB".to_owned(),
            format!("help k=\"{}", "q".repeat(1 << 20)).into_bytes(),
        ),
        (
            "100 000 arguments".to_owned(),
            format!("help{}", " a=1".repeat(100_000)).into_bytes(),
        ),
        (
            "100 000 statements".to_owned(),
            "help;".repeat(100_000).into_bytes(),
        ),
        (
            "a control character in a word".to_owned(),
            b"help \x1b[31m=1 =\x01".to_vec(),
        ),
    ]);
}

#[test]
fn command_errors_say_where() {
    let err = Call::parse("help k=\"open").unwrap_err();
    assert_eq!(err.message, "a quote is not closed");
    let err = api::parse_script("help\nhelp =x\n").unwrap_err();
    assert!(err.message.starts_with("line 2: "), "{}", err.message);
    // A long word is shown by its start and its length.
    let word = format!("={}", "v".repeat(10_000));
    let err = Call::parse(&format!("help {word}")).unwrap_err();
    check_quoting_sentence(&err.message).unwrap();
    assert!(
        err.message.contains("(10001 bytes long)"),
        "{}",
        err.message
    );
    // Regression (found by `command_never_panics_on_mutations`): `""` read
    // as a command with an empty name, which cannot be written back.
    let err = Call::parse("\"\" entry=main").unwrap_err();
    assert_eq!(err.message, "a command starts with its name (try help)");
    let err = Call::parse("help \"\"").unwrap_err();
    check_quoting_sentence(&err.message).unwrap();
}

// ---- ai_settings (the assistant's ai.json, through `AiSettings::with_store`) ------

/// The assistant's settings read from `dir` the way every test makes them:
/// the reader is `AiSettings::load`, and the keys would go to a store in
/// memory, never to the system's (docs/testing.md, "Secrets in tests").
fn ai_settings_in(dir: &Path) -> AiSettings {
    AiSettings::with_store(Some(dir.to_path_buf()), Arc::new(MemoryStore::default()))
}

/// `ai.json` as the assistant writes it: two providers, a default, total
/// and per-provider budgets, a compaction level and a mode.
fn ai_settings_text() -> String {
    let mut s = AiSettings::in_memory();
    s.providers = ai_core::providers::presets()
        .into_iter()
        .take(2)
        .map(|p| p.provider)
        .collect();
    s.default = s.providers.first().map(|p| p.id.clone());
    s.budgets.total = Budget {
        day_usd: Some(5.0),
        chat_tokens: Some(200_000),
        ..Budget::default()
    };
    if let Some(p) = s.providers.get(1) {
        s.budgets.set(
            &p.id,
            Budget {
                month_usd: Some(20.0),
                ..Budget::default()
            },
        );
    }
    s.compact_at = Some(0.7);
    s.mode = PermissionMode::Plan;
    serde_json::to_string_pretty(&s.to_json()).unwrap()
}

/// Lenient: `ai.json` holding `input` loads (the defaults stand in for what
/// cannot be read); what it loads is written and read back the same; the
/// budgets are checked against an empty ledger kept in memory and the
/// default provider is looked up without a panic.
fn ai_settings_judge(dir: &Path, input: &[u8]) -> Result<(), String> {
    std::fs::write(dir.join("ai.json"), input)
        .map_err(|e| format!("cannot write the test file: {e}"))?;
    let s = ai_settings_in(dir);
    let once = AiSettings::from_json(&s.to_json());
    if once.to_json() != s.to_json() || AiSettings::from_json(&once.to_json()) != once {
        return Err("the assistant settings written back read differently".to_owned());
    }
    let ledger = Ledger::load(None);
    let _ = s.budgets.total.check(&ledger, "chat", 0);
    for p in &s.providers {
        let _ = s.budgets.check(&ledger, "chat", &p.id, 0);
    }
    let _ = s.provider(None);
    Ok(())
}

fn ai_settings_cases(name: &str, cases: Vec<(String, Vec<u8>)>) {
    for (k, (what, input)) in cases.into_iter().enumerate() {
        let dir = scratch(&format!("ai-settings-{name}-{k}"));
        let owned = input.clone();
        let inner = dir.clone();
        expect_robust("ai_settings", &what, &input, move || {
            ai_settings_judge(&inner, &owned)
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

const AI_SETTINGS_TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"",
    "null",
    "-1",
    "0",
    "1e308",
    "\"providers\"",
    "\"budget\"",
    "\"budgets\"",
    "\"day_usd\"",
    "\"chat_tokens\"",
    "\"compact_at\"",
    "\"mode\"",
];

#[test]
fn ai_settings_never_panics_on_truncations() {
    ai_settings_cases(
        "cut",
        truncation_cases("ai.json", ai_settings_text().as_bytes()),
    );
}

#[test]
fn ai_settings_never_panics_on_mutations() {
    let seed = ai_settings_text();
    let mut rng = SplitMix64::new(0x0A3B_F000);
    ai_settings_cases(
        "mutated",
        mutation_cases(&mut rng, "ai.json", seed.as_bytes(), AI_SETTINGS_TOKENS),
    );
}

#[test]
fn ai_settings_hostile_counts_are_handled() {
    let seed = ai_settings_text();
    let mut rng = SplitMix64::new(0x0A3B_F100);
    ai_settings_cases(
        "hostile",
        hostile_cases(&mut rng, "ai.json", seed.as_bytes()),
    );
    ai_settings_cases("texts", hostile_texts());
    ai_settings_cases(
        "made",
        vec![
            (
                "budgets at the top of their ranges".to_owned(),
                json!({"budget": {"day_usd": 1e308, "chat_tokens": u64::MAX, "month_tokens": u64::MAX},
                       "budgets": {"a": {"chat_usd": 1e-308}, "A": {"day_tokens": 1}}})
                .to_string()
                .into_bytes(),
            ),
            (
                "10 000 per-provider budgets".to_owned(),
                json!({"budgets": (0..10_000)
                    .map(|i| (format!("p{i}"), json!({"day_usd": i})))
                    .collect::<serde_json::Map<String, Value>>()})
                .to_string()
                .into_bytes(),
            ),
            (
                "providers that are not objects".to_owned(),
                br#"{"providers": [1, "x", null, [], {}], "default": 3, "mode": "none"}"#.to_vec(),
            ),
        ],
    );
    // Two ids that differ only in case keep one budget (ids ignore case).
    let dir = scratch("ai-settings-case");
    std::fs::write(
        dir.join("ai.json"),
        br#"{"budgets": {"a": {"day_usd": 1}, "A": {"day_usd": 2}}}"#,
    )
    .unwrap();
    let s = ai_settings_in(&dir);
    assert_eq!(s.budgets.per_provider.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- rate_limits (the providers' last rate limits, `assistant::load_limits`) -----

/// The rate-limits file as `save_limits` writes it: two providers, one with
/// every limit and a reset, one with a single limit.
fn rate_limits_text(dir: &Path) -> Vec<u8> {
    let path = dir.join("seed-limits.json");
    let full = RateLimits {
        requests: Some(Limit {
            limit: 4000,
            remaining: 3990,
            reset: "2026-12-23T10:03:10Z".to_owned(),
        }),
        tokens: None,
        input: Some(Limit {
            limit: 2_000_000,
            remaining: 1_990_000,
            reset: String::new(),
        }),
        output: Some(Limit {
            limit: 400_000,
            remaining: 0,
            reset: "6m0s".to_owned(),
        }),
    };
    let one = RateLimits {
        tokens: Some(Limit {
            limit: 30_000,
            remaining: 29_000,
            reset: String::new(),
        }),
        ..RateLimits::default()
    };
    assistant::save_limits(&path, "anthropic", 1_766_484_190, &full).unwrap();
    assistant::save_limits(&path, "openai", 1_766_484_200, &one).unwrap();
    let text = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    text
}

/// Lenient: any file gives a map (empty when it cannot be read); each entry
/// is described and its time written as `ai.usage` shows them; a map of at
/// most 50 providers is saved provider by provider into a fresh file and
/// reads back the same.
fn rate_limits_judge(dir: &Path, input: &[u8]) -> Result<(), String> {
    let path = dir.join("limits.json");
    std::fs::write(&path, input).map_err(|e| format!("cannot write the test file: {e}"))?;
    let all = assistant::load_limits(Some(&path));
    for (at, l) in all.values() {
        let _ = l.describe();
        let _ = l.ran_out();
        let _ = ai_core::timefmt::format_rfc3339(*at);
    }
    if all.len() <= 50 {
        let again = dir.join("again.json");
        let _ = std::fs::remove_file(&again);
        for (id, (at, l)) in &all {
            assistant::save_limits(&again, id, *at, l)?;
        }
        if assistant::load_limits(Some(&again)) != all {
            return Err("the rate limits written back read differently".to_owned());
        }
    }
    Ok(())
}

fn rate_limits_cases(name: &str, cases: Vec<(String, Vec<u8>)>) {
    for (k, (what, input)) in cases.into_iter().enumerate() {
        let dir = scratch(&format!("rate-limits-{name}-{k}"));
        let owned = input.clone();
        let inner = dir.clone();
        expect_robust("rate_limits", &what, &input, move || {
            rate_limits_judge(&inner, &owned)
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

const RATE_LIMIT_TOKENS: &[&str] = &[
    "{",
    "}",
    ":",
    ",",
    "\"",
    "null",
    "-1",
    "\"at\"",
    "\"limit\"",
    "\"remaining\"",
    "\"reset\"",
    "\"requests\"",
    "18446744073709551615",
];

#[test]
fn rate_limits_never_panics_on_truncations() {
    let home = scratch("rate-limits-cut-home");
    let seed = rate_limits_text(&home);
    rate_limits_cases("cut", truncation_cases("limits", &seed));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn rate_limits_never_panics_on_mutations() {
    let home = scratch("rate-limits-mutated-home");
    let seed = rate_limits_text(&home);
    let mut rng = SplitMix64::new(0x0A3B_F200);
    rate_limits_cases(
        "mutated",
        mutation_cases(&mut rng, "limits", &seed, RATE_LIMIT_TOKENS),
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn rate_limits_hostile_counts_are_handled() {
    let home = scratch("rate-limits-hostile-home");
    let seed = rate_limits_text(&home);
    let mut rng = SplitMix64::new(0x0A3B_F300);
    rate_limits_cases("hostile", hostile_cases(&mut rng, "limits", &seed));
    rate_limits_cases("texts", hostile_texts());
    rate_limits_cases(
        "made",
        vec![
            (
                "a time at the top of u64".to_owned(),
                format!(
                    "{{\"p\": {{\"at\": {}, \"requests\": {{\"limit\": {0}, \"remaining\": {0}}}}}}}",
                    u64::MAX
                )
                .into_bytes(),
            ),
            (
                "100 000 providers".to_owned(),
                json!((0..100_000)
                    .map(|i| (format!("p{i}"), json!({"at": i})))
                    .collect::<serde_json::Map<String, Value>>())
                .to_string()
                .into_bytes(),
            ),
        ],
    );
    let _ = std::fs::remove_dir_all(&home);
}

// ---- cell (a controller backup folder opened as a cell) ---------------------------

/// The sample backup written into a fresh folder.
fn sample_backup(name: &str) -> PathBuf {
    let dir = scratch(name).join("backup");
    imported::write_sample_backup(&dir).unwrap();
    dir
}

/// The backup is opened as a cell, or refused with a sentence: a refusal of
/// the folder names it, or says that it holds no motion task.
fn cell_judge(dir: &Path) -> Result<(), String> {
    match ImportedCell::open(dir) {
        Ok(cell) => {
            let _ = cell.modules.len();
            let _ = cell.build.diagnostics.len();
            Ok(())
        }
        Err(e) => {
            let message = e.to_string();
            check_quoting_sentence(&message)?;
            let names_folder = message.contains(&dir.display().to_string());
            let fixed = message.starts_with("the backup has no task with program modules");
            if names_folder || fixed {
                Ok(())
            } else {
                Err(format!(
                    "a backup refusal that names no folder: {message:?}"
                ))
            }
        }
    }
}

/// The member files a damage is written into, one at a time.
const CELL_VICTIMS: [&str; 3] = [
    "BACKINFO/backinfo.txt",
    "RAPID/TASK1/PROGMOD/MainModule.mod",
    "SYSPAR/EIO.cfg",
];

/// Write each input of `make` into one member of the sample backup in turn,
/// open it each time, then put the file back.
fn cell_cases(name: &str, mut make: impl FnMut(&[u8]) -> Vec<(String, Vec<u8>)>) {
    let dir = sample_backup(name);
    for victim in CELL_VICTIMS {
        let path = dir.join(victim);
        let original = std::fs::read(&path).unwrap_or_else(|e| panic!("{victim}: {e}"));
        for (what, input) in make(&original) {
            std::fs::write(&path, &input).unwrap();
            let owned = dir.clone();
            expect_robust("cell", &format!("{victim} {what}"), &input, move || {
                cell_judge(&owned)
            });
        }
        std::fs::write(&path, &original).unwrap();
    }
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn cell_seed_opens() {
    let dir = sample_backup("cell-seed");
    let cell = ImportedCell::open(&dir).unwrap();
    assert!(!cell.modules.is_empty());
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn cell_never_panics_on_truncations() {
    cell_cases("cell-cut", |seed| {
        bytes::truncations(seed, 6)
            .into_iter()
            .map(|cut| (format!("cut to {} bytes", cut.len()), cut.to_vec()))
            .collect()
    });
}

#[test]
fn cell_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_1C00);
    cell_cases("cell-mutated", |seed| {
        (0..8)
            .map(|k| {
                let (input, how) = mutated(
                    &mut rng,
                    seed,
                    &[
                        "\r\n", ";", ":=", "PROC ", "ENDPROC", "MODULE ", ">>TASK1:", "@",
                    ],
                );
                (format!("mutation {k} ({how})"), input)
            })
            .collect()
    });
}

#[test]
fn cell_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_1D00);
    cell_cases("cell-hostile", |seed| {
        let mut cases: Vec<(String, Vec<u8>)> = (0..6)
            .map(|k| {
                let mut input = seed.to_vec();
                bytes::replace_number(&mut rng, &mut input, HOSTILE_NUMBERS, seed.len() * 2 + 64);
                (format!("hostile number, case {k}"), input)
            })
            .collect();
        cases.push(("emptied".to_owned(), Vec::new()));
        cases.push(("bytes that are not UTF-8".to_owned(), vec![0xFF; 4096]));
        cases
    });
    // An empty folder and a missing one are refused by name.
    let empty = scratch("cell-empty");
    cell_judge(&empty).unwrap();
    assert!(ImportedCell::open(&empty).is_err());
    cell_judge(&empty.join("gone")).unwrap();
    let _ = std::fs::remove_dir_all(&empty);
}

// ---- pictures (the assistant's picture headers and the clipboard bitmap, M8-2a9) --

/// Headers of each picture format and a clipboard bitmap, written here.
fn picture_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let rgba: Vec<u8> = (0..6 * 4).flat_map(|i| [i as u8, 7, 9, 255]).collect();
    let png = openstation_app::shot::encode_png_small(6, 4, &rgba).unwrap();
    let mut gif = b"GIF89a".to_vec();
    gif.extend_from_slice(&[6, 0, 4, 0, 0, 0, 0]);
    let jpeg = vec![
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x0B, 8, 0, 4, 0, 6, 1,
        1, 0x11, 0, 0xFF, 0xD9,
    ];
    let webp = |fourcc: &[u8; 4], payload: &[u8]| {
        let mut b = b"RIFF".to_vec();
        b.extend_from_slice(&((12 + payload.len()) as u32).to_le_bytes());
        b.extend_from_slice(b"WEBP");
        b.extend_from_slice(fourcc);
        b.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        b.extend_from_slice(payload);
        b
    };
    let lossy = webp(b"VP8 ", &[0x10, 2, 0, 0x9D, 1, 0x2A, 6, 0, 4, 0]);
    let lossless = webp(b"VP8L", &[0x2F, 5, 0xC0, 0, 0]);
    let extended = webp(b"VP8X", &[0x10, 0, 0, 0, 5, 0, 0, 3, 0, 0]);
    // A 2 x 2 bitmap of 24 bits, bottom-up, rows padded to 8 bytes.
    let mut dib = vec![0u8; 40];
    dib[0] = 40;
    dib[4] = 2;
    dib[8] = 2;
    dib[12] = 1;
    dib[14] = 24;
    dib.extend_from_slice(&[1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0]);
    vec![
        ("png", png),
        ("gif", gif),
        ("jpeg", jpeg),
        ("webp-lossy", lossy),
        ("webp-lossless", lossless),
        ("webp-extended", extended),
        ("dib", dib),
    ]
}

/// A picture header is read or refused with a sentence; a clipboard bitmap
/// gives exactly its pixels or a sentence.
fn picture_judge(input: &[u8]) -> Result<(), String> {
    match openstation_app::imgsize::size_of(input) {
        Ok((_, w, h)) if w == 0 || h == 0 => Err("a picture of size zero was taken".to_owned()),
        Ok(_) => Ok(()),
        Err(e) => fuzzkit::oracle::check_sentence(&e.to_string()),
    }?;
    match openstation_app::osclip::rgba_from_dib(input) {
        Ok((w, h, rgba)) if rgba.len() == w * h * 4 => Ok(()),
        Ok((w, h, rgba)) => Err(format!(
            "a {w} x {h} bitmap gave {} bytes of pixels",
            rgba.len()
        )),
        Err(e) => fuzzkit::oracle::check_sentence(&e),
    }
}

#[test]
fn picture_headers_and_clipboard_bitmaps_never_panic() {
    let mut rng = SplitMix64::new(0x0829_A900);
    for (name, seed) in picture_seeds() {
        assert!(picture_judge(&seed).is_ok(), "seed {name}");
        let mut cases = truncation_cases(name, &seed);
        cases.extend(mutation_cases(
            &mut rng,
            name,
            &seed,
            &["\u{ff}", "\0", "IHDR", "VP8X"],
        ));
        cases.extend(hostile_cases(&mut rng, name, &seed));
        for (what, input) in cases {
            let owned = input.clone();
            expect_robust("pictures", &what, &input, move || picture_judge(&owned));
        }
    }
    // The seeds read as what they are.
    let seeds = picture_seeds();
    for (name, seed) in &seeds[..6] {
        let (_, w, h) = openstation_app::imgsize::size_of(seed).unwrap();
        assert_eq!((w, h), (6, 4), "{name}");
    }
    let (w, h, _) = openstation_app::osclip::rgba_from_dib(&seeds[6].1).unwrap();
    assert_eq!((w, h), (2, 2));
}

// ---- The harness itself ------------------------------------------------------------

#[test]
fn the_oracle_can_fail() {
    assert!(check_station_error(&ArchiveError::Schema("something is wrong".into())).is_err());
    assert!(
        check_station_error(&ArchiveError::Schema("objects[1].name is missing".into())).is_ok()
    );
    assert!(check_station_error(&ArchiveError::Json("bad".into())).is_err());
    assert!(check_station_error(&ArchiveError::Json("at byte 3: bad".into())).is_ok());
    assert!(
        check_station_error(&ArchiveError::Schema(format!(
            "objects[1]: {}",
            "x".repeat(400)
        )))
        .is_err()
    );
    assert!(json_judge(b"[1, 2]").is_ok());
    assert!(command_judge(b"help\nhelp =x").is_ok());
    let empty = scratch("oracle-cell");
    assert!(cell_judge(&empty).is_ok());
    let _ = std::fs::remove_dir_all(&empty);
    let panicked = match run_guarded(|| -> u8 { panic!("planted") }, LIMIT) {
        Outcome::Panicked(m) => m,
        other => panic!("expected a panic, got {other:?}"),
    };
    assert_eq!(panicked, "planted");
}
