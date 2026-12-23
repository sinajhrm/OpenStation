//! Formatter acceptance tests (M1): idempotence over the whole corpus, and
//! the round-trip property — `parse(format(s))` equals `parse(s)` as an AST,
//! spans aside — over every valid corpus file (docs/testing.md), once per
//! RobotWare target a file names (ADR-009; see `common`).

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

mod common;

use common::{corpus_files, format, parse, target_name, targets};
use proptest::prelude::*;
use rapid_core::ast::{Arg, Decl, Expr, Module, ParamGroup, Stmt};
use rapid_core::format::format_source;
use rapid_core::lexer::Span;
use rapid_core::target::Target;
use std::fs;
use std::path::PathBuf;

// ---------------------------------------------------------------------------
// Span stripping: structural AST equality ignores positions.
// ---------------------------------------------------------------------------

fn zs(span: &mut Span) {
    span.start = 0;
    span.end = 0;
}

fn strip_module(m: &mut Module) {
    zs(&mut m.span);
    zs(&mut m.name.span);
    for a in &mut m.attributes {
        zs(&mut a.span);
    }
    for d in &mut m.decls {
        strip_decl(d);
    }
}

fn strip_decl(d: &mut Decl) {
    match d {
        Decl::Data(data) => {
            zs(&mut data.span);
            zs(&mut data.ty.span);
            zs(&mut data.name.span);
            for e in &mut data.dims {
                strip_expr(e);
            }
            if let Some(e) = &mut data.init {
                strip_expr(e);
            }
        }
        Decl::Record(r) => {
            zs(&mut r.span);
            zs(&mut r.name.span);
            for (ty, name, span) in &mut r.components {
                zs(&mut ty.span);
                zs(&mut name.span);
                zs(span);
            }
        }
        Decl::Alias(a) => {
            zs(&mut a.span);
            zs(&mut a.base.span);
            zs(&mut a.name.span);
        }
        Decl::Routine(r) => {
            zs(&mut r.span);
            zs(&mut r.name.span);
            if let rapid_core::ast::RoutineKind::Func { ret } = &mut r.kind {
                zs(&mut ret.span);
            }
            for g in &mut r.params {
                let params = match g {
                    ParamGroup::Required(p) => std::slice::from_mut(p),
                    ParamGroup::Optional(ps) => ps.as_mut_slice(),
                };
                for p in params {
                    zs(&mut p.span);
                    zs(&mut p.ty.span);
                    zs(&mut p.name.span);
                }
            }
            for l in &mut r.locals {
                zs(&mut l.span);
                zs(&mut l.ty.span);
                zs(&mut l.name.span);
                for e in &mut l.dims {
                    strip_expr(e);
                }
                if let Some(e) = &mut l.init {
                    strip_expr(e);
                }
            }
            for s in &mut r.body {
                strip_stmt(s);
            }
            if let Some(b) = &mut r.backward {
                for s in b {
                    strip_stmt(s);
                }
            }
            if let Some((exprs, stmts)) = &mut r.error {
                for e in exprs {
                    strip_expr(e);
                }
                for s in stmts {
                    strip_stmt(s);
                }
            }
            if let Some(b) = &mut r.undo {
                for s in b {
                    strip_stmt(s);
                }
            }
        }
        Decl::Error(span) => zs(span),
        _ => {}
    }
}

fn strip_stmt(s: &mut Stmt) {
    match s {
        Stmt::Assign {
            target,
            value,
            span,
        } => {
            strip_expr(target);
            strip_expr(value);
            zs(span);
        }
        Stmt::Call { name, args, span } => {
            zs(&mut name.span);
            for a in args {
                strip_arg(a);
            }
            zs(span);
        }
        Stmt::If {
            arms,
            else_body,
            span,
            ..
        } => {
            for (cond, body) in arms {
                strip_expr(cond);
                for s in body {
                    strip_stmt(s);
                }
            }
            if let Some(body) = else_body {
                for s in body {
                    strip_stmt(s);
                }
            }
            zs(span);
        }
        Stmt::While { cond, body, span } => {
            strip_expr(cond);
            for s in body {
                strip_stmt(s);
            }
            zs(span);
        }
        Stmt::For {
            var,
            from,
            to,
            step,
            body,
            span,
        } => {
            zs(&mut var.span);
            strip_expr(from);
            strip_expr(to);
            if let Some(e) = step {
                strip_expr(e);
            }
            for s in body {
                strip_stmt(s);
            }
            zs(span);
        }
        Stmt::Test {
            subject,
            cases,
            default,
            span,
        } => {
            strip_expr(subject);
            for c in cases {
                for v in &mut c.values {
                    strip_expr(v);
                }
                for s in &mut c.body {
                    strip_stmt(s);
                }
                zs(&mut c.span);
            }
            if let Some(body) = default {
                for s in body {
                    strip_stmt(s);
                }
            }
            zs(span);
        }
        Stmt::Goto { label, span } => {
            zs(&mut label.span);
            zs(span);
        }
        Stmt::Label { name, span } => {
            zs(&mut name.span);
            zs(span);
        }
        Stmt::Return { value, span } => {
            if let Some(e) = value {
                strip_expr(e);
            }
            zs(span);
        }
        Stmt::Raise { error, span } => {
            if let Some(e) = error {
                strip_expr(e);
            }
            zs(span);
        }
        Stmt::Connect {
            interrupt,
            trap,
            span,
        } => {
            strip_expr(interrupt);
            zs(&mut trap.span);
            zs(span);
        }
        Stmt::Retry { span }
        | Stmt::TryNext { span }
        | Stmt::Break { span }
        | Stmt::Continue { span }
        | Stmt::Exit { span }
        | Stmt::Error { span } => zs(span),
        _ => {}
    }
}

