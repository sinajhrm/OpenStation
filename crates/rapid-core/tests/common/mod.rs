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
use rapid_core::lexer::{TokenKind, lex, lex_with};
use rapid_core::parser::{ParseOutcome, parse_module, parse_module_for};
use rapid_core::target::Target;
use std::fs;
use std::path::{Path, PathBuf};

/// Invalid-corpus files that are broken at the *lexical* level: lexing them
/// yields error tokens. Every other corpus file lexes cleanly and is caught
/// by the parser, the checker or lowering instead. The lexer tests pin the
/// list; the round-trip test uses it to say which property a file gets.
pub const LEX_INVALID: &[&str] = &[
    "58-bad-radix-digits.mod",
    "59-number-runs-into-name.mod",
    "90-unterminated-string.mod",
    "91-stray-characters.mod",
    "92-bad-exponent.mod",
    "93-bad-string-escape.mod",
];

/// A corpus file's bare name, as failure messages and snapshots print it.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// True when lexing `source` for `target` (None: the union) yields no error
/// token, the way the parser lexes it.
pub fn lexes_clean(source: &str, target: Option<&Target>) -> bool {
    let tokens = match target {
        Some(t) => lex_with(source, t.reserved_words()),
        None => lex(source),
    };
    !tokens.iter().any(|t| matches!(t.kind, TokenKind::Error(_)))
}

/// Every `Span { start: a, end: b }` in a tree's `Debug` text that is not
/// `0..0`, as printed. Independent of the stripper's walk
/// (`rapid_core::ast::normalize`): it reads what `derive(Debug)` printed, so
/// a span kind the walk forgets shows up here. The one reader of that text
/// form; the tests that ask "is any span left?" all go through it.
pub fn spans_left(module: &Module) -> Vec<String> {
    const OPEN: &str = "Span { start: ";
    let text = format!("{module:?}");
    let mut left = Vec::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find(OPEN) {
        let tail = &rest[i..];
        let end = tail.find('}').map_or(tail.len(), |j| j + 1);
        let span = &tail[..end];
        if span != "Span { start: 0, end: 0 }" {
            left.push(span.to_owned());
        }
        rest = &tail[end..];
    }
    left
}

/// Where the golden files live: `tests/golden/<name>`.
pub fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(name)
}

/// The first difference between a golden text and what a test produced, as
/// the message to fail with; `None` when they agree. Compared line by line,
/// so a checkout with other line endings still agrees.
pub fn golden_difference(want: &str, got: &str) -> Option<String> {
    let (mut want_lines, mut got_lines) = (want.lines(), got.lines());
    let mut n = 0;
    loop {
        n += 1;
        match (want_lines.next(), got_lines.next()) {
            (None, None) => return None,
            (Some(w), Some(g)) if w == g => {}
            (Some(w), Some(g)) => {
                return Some(format!(
                    "first difference at line {n}:\n  want: {w}\n  got:  {g}"
                ));
            }
            (Some(w), None) => {
                return Some(format!(
                    "the golden file has {} more line(s), from line {n}:\n  want: {w}\n  got:  \
                     (nothing)",
                    1 + want_lines.count()
                ));
            }
            (None, Some(g)) => {
                return Some(format!(
                    "the output has {} more line(s), from line {n}:\n  want: (nothing)\n  got:  \
                     {g}",
                    1 + got_lines.count()
                ));
            }
        }
    }
}

/// Compare `text` with the golden file at `path`, or rewrite the file when
/// the run opts in with `OPENSTATION_BLESS=1` (docs/testing.md: regenerating
/// a fixture is an explicit choice for that run, and the change says why).
/// A difference fails the test and names the first differing line.
pub fn compare_or_bless(path: &Path, text: &str) {
    if std::env::var_os("OPENSTATION_BLESS").is_some_and(|v| v == "1") {
        fs::write(path, text.replace("\r\n", "\n"))
            .unwrap_or_else(|e| panic!("{}: cannot write the golden file: {e}", path.display()));
        return;
    }
    let want = fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "{}: cannot read the golden file: {e}\n(rerun with OPENSTATION_BLESS=1 to create it)",
            path.display()
        )
    });
    if let Some(difference) = golden_difference(&want, text) {
        panic!(
            "{}: {difference}\n(rerun with OPENSTATION_BLESS=1 after a deliberate change)",
            path.display()
        );
    }
}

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
