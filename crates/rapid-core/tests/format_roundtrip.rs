//! Formatter acceptance tests (M1): idempotence and the round-trip property
//! (text → AST → text → AST) over the whole corpus, valid and invalid, once
//! per RobotWare target a file names (ADR-009; see `common`).
//!
//! The round-trip property, as `whole_corpus_round_trips` states it:
//!
//! - a file that **lexes clean** parses to the same syntax tree before and
//!   after formatting, spans aside (`rapid_core::ast::normalize`), the
//!   recovered tree of a broken file included, and reports the same parse
//!   diagnostics, except the RobotWare 8 rule that a PERS declaration
//!   stands alone on its line, which formatting fixes;
//! - a file with a **lexical error** keeps an error after formatting, and
//!   its formatted text is a fixpoint. Its trees are not compared: an
//!   unterminated string legally takes the rest of its line, so formatting
//!   may change what follows it (docs/decisions.md, formatter contract).

#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::print_stdout
)]

mod common;

use common::{
    LEX_INVALID, compare_or_bless, corpus_files, file_name, format, golden_path, lexes_clean,
    parse, target_name, targets,
};
use proptest::prelude::*;
use rapid_core::ast::Module;
use rapid_core::ast::normalize::strip_spans;
use rapid_core::diag::{Diagnostic, Severity};
use rapid_core::format::format_source;
use rapid_core::target::Target;
use std::fs;
use std::path::PathBuf;

// ---------------------------------------------------------------------------
// The round-trip property
// ---------------------------------------------------------------------------

/// How a text takes part in the round-trip property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Lexes clean and parses without an error: the whole tree round-trips.
    Complete,
    /// Lexes clean but the parse reports an error: the recovered tree (or
    /// the absence of one) and the diagnostics round-trip.
    Recovered,
    /// Has a lexical error: the weaker property.
    LexError,
}

/// The phrase of the one parse diagnostic that depends on layout: the
/// RobotWare 8 rule "each persistent declaration must stand alone on its
/// line" (`check_persistent_lines` in `src/target.rs`). The formatter puts
/// every declaration on its own line, so this diagnostic goes away.
const PERS_LINE_RULE: &str = "sharing its line with other code";

fn has_error(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|d| d.severity == Severity::Error)
}

/// A parse's diagnostics as a sorted multiset of `severity: message`, the
/// layout rule left out.
fn messages(diagnostics: &[Diagnostic]) -> Vec<String> {
    let mut out: Vec<String> = diagnostics
        .iter()
        .filter(|d| !d.message.contains(PERS_LINE_RULE))
        .map(|d| format!("{}: {}", d.severity, d.message))
        .collect();
    out.sort();
    out
}

fn stripped(module: Option<Module>) -> Option<Module> {
    module.map(|mut m| {
        strip_spans(&mut m);
        m
    })
}

/// Where two stripped trees first differ, read off their `Debug` text.
fn tree_difference(before: Option<&Module>, after: Option<&Module>) -> String {
    let (a, b) = (format!("{before:#?}"), format!("{after:#?}"));
    a.lines()
        .zip(b.lines())
        .enumerate()
        .find(|(_, (x, y))| x != y)
        .map_or_else(
            || {
                format!(
                    "one tree is a prefix of the other ({} and {} lines)",
                    a.lines().count(),
                    b.lines().count()
                )
            },
            |(i, (x, y))| {
                format!(
                    "line {} of the tree:\n    source:    {}\n    formatted: {}",
                    i + 1,
                    x.trim(),
                    y.trim()
                )
            },
        )
}

