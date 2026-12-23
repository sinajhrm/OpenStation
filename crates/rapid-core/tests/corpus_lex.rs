//! Corpus-driven lexer tests: every `valid/` file lexes with zero error
//! tokens; every `invalid/` file produces at least one; and every file —
//! valid or not — round-trips byte-for-byte (lossless guarantee).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rapid_core::lexer::{TokenKind, lex};
use std::fs;
use std::path::PathBuf;

fn corpus_files(sub: &str) -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("corpus")
        .join(sub);
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read corpus dir {}: {e}", dir.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "mod"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no corpus files under {}", dir.display());
    files
}

fn lex_roundtrip(path: &PathBuf) -> (String, Vec<TokenKind>) {
    let source =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let tokens = lex(&source);

    // Lossless: concatenated token texts reproduce the source exactly.
    let rebuilt: String = tokens.iter().map(|t| t.text(&source)).collect();
    assert_eq!(rebuilt, source, "round-trip failed for {}", path.display());

    // Tiling: contiguous spans from 0 to len.
    let mut pos = 0;
    for t in &tokens {
        assert_eq!(t.span.start, pos, "span gap in {}", path.display());
        pos = t.span.end;
    }
    assert_eq!(pos, source.len(), "spans do not cover {}", path.display());

    (source, tokens.into_iter().map(|t| t.kind).collect())
}

#[test]
fn valid_corpus_lexes_without_errors() {
    for path in corpus_files("valid") {
        let (source, kinds) = lex_roundtrip(&path);
        let errors: Vec<_> = lex(&source)
            .into_iter()
            .filter(|t| matches!(t.kind, TokenKind::Error(_)))
            .collect();
        assert!(
            errors.is_empty(),
            "{}: unexpected error tokens: {:?} (texts: {:?})",
            path.display(),
            errors,
            errors.iter().map(|t| t.text(&source)).collect::<Vec<_>>()
        );
        assert!(!kinds.is_empty(), "{} lexed to nothing", path.display());
    }
}

/// Invalid-corpus files that are broken at the *lexical* level. The rest of
/// `invalid/` lexes cleanly and is caught by the parser instead
/// (`corpus_parse.rs` asserts every invalid file yields a diagnostic).
const LEX_INVALID: &[&str] = &[
    "58-bad-radix-digits.mod",
    "59-number-runs-into-name.mod",
    "90-unterminated-string.mod",
    "91-stray-characters.mod",
    "92-bad-exponent.mod",
    "93-bad-string-escape.mod",
];

#[test]
fn invalid_corpus_still_roundtrips() {
    for path in corpus_files("invalid") {
        let _ = lex_roundtrip(&path);
    }
}

#[test]
fn lex_invalid_files_produce_error_tokens() {
    let mut seen = 0;
    for path in corpus_files("invalid") {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !LEX_INVALID.contains(&name.as_str()) {
            continue;
        }
        seen += 1;
        let (_, kinds) = lex_roundtrip(&path);
        assert!(
            kinds.iter().any(|k| matches!(k, TokenKind::Error(_))),
            "{} was expected to produce at least one error token",
            path.display()
        );
    }
    assert_eq!(
        seen,
        LEX_INVALID.len(),
        "a lex-invalid corpus file is missing or was renamed"
    );
}

#[test]
fn valid_corpus_has_at_least_ten_files() {
    assert!(
        corpus_files("valid").len() >= 10,
        "M1 starts with ten corpus files and grows to 60+"
    );
}
