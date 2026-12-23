//! Corpus-driven parser and checker tests (docs/testing.md, M1): every valid
//! corpus file parses *and semantically checks* with zero diagnostics; every
//! invalid file is rejected somewhere in the pipeline (parse, check or lower
//! — each has dedicated negative cases) *for the reason it was written for*,
//! named by its `! expect: <text>` lines — and nothing ever panics. Each file
//! runs once per RobotWare target its `! target:` lines name (ADR-009; see
//! `common`).

#![allow(clippy::panic, clippy::expect_used)]

mod common;

use common::{check, corpus_files, parse, target_name, targets};
use rapid_core::diag::LineIndex;
use rapid_core::lower::lower_module;
use rapid_core::target::Target;
use std::path::Path;

/// The M1 corpus floor: at least 60 files in all (milestone scope).
#[test]
fn corpus_has_at_least_60_files() {
    let total = corpus_files("valid").len() + corpus_files("invalid").len();
    assert!(total >= 60, "corpus holds {total} files, M1 requires 60");
}

#[test]
fn valid_corpus_parses_clean() {
    let files = corpus_files("valid");
    assert!(
        files.len() >= 39,
        "corpus shrank? found only {} valid files",
        files.len()
    );
    // Collect every failing file before panicking: one run shows them all.
    let mut failures: Vec<String> = Vec::new();
    for (path, source) in &files {
        let index = LineIndex::new(source);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let name = name.unwrap_or_default();
        for target in targets(path, source) {
            let target = target.as_ref();
            let for_target = target_name(target);
            let out = parse(source, target);
            if !out.diagnostics.is_empty() {
                let rendered: Vec<String> = out
                    .diagnostics
                    .iter()
                    .map(|d| d.render(&name, source, &index))
                    .collect();
                failures.push(format!(
                    "{} must parse clean for {for_target} but produced {} diagnostic(s):\n{}",
                    path.display(),
                    rendered.len(),
                    rendered.join("\n")
                ));
                continue;
            }
            let module = out
                .module
                .unwrap_or_else(|| panic!("{} parsed clean but yielded no module", path.display()));
            assert!(
                !module.decls.is_empty(),
                "{}: corpus modules declare at least one thing",
                path.display()
            );
            let check_diags = check(&module, target);
            if !check_diags.is_empty() {
                let rendered: Vec<String> = check_diags
                    .iter()
                    .map(|d| d.render(&name, source, &index))
                    .collect();
                failures.push(format!(
                    "{} must check clean for {for_target} but produced {} semantic \
                     diagnostic(s):\n{}",
                    path.display(),
                    rendered.len(),
                    rendered.join("\n")
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} valid corpus problem(s):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// The `! expect: <text>` comment lines of an invalid-corpus file. Each
/// names text that a diagnostic of the first failing stage must contain, so
/// a file cannot pass by tripping over something other than the error it was
/// written for.
fn expectations(source: &str) -> Vec<&str> {
    source
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("! expect:"))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect()
}

/// Run the pipeline the way a caller would — parse, then check, then lower —
/// and return the messages of the first stage that complains. Empty when
/// every stage passes the file.
fn first_failing_stage(path: &Path, source: &str, target: Option<&Target>) -> Vec<String> {
    let parsed = parse(source, target);
    if !parsed.diagnostics.is_empty() {
        return parsed
            .diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect();
    }
    let module = parsed
        .module
        .unwrap_or_else(|| panic!("{} parsed clean but yielded no module", path.display()));
    let checked = check(&module, target);
    if !checked.is_empty() {
        return checked.iter().map(|d| d.message.clone()).collect();
    }
    lower_module(&module)
        .diagnostics
        .iter()
        .map(|d| d.message.clone())
        .collect()
}

#[test]
fn invalid_corpus_reports_diagnostics() {
    let files = corpus_files("invalid");
    assert!(
        files.len() >= 24,
        "corpus shrank? found only {} invalid files",
        files.len()
    );
    // Collect every problem before panicking: one run shows them all.
    let mut failures: Vec<String> = Vec::new();
    for (path, source) in &files {
        let expected = expectations(source);
        for target in targets(path, source) {
            let target = target.as_ref();
            let for_target = target_name(target);
            let messages = first_failing_stage(path, source, target);
            if messages.is_empty() {
                failures.push(format!(
                    "{} is an invalid-corpus file but parse, check and lower all passed it \
                     for {for_target}",
                    path.display()
                ));
            } else if expected.is_empty() {
                failures.push(format!(
                    "{} has no '! expect: <text>' line naming the error it was written for; \
                     its first failing stage reports for {for_target}:\n  {}",
                    path.display(),
                    messages.join("\n  ")
                ));
            } else {
                for text in &expected {
                    if !messages.iter().any(|m| m.contains(text)) {
                        failures.push(format!(
                            "{}: no diagnostic for {for_target} contains '{text}'; its first \
                             failing stage reports:\n  {}",
                            path.display(),
                            messages.join("\n  ")
                        ));
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} invalid corpus problem(s):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}
