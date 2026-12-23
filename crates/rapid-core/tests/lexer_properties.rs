//! Property-based lexer guarantees (`docs/testing.md`): totality and
//! losslessness over arbitrary input, not just the corpus.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use proptest::prelude::*;
use rapid_core::lexer::{TokenKind, lex};

proptest! {
    /// Any string whatsoever: the lexer must not panic, must tile the input
    /// with contiguous spans, and must round-trip byte-for-byte.
    #[test]
    fn lexing_is_total_and_lossless(source in ".*") {
        let tokens = lex(&source);
        let mut pos = 0;
        for t in &tokens {
            prop_assert_eq!(t.span.start, pos, "gap/overlap at byte {}", pos);
            prop_assert!(t.span.end > t.span.start, "empty token at {}", pos);
            pos = t.span.end;
        }
        prop_assert_eq!(pos, source.len(), "tokens do not cover the input");
        let rebuilt: String = tokens.iter().map(|t| t.text(&source)).collect();
        prop_assert_eq!(rebuilt, source);
    }

    /// RAPID-ish token soup (identifiers, numbers, strings, punctuation,
    /// keywords in mixed case) must lex with no error tokens.
    #[test]
    fn plausible_rapid_text_lexes_cleanly(
        parts in prop::collection::vec(
            prop_oneof![
                "[A-Za-z][A-Za-z0-9_]{0,8}",                  // identifiers/keywords
                // Numbers in every form of kernel §2.5. Exponents stay at two
                // digits: beyond the IEEE 754 range a literal is a lexical
                // error (NumberOutOfRange), which this property excludes.
                "[0-9]{1,5}(\\.[0-9]{0,4})?([Ee][+-]?[0-9]{1,2})?",
                "\\.[0-9]{1,4}([Ee][+-]?[0-9]{1,2})?",
                "0[xX][0-9A-Fa-f]{1,6}|0[oO][0-7]{1,6}|0[bB][01]{1,8}|0[dD][0-9]{1,5}",
                "\"[a-zA-Z0-9 _]{0,10}\"",                   // strings
                Just(":=".to_owned()),
                Just("<>".to_owned()),
                Just("<=".to_owned()),
                Just(">=".to_owned()),
                prop::sample::select(vec![
                    "+", "-", "*", "/", "(", ")", "[", "]", "{", "}",
                    ",", ";", ":", ".", "<", ">", "=", "\\", "|", "?", "%",
                ]).prop_map(str::to_owned),
            ],
            0..64,
        )
    ) {
        // Join with spaces so adjacent parts cannot merge into new tokens.
        let source = parts.join(" ");
        let tokens = lex(&source);
        for t in &tokens {
            prop_assert!(
                !matches!(t.kind, TokenKind::Error(_)),
                "error token {:?} on {:?} in {:?}",
                t.kind,
                t.text(&source),
                source
            );
        }
        let rebuilt: String = tokens.iter().map(|t| t.text(&source)).collect();
        prop_assert_eq!(rebuilt, source);
    }
}
