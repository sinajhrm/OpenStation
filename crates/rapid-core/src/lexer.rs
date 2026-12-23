//! RAPID lexer: total, lossless, span-carrying.
//!
//! Guarantees, tested in this module and over the corpus:
//!
//! - **Total.** Any byte sequence lexes; invalid input becomes
//!   [`TokenKind::Error`] tokens with spans, never a panic.
//! - **Lossless.** Concatenating every token's text (trivia included)
//!   reproduces the source byte-for-byte — the foundation of the M1
//!   round-trip requirement (`docs/testing.md`).
//! - **Spanned.** Every token carries a byte-offset [`Span`]; line/column
//!   rendering for diagnostics lands with the parser.
//!
//! Lexical-level RAPID facts below are VERIFIED against the official
//! *Technical reference manual — RAPID kernel*, 3HAC098388-001 rev C
//! (RobotWare 8.3), chapter 2 "Lexical elements" — section/page cited at
//! each rule; the verification log is in `docs/decisions.md`. The RobotWare
//! 6 kernel (3HAC050946-001 rev L) states the same lexical rules except the
//! reserved-word list ([`ReservedWords`]) and the character set, which the
//! target-conformance pass handles ([`crate::target`]).

use std::fmt;

/// A half-open byte range `[start, end)` into the lexed source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    /// Byte offset of the first byte.
    pub start: usize,
    /// Byte offset one past the last byte.
    pub end: usize,
}

impl Span {
    /// The text this span covers in `source`.
    ///
    /// Returns `""` when the span does not lie on char boundaries of
    /// `source`, which cannot happen for spans produced by [`lex`] over that
    /// same source.
    #[must_use]
    pub fn text<'s>(&self, source: &'s str) -> &'s str {
        source.get(self.start..self.end).unwrap_or("")
    }

    /// Length in bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// True when the span covers no bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// RAPID reserved words — exactly the 59 words of the kernel manual's list
/// (VERIFIED: 3HAC098388-001 rev C §2.4, p. 24).
///
/// `TASK` is deliberately absent: the manual does not reserve it, though its
/// data-declaration grammar uses it (`TASK PERS …`, §2.18). The parser
/// recognizes it there contextually, as an identifier spelled `TASK`.
/// `BREAK` and `CONTINUE` are in the RW 8.3 list (§2.4) with their statements
/// in §4.8 / §4.9, but not in the RobotWare 6 list: see [`ReservedWords`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)] // each variant *is* one RAPID reserved word, verbatim
#[non_exhaustive]
pub enum Kw {
    Alias,
    And,
    Backward,
    Break,
    Case,
    Connect,
    Const,
    Continue,
    Default,
    Div,
    Do,
    Else,
    Elseif,
    Endfor,
    Endfunc,
    Endif,
    Endmodule,
    Endproc,
    Endrecord,
    Endtest,
    Endtrap,
    Endwhile,
    Error,
    Exit,
    False,
    For,
    From,
    Func,
    Goto,
    If,
    Inout,
    Local,
    Mod,
    Module,
    Nostepin,
    Not,
    Noview,
    Or,
    Pers,
    Proc,
    Raise,
    Readonly,
    Record,
    Retry,
    Return,
    Step,
    Sysmodule,
    Test,
    Then,
    To,
    Trap,
    True,
    Trynext,
    Undo,
    Var,
    Viewonly,
    While,
    With,
    Xor,
}

