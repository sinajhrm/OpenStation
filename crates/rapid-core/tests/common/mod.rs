//! Corpus helpers shared by the integration tests.
//!
//! A corpus file names the RobotWare targets it is written for with
//! `! target: <version>` comment lines (ADR-009); `! target: any` is the
//! union of the manuals on file ("any RobotWare"). A file without such lines
//! is for the union only. Every file runs once per target it names.

#![allow(dead_code, clippy::panic)]

use rapid_core::ast::Module;
use rapid_core::check::{check_module, check_module_for};
use rapid_core::diag::Diagnostic;
use rapid_core::format::{format_source, format_source_for};
use rapid_core::parser::{ParseOutcome, parse_module, parse_module_for};
use rapid_core::target::Target;
use std::fs;
use std::path::{Path, PathBuf};

/// Every `.mod` file of `tests/corpus/<kind>`, sorted, with its text.
pub fn corpus_files(kind: &str) -> Vec<(PathBuf, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("corpus")
        .join(kind);
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read corpus dir {}: {e}", dir.display()))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "mod"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let text = fs::read_to_string(&p)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()));
            (p, text)
        })
        .collect()
}

/// The targets a corpus file names; `None` stands for the union.
pub fn targets(path: &Path, source: &str) -> Vec<Option<Target>> {
    let mut out: Vec<Option<Target>> =
        source
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("! target:"))
            .map(str::trim)
            .map(|spec| {
                if spec.eq_ignore_ascii_case("any") {
                    None
                } else {
                    Some(Target::parse(spec).unwrap_or_else(|e| {
                        panic!("{}: bad '! target:' line: {e}", path.display())
                    }))
                }
            })
            .collect();
    if out.is_empty() {
        out.push(None);
    }
    out
}

/// How a target is named in failure messages.
pub fn target_name(target: Option<&Target>) -> String {
    target.map_or_else(|| "any RobotWare".to_owned(), ToString::to_string)
}

/// Parse for `target`, or for the union.
pub fn parse(source: &str, target: Option<&Target>) -> ParseOutcome {
    match target {
        Some(t) => parse_module_for(source, t),
        None => parse_module(source),
    }
}

/// Check for `target`, or for the union.
pub fn check(module: &Module, target: Option<&Target>) -> Vec<Diagnostic> {
    match target {
        Some(t) => check_module_for(module, t),
        None => check_module(module),
    }
}

/// Format for `target`, or for the union.
pub fn format(source: &str, target: Option<&Target>) -> String {
    match target {
        Some(t) => format_source_for(source, t),
        None => format_source(source),
    }
}
