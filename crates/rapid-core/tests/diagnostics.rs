//! Diagnostic hygiene over the whole corpus (M1 acceptance: "every
//! diagnostic carries a span and caret snippet").
//!
//! For every corpus file and every RobotWare target it names, the
//! diagnostics of **all** stages are collected (parse, then check on
//! whatever tree the parse recovered, then lowering when the parse had no
//! error), not only those of the first stage that complains. Each one must
//! point at real text and render as `file:line:col: severity: message` plus
//! the source line and a caret line with the caret under the right
//! character. The rendered diagnostics of every invalid file are pinned in
//! one snapshot, `tests/golden/invalid-diagnostics.txt`
//! (`OPENSTATION_BLESS=1` rewrites it after a deliberate change).

#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::print_stdout
)]

mod common;

use common::{
    check, compare_or_bless, corpus_files, file_name, golden_difference, golden_path, parse,
    target_name, targets,
};
use rapid_core::diag::{Diagnostic, LineIndex, Severity};
use rapid_core::lexer::Span;
use rapid_core::lower::lower_module;
use rapid_core::target::Target;

/// Messages that only a bug in OpenStation produces (`parser.rs`,
/// `check.rs`, `lower.rs`). No input may ever show one.
const INTERNAL_ERRORS: &[&str] = &[
    "internal parser failure",
    "internal checker failure",
    "internal lowering error",
];

/// The diagnostics of every stage, in stage order and, within a stage, in
/// source order.
fn all_stage_diagnostics(source: &str, target: Option<&Target>) -> Vec<Diagnostic> {
    fn in_source_order(mut diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
        diagnostics.sort_by_key(|d| (d.span.start, d.span.end));
        diagnostics
    }
    let parsed = parse(source, target);
    let parse_failed = parsed
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error);
    let mut all = in_source_order(parsed.diagnostics);
    if let Some(module) = &parsed.module {
        // The checker is total on recovered trees.
        all.extend(in_source_order(check(module, target)));
        if !parse_failed {
            all.extend(in_source_order(lower_module(module).diagnostics));
        }
    }
    all
}

/// Everything wrong with one diagnostic of `source`; empty when it meets
/// the bar.
fn hygiene_problems(name: &str, source: &str, d: &Diagnostic) -> Vec<String> {
    let mut problems = Vec::new();
    let Span { start, end } = d.span;
    let span_ok = start <= end
        && end <= source.len()
        && source.is_char_boundary(start)
        && source.is_char_boundary(end);
    if !span_ok {
        problems.push(format!(
            "its span {start}..{end} is not a range of whole characters inside the {} bytes of \
             the source",
            source.len()
        ));
    }
    for internal in INTERNAL_ERRORS {
        if d.message.contains(internal) {
            problems.push(format!("it is an internal error ('{internal}')"));
        }
    }
    if d.message.is_empty() {
        problems.push("its message is empty".to_owned());
    }
    if d.message.contains(['\n', '\r']) {
        problems.push("its message holds a line break".to_owned());
    }
    if d.message.ends_with(char::is_whitespace) {
        problems.push("its message ends with white space".to_owned());
    }
    // Rendering is total, whatever the span.
    let index = LineIndex::new(source);
    let rendered = d.render(name, source, &index);
    if span_ok {
        problems.extend(render_problems(&rendered, name, source, &index, d));
    }
    problems
}

