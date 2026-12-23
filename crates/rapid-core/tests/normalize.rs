//! The public span stripper (`rapid_core::ast::normalize`) leaves no span
//! behind: in a module that uses every node kind, in the recovered tree of
//! a broken file, and in every tree the corpus yields.
//!
//! "No span behind" is read off the trees' `Debug` text by one helper,
//! `common::spans_left`, which does not share the stripper's walk. What the
//! stripper keeps and what it makes equal is tested beside it, in the unit
//! tests of `src/ast/normalize.rs`.

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

mod common;

use common::{corpus_files, parse, spans_left, targets};
use rapid_core::ast::normalize::strip_spans;
use rapid_core::parser::parse_module;

/// A module using every node kind the parser builds from valid text.
const EVERYTHING: &str = "MODULE m(SYSMODULE, NOSTEPIN)\n\
    RECORD pair\n\
    num a;\n\
    num b;\n\
    ENDRECORD\n\
    ALIAS num level;\n\
    LOCAL CONST num limit{2} := [1, 2];\n\
    TASK PERS num shared := 0;\n\
    VAR intnum irq;\n\
    VAR pair pr;\n\
    FUNC num f(num x, \\switch on | num off, INOUT num arr{*})\n\
    VAR num t := 1;\n\
    t := -x + (limit{1} * pr.a) / 2;\n\
    IF Present(on) AND NOT x > 1 RETURN t;\n\
    RETURN f(x \\on, arr);\n\
    ERROR (1, 2)\n\
    RAISE 3;\n\
    ENDFUNC\n\
    PROC p(\\num opt)\n\
    VAR num i;\n\
    CONNECT irq WITH t1;\n\
    FOR k FROM 1 TO 10 STEP 2 DO\n\
    i := i + k;\n\
    ENDFOR\n\
    WHILE i > 0 DO\n\
    i := i - 1;\n\
    ENDWHILE\n\
    TEST i\n\
    CASE 1, 2:\n\
    q \\opt ? opt;\n\
    DEFAULT:\n\
    EXIT;\n\
    ENDTEST\n\
    IF i = 1 THEN\n\
    GOTO done;\n\
    ELSEIF i = 2 THEN\n\
    q a := \"text\" \\opt := TRUE;\n\
    ELSE\n\
    RAISE;\n\
    ENDIF\n\
    done:\n\
    RETURN;\n\
    BACKWARD\n\
    i := 0;\n\
    ERROR\n\
    RETRY;\n\
    TRYNEXT;\n\
    UNDO\n\
    i := 0;\n\
    ENDPROC\n\
    TRAP t1\n\
    WHILE TRUE DO\n\
    BREAK;\n\
    CONTINUE;\n\
    ENDWHILE\n\
    ENDTRAP\n\
    ENDMODULE\n";

#[test]
fn strip_spans_leaves_no_span_behind() {
    let outcome = parse_module(EVERYTHING);
    assert!(
        outcome.diagnostics.is_empty(),
        "the test text must parse clean: {:?}",
        outcome.diagnostics
    );
    let mut module = outcome.module.expect("a module");
    // The text really exercises the node kinds: the count is a floor that a
    // much smaller tree would not reach.
    let before = spans_left(&module);
    assert!(before.len() > 150, "only {} spans", before.len());
    strip_spans(&mut module);
    assert_eq!(spans_left(&module), Vec::<String>::new());
}

#[test]
fn strip_spans_zeroes_recovered_error_nodes() {
    // A broken statement, a broken expression and a broken declaration.
    let text = "MODULE m\nVAR num;\nPROC p()\nx ?= 1;\ny := (1 + );\nENDPROC\nENDMODULE\n";
    let outcome = parse_module(text);
    assert!(!outcome.diagnostics.is_empty());
    let mut module = outcome.module.expect("a recovered module");
    let debug = format!("{module:?}");
    for node in ["Error(Span {", "Error { span"] {
        assert!(debug.contains(node), "no '{node}' node in {debug}");
    }
    strip_spans(&mut module);
    assert_eq!(spans_left(&module), Vec::<String>::new());
}

/// The stripper zeroes every span of every tree the corpus yields, the
/// recovered ones with their `Error` nodes included: nothing positional is
/// left for the round-trip comparison (`tests/format_roundtrip.rs`) to trip
/// over, or to hide behind.
#[test]
fn strip_spans_zeroes_every_span_in_the_corpus() {
    let (mut trees, mut with_error_nodes) = (0usize, 0usize);
    for kind in ["valid", "invalid"] {
        for (path, source) in corpus_files(kind) {
            for target in targets(&path, &source) {
                let Some(mut module) = parse(&source, target.as_ref()).module else {
                    continue;
                };
                trees += 1;
                assert!(
                    !spans_left(&module).is_empty(),
                    "{}: a parsed tree has spans",
                    path.display()
                );
                strip_spans(&mut module);
                assert_eq!(
                    spans_left(&module),
                    Vec::<String>::new(),
                    "{}: spans left after stripping",
                    path.display()
                );
                // `Decl::Error(span)`, `Stmt::Error { span }`, `Expr::Error { span }`.
                let debug = format!("{module:?}");
                if debug.contains("Error(Span") || debug.contains("Error { span") {
                    with_error_nodes += 1;
                }
            }
        }
    }
    assert!(trees >= 100, "only {trees} trees");
    assert!(with_error_nodes > 0, "no recovered tree in the corpus");
}
