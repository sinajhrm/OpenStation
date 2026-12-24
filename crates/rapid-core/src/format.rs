//! RAPID formatter, v1 (M1): deterministic, idempotent pretty-printing.
//!
//! Works on the lossless *token stream*, not the AST, so comments and blank
//! lines survive and invalid code still formats (total: never panics).
//! Because it never adds, drops or reorders non-trivia tokens, formatting
//! preserves the parse: `parse(format(s))` equals `parse(s)` up to spans —
//! the M1 round-trip property, tested over the corpus in
//! `tests/format_roundtrip.rs`.
//!
//! Style (fixed, no configuration in v1): 4-space indent; one statement or
//! declaration per line; `UPPERCASE` reserved words (and the contextual
//! `TASK` declaration prefix); one space around binary operators and
//! statement `:=`; tight `\Switch:=value` and conditional `\Switch?param`; no
//! spaces inside brackets; runs of blank lines collapse to one; no line
//! wrapping (long aggregates stay on one line).

use crate::lexer::{self, Kw, LexErrorKind, ReservedWords, Token, TokenKind};
use crate::target::Target;

/// One indent level.
const INDENT: &str = "    ";

/// Format RAPID source text for "any RobotWare" (the RobotWare 8 reserved
/// words, ADR-009). Total: any input (valid or not) produces output; unknown
/// or invalid tokens are kept verbatim so nothing is lost.
#[must_use]
pub fn format_source(source: &str) -> String {
    format_with(source, ReservedWords::default())
}

/// [`format_source`] for `target`: only the target's reserved words are
/// upper-cased, so a RobotWare 6 `Break` instruction keeps its spelling.
#[must_use]
pub fn format_source_for(source: &str, target: &Target) -> String {
    format_with(source, target.reserved_words())
}

fn format_with(source: &str, words: ReservedWords) -> String {
    let items = gather(source, words);
    Printer::new(source.len()).print(&items)
}

/// One non-trivia token plus the trivia context around it. A sentinel item
/// with empty `text` carries file-final comments.
struct Item<'s> {
    kind: TokenKind,
    text: &'s str,
    /// A blank line separated this item from the previous code.
    blank_before: bool,
    /// Comments that stood on their own line(s) before this item.
    own_line_comments: Vec<&'s str>,
    /// A comment that trailed this item on its original line.
    trailing_comment: Option<&'s str>,
}

/// Split the raw token stream into non-trivia items with attached trivia.
fn gather(source: &str, words: ReservedWords) -> Vec<Item<'_>> {
    let tokens: Vec<Token> = lexer::lex_with(source, words);
    let mut items: Vec<Item<'_>> = Vec::new();
    let mut pending_comments: Vec<&str> = Vec::new();
    let mut newlines_since_code = 0usize;
    let mut newlines_since_comment = 0usize;
    let mut blank = false;

    for t in &tokens {
        match t.kind {
            TokenKind::Whitespace => {}
            TokenKind::Newline => {
                newlines_since_code += 1;
                newlines_since_comment += 1;
                // Two line breaks with no comment between them: a blank line.
                if newlines_since_comment >= 2 {
                    blank = true;
                }
            }
            TokenKind::Comment => {
                if newlines_since_code == 0 {
                    if let Some(prev) = items.last_mut() {
                        // Trails the previous code on its original line.
                        prev.trailing_comment = Some(t.text(source));
                    } else {
                        pending_comments.push(t.text(source));
                    }
                } else {
                    pending_comments.push(t.text(source));
                }
                newlines_since_comment = 0;
            }
            _ => {
                items.push(Item {
                    kind: t.kind,
                    text: t.text(source),
                    blank_before: blank,
                    own_line_comments: std::mem::take(&mut pending_comments),
                    trailing_comment: None,
                });
                newlines_since_code = 0;
                newlines_since_comment = 0;
                blank = false;
            }
        }
    }
    if !pending_comments.is_empty() {
        items.push(Item {
            kind: TokenKind::Whitespace, // sentinel: comments-only tail
            text: "",
            blank_before: blank,
            own_line_comments: pending_comments,
            trailing_comment: None,
        });
    }
    items
}