/// Check a rendered diagnostic against the documented form. `d.span` must
/// be a range of whole characters inside `source`.
fn render_problems(
    rendered: &str,
    name: &str,
    source: &str,
    index: &LineIndex,
    d: &Diagnostic,
) -> Vec<String> {
    let lines: Vec<&str> = rendered.split('\n').collect();
    let [header, text_line, caret_line] = lines.as_slice() else {
        return vec![format!(
            "its rendered form has {} line(s), not the header, the source line and the caret line",
            lines.len()
        )];
    };
    let mut problems = Vec::new();
    let (line, col) = index.line_col(source, d.span.start);
    let want_header = format!("{name}:{line}:{col}: {}: {}", d.severity, d.message);
    if *header != want_header {
        problems.push(format!("its header is '{header}', not '{want_header}'"));
    }
    let text = index.line_text(source, line);
    let want_text = format!("    {}", text.trim_end());
    if *text_line != want_text {
        problems.push(format!(
            "its source line is '{text_line}', not '{want_text}'"
        ));
    }

    // The caret line: four spaces, a pad, '^', then only '~'.
    let Some(body) = caret_line.strip_prefix("    ") else {
        problems.push(format!(
            "its caret line '{caret_line}' is not indented by four spaces"
        ));
        return problems;
    };
    let Some(caret_at) = body.find('^') else {
        problems.push(format!("its caret line '{caret_line}' has no caret"));
        return problems;
    };
    let (pad, run) = body.split_at(caret_at);
    // The pad stands under the characters before the span: as many as the
    // column says, a tab under a tab and a space under anything else.
    let line_start = index.line_start(line);
    let before = source.get(line_start..d.span.start).unwrap_or("");
    let want_pad: String = before
        .chars()
        .map(|c| if c == '\t' { '\t' } else { ' ' })
        .collect();
    if pad.chars().count() != col - 1 {
        problems.push(format!(
            "its caret is in column {}, but the header says column {col}",
            pad.chars().count() + 1
        ));
    }
    if pad != want_pad {
        problems.push(format!(
            "its caret pad is {pad:?}, not {want_pad:?} (a tab under each tab, a space under \
             any other character)"
        ));
    }
    // The run underlines the span's characters on this line.
    let tildes = run.get(1..).unwrap_or("");
    if !tildes.chars().all(|c| c == '~') {
        problems.push(format!(
            "its caret line '{caret_line}' has something other than '~' after the caret"
        ));
    }
    let line_end = line_start + text.len();
    let on_line = source
        .get(d.span.start..d.span.end.min(line_end))
        .map_or(0, |s| s.chars().count())
        .max(1);
    if tildes.chars().count() + 1 != on_line {
        problems.push(format!(
            "its caret run is {} wide, but the span covers {on_line} character(s) of the line",
            tildes.chars().count() + 1
        ));
    }
    problems
}

/// The hygiene problems of every diagnostic of `source`, each prefixed with
/// the rendered diagnostic it is about, and the number of diagnostics.
fn problems_of(name: &str, source: &str, target: Option<&Target>) -> (usize, Vec<String>) {
    let index = LineIndex::new(source);
    let diagnostics = all_stage_diagnostics(source, target);
    let mut problems = Vec::new();
    for d in &diagnostics {
        for problem in hygiene_problems(name, source, d) {
            problems.push(format!("{problem}:\n{}", d.render(name, source, &index)));
        }
    }
    (diagnostics.len(), problems)
}

