//! Corpus-driven parser and checker tests (docs/testing.md, M1): every valid
//! corpus file parses *and semantically checks* with zero diagnostics; every
//! invalid file is rejected somewhere in the pipeline (parse, check or lower
//! — each has dedicated negative cases) *for the reason it was written for*,
//! named by its `! expect: <text>` lines — and nothing ever panics. Each file
//! runs once per RobotWare target its `! target:` lines name (ADR-009; see
//! `common`).

// One test prints its count line (seen with `-- --nocapture`), as the
// whole-corpus tests do.
#![allow(clippy::panic, clippy::expect_used, clippy::print_stdout)]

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

/// The phrase every diagnostic about a builtin's arguments carries: the page
/// of its Syntax block in the instructions manual (3HAC050917-001 rev AC).
const SYNTAX_PAGE: &str = "syntax p.";

/// Builtin arguments are judged for RobotWare 6 releases up to 6.16.04
/// against the manual's Syntax blocks. Every valid file is run for the
/// newest release the manual describes and for 6.10.01, whatever targets it
/// names: no call in it may be faulted. A file that fails here is wrong, or
/// the manual was misread; there is no list of exceptions.
#[test]
fn valid_corpus_passes_rw6_builtin_signatures() {
    let files = corpus_files("valid");
    let mut failures: Vec<String> = Vec::new();
    let (mut checked, mut without_module) = (0usize, 0usize);
    for version in ["6.10.01", "6.16.04"] {
        let target = Target::parse(version).unwrap_or_else(|e| panic!("{version}: {e}"));
        for (path, source) in &files {
            // A file written for RobotWare 8 may not parse here; what was
            // recovered is still checked.
            let Some(module) = parse(source, Some(&target)).module else {
                without_module += 1;
                continue;
            };
            checked += 1;
            let index = LineIndex::new(source);
            let name = common::file_name(path);
            for d in check(&module, Some(&target)) {
                if d.message.contains(SYNTAX_PAGE) {
                    failures.push(format!(
                        "for RobotWare {version}:\n{}",
                        d.render(&name, source, &index)
                    ));
                }
            }
        }
    }
    println!(
        "builtin signatures: {checked} checked, {without_module} without a module (files x \
         targets)"
    );
    assert!(
        failures.is_empty(),
        "{} builtin call(s) in valid corpus files are faulted:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    assert!(
        checked >= 80,
        "only {checked} valid files x targets were checked ({without_module} gave no module)"
    );

    // The filter above is live: the argument-order slip of the invalid
    // corpus is reported with that phrase for both releases.
    let slip = corpus_files("invalid")
        .into_iter()
        .find(|(path, _)| common::file_name(path) == "109-rw6-movel-id-before-topoint.mod")
        .unwrap_or_else(|| panic!("the invalid corpus has no file 109"))
        .1;
    for version in ["6.10.01", "6.16.04"] {
        let target = Target::parse(version).unwrap_or_else(|e| panic!("{version}: {e}"));
        let module = parse(&slip, Some(&target))
            .module
            .unwrap_or_else(|| panic!("file 109 gives no module for {version}"));
        let found = check(&module, Some(&target));
        assert!(
            found.iter().any(|d| d.message.contains(SYNTAX_PAGE)),
            "file 109 is not faulted for {version}: {found:?}"
        );
    }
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
