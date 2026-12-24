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
