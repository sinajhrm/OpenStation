//! The cargo-fuzz workspace `fuzz/` (run only in nightly CI) takes its seeds
//! and dictionaries from the malformed-input harness
//! (`tests/malformed_inputs/mod.rs`), written out as files because libFuzzer
//! reads them from disk. These tests fail when the committed files under
//! `fuzz/seeds/` and `fuzz/dict/` no longer match the harness, and when a
//! target of `fuzz/Cargo.toml` is missing or runs another reader than its
//! name says. After a deliberate change to the seeds or tokens, rewrite the
//! files with
//!
//! ```text
//! OPENSTATION_BLESS=1 cargo test -p station-model --test fuzz_files
//! ```

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod malformed_inputs;

use std::fs;
use std::path::{Path, PathBuf};

use fuzzkit::libfuzzer::{
    compare_files, dictionary, versions_differing_from_root, workflow_targets, write_files,
};
use malformed_inputs::Target;

/// The cargo-fuzz targets, in the order of `fuzz/Cargo.toml`, and the reader
/// each one runs. Part 21 has no target of its own: `import_step` parses
/// every input with it first.
const FUZZ_TARGETS: [(&str, Target); 5] = [
    ("import_step", Target::Step),
    ("import_sat", Target::Sat),
    ("import_stl", Target::Stl),
    ("import_obj", Target::Obj),
    ("import_gltf", Target::Gltf),
];

fn fuzz_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fuzz")
}

/// The repository's root folder (this crate is `crates/station-model`).
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// Write the files when blessing (`OPENSTATION_BLESS=1`), else compare.
fn check_or_bless(dir: &Path, files: &[(String, Vec<u8>)]) {
    if std::env::var_os("OPENSTATION_BLESS").is_some_and(|v| v == "1") {
        write_files(dir, files).unwrap_or_else(|e| panic!("{e}"));
        return;
    }
    let problems = compare_files(dir, files);
    assert!(
        problems.is_empty(),
        "{}\n(rerun with OPENSTATION_BLESS=1 after a deliberate change to the seeds or tokens)",
        problems.join("\n")
    );
}

/// The seed files of one target: each harness seed under its own name, with
/// the extension the stable fuzzer gives its saved inputs.
fn seed_files(target: Target) -> Vec<(String, Vec<u8>)> {
    target
        .seeds()
        .into_iter()
        .map(|(name, bytes)| (format!("{name}.{}", target.extension()), bytes))
        .collect()
}

/// The `name = "..."` of every `[[bin]]` table of a Cargo manifest, in order.
fn bin_names(manifest: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_bin = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_bin = line == "[[bin]]";
        } else if in_bin
            && let Some(value) = line
                .strip_prefix("name")
                .map(str::trim_start)
                .and_then(|rest| rest.strip_prefix('='))
        {
            names.push(value.trim().trim_matches('"').to_owned());
        }
    }
    names
}

#[test]
fn fuzz_seed_folders_hold_the_harness_seeds() {
    for (name, target) in FUZZ_TARGETS {
        let files = seed_files(target);
        assert!(!files.is_empty(), "{name}: the harness has no seed");
        check_or_bless(&fuzz_dir().join("seeds").join(name), &files);
    }
    // Nothing but the targets' folders under seeds/.
    let stray: Vec<String> = fs::read_dir(fuzz_dir().join("seeds"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|entry| !FUZZ_TARGETS.iter().any(|(name, _)| name == entry))
        .collect();
    assert!(
        stray.is_empty(),
        "fuzz/seeds holds entries that are not targets: {stray:?}"
    );
}

#[test]
fn fuzz_dictionaries_hold_the_harness_tokens() {
    let files: Vec<(String, Vec<u8>)> = FUZZ_TARGETS
        .iter()
        .map(|(name, target)| {
            let header = format!(
                "libFuzzer dictionary of the cargo-fuzz target {name} (station-model).\n\
                 Generated from tests/malformed_inputs/mod.rs; do not edit by hand.\n\
                 Regenerate: OPENSTATION_BLESS=1 cargo test -p station-model --test fuzz_files"
            );
            (
                format!("{name}.dict"),
                dictionary(&header, target.dictionary()).into_bytes(),
            )
        })
        .collect();
    check_or_bless(&fuzz_dir().join("dict"), &files);
}

#[test]
fn every_fuzz_target_is_declared_and_runs_its_reader() {
    let manifest = fs::read_to_string(fuzz_dir().join("Cargo.toml")).unwrap();
    let expected: Vec<String> = FUZZ_TARGETS
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .collect();
    assert_eq!(
        bin_names(&manifest),
        expected,
        "fuzz/Cargo.toml [[bin]] names"
    );
    // Every reader of the harness, so a target that runs one of the others
    // (Part 21 included) is caught too.
    for (name, target) in FUZZ_TARGETS {
        let path = fuzz_dir().join("fuzz_targets").join(format!("{name}.rs"));
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: cannot read: {e}", path.display()));
        for other in Target::ALL {
            let call = format!("Target::{other:?}");
            assert_eq!(
                source.contains(&call),
                other == target,
                "{}: should run {target:?} only (found {call}: {})",
                path.display(),
                source.contains(&call)
            );
        }
    }
}

/// nightly.yml's cargo-fuzz row for this crate runs exactly the declared
/// targets, so a renamed target fails here and not in the next nightly run.
#[test]
fn nightly_workflow_runs_every_fuzz_target() {
    let path = repo_root()
        .join(".github")
        .join("workflows")
        .join("nightly.yml");
    let workflow = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: cannot read: {e}", path.display()));
    let expected: Vec<String> = FUZZ_TARGETS
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .collect();
    assert_eq!(
        workflow_targets(&workflow, "station-model"),
        vec![expected],
        "nightly.yml: the `targets:` of the cargo-fuzz row `crate: station-model`"
    );
}

/// The fuzz workspace's lock keeps every crate it shares with the program at
/// the version the root Cargo.lock ships (glam, serde_json, gltf, ...), so
/// the fuzzed readers are built against the same dependencies as the program
/// and a crash found by libFuzzer replays with `--example import_fuzz --
/// --replay`; only the fuzzer's own crates (libfuzzer-sys, arbitrary) are its
/// own.
#[test]
fn fuzz_lock_uses_the_root_lock_versions() {
    let root = fs::read_to_string(repo_root().join("Cargo.lock")).unwrap();
    let fuzz = fs::read_to_string(fuzz_dir().join("Cargo.lock")).unwrap();
    let differing = versions_differing_from_root(&fuzz, &root);
    assert!(
        differing.is_empty(),
        "fuzz/Cargo.lock differs from the root Cargo.lock: {differing:?}\n\
         (seed it from the root lock: copy ../../Cargo.lock to fuzz/Cargo.lock, then \
         let cargo add the fuzzer's crates, e.g. `cargo metadata` in fuzz/)"
    );
}

#[test]
fn bin_names_reads_only_bin_tables() {
    let manifest = "[package]\nname = \"pkg\"\n\n[[bin]]\nname = \"a\"\npath = \"x\"\n\
                    [dependencies]\nname = \"not-a-bin\"\n[[bin]]\nname=\"b\"\n";
    assert_eq!(bin_names(manifest), ["a", "b"]);
}
