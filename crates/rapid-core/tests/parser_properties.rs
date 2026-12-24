//! Property tests for the parser (docs/testing.md): totality on arbitrary
//! input, and "no diagnostics ⇒ a module came back"; and a guard on the
//! grammar's source against the shape that leaked it on every parse.

#![allow(clippy::panic, clippy::expect_used)]

use proptest::prelude::*;
use rapid_core::parser::parse_module;

proptest! {
    /// The parser is total: any string at all produces an outcome, never a
    /// panic or a crash.
    #[test]
    fn parser_never_panics_on_arbitrary_input(source in ".{0,400}") {
        let _ = parse_module(&source);
    }

    /// Token soup made of RAPID-ish fragments cannot panic the parser either,
    /// and a clean parse always carries a module.
    #[test]
    fn parser_is_total_on_rapid_token_soup(
        pieces in prop::collection::vec(
            prop::sample::select(vec![
                "MODULE", "ENDMODULE", "PROC", "ENDPROC", "IF", "THEN", "ENDIF",
                "WHILE", "DO", "ENDWHILE", "FOR", "FROM", "TO", "STEP", "ENDFOR",
                "TEST", "CASE", "DEFAULT", "ENDTEST", "VAR", "PERS", "CONST",
                "RETURN", "RAISE", "GOTO", "BREAK", "CONTINUE", "ALIAS", "TASK",
                "LOCAL", ":=", ";", ",", ":", "(", ")", "[",
                "]", "{", "}", "\\", "|", "?", "+", "-", "*", "/", "<", ">", "<>",
                "<=", ">=", "=", "AND", "OR", "XOR", "NOT", "DIV", "MOD",
                "x", "y", "p10", "v1000", "tool0", "num", "bool", "1", "2.5",
                "9E9", "\"s\"", "TRUE", "FALSE", "MoveJ", "main",
            ]),
            0..120,
        )
    ) {
        let source = pieces.join(" ");
        let out = parse_module(&source);
        if out.diagnostics.is_empty() {
            prop_assert!(
                out.module.is_some(),
                "no diagnostics but no module either on: {source}"
            );
        }
    }
}

/// The grammar is built on every parse, so it must not hold itself alive.
/// chumsky 0.14's declared recursive parser keeps a strong handle to itself
/// (`RecursiveInner::Owned(Rc<..>)`), and used inside the grammar it defines
/// it formed a reference cycle that leaked the grammar on every call; the
/// handle `recursive(|p| ..)` passes in is weak. A cheap guard beside the
/// allocation count of `tests/parse_no_leak.rs` (docs/decisions.md, package
/// M1-a7).
#[test]
fn parser_source_declares_no_recursive_parser() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("parser.rs");
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let found: Vec<usize> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("Recursive::declare"))
        .map(|(i, _)| i + 1)
        .collect();
    assert!(
        found.is_empty(),
        "{} uses `Recursive::declare` at line(s) {found:?}: a declared recursive parser holds \
         a strong handle to itself and leaks the grammar on every parse; build the inner \
         grammar inside `recursive(|p| ..)` over the weak handle it passes in",
        path.display()
    );
}
