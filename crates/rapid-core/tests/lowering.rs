//! Lowering acceptance tests (M1 / ADR-006): every valid corpus file lowers
//! cleanly to structurally sound IR; recovered parses are refused; lowering is
//! total on arbitrary input.

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

mod common;

use common::{check, corpus_files, parse, target_name, targets};
use proptest::prelude::*;
use rapid_core::lower::lower_module;
use rapid_core::parser::parse_module;
use std::fs;
use std::path::PathBuf;

/// The full M1 pipeline over every valid corpus file, once per RobotWare
/// target it names: parse clean, check clean, lower clean, and the IR
/// passes structural validation.
#[test]
fn valid_corpus_lowers_to_sound_ir() {
    let files = corpus_files("valid");
    assert!(files.len() >= 39, "corpus unexpectedly small");
    for (path, source) in files {
        for target in targets(&path, &source) {
            let target = target.as_ref();
            let for_target = target_name(target);
            let parsed = parse(&source, target);
            assert!(
                parsed.diagnostics.is_empty(),
                "{} must parse clean for {for_target}",
                path.display()
            );
            let module = parsed.module.expect("module");
            assert!(
                check(&module, target).is_empty(),
                "{} must check clean for {for_target}",
                path.display()
            );
            let lowered = lower_module(&module);
            assert!(
                lowered.diagnostics.is_empty(),
                "{} must lower clean for {for_target}, got: {:?}",
                path.display(),
                lowered.diagnostics
            );
            let ir = lowered.module.expect("lowered module");
            let violations = program_ir::validate::validate(&ir);
            assert!(
                violations.is_empty(),
                "{} produced structurally unsound IR for {for_target}:\n{}",
                path.display(),
                violations.join("\n")
            );
        }
    }
}

/// Files whose parse recovers with AST `Error` nodes — skipped text, or the
/// marker an inserted ENDIF / THEN / TO / ':' / ENDPROC leaves — must be
/// refused by lowering: with diagnostics, never silently.
#[test]
fn recovered_parses_are_refused() {
    for name in [
        "94-missing-endif.mod",
        "95-broken-declaration.mod",
        "96-missing-endproc.mod",
        "97-elseif-without-then.mod",
        "98-for-missing-to.mod",
        "99-case-missing-colon.mod",
    ] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("corpus")
            .join("invalid")
            .join(name);
        let source = fs::read_to_string(&path).expect("corpus file");
        let parsed = parse_module(&source);
        assert!(
            !parsed.diagnostics.is_empty(),
            "{name} must have parse errors"
        );
        let module = parsed.module.expect("recovered module");
        let lowered = lower_module(&module);
        assert!(
            lowered.module.is_none(),
            "{name} must be refused by lowering"
        );
        assert!(!lowered.diagnostics.is_empty());
    }
}

/// Hand-reviewed golden IR dump: pins name resolution, jump layout and the
/// FOR/TEST scaffolds over a real corpus file.
#[test]
fn golden_ir_dump() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let source = fs::read_to_string(
        root.join("corpus")
            .join("valid")
            .join("05-control-flow.mod"),
    )
    .expect("corpus file");
    let golden = fs::read_to_string(root.join("golden").join("05-control-flow.ir.txt"))
        .expect("golden file");
    let parsed = parse_module(&source);
    assert!(parsed.diagnostics.is_empty());
    let lowered = lower_module(&parsed.module.expect("module"));
    assert!(lowered.diagnostics.is_empty(), "{:?}", lowered.diagnostics);
    let text = program_ir::text::module_to_text(&lowered.module.expect("ir"));
    for (i, (got, want)) in text.lines().zip(golden.lines()).enumerate() {
        assert_eq!(got, want, "first difference at line {}", i + 1);
    }
    assert_eq!(
        text.lines().count(),
        golden.lines().count(),
        "line counts differ"
    );
}

proptest! {
    /// Lowering is total on whatever the parser produces, recovered or not.
    #[test]
    fn lowering_never_panics(source in ".{0,400}") {
        let parsed = parse_module(&source);
        if let Some(module) = parsed.module {
            let _ = lower_module(&module);
        }
    }

    /// RAPID-ish token soup: parse, and when a module comes out, lowering
    /// stays total and any produced IR is structurally sound.
    #[test]
    fn soup_lowers_totally_and_soundly(
        pieces in prop::collection::vec(
            prop::sample::select(vec![
                "MODULE", "ENDMODULE", "PROC", "ENDPROC", "IF", "THEN", "ENDIF",
                "WHILE", "DO", "ENDWHILE", "FOR", "FROM", "TO", "STEP", "ENDFOR",
                "TEST", "CASE", "DEFAULT", "ENDTEST", "VAR", "CONST", "ERROR",
                "RETURN", "GOTO", "RETRY", "EXIT", "BREAK", "CONTINUE", "ALIAS",
                "MoveJ", "Set", "WaitTime",
                ":=", ";", ",", ":", "(", ")", "[", "]", "{", "}", "\\", "|", "?",
                "+", "-", "*", "/", "<", ">", "=", "AND", "NOT",
                "x", "y", "p10", "num", "1", "2.5", "\"s\"", "TRUE",
            ]),
            0..60,
        )
    ) {
        let source = pieces.join(" ");
        let parsed = parse_module(&source);
        if let Some(module) = parsed.module {
            let lowered = lower_module(&module);
            if let Some(ir) = lowered.module {
                let violations = program_ir::validate::validate(&ir);
                prop_assert!(violations.is_empty(), "unsound IR from: {source}\n{violations:?}");
            }
        }
    }
}