/// Check the round-trip property for `source` and the text the formatter
/// made of it. Returns the class the text falls in and every part of the
/// property that does not hold (empty: it round-trips).
fn round_trip(source: &str, formatted: &str, target: Option<&Target>) -> (Class, Vec<String>) {
    let mut problems = Vec::new();
    let before = parse(source, target);
    let after = parse(formatted, target);
    if format(formatted, target) != formatted {
        problems.push("the formatted text is not a fixpoint of the formatter".to_owned());
    }

    if !lexes_clean(source, target) {
        if !has_error(&after.diagnostics) {
            problems.push(
                "the source has a lexical error, but the formatted text parses without an error"
                    .to_owned(),
            );
        }
        return (Class::LexError, problems);
    }

    let had_error = has_error(&before.diagnostics);
    let class = if had_error {
        Class::Recovered
    } else {
        Class::Complete
    };
    let (messages_before, messages_after) =
        (messages(&before.diagnostics), messages(&after.diagnostics));
    if messages_before != messages_after {
        let only = |a: &[String], b: &[String]| {
            let mut rest = b.to_vec();
            let mut out = Vec::new();
            for m in a {
                match rest.iter().position(|r| r == m) {
                    Some(i) => {
                        rest.swap_remove(i);
                    }
                    None => out.push(format!("    {m}")),
                }
            }
            out.join("\n")
        };
        problems.push(format!(
            "formatting changed the parse diagnostics.\n  only for the source:\n{}\n  only for \
             the formatted text:\n{}",
            only(&messages_before, &messages_after),
            only(&messages_after, &messages_before)
        ));
    }
    if after
        .diagnostics
        .iter()
        .any(|d| d.message.contains(PERS_LINE_RULE))
    {
        problems.push(
            "the formatted text still has a PERS declaration sharing its line, which formatting \
             is expected to fix"
                .to_owned(),
        );
    }
    if !had_error && has_error(&after.diagnostics) {
        problems.push("the source parses without an error, the formatted text does not".to_owned());
    }
    let (tree_before, tree_after) = (stripped(before.module), stripped(after.module));
    if tree_before != tree_after {
        problems.push(format!(
            "formatting changed the syntax tree at {}",
            tree_difference(tree_before.as_ref(), tree_after.as_ref())
        ));
    }
    (class, problems)
}

/// "Round-trip property test (text → AST → text → AST) green over the whole
/// corpus" (M1 acceptance), in the reading the module docs state. Prints
/// how many file × target runs fell in each class; run with `--nocapture`
/// to read it.
#[test]
fn whole_corpus_round_trips() {
    let mut failures: Vec<String> = Vec::new();
    let (mut complete, mut recovered, mut lex_error) = (0usize, 0usize, 0usize);
    let (mut files, mut lex_error_files) = (0usize, 0usize);
    for kind in ["valid", "invalid"] {
        for (path, source) in corpus_files(kind) {
            files += 1;
            let name = file_name(&path);
            let listed = LEX_INVALID.contains(&name.as_str());
            if listed {
                lex_error_files += 1;
            }
            for target in targets(&path, &source) {
                let target = target.as_ref();
                let for_target = target_name(target);
                let formatted = format(&source, target);
                let (class, problems) = round_trip(&source, &formatted, target);
                match class {
                    Class::Complete => complete += 1,
                    Class::Recovered => recovered += 1,
                    Class::LexError => lex_error += 1,
                }
                // Which files get only the weaker property is pinned by
                // name: a file that starts or stops lexing clean must not
                // change class silently.
                if (class == Class::LexError) != listed {
                    failures.push(format!(
                        "{kind}/{name} for {for_target}: is {class:?}, but the list of \
                         lexically invalid files (LEX_INVALID in tests/common/mod.rs) says {}",
                        if listed {
                            "it has a lexical error"
                        } else {
                            "it lexes clean"
                        }
                    ));
                }
                if kind == "valid" && class != Class::Complete {
                    failures.push(format!(
                        "valid/{name} for {for_target}: a valid file must parse without an \
                         error, but is {class:?}"
                    ));
                }
                for problem in problems {
                    failures.push(format!(
                        "{kind}/{name} for {for_target}: {problem}\nFormatted text:\n{formatted}"
                    ));
                }
            }
        }
    }
    println!(
        "round-trip: complete {complete}, recovered {recovered}, lex-error {lex_error} (files x \
         targets)"
    );
    println!(
        "round-trip: {files} files, {} lex clean, {lex_error_files} with a lexical error",
        files - lex_error_files
    );
    assert!(
        failures.is_empty(),
        "{} round-trip problem(s):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    // Every part of the property was exercised, over the whole corpus.
    assert!(files >= 100, "corpus shrank? found only {files} files");
    assert_eq!(lex_error_files, LEX_INVALID.len(), "a listed file is gone");
    assert!(
        complete > 0 && recovered > 0 && lex_error > 0,
        "a class is empty: complete {complete}, recovered {recovered}, lex-error {lex_error}"
    );
}

const SMALL: &str = "MODULE m\nPROC p()\nx := 1;\nENDPROC\nENDMODULE\n";

/// The property holds for a well-formed pair, so the failures below are
/// caused by what each test changes.
#[test]
fn round_trip_accepts_what_the_formatter_writes() {
    let (class, problems) = round_trip(SMALL, &format_source(SMALL), None);
    assert_eq!(class, Class::Complete);
    assert_eq!(problems, Vec::<String>::new());
}

#[test]
fn round_trip_reports_a_changed_tree() {
    // A "formatter" that changes a number, and one that drops parentheses.
    let (_, problems) = round_trip(SMALL, &format_source(SMALL).replace("1;", "2;"), None);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("changed the syntax tree"),
        "{problems:?}"
    );
    assert!(problems[0].contains("value: 2.0"), "{problems:?}");

    let source = "MODULE m\nPROC p()\nx := (a + b);\nENDPROC\nENDMODULE\n";
    let dropped = format_source(source).replace("(a + b)", "a + b");
    let (_, problems) = round_trip(source, &dropped, None);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("changed the syntax tree")),
        "{problems:?}"
    );
}