/// Keywords that break onto their own line one level shallower: they close
/// or continue a block (`ENDIF`, `ELSE`, `CASE`, routine sections, …).
fn closes_level(kw: Kw) -> bool {
    matches!(
        kw,
        Kw::Elseif
            | Kw::Else
            | Kw::Endif
            | Kw::Endwhile
            | Kw::Endfor
            | Kw::Endtest
            | Kw::Case
            | Kw::Default
            | Kw::Endproc
            | Kw::Endfunc
            | Kw::Endtrap
            | Kw::Endrecord
            | Kw::Endmodule
            | Kw::Error
            | Kw::Backward
            | Kw::Undo
    )
}

/// Keywords that start a declaration line.
fn starts_decl(kw: Kw) -> bool {
    matches!(
        kw,
        Kw::Local
            | Kw::Alias
            | Kw::Var
            | Kw::Pers
            | Kw::Const
            | Kw::Proc
            | Kw::Func
            | Kw::Trap
            | Kw::Record
    )
}

/// `TASK` right before `VAR`/`PERS` acts as a declaration keyword although
/// it is not reserved (kernel §2.4, §2.18): it starts a declaration line and
/// prints in uppercase like the reserved words around it.
fn is_task_prefix(items: &[Item<'_>], i: usize) -> bool {
    items
        .get(i)
        .is_some_and(|it| it.kind == TokenKind::Ident && it.text.eq_ignore_ascii_case("task"))
        && items
            .get(i + 1)
            .is_some_and(|n| matches!(n.kind, TokenKind::Keyword(Kw::Var | Kw::Pers)))
}

/// Token classes that end a value, making a following `+`/`-` binary.
fn ends_value(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Ident
            | TokenKind::Number
            | TokenKind::String
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace
            | TokenKind::Keyword(Kw::True | Kw::False)
    )
}

/// A number, or a lexical error the number scanner produced: the tokens a
/// dot next to them could merge with on re-lexing.
fn number_like(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Number
            | TokenKind::Error(
                LexErrorKind::MalformedNumber
                    | LexErrorKind::BadRadixDigits
                    | LexErrorKind::NumberRunsIntoName
                    | LexErrorKind::NumberOutOfRange
            )
    )
}

/// Which header construct is currently open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Header {
    /// `MODULE name [(attrs)]`.
    Module,
    /// `PROC name (params)` / `FUNC type name (params)`.
    ProcFunc,
    /// `TRAP name` / `RECORD name`.
    TrapRecord,
}

struct Printer {
    out: String,
    indent: usize,
    at_line_start: bool,
    newline_pending: bool,
    /// Kinds of the last three tokens printed (newest last).
    recent: [Option<TokenKind>; 3],
    /// Inside `(…)` / `[…]` / `{…}`: structural triggers are off.
    delim_depth: usize,
    header: Option<Header>,
    /// First keyword on the current output line, if any.
    line_leader: Option<Kw>,
    /// The last printed token was a contextual `TASK` declaration prefix.
    prev_task: bool,
}

impl Printer {
    fn new(source_len: usize) -> Self {
        Self {
            out: String::with_capacity(source_len + source_len / 8),
            indent: 0,
            at_line_start: true,
            newline_pending: false,
            recent: [None; 3],
            delim_depth: 0,
            header: None,
            line_leader: None,
            prev_task: false,
        }
    }