impl Kw {
    /// Keyword lookup, case-insensitive: identifiers differing only in
    /// letter case are the same (VERIFIED: §2.3, p. 23), so `module`,
    /// `MODULE` and `Module` are one reserved word. Every reserved word is
    /// ASCII, so ASCII folding is exact here.
    #[must_use]
    pub fn from_ident(text: &str) -> Option<Self> {
        // Longest reserved word is 9 ASCII chars; skip allocation for others.
        if text.len() > 9 {
            return None;
        }
        let mut buf = [0u8; 9];
        let bytes = text.as_bytes();
        let upper = buf.get_mut(..bytes.len()).map(|dst| {
            for (d, s) in dst.iter_mut().zip(bytes) {
                *d = s.to_ascii_uppercase();
            }
            &*dst
        });
        let upper = upper?;
        Some(match upper {
            b"ALIAS" => Self::Alias,
            b"AND" => Self::And,
            b"BACKWARD" => Self::Backward,
            b"BREAK" => Self::Break,
            b"CASE" => Self::Case,
            b"CONNECT" => Self::Connect,
            b"CONST" => Self::Const,
            b"CONTINUE" => Self::Continue,
            b"DEFAULT" => Self::Default,
            b"DIV" => Self::Div,
            b"DO" => Self::Do,
            b"ELSE" => Self::Else,
            b"ELSEIF" => Self::Elseif,
            b"ENDFOR" => Self::Endfor,
            b"ENDFUNC" => Self::Endfunc,
            b"ENDIF" => Self::Endif,
            b"ENDMODULE" => Self::Endmodule,
            b"ENDPROC" => Self::Endproc,
            b"ENDRECORD" => Self::Endrecord,
            b"ENDTEST" => Self::Endtest,
            b"ENDTRAP" => Self::Endtrap,
            b"ENDWHILE" => Self::Endwhile,
            b"ERROR" => Self::Error,
            b"EXIT" => Self::Exit,
            b"FALSE" => Self::False,
            b"FOR" => Self::For,
            b"FROM" => Self::From,
            b"FUNC" => Self::Func,
            b"GOTO" => Self::Goto,
            b"IF" => Self::If,
            b"INOUT" => Self::Inout,
            b"LOCAL" => Self::Local,
            b"MOD" => Self::Mod,
            b"MODULE" => Self::Module,
            b"NOSTEPIN" => Self::Nostepin,
            b"NOT" => Self::Not,
            b"NOVIEW" => Self::Noview,
            b"OR" => Self::Or,
            b"PERS" => Self::Pers,
            b"PROC" => Self::Proc,
            b"RAISE" => Self::Raise,
            b"READONLY" => Self::Readonly,
            b"RECORD" => Self::Record,
            b"RETRY" => Self::Retry,
            b"RETURN" => Self::Return,
            b"STEP" => Self::Step,
            b"SYSMODULE" => Self::Sysmodule,
            b"TEST" => Self::Test,
            b"THEN" => Self::Then,
            b"TO" => Self::To,
            b"TRAP" => Self::Trap,
            b"TRUE" => Self::True,
            b"TRYNEXT" => Self::Trynext,
            b"UNDO" => Self::Undo,
            b"VAR" => Self::Var,
            b"VIEWONLY" => Self::Viewonly,
            b"WHILE" => Self::While,
            b"WITH" => Self::With,
            b"XOR" => Self::Xor,
            _ => return None,
        })
    }
}

/// Which RobotWare line's reserved-word list the lexer applies. The lists
/// differ in exactly two words (ADR-009; verification log in
/// `docs/decisions.md`):
///
/// - **RobotWare 8** reserves 59 words, `BREAK` and `CONTINUE` among them
///   (VERIFIED: kernel 3HAC098388-001 rev C §2.4, p. 24).
/// - **RobotWare 6** reserves the other 57 (VERIFIED: kernel 3HAC050946-001
///   rev L §2.4, p. 22). There `Break` is an ordinary instruction, a
///   debugging stop (3HAC050917-001 rev AC, p. 53), and `\Continue` an
///   argument of `RaiseToUser` (p. 585).
///
/// So `Break;` means a loop exit under one list and a breakpoint under the
/// other; the target decides ([`crate::target::Target::reserved_words`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReservedWords {
    /// The RobotWare 8.3 list, 59 words: the default when no target is
    /// chosen (today's "any RobotWare" behaviour).
    #[default]
    Rw8,
    /// The RobotWare 6 list, 57 words: `BREAK` and `CONTINUE` are names.
    Rw6,
}

impl ReservedWords {
    /// Whether `kw` is reserved under this list.
    #[must_use]
    pub fn reserves(self, kw: Kw) -> bool {
        match self {
            Self::Rw8 => true,
            Self::Rw6 => !matches!(kw, Kw::Break | Kw::Continue),
        }
    }
}

/// Why a [`TokenKind::Error`] token was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LexErrorKind {
    /// A string literal hit end of line or end of file before its closing
    /// quote.
    UnterminatedString,
    /// A backslash inside a string that is neither `\\` nor `\xx` (two hex
    /// digits).
    BadStringEscape,
    /// A numeric literal with a broken exponent part (`1.5E+` with no
    /// digits).
    MalformedNumber,
    /// A `0x` / `0o` / `0b` / `0d` literal without digits of its base, or
    /// running into characters that are not (`0b12`, `0xFG`).
    BadRadixDigits,
    /// A number directly followed by a name (`1Exit`, `10TO`): RAPID
    /// requires a separator between a numeric literal and a following
    /// identifier or reserved word (§2.2, p. 22).
    NumberRunsIntoName,
    /// A numeric literal outside the IEEE 754 range (`2E52786`) — a lexical
    /// error per the kernel's error classification (§1.4, §2.5).
    NumberOutOfRange,
    /// A character that cannot start any RAPID token.
    UnexpectedChar,
}