#[test]
fn every_diagnostic_has_a_span_and_caret() {
    let mut failures: Vec<String> = Vec::new();
    let (mut runs, mut invalid_runs, mut checked) = (0usize, 0usize, 0usize);
    for kind in ["valid", "invalid"] {
        for (path, source) in corpus_files(kind) {
            let name = file_name(&path);
            for target in targets(&path, &source) {
                let target = target.as_ref();
                let for_target = target_name(target);
                runs += 1;
                let (count, problems) = problems_of(&name, &source, target);
                checked += count;
                for problem in problems {
                    failures.push(format!("{kind}/{name} for {for_target}: {problem}"));
                }
                if kind == "valid" {
                    if count != 0 {
                        failures.push(format!(
                            "valid/{name} for {for_target}: a valid file must produce no \
                             diagnostic in any stage, but produced {count}"
                        ));
                    }
                } else {
                    invalid_runs += 1;
                    if count == 0 {
                        failures.push(format!(
                            "invalid/{name} for {for_target}: no stage reports anything"
                        ));
                    }
                }
            }
        }
    }
    println!(
        "diagnostics: {checked} checked over {runs} files x targets ({invalid_runs} of them \
         invalid files)"
    );
    assert!(
        failures.is_empty(),
        "{} diagnostic problem(s):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    assert!(runs >= 100, "corpus shrank? only {runs} files x targets");
    assert!(
        checked >= invalid_runs && invalid_runs >= 52,
        "too little was checked: {checked} diagnostics over {invalid_runs} invalid runs"
    );
}

/// The corpus has no tab and little text beyond ASCII, so the caret rules
/// that depend on them are checked here, on real diagnostics of small
/// broken modules: tab indentation, wide characters before and inside the
/// span, CRLF line ends, a missing final line break, and input that is
/// empty or only white space (the end-of-file diagnostic at `len..len`).
#[test]
fn hygiene_holds_for_tabs_wide_characters_and_empty_input() {
    let long_name = "é".repeat(40);
    let sources = [
        "MODULE m\n\tPROC p()\n\t\tx ?= 1;\n\tENDPROC\nENDMODULE\n".to_owned(),
        "MODULE m\n\tPROC p()\n\t x\t?=\t1;\n\tENDPROC\nENDMODULE\n".to_owned(),
        "MODULE m\nPROC p()\n    s := \"åäö\" ?= \"ÿ\";\nENDPROC\nENDMODULE\n".to_owned(),
        format!("MODULE m\n\tVAR num {long_name} := 1;\nENDMODULE\n"),
        "MODULE m\r\n\tPROC p()\r\n\t\tx ?= 1;\r\n\tENDPROC\r\nENDMODULE\r\n".to_owned(),
        "MODULE m\n\tPROC p()\n\t\tx := 1".to_owned(),
        "MODULE m\n\tPROC p()\n\t\tTPWrite \"never closed;\n\tENDPROC\nENDMODULE\n".to_owned(),
        String::new(),
        "\n".to_owned(),
        "\t\r\n".to_owned(),
        "MODULE m\n".to_owned(),
    ];
    let rw6 = Target::parse("6.10.01").unwrap();
    for source in &sources {
        for target in [None, Some(&rw6)] {
            let (count, problems) = problems_of("t.mod", source, target);
            assert!(count > 0, "{source:?} must produce a diagnostic");
            assert_eq!(problems, Vec::<String>::new(), "{source:?}");
        }
    }
    // The over-long name is underlined by its characters, not its bytes.
    let source = &sources[3];
    let rendered: Vec<String> = all_stage_diagnostics(source, None)
        .iter()
        .map(|d| d.render("t.mod", source, &LineIndex::new(source)))
        .collect();
    let caret = format!("    \t        ^{}", "~".repeat(39));
    assert!(rendered.iter().any(|r| r.ends_with(&caret)), "{rendered:?}");
}

fn diagnostic(start: usize, end: usize, message: &str) -> Diagnostic {
    Diagnostic::error(Span { start, end }, message)
}

/// The checks above can fail: each rule rejects a diagnostic made to break
/// it, and accepts the same diagnostic made well.
#[test]
fn hygiene_rules_reject_bad_diagnostics() {
    let source = "MODULE m\n    x := \"é\";\nENDMODULE\n";
    let x = source.find('x').unwrap();
    let inside_e = source.find('é').unwrap() + 1;
    let problems = |d: &Diagnostic| hygiene_problems("t.mod", source, d).join("; ");

    assert_eq!(problems(&diagnostic(x, x + 1, "a clear message")), "");
    assert_eq!(
        problems(&diagnostic(source.len(), source.len(), "at the end")),
        ""
    );

    assert!(problems(&diagnostic(x + 1, x, "m")).contains("its span"));
    assert!(problems(&diagnostic(x, source.len() + 1, "m")).contains("its span"));
    assert!(problems(&diagnostic(x, inside_e, "m")).contains("its span"));
    assert!(problems(&diagnostic(inside_e, inside_e + 1, "m")).contains("its span"));
    assert!(
        problems(&diagnostic(
            0,
            0,
            "internal parser failure on this file — please report it"
        ))
        .contains("internal error")
    );
    assert!(
        problems(&diagnostic(x, x + 1, "internal lowering error: no block"))
            .contains("internal error")
    );
    assert!(problems(&diagnostic(x, x + 1, "")).contains("message is empty"));
    assert!(problems(&diagnostic(x, x + 1, "two\nlines")).contains("line break"));
    assert!(problems(&diagnostic(x, x + 1, "trailing ")).contains("ends with white space"));
}

#[test]
fn render_check_rejects_a_wrong_rendering() {
    let source = "MODULE m\n\tx ?= \"åäö\";\nENDMODULE\n";
    let index = LineIndex::new(source);
    let start = source.find("åäö").unwrap();
    let d = diagnostic(start, start + "åäö".len(), "m");
    let problems =
        |rendered: &str| render_problems(rendered, "t.mod", source, &index, &d).join("; ");
    let header = "t.mod:2:8: error: m";
    let text = "    \tx ?= \"åäö\";";

    // The right form, which is also what `render` gives.
    let good = format!("{header}\n{text}\n    \t      ^~~");
    assert_eq!(problems(&good), "");
    assert_eq!(d.render("t.mod", source, &index), good);

    // No caret line; an extra line.
    assert!(problems(&format!("{header}\n{text}")).contains("2 line(s)"));
    assert!(problems(&format!("{good}\n")).contains("4 line(s)"));
    // A wrong position in the header, a wrong source line.
    assert!(problems(&good.replace("2:8", "2:9")).contains("its header"));
    assert!(problems(&good.replace("x ?=", "x :=")).contains("its source line"));
    // The pad made of spaces only (the old form): right count, wrong under
    // the tab.
    let spaces = format!("{header}\n{text}\n           ^~~");
    assert!(problems(&spaces).contains("its caret pad"));
    assert!(!problems(&spaces).contains("in column"));
    // The caret one column off.
    let shifted = format!("{header}\n{text}\n    \t       ^~~");
    assert!(problems(&shifted).contains("in column 9"));
    // The run counted in bytes (the old form), and a run of other characters.
    let bytes = format!("{header}\n{text}\n    \t      ^~~~~~");
    assert!(problems(&bytes).contains("its caret run is 6 wide"));
    let other = format!("{header}\n{text}\n    \t      ^^^");
    assert!(problems(&other).contains("other than '~'"));
    // No caret at all, no indentation.
    assert!(problems(&format!("{header}\n{text}\n    \t      ")).contains("no caret"));
    assert!(problems(&format!("{header}\n{text}\n\t^~~")).contains("four spaces"));
}

/// The rendered diagnostics of every invalid corpus file, all stages, per
/// target: one reviewed snapshot, so a changed message, position or caret
/// shows up as a diff.
#[test]
fn invalid_corpus_diagnostics_match_snapshot() {
    let mut text = String::new();
    for (path, source) in corpus_files("invalid") {
        let name = file_name(&path);
        let index = LineIndex::new(&source);
        for target in targets(&path, &source) {
            let target = target.as_ref();
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("== {name} for {} ==\n", target_name(target)));
            for d in all_stage_diagnostics(&source, target) {
                text.push_str(&d.render(&name, &source, &index));
                text.push('\n');
            }
        }
    }
    compare_or_bless(&golden_path("invalid-diagnostics.txt"), &text);
}

#[test]
fn golden_difference_names_the_first_differing_line() {
    assert_eq!(golden_difference("a\nb\n", "a\nb\n"), None);
    // Line endings of the checkout do not count.
    assert_eq!(golden_difference("a\r\nb\r\n", "a\nb\n"), None);
    assert_eq!(
        golden_difference("a\nb\nc\n", "a\nB\nc\n").as_deref(),
        Some("first difference at line 2:\n  want: b\n  got:  B")
    );
    // White space at a line's end counts: the caret snippets depend on it.
    assert!(golden_difference("a\n    \n", "a\n\n").is_some());
    let shorter = golden_difference("a\nb\nc\n", "a\n").unwrap();
    assert!(
        shorter.contains("the golden file has 2 more line(s), from line 2"),
        "{shorter}"
    );
    let longer = golden_difference("a\n", "a\nb\n").unwrap();
    assert!(
        longer.contains("the output has 1 more line(s), from line 2"),
        "{longer}"
    );
}