    fn print(mut self, items: &[Item<'_>]) -> String {
        for i in 0..items.len() {
            let item = &items[i];
            if item.text.is_empty() {
                // Sentinel: file-final comments.
                self.flush_own_line_comments(item);
                continue;
            }

            // Structural line breaks before block-closing and declaration
            // keywords (outside brackets only).
            let task_prefix = is_task_prefix(items, i);
            if self.delim_depth == 0
                && let TokenKind::Keyword(kw) = item.kind
                && (closes_level(kw) || (starts_decl(kw) && !self.prev_is_decl_chain()))
            {
                self.newline_pending = true;
            }
            if self.delim_depth == 0 && task_prefix && !self.prev_is_decl_chain() {
                self.newline_pending = true;
            }

            let had_comments = !item.own_line_comments.is_empty();
            self.flush_own_line_comments(item);
            let blank = item.blank_before && !had_comments;

            if self.newline_pending {
                self.break_line(blank);
            }

            // Dedent before printing a block-closing keyword.
            if self.at_line_start
                && self.delim_depth == 0
                && let TokenKind::Keyword(kw) = item.kind
                && closes_level(kw)
            {
                self.indent = self.indent.saturating_sub(1);
            }

            self.emit(item, task_prefix);
            self.prev_task = task_prefix;
            let next_kind = items.get(i + 1).map(|n| n.kind);
            self.post_token(item.kind, next_kind);

            if let Some(c) = item.trailing_comment {
                self.out.push(' ');
                self.out.push_str(c);
                self.newline_pending = true;
            }
        }
        while self.out.ends_with(['\n', ' ']) {
            self.out.pop();
        }
        if !self.out.is_empty() {
            self.out.push('\n');
        }
        self.out
    }

    /// Standalone comments: each on its own line at the current indent.
    fn flush_own_line_comments(&mut self, item: &Item<'_>) {
        let mut first = true;
        for c in &item.own_line_comments {
            if !self.at_line_start || self.newline_pending {
                self.break_line(first && item.blank_before);
            }
            first = false;
            self.write_indent();
            self.out.push_str(c);
            self.newline_pending = true;
        }
    }

    fn break_line(&mut self, blank: bool) {
        self.out.push('\n');
        if blank {
            self.out.push('\n');
        }
        self.at_line_start = true;
        self.newline_pending = false;
        self.line_leader = None;
    }

    fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str(INDENT);
        }
        self.at_line_start = false;
    }

    fn emit(&mut self, item: &Item<'_>, task_prefix: bool) {
        if self.at_line_start {
            self.write_indent();
            if let TokenKind::Keyword(kw) = item.kind {
                self.line_leader = Some(kw);
            }
        } else if self.needs_space_before(item.kind) {
            self.out.push(' ');
        }

        if task_prefix || matches!(item.kind, TokenKind::Keyword(_)) {
            // Canonical casing for reserved words (and contextual TASK).
            for ch in item.text.chars() {
                self.out.push(ch.to_ascii_uppercase());
            }
        } else {
            self.out.push_str(item.text);
        }

        self.recent = [self.recent[1], self.recent[2], Some(item.kind)];
    }

    /// The token printed immediately before the current one.
    fn prev(&self) -> Option<TokenKind> {
        self.recent[2]
    }

    fn prev_is_decl_chain(&self) -> bool {
        self.prev_task || matches!(self.prev(), Some(TokenKind::Keyword(Kw::Local)))
    }

    /// `\Name:=value` is written tight: an Assign following `\` + ident.
    fn assign_is_switch(&self) -> bool {
        matches!(
            (self.recent[1], self.recent[2]),
            (Some(TokenKind::Backslash), Some(TokenKind::Ident))
        )
    }

    fn needs_space_before(&self, kind: TokenKind) -> bool {
        use TokenKind as T;
        let Some(prev) = self.prev() else {
            return false;
        };

        // Merge guards: `1 . 5` must not become `1.5`, nor `p. 2` become
        // `p.2` (a name and the number `.2`), on re-lexing, so dots keep
        // their distance from number neighbours on both sides. Valid RAPID
        // never puts a number next to a component-access dot. A broken
        // number (`2P`, `1.5E+`) counts as a number: `p. 2P` must not
        // become `p.2P`, the name `p` and the broken number `.2P`. (Both
        // cases were found by the RAPID fuzzer, M1-a2b.)
        if matches!(kind, T::Dot) && number_like(prev) {
            return true;
        }
        if number_like(kind) && matches!(prev, T::Dot) {
            return true;
        }
        // Always tight after these (`?` only occurs in conditional
        // arguments, `\Switch?param`)…
        if matches!(
            prev,
            T::LParen | T::LBracket | T::LBrace | T::Dot | T::Backslash | T::Question
        ) {
            return false;
        }
        // …and always tight before these.
        if matches!(
            kind,
            T::Comma | T::Semi | T::Colon | T::Dot | T::RParen | T::RBracket | T::RBrace
        ) {
            return false;
        }
        match kind {
            // `x := 1` spaced; `\Num:=5` tight.
            T::Assign => !self.assign_is_switch(),
            // Conditional argument `\WObj?wobj`: tight like `\Num:=5`.
            T::Question => !self.assign_is_switch(),
            // Opening delimiters: tight after a callee/array name or a
            // closing delimiter (`Abs(…`, `samples{…`, `[[…`); spaced after
            // keywords, operators, `:=`, commas — and before a module
            // attribute list (`MODULE m (SYSMODULE)`, manual style p. 330).
            T::LParen | T::LBrace => {
                if self.header == Some(Header::Module) {
                    return true;
                }
                !matches!(prev, T::Ident | T::RParen | T::RBracket | T::RBrace)
            }
            T::LBracket => !matches!(prev, T::Ident | T::RBracket),
            // A switch `\` is spaced from what precedes it.
            T::Backslash => true,
            // Signs and binary +/- always get a space before them (after an
            // opening delimiter the early return above already said tight).
            T::Plus | T::Minus => true,
            _ => {
                // After `:=`: spaced unless it was a tight switch-assign.
                if matches!(prev, T::Assign) {
                    return !matches!(self.recent[0], Some(T::Backslash));
                }
                // After `+`/`-`: space only when that sign was binary, which
                // is when the token before the sign ended a value.
                if matches!(prev, T::Plus | T::Minus) {
                    return self.recent[1].is_some_and(ends_value);
                }
                true
            }
        }
    }

    fn post_token(&mut self, kind: TokenKind, next: Option<TokenKind>) {
        use TokenKind as T;
        match kind {
            T::LParen | T::LBracket | T::LBrace => self.delim_depth += 1,
            T::RParen | T::RBracket | T::RBrace => {
                self.delim_depth = self.delim_depth.saturating_sub(1);
                // End of `PROC p(params)` / `FUNC t f(params)` /
                // `MODULE m (attrs)` headers.
                if self.delim_depth == 0
                    && matches!(kind, T::RParen)
                    && matches!(self.header, Some(Header::ProcFunc | Header::Module))
                {
                    self.header = None;
                    self.newline_pending = true;
                    self.indent += 1;
                }
            }
            T::Semi => {
                if self.delim_depth == 0 {
                    self.newline_pending = true;
                }
            }
            // An unterminated string ran to the end of its line: whatever
            // followed on the next line must stay there, or re-lexing would
            // read it into the string (found by the RAPID fuzzer, M1-a2b).
            T::Error(LexErrorKind::UnterminatedString) => self.newline_pending = true,
            T::Colon => {
                if self.delim_depth == 0 {
                    // CASE/DEFAULT bodies indent; labels do not.
                    if matches!(self.line_leader, Some(Kw::Case | Kw::Default)) {
                        self.indent += 1;
                    }
                    self.newline_pending = true;
                }
            }
            T::Ident if self.delim_depth == 0 => match self.header {
                // `TRAP name` / `RECORD name`: the header ends at the name.
                Some(Header::TrapRecord) => {
                    self.header = None;
                    self.newline_pending = true;
                    self.indent += 1;
                }
                // `MODULE name`: ends here unless an attribute list follows.
                Some(Header::Module) if next != Some(T::LParen) => {
                    self.header = None;
                    self.newline_pending = true;
                    self.indent += 1;
                }
                _ => {}
            },
            T::Keyword(kw) if self.delim_depth == 0 => match kw {
                Kw::Module => self.header = Some(Header::Module),
                Kw::Proc | Kw::Func => self.header = Some(Header::ProcFunc),
                Kw::Trap | Kw::Record => self.header = Some(Header::TrapRecord),
                // These end their line and open an indented block. (A
                // parenthesised ERROR list would land on the next line —
                // tolerated in v1; it still reparses identically.)
                Kw::Then | Kw::Do | Kw::Else | Kw::Error | Kw::Backward | Kw::Undo => {
                    self.newline_pending = true;
                    self.indent += 1;
                }
                // TEST indents its CASE bodies via CASE's close-and-reopen.
                Kw::Test => self.indent += 1,
                // Block-enders stand alone: nothing follows them on a line.
                Kw::Endif
                | Kw::Endwhile
                | Kw::Endfor
                | Kw::Endtest
                | Kw::Endproc
                | Kw::Endfunc
                | Kw::Endtrap
                | Kw::Endrecord
                | Kw::Endmodule => {
                    self.newline_pending = true;
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn formats_a_small_module() {
        let src = "module  m\nproc main()\nx:=1;  ! trailing\n\n! own line\nif x>0 then\nx := x*2 ;\nendif\nendproc\nendmodule";
        let expected = "MODULE m\n    PROC main()\n        x := 1; ! trailing\n\n        ! own line\n        IF x > 0 THEN\n            x := x * 2;\n        ENDIF\n    ENDPROC\nENDMODULE\n";
        assert_eq!(format_source(src), expected);
    }

    #[test]
    fn formatting_is_idempotent_on_basics() {
        let src = "MODULE m\n    VAR num x := -3;\n    PROC p(num a, \\num b | num c)\n        MoveJ \\Conc, p10, v1000 \\V:=1200, z50, tool0 \\WObj:=wobj1;\n        samples{1} := Abs(-a + +b) * 2;\n    ENDPROC\nENDMODULE\n";
        let once = format_source(src);
        let twice = format_source(&once);
        assert_eq!(once, twice, "second pass changed the output:\n{once}");
    }

    #[test]
    fn test_case_layout() {
        let src = "MODULE m\nPROC p()\nTEST n CASE 1, 2: x := 1; CASE 3: x := 2; DEFAULT: x := 3; ENDTEST\nENDPROC\nENDMODULE\n";
        let formatted = format_source(src);
        let expected = "MODULE m\n    PROC p()\n        TEST n\n        CASE 1, 2:\n            x := 1;\n        CASE 3:\n            x := 2;\n        DEFAULT:\n            x := 3;\n        ENDTEST\n    ENDPROC\nENDMODULE\n";
        assert_eq!(formatted, expected);
    }

    #[test]
    fn labels_do_not_indent_and_compact_if_stays_one_line() {
        let src = "MODULE m\nPROC p()\nIF n = 7 GOTO skip;\nskip:\nn := 0;\nENDPROC\nENDMODULE\n";
        let formatted = format_source(src);
        let expected = "MODULE m\n    PROC p()\n        IF n = 7 GOTO skip;\n        skip:\n        n := 0;\n    ENDPROC\nENDMODULE\n";
        assert_eq!(formatted, expected);
    }

    #[test]
    fn statement_after_block_end_gets_its_own_line() {
        let src = "MODULE m\nPROC p()\nIF a THEN\nx := 1;\nENDIF y := 2;\nWHILE a DO\nx := 1;\nENDWHILE z := 3;\nENDPROC\nENDMODULE\n";
        let formatted = format_source(src);
        let expected = "MODULE m\n    PROC p()\n        IF a THEN\n            x := 1;\n        ENDIF\n        y := 2;\n        WHILE a DO\n            x := 1;\n        ENDWHILE\n        z := 3;\n    ENDPROC\nENDMODULE\n";
        assert_eq!(formatted, expected);
    }

    #[test]
    fn module_attributes_stay_on_header_line() {
        let src = "MODULE m (SYSMODULE, NOSTEPIN)\nVAR num x;\nENDMODULE\n";
        let formatted = format_source(src);
        let expected = "MODULE m (SYSMODULE, NOSTEPIN)\n    VAR num x;\nENDMODULE\n";
        assert_eq!(formatted, expected);
    }

    #[test]
    fn error_section_and_blank_lines() {
        let src = "MODULE m\nPROC p()\nx := 1;\n\n\n\ny := 2;\nERROR\nRAISE;\nENDPROC\nENDMODULE\n";
        let formatted = format_source(src);
        let expected = "MODULE m\n    PROC p()\n        x := 1;\n\n        y := 2;\n    ERROR\n        RAISE;\n    ENDPROC\nENDMODULE\n";
        assert_eq!(formatted, expected);
    }

    #[test]
    fn total_on_invalid_input() {
        let out = format_source("@@ \"unterminated\n%% ???");
        assert!(!out.is_empty());
        // Non-trivia bytes survive verbatim.
        assert!(out.contains("@"));
        assert!(out.contains("\"unterminated"));
    }

    /// A dot never touches a number: `p.2` would re-lex as the name `p` and
    /// the number `.2`, changing the tokens (found by the RAPID fuzzer,
    /// regression file `tests/corpus/fuzz/dot-before-number.mod`).
    #[test]
    fn a_dot_keeps_its_distance_from_numbers() {
        for (src, want) in [
            ("p. 2", "p. 2\n"),
            ("p .2", "p .2\n"),
            ("1 . 5", "1 . 5\n"),
            ("x.y", "x.y\n"),
            // Broken numbers too (`tests/corpus/fuzz/dot-before-broken-number.mod`).
            ("p. 2P", "p. 2P\n"),
            ("p. 1.5E+", "p. 1.5E+\n"),
            ("2P .x", "2P .x\n"),
        ] {
            let once = format_source(src);
            assert_eq!(once, want, "{src:?}");
            let kinds = |s: &str| {
                lexer::lex(s)
                    .into_iter()
                    .filter(|t| !t.kind.is_trivia())
                    .map(|t| t.kind)
                    .collect::<Vec<_>>()
            };
            assert_eq!(kinds(&once), kinds(src), "{src:?} re-lexes differently");
            assert_eq!(format_source(&once), once, "{src:?} is not a fixpoint");
        }
    }

    /// What follows an unterminated string on the next line stays on its
    /// own line: joined, it would re-lex as part of the string (found by
    /// the RAPID fuzzer, regression file
    /// `tests/corpus/fuzz/unterminated-string-next-line.mod`).
    #[test]
    fn an_unterminated_string_keeps_its_line_end() {
        let src = "MODULE m\nPROC p()\nTPWrite \"open;\nRAISE;\nENDPROC\nENDMODULE\n";
        let once = format_source(src);
        assert_eq!(
            once,
            "MODULE m\n    PROC p()\n        TPWrite \"open;\n        RAISE;\n    ENDPROC\nENDMODULE\n",
            "{src:?}"
        );
        let kinds = |s: &str| {
            lexer::lex(s)
                .into_iter()
                .filter(|t| !t.kind.is_trivia())
                .map(|t| t.kind)
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds(&once), kinds(src), "re-lexes differently");
        assert_eq!(format_source(&once), once, "not a fixpoint");
    }

    #[test]
    fn empty_input_formats_to_empty() {
        assert_eq!(format_source(""), "");
        assert_eq!(format_source("   \n\n  "), "");
    }
}
