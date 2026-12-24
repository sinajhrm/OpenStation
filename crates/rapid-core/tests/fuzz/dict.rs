//! The RAPID fuzzer's dictionary: tokens its mutators insert.

use rapid_core::target::rw6_catalog;

/// Every reserved word the lexer knows (`Kw::from_ident` in `src/lexer.rs`,
/// the 59 words of kernel 3HAC098388-001 rev C §2.4). Copied here because
/// `Kw` cannot be enumerated from outside the crate; a test asserts that
/// each still lexes as a keyword.
pub const KEYWORDS: &[&str] = &[
    "ALIAS",
    "AND",
    "BACKWARD",
    "BREAK",
    "CASE",
    "CONNECT",
    "CONST",
    "CONTINUE",
    "DEFAULT",
    "DIV",
    "DO",
    "ELSE",
    "ELSEIF",
    "ENDFOR",
    "ENDFUNC",
    "ENDIF",
    "ENDMODULE",
    "ENDPROC",
    "ENDRECORD",
    "ENDTEST",
    "ENDTRAP",
    "ENDWHILE",
    "ERROR",
    "EXIT",
    "FALSE",
    "FOR",
    "FROM",
    "FUNC",
    "GOTO",
    "IF",
    "INOUT",
    "LOCAL",
    "MOD",
    "MODULE",
    "NOSTEPIN",
    "NOT",
    "NOVIEW",
    "OR",
    "PERS",
    "PROC",
    "RAISE",
    "READONLY",
    "RECORD",
    "RETRY",
    "RETURN",
    "STEP",
    "SYSMODULE",
    "TEST",
    "THEN",
    "TO",
    "TRAP",
    "TRUE",
    "TRYNEXT",
    "UNDO",
    "VAR",
    "VIEWONLY",
    "WHILE",
    "WITH",
    "XOR",
];

/// Words the grammar uses that are not reserved: `TASK` (kernel §2.18) and
/// the types and names most RAPID text holds.
pub const NAMES: &[&str] = &[
    "TASK",
    "num",
    "dnum",
    "bool",
    "string",
    "switch",
    "robtarget",
    "jointtarget",
    "tooldata",
    "wobjdata",
    "speeddata",
    "zonedata",
    "main",
    "x",
    "p10",
    "tool0",
    "wobj0",
    "v100",
    "z10",
    "fine",
];

/// Operators and punctuation.
pub const OPERATORS: &[&str] = &[
    ":=", "<>", "<=", ">=", "=", "<", ">", "+", "-", "*", "/", "(", ")", "[", "]", "{", "}", ",",
    ";", ":", ".", "\\", "|", "?", "%",
];

/// Number forms, the out-of-range and integer-edge ones included.
pub const NUMBERS: &[&str] = &[
    "0", "9E9", ".5", "2.", "0x1F", "1E400", "8388609", "1E", "0b12", "0xFG", "1Exit",
];

/// String forms: empty, a doubled quote, a backslash pair, a hex escape and
/// an unterminated quote.
pub const STRINGS: &[&str] = &["\"\"", "\"a\"\"b\"", "\"\\\\\"", "\"\\41\"", "\""];

/// Comments, line ends, white space and characters beyond ASCII.
pub const TRIVIA: &[&str] = &[
    "! note", "!", "\r", "\n", "\r\n", "\t", "\0", " ", "\u{e9}", "\u{ff}", "\u{2014}",
];

/// The whole dictionary: everything above plus the name of every section of
/// the RobotWare 6 instructions manual (`rw6_catalog`).
pub fn dictionary() -> Vec<String> {
    let mut out: Vec<String> = [KEYWORDS, NAMES, OPERATORS, NUMBERS, STRINGS, TRIVIA]
        .iter()
        .flat_map(|list| list.iter().map(|s| (*s).to_owned()))
        .collect();
    out.extend(rw6_catalog().map(|entry| entry.name.to_owned()));
    out
}

/// Where the cargo-fuzz targets' copy of the dictionary lives, relative to
/// the crate: `fuzz/dict/rapid.dict`.
pub const LIBFUZZER_DICT: [&str; 3] = ["fuzz", "dict", "rapid.dict"];

/// [`dictionary`] in libFuzzer's dictionary format, for the cargo-fuzz
/// targets (`-dict=`, M1-a3): comment lines start with `#`, and each entry
/// is one quoted line, `\\` for a backslash, `\"` for a quote and `\xAB`
/// for any other byte (https://llvm.org/docs/LibFuzzer.html, section
/// "Dictionaries"). Entries are the UTF-8 bytes of each token, in the order
/// of [`dictionary`], each once. `tests/fuzz_smoke.rs` keeps the committed
/// file equal to this text.
pub fn libfuzzer_dictionary() -> String {
    let mut out = String::from(
        "# libFuzzer dictionary of the cargo-fuzz targets of rapid-core (M1-a3).\n\
         # Generated from crates/rapid-core/tests/fuzz/dict.rs; do not edit by hand.\n\
         # Regenerate: OPENSTATION_BLESS=1 cargo test -p rapid-core --test fuzz_smoke \
         dict_file_matches_the_dictionary\n",
    );
    let mut seen = std::collections::HashSet::new();
    for token in dictionary() {
        if seen.insert(token.clone()) {
            out.push_str(&libfuzzer_entry(&token));
            out.push('\n');
        }
    }
    out
}

/// One dictionary entry: `token`'s UTF-8 bytes, quoted and escaped.
pub fn libfuzzer_entry(token: &str) -> String {
    let mut out = String::from("\"");
    for &b in token.as_bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            0x20..=0x7E => out.push(char::from(b)),
            _ => out.push_str(&format!("\\x{b:02X}")),
        }
    }
    out.push('"');
    out
}