fn strip_arg(a: &mut Arg) {
    match a {
        Arg::Positional(e) => strip_expr(e),
        Arg::Named { name, value, span } => {
            zs(&mut name.span);
            strip_expr(value);
            zs(span);
        }
        Arg::Switch { name, value, span } => {
            zs(&mut name.span);
            if let Some(e) = value {
                strip_expr(e);
            }
            zs(span);
        }
        Arg::Conditional { name, param, span } => {
            zs(&mut name.span);
            strip_expr(param);
            zs(span);
        }
        _ => {}
    }
}

fn strip_expr(e: &mut Expr) {
    match e {
        Expr::Num { span, .. }
        | Expr::Str { span, .. }
        | Expr::Bool { span, .. }
        | Expr::Error { span } => zs(span),
        Expr::Ref(id) => zs(&mut id.span),
        Expr::Call { name, args, span } => {
            zs(&mut name.span);
            for a in args {
                strip_arg(a);
            }
            zs(span);
        }
        Expr::Index {
            base,
            indices,
            span,
        } => {
            strip_expr(base);
            for i in indices {
                strip_expr(i);
            }
            zs(span);
        }
        Expr::Field { base, name, span } => {
            strip_expr(base);
            zs(&mut name.span);
            zs(span);
        }
        Expr::Unary { operand, span, .. } => {
            strip_expr(operand);
            zs(span);
        }
        Expr::Binary { lhs, rhs, span, .. } => {
            strip_expr(lhs);
            strip_expr(rhs);
            zs(span);
        }
        Expr::Aggregate { items, span } => {
            for i in items {
                strip_expr(i);
            }
            zs(span);
        }
        Expr::Paren { inner, span } => {
            strip_expr(inner);
            zs(span);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// Hand-reviewed snapshots pin the exact layout: structural-equality tests
/// cannot see joined lines or wrong indentation, goldens can.
#[test]
fn golden_formatted_output() {
    for name in ["05-control-flow", "06-procedures-functions"] {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
        let src = fs::read_to_string(
            root.join("corpus")
                .join("valid")
                .join(format!("{name}.mod")),
        )
        .expect("corpus file");
        let golden = fs::read_to_string(root.join("golden").join(format!("{name}.formatted.mod")))
            .expect("golden file");
        // Compare per-line so a failure names the first diverging line.
        let formatted = format_source(&src);
        for (i, (got, want)) in formatted.lines().zip(golden.lines()).enumerate() {
            assert_eq!(got, want, "{name}: first difference at line {}", i + 1);
        }
        assert_eq!(
            formatted.lines().count(),
            golden.lines().count(),
            "{name}: line counts differ"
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

#[test]
fn corpus_format_preserves_the_parse() {
    for (path, source) in corpus_files("valid") {
        for target in targets(&path, &source) {
            assert_format_preserves_the_parse(&path, &source, target.as_ref());
        }
    }
}

fn assert_format_preserves_the_parse(
    path: &std::path::Path,
    source: &str,
    target: Option<&Target>,
) {
    let for_target = target_name(target);
    let before = parse(source, target);
    assert!(
        before.diagnostics.is_empty(),
        "{} must parse clean pre-format for {for_target}",
        path.display()
    );
    let formatted = format(source, target);
    let after = parse(&formatted, target);
    assert!(
        after.diagnostics.is_empty(),
        "{} no longer parses clean for {for_target} after formatting:\n{formatted}",
        path.display()
    );
    let mut m1 = before.module.expect("module before");
    let mut m2 = after.module.expect("module after");
    strip_module(&mut m1);
    strip_module(&mut m2);
    assert_eq!(
        m1,
        m2,
        "{}: formatting for {for_target} changed the AST.\nFormatted text:\n{formatted}",
        path.display()
    );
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
