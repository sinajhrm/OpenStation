//! Property tests for the parser (docs/testing.md): totality on arbitrary
//! input, and "no diagnostics ⇒ a module came back".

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