impl LexErrorKind {
    /// Actionable, user-facing message (docs/conventions.md error bar).
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::UnterminatedString => {
                "string is not closed before the end of the line — add a closing '\"' \
                 (write a literal '\"' inside a string by doubling it: \"\")"
            }
            Self::BadStringEscape => {
                "lone backslash inside a string — write a literal backslash by doubling \
                 it (\\\\), or use \\xx with two hex digits for a raw byte"
            }
            Self::MalformedNumber => {
                "number has a broken exponent — after 'E' write an optional sign and at \
                 least one digit, like 1.5E+3"
            }
            Self::BadRadixDigits => {
                "prefixed number has no digits of its base, or ends in characters outside \
                 it — hex 0x uses 0-9 and A-F, octal 0o uses 0-7, binary 0b uses 0-1, \
                 decimal 0d uses 0-9"
            }
            Self::NumberRunsIntoName => {
                "a number runs straight into a name — put a space between them, like \
                 '10 TO' instead of '10TO'"
            }
            Self::NumberOutOfRange => {
                "number is too large to represent (outside the IEEE 754 range) — use a \
                 smaller exponent"
            }
            Self::UnexpectedChar => {
                "this character cannot start any RAPID token — remove it or, if it \
                 belongs in text, put it inside a string literal"
            }
        }
    }
}

/// What a token is. Trivia kinds (whitespace, newline, comment) are kept so
/// the token stream is lossless; parsers skip them, the formatter keeps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TokenKind {
    /// Run of spaces and/or tabs.
    Whitespace,
    /// One line break: `\n`, `\r\n`, or a lone `\r`.
    Newline,
    /// `!` comment, up to but not including the line break; there are no
    /// block comments (VERIFIED: §2.10, p. 30).
    Comment,
    /// Identifier: a letter followed by letters, digits or underscores,
    /// where "letter" is ASCII A–Z/a–z plus the ISO 8859-1 letters À–ÿ
    /// except × and ÷ (VERIFIED: §2.1 p. 21, §2.3 p. 23). At most
    /// [`MAX_IDENT_LEN`] characters — reported by the parser, which keeps the
    /// token so the parse stays intact.
    Ident,
    /// A reserved word (see [`Kw`]).
    Keyword(Kw),
    /// Numeric literal (VERIFIED: §2.5, p. 25): `12`, `3.14`, `2.`, `.5`,
    /// exponents `1E3` / `2.5e-2` / `7E+10`, and the prefixed integers
    /// `0xFF` (hex), `0o17` (octal), `0b101` (binary), `0d12` (decimal,
    /// optionally with an exponent). Value: [`number_value`].
    Number,
    /// String literal in double quotes (VERIFIED: §2.7, p. 27): `""` embeds
    /// one quote, `\\` one backslash, and `\xx` (two hex digits) the
    /// character with that code; any other backslash is an error.
    String,
    /// `,`
    Comma,
    /// `;`
    Semi,
    /// `:`
    Colon,
    /// `.`
    Dot,
    /// `:=`
    Assign,
    /// `=`
    Eq,
    /// `<`
    Lt,
    /// `>`
    Gt,
    /// `<=`
    Le,
    /// `>=`
    Ge,
    /// `<>`
    Ne,
    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `*`
    Star,
    /// `/`
    Slash,
    /// `\` — introduces a switch / optional argument.
    Backslash,
    /// `|`
    Pipe,
    /// `?`
    Question,
    /// `%` — used by late-binding calls (`%"name"%`).
    Percent,
    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `[`
    LBracket,
    /// `]`
    RBracket,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// Invalid input, preserved verbatim; see [`LexErrorKind`].
    Error(LexErrorKind),
}

impl TokenKind {
    /// True for whitespace, newline and comment tokens.
    #[must_use]
    pub fn is_trivia(self) -> bool {
        matches!(self, Self::Whitespace | Self::Newline | Self::Comment)
    }
}

/// Maximum identifier length in characters (VERIFIED: §2.3, p. 23).
/// Enforced as a parse diagnostic by [`crate::parser::parse_module`].
pub const MAX_IDENT_LEN: usize = 32;

/// One lexed token: kind plus the span of source text it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// What the token is.
    pub kind: TokenKind,
    /// Where it is, as byte offsets into the lexed source.
    pub span: Span,
}

impl Token {
    /// The source text this token covers.
    #[must_use]
    pub fn text<'s>(&self, source: &'s str) -> &'s str {
        self.span.text(source)
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}@{}..{}", self.kind, self.span.start, self.span.end)
    }
}

struct Cursor<'s> {
    src: &'s str,
    pos: usize,
}