#[test]
fn round_trip_reports_a_changed_recovered_tree() {
    // The source has a broken statement; a "formatter" that repaired it
    // would change both the tree and the diagnostics.
    let source = "MODULE m\nPROC p()\nx ?= 1;\ny := 2;\nENDPROC\nENDMODULE\n";
    let (class, problems) = round_trip(source, &format_source(source), None);
    assert_eq!(class, Class::Recovered);
    assert_eq!(problems, Vec::<String>::new());

    let repaired = format_source(source).replace("?=", ":=");
    let (class, problems) = round_trip(source, &repaired, None);
    assert_eq!(class, Class::Recovered);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("changed the parse diagnostics")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("changed the syntax tree")),
        "{problems:?}"
    );
}

#[test]
fn round_trip_reports_changed_diagnostics_when_the_tree_is_the_same() {
    // Under RobotWare 6 a character beyond ISO 8859-1 in a comment is an
    // error; comments are not in the tree, so only the diagnostics can show
    // that a "formatter" dropped this one.
    let rw6 = Target::parse("6.10.01").unwrap();
    let source = "MODULE m\n! a dash \u{2014} here\nPROC p()\nx := 1;\nENDPROC\nENDMODULE\n";
    let formatted = format(source, Some(&rw6));
    let (class, problems) = round_trip(source, &formatted, Some(&rw6));
    assert_eq!(class, Class::Recovered);
    assert_eq!(problems, Vec::<String>::new());

    let dropped = format(&source.replace("! a dash \u{2014} here\n", ""), Some(&rw6));
    assert!(!dropped.contains('\u{2014}'));
    let (_, problems) = round_trip(source, &dropped, Some(&rw6));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("changed the parse diagnostics"),
        "{problems:?}"
    );
}

#[test]
fn round_trip_exempts_only_the_pers_line_rule() {
    let rw8 = Target::parse("8.3").unwrap();
    let source = "MODULE m\nPERS num a := 1; PERS num b := 2;\nENDMODULE\n";
    let before = parse(source, Some(&rw8));
    assert!(
        before
            .diagnostics
            .iter()
            .any(|d| d.message.contains(PERS_LINE_RULE)),
        "the rule's message no longer holds the phrase this test file filters on: {:?}",
        before.diagnostics
    );
    // Formatting fixes the layout, and the property accepts that.
    let formatted = format(source, Some(&rw8));
    let (class, problems) = round_trip(source, &formatted, Some(&rw8));
    assert_eq!(class, Class::Recovered);
    assert_eq!(problems, Vec::<String>::new());
    // A "formatter" that left the line as it was is reported.
    let (_, problems) = round_trip(source, source, Some(&rw8));
    assert!(
        problems
            .iter()
            .any(|p| p.contains("still has a PERS declaration sharing its line")),
        "{problems:?}"
    );
}

#[test]
fn round_trip_reports_a_lost_lexical_error() {
    let source = "MODULE m\nPROC p()\nTPWrite \"never closed;\nENDPROC\nENDMODULE\n";
    let (class, problems) = round_trip(source, &format_source(source), None);
    assert_eq!(class, Class::LexError);
    assert_eq!(problems, Vec::<String>::new());
    // A "formatter" that closed the string.
    let (class, problems) = round_trip(source, &format_source(SMALL), None);
    assert_eq!(class, Class::LexError);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("parses without an error"),
        "{problems:?}"
    );
}

#[test]
fn round_trip_reports_a_text_that_is_not_a_fixpoint() {
    // Unformatted text handed in as "formatted".
    let source = "MODULE m\nPROC p()\nx:=1;\nENDPROC\nENDMODULE\n";
    let (_, problems) = round_trip(source, source, None);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("not a fixpoint"), "{problems:?}");
}

// That the stripper leaves no span behind in any corpus tree (so nothing
// positional is left for the comparison above to trip over, or to hide
// behind) is checked in `tests/normalize.rs`.

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

/// Hand-reviewed snapshots pin the exact layout: structural-equality tests
/// cannot see joined lines or wrong indentation, goldens can.
#[test]
fn golden_formatted_output() {
    for name in ["05-control-flow", "06-procedures-functions"] {
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("corpus")
            .join("valid")
            .join(format!("{name}.mod"));
        let src = fs::read_to_string(source).expect("corpus file");
        compare_or_bless(
            &golden_path(&format!("{name}.formatted.mod")),
            &format_source(&src),
        );
    }
}

#[test]
fn corpus_formatting_is_idempotent() {
    for kind in ["valid", "invalid"] {
        for (path, source) in corpus_files(kind) {
            for target in targets(&path, &source) {
                let target = target.as_ref();
                let once = format(&source, target);
                let twice = format(&once, target);
                assert_eq!(
                    once,
                    twice,
                    "{} does not reach a fixpoint after one format for {}",
                    path.display(),
                    target_name(target)
                );
            }
        }
    }
}

/// Under a RobotWare 6 target only reserved words are upper-cased: the
/// Break instruction and a variable named `continue` keep their spelling.
#[test]
fn robotware_6_formatting_keeps_names_that_robotware_8_reserves() {
    let rw6 = Target::parse("6.10.01").unwrap();
    let source = "MODULE m\nVAR bool continue:=FALSE;\nPROC p()\nif continue then\nBreak;\nendif\nENDPROC\nENDMODULE\n";
    let formatted = format(source, Some(&rw6));
    assert!(
        formatted.contains("VAR bool continue := FALSE;"),
        "{formatted}"
    );
    assert!(formatted.contains("        Break;"), "{formatted}");
    assert!(formatted.contains("IF continue THEN"), "{formatted}");
    // The union reads the same text with RobotWare 8 words.
    assert!(format_source(source).contains("BREAK;"));
}

proptest! {
    /// Formatting is total on arbitrary input.
    #[test]
    fn format_never_panics(source in ".{0,400}") {
        let _ = format_source(&source);
    }

    /// Formatting RAPID-ish token soup is idempotent (lex-clean input only:
    /// unterminated strings may legitimately merge following tokens).
    #[test]
    fn format_idempotent_on_token_soup(
        pieces in prop::collection::vec(
            prop::sample::select(vec![
                "MODULE", "ENDMODULE", "PROC", "ENDPROC", "IF", "THEN", "ENDIF",
                "WHILE", "DO", "ENDWHILE", "FOR", "FROM", "TO", "ENDFOR",
                "TEST", "CASE", "DEFAULT", "ENDTEST", "VAR", "CONST", "ERROR",
                "RETURN", "GOTO", "BREAK", "CONTINUE", "ALIAS", "TASK", "LOCAL",
                "PERS", ":=", ";", ",", ":", "(", ")", "[", "]",
                "{", "}", "\\", "|", "?", "+", "-", "*", "/", "<", ">", "<>", "=",
                "AND", "NOT", "x", "y", "p10", "num", "1", "2.5", "9E9", ".5",
                "0x1F", "\"s\"", "TRUE", "! note",
            ]),
            0..80,
        )
    ) {
        let source = pieces.join(" ");
        let once = format_source(&source);
        let twice = format_source(&once);
        prop_assert_eq!(once, twice);
    }
}