impl<'s> Cursor<'s> {
    fn rest(&self) -> &'s str {
        self.src.get(self.pos..).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek_nth(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    /// Consume characters while `pred` holds.
    fn eat_while(&mut self, pred: impl Fn(char) -> bool) {
        while let Some(c) = self.peek() {
            if pred(c) {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }
}

/// A RAPID `<letter>` (§2.1, p. 21): ASCII letters plus the ISO 8859-1
/// letters U+00C0–U+00FF, which excludes only × (U+00D7) and ÷ (U+00F7).
fn is_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || (matches!(c, '\u{C0}'..='\u{FF}') && c != '\u{D7}' && c != '\u{F7}')
}

fn is_ident_start(c: char) -> bool {
    is_letter(c)
}

fn is_ident_continue(c: char) -> bool {
    is_letter(c) || c.is_ascii_digit() || c == '_'
}

/// Case-fold an identifier the way RAPID compares names: identifiers that
/// differ only in letter case are the same (§2.3, p. 23), accented ISO 8859-1
/// letters included (`Ä` = `ä`).
#[must_use]
pub fn fold_ident(text: &str) -> String {
    text.to_lowercase()
}

/// The value of a numeric literal's text, `None` when `text` is not one.
/// Handles every form of §2.5 — including `0x`/`0o`/`0b` integers, which
/// Rust's float parser does not — and returns an infinite value for
/// literals beyond the IEEE 754 range (the lexer flags those).
#[must_use]
pub fn number_value(text: &str) -> Option<f64> {
    let mut chars = text.chars();
    if chars.next() == Some('0') {
        let radix = match chars.next() {
            Some('x' | 'X') => Some(16),
            Some('o' | 'O') => Some(8),
            Some('b' | 'B') => Some(2),
            Some('d' | 'D') => return text.get(2..).and_then(|rest| rest.parse::<f64>().ok()),
            _ => None,
        };
        if let Some(radix) = radix {
            let digits = text.get(2..).unwrap_or("");
            if digits.is_empty() {
                return None;
            }
            let mut value = 0.0_f64;
            for c in digits.chars() {
                value = value * f64::from(radix) + f64::from(c.to_digit(radix)?);
            }
            return Some(value);
        }
    }
    text.parse::<f64>().ok()
}

/// Lex `source` completely with the default reserved words
/// ([`ReservedWords::Rw8`]). Total: never fails, never panics; invalid input
/// becomes [`TokenKind::Error`] tokens. The returned tokens tile the input
/// exactly: spans are contiguous, start at 0 and end at `source.len()`.
#[must_use]
pub fn lex(source: &str) -> Vec<Token> {
    lex_with(source, ReservedWords::default())
}

/// [`lex`] with an explicit reserved-word list: a word the list does not
/// reserve lexes as [`TokenKind::Ident`]. Same guarantees as [`lex`].
#[must_use]
pub fn lex_with(source: &str, words: ReservedWords) -> Vec<Token> {
    let mut cur = Cursor {
        src: source,
        pos: 0,
    };
    let mut tokens = Vec::new();
    while let Some(c) = cur.peek() {
        let start = cur.pos;
        let mut kind = next_kind(&mut cur, c);
        if let TokenKind::Keyword(kw) = kind
            && !words.reserves(kw)
        {
            kind = TokenKind::Ident;
        }
        debug_assert!(cur.pos > start, "lexer must always make progress");
        tokens.push(Token {
            kind,
            span: Span {
                start,
                end: cur.pos,
            },
        });
    }
    tokens
}

fn next_kind(cur: &mut Cursor<'_>, first: char) -> TokenKind {
    match first {
        '\n' => {
            cur.bump();
            TokenKind::Newline
        }
        '\r' => {
            cur.bump();
            if cur.peek() == Some('\n') {
                cur.bump();
            }
            TokenKind::Newline
        }
        ' ' | '\t' => {
            cur.eat_while(|c| c == ' ' || c == '\t');
            TokenKind::Whitespace
        }
        '!' => {
            cur.eat_while(|c| c != '\n' && c != '\r');
            TokenKind::Comment
        }
        '"' => lex_string(cur),
        c if is_ident_start(c) => {
            let start = cur.pos;
            cur.eat_while(is_ident_continue);
            let text = cur.src.get(start..cur.pos).unwrap_or("");
            match Kw::from_ident(text) {
                Some(kw) => TokenKind::Keyword(kw),
                None => TokenKind::Ident,
            }
        }
        c if c.is_ascii_digit() => lex_number(cur, false),
        '.' => {
            if cur.peek_nth(1).is_some_and(|c| c.is_ascii_digit()) {
                lex_number(cur, true)
            } else {
                cur.bump();
                TokenKind::Dot
            }
        }
        ':' => {
            cur.bump();
            if cur.peek() == Some('=') {
                cur.bump();
                TokenKind::Assign
            } else {
                TokenKind::Colon
            }
        }
        '<' => {
            cur.bump();
            match cur.peek() {
                Some('=') => {
                    cur.bump();
                    TokenKind::Le
                }
                Some('>') => {
                    cur.bump();
                    TokenKind::Ne
                }
                _ => TokenKind::Lt,
            }
        }
        '>' => {
            cur.bump();
            if cur.peek() == Some('=') {
                cur.bump();
                TokenKind::Ge
            } else {
                TokenKind::Gt
            }
        }
        ',' => one(cur, TokenKind::Comma),
        ';' => one(cur, TokenKind::Semi),
        '=' => one(cur, TokenKind::Eq),
        '+' => one(cur, TokenKind::Plus),
        '-' => one(cur, TokenKind::Minus),
        '*' => one(cur, TokenKind::Star),
        '/' => one(cur, TokenKind::Slash),
        '\\' => one(cur, TokenKind::Backslash),
        '|' => one(cur, TokenKind::Pipe),
        '?' => one(cur, TokenKind::Question),
        '%' => one(cur, TokenKind::Percent),
        '(' => one(cur, TokenKind::LParen),
        ')' => one(cur, TokenKind::RParen),
        '[' => one(cur, TokenKind::LBracket),
        ']' => one(cur, TokenKind::RBracket),
        '{' => one(cur, TokenKind::LBrace),
        '}' => one(cur, TokenKind::RBrace),
        _ => {
            cur.bump();
            TokenKind::Error(LexErrorKind::UnexpectedChar)
        }
    }
}

fn one(cur: &mut Cursor<'_>, kind: TokenKind) -> TokenKind {
    cur.bump();
    kind
}

/// Lex a string literal; the opening `"` is at the cursor.
///
/// Escapes (VERIFIED: kernel §2.7 p. 27, matching rev J §3.57): `""` is one
/// quote, `\\` is one backslash, `\xx` (two hex digits) is a character code.
/// Any other backslash marks the literal [`LexErrorKind::BadStringEscape`];
/// the scan still runs to the closing quote so one bad escape yields one
/// error token, not a cascade.
fn lex_string(cur: &mut Cursor<'_>) -> TokenKind {
    cur.bump(); // opening quote
    let mut bad_escape = false;
    loop {
        match cur.peek() {
            None | Some('\n' | '\r') => {
                // Do not consume the line break: it stays its own token, so
                // the stream remains lossless and line counting stays right.
                return TokenKind::Error(LexErrorKind::UnterminatedString);
            }
            Some('"') => {
                cur.bump();
                if cur.peek() == Some('"') {
                    cur.bump(); // doubled quote: literal `"` inside the string
                } else if bad_escape {
                    return TokenKind::Error(LexErrorKind::BadStringEscape);
                } else {
                    return TokenKind::String;
                }
            }
            Some('\\') => {
                cur.bump();
                match (cur.peek(), cur.peek_nth(1)) {
                    (Some('\\'), _) => {
                        cur.bump(); // doubled backslash: literal `\`
                    }
                    (Some(h), Some(l)) if h.is_ascii_hexdigit() && l.is_ascii_hexdigit() => {
                        cur.bump(); // `\xx`: one character code (§2.7)
                        cur.bump();
                    }
                    _ => bad_escape = true,
                }
            }
            Some(_) => {
                cur.bump();
            }
        }
    }
}

/// Lex a numeric literal (§2.5, p. 25); the first digit (or the leading dot
/// when `leading_dot`) is at the cursor.
fn lex_number(cur: &mut Cursor<'_>, leading_dot: bool) -> TokenKind {
    let start = cur.pos;
    if !leading_dot
        && cur.peek() == Some('0')
        && let Some(prefix) = cur
            .peek_nth(1)
            .filter(|c| matches!(c, 'x' | 'X' | 'o' | 'O' | 'b' | 'B' | 'd' | 'D'))
    {
        return lex_radix_number(cur, start, prefix);
    }
    if leading_dot {
        cur.bump(); // '.'
        cur.eat_while(|c| c.is_ascii_digit());
    } else {
        cur.eat_while(|c| c.is_ascii_digit());
        if cur.peek() == Some('.') {
            cur.bump();
            cur.eat_while(|c| c.is_ascii_digit());
        }
    }
    if let Err(kind) = lex_exponent(cur) {
        return kind;
    }
    finish_number(cur, start, LexErrorKind::NumberRunsIntoName)
}

/// `0x`/`0o`/`0b`/`0d` integers (§2.5); the `0` is at the cursor and
/// `prefix` is the letter after it. Only the decimal form takes an exponent.
fn lex_radix_number(cur: &mut Cursor<'_>, start: usize, prefix: char) -> TokenKind {
    let is_digit: fn(char) -> bool = match prefix {
        'x' | 'X' => |c| c.is_ascii_hexdigit(),
        'o' | 'O' => |c| matches!(c, '0'..='7'),
        'b' | 'B' => |c| matches!(c, '0' | '1'),
        _ => |c| c.is_ascii_digit(),
    };
    cur.bump(); // '0'
    cur.bump(); // prefix letter
    let digits_start = cur.pos;
    cur.eat_while(is_digit);
    if cur.pos == digits_start {
        cur.eat_while(is_ident_continue);
        return TokenKind::Error(LexErrorKind::BadRadixDigits);
    }
    if matches!(prefix, 'd' | 'D')
        && let Err(kind) = lex_exponent(cur)
    {
        return kind;
    }
    finish_number(cur, start, LexErrorKind::BadRadixDigits)
}

/// Consume an exponent tail `E[+|-]digits` if one starts here. A broken tail
/// (`1.5E+`, `2E;`) is a [`LexErrorKind::MalformedNumber`] error token,
/// never silently split; `E` followed by a letter is no exponent attempt and
/// is left for [`finish_number`]'s adjacency check.
fn lex_exponent(cur: &mut Cursor<'_>) -> Result<(), TokenKind> {
    if !matches!(cur.peek(), Some('e' | 'E')) {
        return Ok(());
    }
    match (cur.peek_nth(1), cur.peek_nth(2)) {
        (Some(d), _) if d.is_ascii_digit() => {
            cur.bump(); // e
            cur.eat_while(|c| c.is_ascii_digit());
            Ok(())
        }
        (Some('+' | '-'), Some(d)) if d.is_ascii_digit() => {
            cur.bump(); // e
            cur.bump(); // sign
            cur.eat_while(|c| c.is_ascii_digit());
            Ok(())
        }
        (Some(c), _) if is_ident_continue(c) => Ok(()),
        _ => {
            // Consume the broken tail so the error span covers the literal.
            cur.bump(); // e
            if matches!(cur.peek(), Some('+' | '-')) {
                cur.bump();
            }
            Err(TokenKind::Error(LexErrorKind::MalformedNumber))
        }
    }
}

/// Finish a numeric literal that started at `start`: enforce the separator
/// rule (§2.2 — a number may not run into a following identifier, reserved
/// word or digit; the whole run becomes one `run_on` error token) and the
/// IEEE 754 range (§2.5 "Limitations").
fn finish_number(cur: &mut Cursor<'_>, start: usize, run_on: LexErrorKind) -> TokenKind {
    if cur.peek().is_some_and(is_ident_continue) {
        cur.eat_while(is_ident_continue);
        return TokenKind::Error(run_on);
    }
    match number_value(cur.src.get(start..cur.pos).unwrap_or("")) {
        Some(v) if v.is_finite() => TokenKind::Number,
        Some(_) => TokenKind::Error(LexErrorKind::NumberOutOfRange),
        None => TokenKind::Error(LexErrorKind::MalformedNumber),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn kinds(source: &str) -> Vec<TokenKind> {
        lex(source).into_iter().map(|t| t.kind).collect()
    }

    fn roundtrip(source: &str) -> String {
        lex(source).iter().map(|t| t.text(source)).collect()
    }

    /// Spans must tile the input: contiguous, 0 → len.
    fn assert_tiling(source: &str) {
        let tokens = lex(source);
        let mut pos = 0;
        for t in &tokens {
            assert_eq!(t.span.start, pos, "gap or overlap at {pos} in {source:?}");
            assert!(t.span.end > t.span.start, "empty token at {pos}");
            pos = t.span.end;
        }
        assert_eq!(pos, source.len(), "tokens do not cover {source:?}");
    }

    #[test]
    fn empty_source_lexes_to_nothing() {
        assert!(lex("").is_empty());
    }

    #[test]
    fn keywords_are_case_insensitive() {
        for text in ["MODULE", "module", "Module", "mOdUlE"] {
            assert_eq!(
                kinds(text),
                vec![TokenKind::Keyword(Kw::Module)],
                "failed on {text}"
            );
        }
    }

    #[test]
    fn idents_are_not_keywords() {
        assert_eq!(kinds("MoveJ"), vec![TokenKind::Ident]);
        assert_eq!(kinds("modules"), vec![TokenKind::Ident]); // prefix only
        assert_eq!(kinds("x_1"), vec![TokenKind::Ident]);
    }

    #[test]
    fn number_forms() {
        // Every form of kernel §2.5, including its own examples
        // (`7990 23.67 2E6 .27 2.5E-3 38.`) and the prefixed integers.
        for text in [
            "0", "42", "3.14", "2.", ".5", "1E3", "9E9", "2.5E-2", "7e+10", "1.e5", "7990",
            "23.67", "2E6", ".27", "2.5E-3", "38.", "0xFF", "0X1f", "0o17", "0O7", "0b101", "0B1",
            "0d12", "0D12E3", "0d7e-1",
        ] {
            assert_eq!(kinds(text), vec![TokenKind::Number], "failed on {text}");
        }
    }

    #[test]
    fn number_values_cover_every_form() {
        let cases = [
            ("42", 42.0),
            ("2.", 2.0),
            (".5", 0.5),
            ("2.5E-3", 0.0025),
            ("0xFF", 255.0),
            ("0x1f", 31.0),
            ("0o17", 15.0),
            ("0b101", 5.0),
            ("0d12", 12.0),
            ("0d12E3", 12000.0),
        ];
        for (text, want) in cases {
            assert_eq!(number_value(text), Some(want), "value of {text}");
        }
        assert_eq!(number_value("0x"), None);
        assert_eq!(number_value("abc"), None);
    }

    #[test]
    fn prefixed_numbers_reject_foreign_digits() {
        for text in ["0x", "0xFG", "0b12", "0o78", "0dx"] {
            assert_eq!(
                kinds(text),
                vec![TokenKind::Error(LexErrorKind::BadRadixDigits)],
                "failed on {text}"
            );
        }
    }

    #[test]
    fn exponent_out_of_ieee_range_is_a_lexical_error() {
        // The kernel's own example of a lexical error (§1.4, p. 20).
        assert_eq!(
            kinds("2E52786"),
            vec![TokenKind::Error(LexErrorKind::NumberOutOfRange)]
        );
        assert_eq!(kinds("1E308"), vec![TokenKind::Number]);
    }

    #[test]
    fn number_then_dot_dot_is_not_a_number() {
        // `1..2`: number `1.` then `.2` — both valid forms, no error.
        assert_eq!(kinds("1..2"), vec![TokenKind::Number, TokenKind::Number]);
    }

    #[test]
    fn malformed_exponent_is_an_error_token() {
        assert_eq!(
            kinds("1.5E+"),
            vec![TokenKind::Error(LexErrorKind::MalformedNumber)]
        );
        assert_eq!(
            kinds("2E-;"),
            vec![
                TokenKind::Error(LexErrorKind::MalformedNumber),
                TokenKind::Semi
            ]
        );
    }

    #[test]
    fn number_running_into_a_name_is_one_error_token() {
        // §2.2: a numeric literal must be separated from a following
        // identifier or reserved word.
        for text in ["1Exit", "10TO", "2abc", "1.5E3x", "3_"] {
            assert_eq!(
                kinds(text),
                vec![TokenKind::Error(LexErrorKind::NumberRunsIntoName)],
                "failed on {text}"
            );
        }
        assert_eq!(
            kinds("10 TO"),
            vec![
                TokenKind::Number,
                TokenKind::Whitespace,
                TokenKind::Keyword(Kw::To)
            ]
        );
    }

    #[test]
    fn reserved_words_match_the_kernel_list() {
        assert_eq!(kinds("BREAK"), vec![TokenKind::Keyword(Kw::Break)]);
        assert_eq!(kinds("continue"), vec![TokenKind::Keyword(Kw::Continue)]);
        // TASK is not reserved (§2.4); the parser treats it contextually.
        assert_eq!(kinds("TASK"), vec![TokenKind::Ident]);
    }

    #[test]
    fn robotware_6_does_not_reserve_break_and_continue() {
        let rw6 = |s: &str| -> Vec<TokenKind> {
            lex_with(s, ReservedWords::Rw6)
                .into_iter()
                .map(|t| t.kind)
                .collect()
        };
        assert_eq!(rw6("Break"), vec![TokenKind::Ident]);
        assert_eq!(rw6("CONTINUE"), vec![TokenKind::Ident]);
        // The other 57 words stay reserved.
        assert_eq!(rw6("WHILE"), vec![TokenKind::Keyword(Kw::While)]);
        assert_eq!(rw6("ENDRECORD"), vec![TokenKind::Keyword(Kw::Endrecord)]);
        // The default list is RobotWare 8's.
        assert_eq!(
            lex("Break").first().map(|t| t.kind),
            Some(TokenKind::Keyword(Kw::Break))
        );
    }

    #[test]
    fn latin1_letters_form_identifiers() {
        for text in ["längd", "Größe", "ÅÄÖ", "café_2", "ÿ", "Ø1"] {
            assert_eq!(kinds(text), vec![TokenKind::Ident], "failed on {text}");
        }
        // × and ÷ are not letters; non-Latin-1 letters are not either.
        assert_eq!(
            kinds("a×b"),
            vec![
                TokenKind::Ident,
                TokenKind::Error(LexErrorKind::UnexpectedChar),
                TokenKind::Ident
            ]
        );
        assert_eq!(
            kinds("π"),
            vec![TokenKind::Error(LexErrorKind::UnexpectedChar)]
        );
        assert_eq!(fold_ident("GRÖSSE_Ä"), fold_ident("grösse_ä"));
    }

    #[test]
    fn strings_with_doubled_quotes() {
        let src = r#""say ""hi"" now""#;
        assert_eq!(kinds(src), vec![TokenKind::String]);
        assert_eq!(roundtrip(src), src);
    }

    #[test]
    fn string_escapes_backslash_pair_and_hex_byte() {
        // Verified rule: `\\` is one backslash (3HAC16581-1 §3.57).
        assert_eq!(kinds(r#""a \\ b""#), vec![TokenKind::String]);
        // Verified (A6): `\xx` character code, two hex digits (kernel
        // 3HAC098388-001 §2.7).
        assert_eq!(kinds(r#""line1\0Dline2""#), vec![TokenKind::String]);
        // Both in one literal, plus doubled quotes.
        let src = r#""say ""hi"" \\ \07 done""#;
        assert_eq!(kinds(src), vec![TokenKind::String]);
        assert_eq!(roundtrip(src), src);
    }

    #[test]
    fn lone_backslash_in_string_is_bad_escape() {
        let src = r#""back \ slash""#;
        assert_eq!(
            kinds(src),
            vec![TokenKind::Error(LexErrorKind::BadStringEscape)]
        );
        assert_eq!(roundtrip(src), src);
        // Non-hex tail after backslash.
        assert_eq!(
            kinds(r#""oops \0G""#),
            vec![TokenKind::Error(LexErrorKind::BadStringEscape)]
        );
    }

    #[test]
    fn unterminated_string_is_error_and_keeps_newline() {
        let src = "\"oops\nSet do1;";
        let tokens = lex(src);
        assert_eq!(
            tokens.first().map(|t| t.kind),
            Some(TokenKind::Error(LexErrorKind::UnterminatedString))
        );
        assert_eq!(tokens.get(1).map(|t| t.kind), Some(TokenKind::Newline));
        assert_eq!(roundtrip(src), src);
    }

    #[test]
    fn comment_runs_to_end_of_line() {
        let src = "! a comment\nMoveJ";
        assert_eq!(
            kinds(src),
            vec![TokenKind::Comment, TokenKind::Newline, TokenKind::Ident]
        );
    }

    #[test]
    fn crlf_is_one_newline() {
        assert_eq!(kinds("\r\n"), vec![TokenKind::Newline]);
        assert_eq!(kinds("\r"), vec![TokenKind::Newline]);
        assert_eq!(kinds("\n\n"), vec![TokenKind::Newline, TokenKind::Newline]);
    }

    #[test]
    fn compound_punctuation() {
        assert_eq!(
            kinds("x := a <> b <= c >= d < e > f = g"),
            vec![
                TokenKind::Ident,
                TokenKind::Whitespace,
                TokenKind::Assign,
                TokenKind::Whitespace,
                TokenKind::Ident,
                TokenKind::Whitespace,
                TokenKind::Ne,
                TokenKind::Whitespace,
                TokenKind::Ident,
                TokenKind::Whitespace,
                TokenKind::Le,
                TokenKind::Whitespace,
                TokenKind::Ident,
                TokenKind::Whitespace,
                TokenKind::Ge,
                TokenKind::Whitespace,
                TokenKind::Ident,
                TokenKind::Whitespace,
                TokenKind::Lt,
                TokenKind::Whitespace,
                TokenKind::Ident,
                TokenKind::Whitespace,
                TokenKind::Gt,
                TokenKind::Whitespace,
                TokenKind::Ident,
                TokenKind::Whitespace,
                TokenKind::Eq,
                TokenKind::Whitespace,
                TokenKind::Ident,
            ]
        );
    }

    #[test]
    fn record_access_is_ident_dot_ident() {
        assert_eq!(
            kinds("p1.trans.x"),
            vec![
                TokenKind::Ident,
                TokenKind::Dot,
                TokenKind::Ident,
                TokenKind::Dot,
                TokenKind::Ident
            ]
        );
    }

    #[test]
    fn unexpected_chars_become_error_tokens() {
        let src = "#@$";
        let tokens = lex(src);
        assert_eq!(tokens.len(), 3);
        for t in &tokens {
            assert_eq!(t.kind, TokenKind::Error(LexErrorKind::UnexpectedChar));
        }
        assert_eq!(roundtrip(src), src);
    }

    #[test]
    fn non_ascii_input_does_not_panic_and_roundtrips() {
        let src = "VAR num å := 1; ! kommentar — ok\n\"snörre\"";
        assert_tiling(src);
        assert_eq!(roundtrip(src), src);
    }

    #[test]
    fn motion_line_lexes_cleanly() {
        let src = r"MoveL p10, v1000, z50, tool0 \WObj:=wobj1;";
        let tokens = lex(src);
        assert!(
            tokens
                .iter()
                .all(|t| !matches!(t.kind, TokenKind::Error(_))),
            "unexpected error token in {tokens:?}"
        );
        assert_eq!(roundtrip(src), src);
        assert_tiling(src);
    }

    #[test]
    fn tiling_holds_on_tricky_inputs() {
        for src in [
            "",
            " ",
            "\t \t",
            "a",
            "1.5E+",
            "\"unterminated",
            "!comment only",
            "x{10} := [1, 2.0, .5];",
            "%\"late\"%",
        ] {
            assert_tiling(src);
            assert_eq!(roundtrip(src), src, "roundtrip failed on {src:?}");
        }
    }
}
