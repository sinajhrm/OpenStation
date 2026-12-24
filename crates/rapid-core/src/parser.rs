//! RAPID module parser (chumsky, ADR-003): token stream → [`crate::ast`],
//! with error recovery and structured [`Diagnostic`]s.
//!
//! Totality: [`parse_module`] never panics and never overflows the stack on
//! hostile input — a pre-scan depth guard rejects absurd nesting, and the
//! parse itself runs on a thread with a large fixed stack (the `stacker`
//! feature of chumsky needs a C compiler this toolchain lacks, ADR-005).
//!
//! Grammar source: the syntax summary of the *Technical reference manual —
//! RAPID kernel*, 3HAC098388-001 rev C (RobotWare 8.3), chapter 10
//! (pp. 131–139), with the statement shapes also matching 3HAC16581-1 rev J.
//! Deliberate, documented differences (`docs/decisions.md`, kernel
//! verification log): prefix `NOT` and unary signs are accepted in any
//! operand position (ABB's own examples write `a AND NOT b`, which the
//! summary EBNF does not derive), and placeholders (`<SMT>`, `<EXP>`, …,
//! §2.9) are not supported yet.

use crate::ast::{
    AliasDecl, Arg, BinOp, DataDecl, DataKind, Decl, Expr, Ident, Module, Param, ParamGroup,
    ParamMode, RecordDecl, RoutineDecl, RoutineKind, Stmt, TestCase, UnOp,
};
use crate::diag::Diagnostic;
use crate::lexer::{self, Kw, Span, TokenKind};
use crate::target::{self, Target};
use chumsky::error::RichReason;
use chumsky::input::{Input as _, MappedInput};
use chumsky::pratt::{infix, left, prefix};
use chumsky::prelude::*;
use std::fmt;

/// Result of [`parse_module`]: the module (present even after recovered
/// errors) and every diagnostic found, lexical ones included.
#[derive(Debug)]
pub struct ParseOutcome {
    /// The parsed module. `None` only when the input is too broken to
    /// recover a module shape at all.
    pub module: Option<Module>,
    /// All diagnostics, in source order of discovery. Empty means the file
    /// parsed cleanly.
    pub diagnostics: Vec<Diagnostic>,
}

/// Deepest allowed nesting (delimiters, block statements, prefix-operator
/// runs). A guard, not a RAPID rule: real programs sit far below it, and the
/// cap keeps the recursive-descent parse within its fixed stack.
pub const MAX_NESTING_DEPTH: usize = 512;

/// Stack size for the parse thread. 512 nested levels of chumsky frames fit
/// comfortably; the default 1 MiB main-thread stack on Windows would not.
const PARSE_STACK_BYTES: usize = 64 * 1024 * 1024;

/// Parse one RAPID module file for "any RobotWare": the union of the
/// manuals on file, with the RobotWare 8 reserved words (ADR-009). Total:
/// any input yields a [`ParseOutcome`], never a panic. Clean parse ⇒
/// `diagnostics` is empty and `module` is `Some`.
#[must_use]
pub fn parse_module(source: &str) -> ParseOutcome {
    let tokens = lexer::lex(source);
    let mut outcome = parse_tokens(source, &tokens);
    let mut hints = target::check_reserved_switches(&tokens, None);
    outcome.diagnostics.append(&mut hints);
    outcome
}

/// Parse one RAPID module file for `target`: lexed with the target's
/// reserved words, then checked against the target rules that need the
/// source text (character set, comments in records, persistent
/// declarations on their own lines; [`crate::target`]). Those checks add
/// errors, and warnings where the manuals on file cannot settle a rule; a
/// clean parse has no diagnostics at all. Total, like [`parse_module`].
#[must_use]
pub fn parse_module_for(source: &str, target: &Target) -> ParseOutcome {
    let tokens = lexer::lex_with(source, target.reserved_words());
    let mut outcome = parse_tokens(source, &tokens);
    let mut hints = target::check_reserved_switches(&tokens, Some(target));
    outcome.diagnostics.append(&mut hints);
    let mut text_diags = target::check_text(source, &tokens, outcome.module.as_ref(), target);
    outcome.diagnostics.append(&mut text_diags);
    outcome
}

/// Parse already-lexed `tokens` of `source`.
fn parse_tokens(source: &str, tokens: &[lexer::Token]) -> ParseOutcome {
    let mut diagnostics = Vec::new();
    for t in tokens {
        match t.kind {
            TokenKind::Error(kind) => diagnostics.push(Diagnostic::error(t.span, kind.message())),
            TokenKind::Ident => {
                // §2.3: at most 32 characters. Reported here, with the token
                // kept, so an over-long name never derails the parse.
                let len = t.text(source).chars().count();
                if len > lexer::MAX_IDENT_LEN {
                    diagnostics.push(Diagnostic::error(
                        t.span,
                        format!(
                            "this name is {len} characters long, but RAPID allows at most {} — \
                             shorten it",
                            lexer::MAX_IDENT_LEN
                        ),
                    ));
                }
            }
            _ => {}
        }
    }
    let ptoks: Vec<(PTok<'_>, SimpleSpan)> =
        tokens.iter().filter_map(|t| to_ptok(t, source)).collect();
    if let Some(d) = depth_guard(&ptoks) {
        diagnostics.push(d);
        return ParseOutcome {
            module: None,
            diagnostics,
        };
    }
    let (module, mut parse_diags) = parse_with_big_stack(source.len(), &ptoks);
    diagnostics.append(&mut parse_diags);
    ParseOutcome {
        module,
        diagnostics,
    }
}

// ---------------------------------------------------------------------------
// Parser-facing tokens
// ---------------------------------------------------------------------------

/// Token as the parser sees it: trivia dropped, text attached where the AST
/// needs it. Spans travel separately as [`SimpleSpan`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum PTok<'s> {
    Ident(&'s str),
    Kw(Kw),
    Num(&'s str),
    Str(&'s str),
    Comma,
    Semi,
    Colon,
    Dot,
    Assign,
    Eq,
    Lt,
    Gt,
    Le,
    Ge,
    Ne,
    Plus,
    Minus,
    Star,
    Slash,
    Backslash,
    Pipe,
    Question,
    Percent,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
}

impl fmt::Display for PTok<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ident(s) | Self::Num(s) | Self::Str(s) => f.write_str(s),
            Self::Kw(k) => write!(f, "{}", format!("{k:?}").to_ascii_uppercase()),
            Self::Comma => f.write_str(","),
            Self::Semi => f.write_str(";"),
            Self::Colon => f.write_str(":"),
            Self::Dot => f.write_str("."),
            Self::Assign => f.write_str(":="),
            Self::Eq => f.write_str("="),
            Self::Lt => f.write_str("<"),
            Self::Gt => f.write_str(">"),
            Self::Le => f.write_str("<="),
            Self::Ge => f.write_str(">="),
            Self::Ne => f.write_str("<>"),
            Self::Plus => f.write_str("+"),
            Self::Minus => f.write_str("-"),
            Self::Star => f.write_str("*"),
            Self::Slash => f.write_str("/"),
            Self::Backslash => f.write_str("\\"),
            Self::Pipe => f.write_str("|"),
            Self::Question => f.write_str("?"),
            Self::Percent => f.write_str("%"),
            Self::LParen => f.write_str("("),
            Self::RParen => f.write_str(")"),
            Self::LBracket => f.write_str("["),
            Self::RBracket => f.write_str("]"),
            Self::LBrace => f.write_str("{"),
            Self::RBrace => f.write_str("}"),
        }
    }
}

/// Lexer token → parser token. Trivia and error tokens return `None` (error
/// tokens already became diagnostics in [`parse_module`]).
fn to_ptok<'s>(t: &lexer::Token, source: &'s str) -> Option<(PTok<'s>, SimpleSpan)> {
    let p = match t.kind {
        TokenKind::Whitespace | TokenKind::Newline | TokenKind::Comment | TokenKind::Error(_) => {
            return None;
        }
        TokenKind::Ident => PTok::Ident(t.text(source)),
        TokenKind::Keyword(k) => PTok::Kw(k),
        TokenKind::Number => PTok::Num(t.text(source)),
        TokenKind::String => PTok::Str(t.text(source)),
        TokenKind::Comma => PTok::Comma,
        TokenKind::Semi => PTok::Semi,
        TokenKind::Colon => PTok::Colon,
        TokenKind::Dot => PTok::Dot,
        TokenKind::Assign => PTok::Assign,
        TokenKind::Eq => PTok::Eq,
        TokenKind::Lt => PTok::Lt,
        TokenKind::Gt => PTok::Gt,
        TokenKind::Le => PTok::Le,
        TokenKind::Ge => PTok::Ge,
        TokenKind::Ne => PTok::Ne,
        TokenKind::Plus => PTok::Plus,
        TokenKind::Minus => PTok::Minus,
        TokenKind::Star => PTok::Star,
        TokenKind::Slash => PTok::Slash,
        TokenKind::Backslash => PTok::Backslash,
        TokenKind::Pipe => PTok::Pipe,
        TokenKind::Question => PTok::Question,
        TokenKind::Percent => PTok::Percent,
        TokenKind::LParen => PTok::LParen,
        TokenKind::RParen => PTok::RParen,
        TokenKind::LBracket => PTok::LBracket,
        TokenKind::RBracket => PTok::RBracket,
        TokenKind::LBrace => PTok::LBrace,
        TokenKind::RBrace => PTok::RBrace,
    };
    Some((p, SimpleSpan::from(t.span.start..t.span.end)))
}

/// Decode a RAPID string literal (raw text with quotes) into its value.
/// `""` → `"`, `\\` → `\`, `\xx` → the character with code `xx` (kernel
/// §2.7: codes above 127 are stored as that character in UTF-8, which is
/// exactly what pushing U+00xx into a Rust `String` does). The lexer
/// guarantees the shape, so malformed tails cannot reach the fallbacks.
fn decode_string(raw: &str) -> String {
    let inner = raw.get(1..raw.len().saturating_sub(1)).unwrap_or("");
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                chars.next(); // the second quote of a doubled pair
                out.push('"');
            }
            '\\' => match chars.next() {
                Some('\\') => out.push('\\'),
                Some(h) => {
                    let l = chars.next().unwrap_or('0');
                    let mut hex = String::new();
                    hex.push(h);
                    hex.push(l);
                    let byte = u8::from_str_radix(&hex, 16).unwrap_or(0);
                    out.push(char::from(byte));
                }
                None => {}
            },
            other => out.push(other),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Guards
// ---------------------------------------------------------------------------

/// Reject input whose nesting could exhaust the parse stack. Counts
/// delimiter depth plus block-statement depth (block `IF` detected by a
/// bounded lookahead for `THEN` before the statement's `;`), and runs of
/// prefix-operator tokens. Purely an implementation guard — logged with
/// ADR-003 in `docs/decisions.md`, not a RAPID language rule.
fn depth_guard(toks: &[(PTok<'_>, SimpleSpan)]) -> Option<Diagnostic> {
    let mut depth: usize = 0;
    let mut prefix_run: usize = 0;
    for (i, (t, s)) in toks.iter().enumerate() {
        match t {
            PTok::LParen | PTok::LBracket | PTok::LBrace => depth += 1,
            PTok::RParen | PTok::RBracket | PTok::RBrace => depth = depth.saturating_sub(1),
            PTok::Kw(Kw::While | Kw::For | Kw::Test) => depth += 1,
            PTok::Kw(Kw::Endwhile | Kw::Endfor | Kw::Endtest | Kw::Endif) => {
                depth = depth.saturating_sub(1);
            }
            PTok::Kw(Kw::If) => {
                // Block IF (`IF c THEN …`) nests; Compact IF (`IF c stmt;`)
                // does not. Lookahead is capped so hostile input stays O(n).
                let block = toks
                    .iter()
                    .skip(i + 1)
                    .take(64)
                    .find_map(|(t2, _)| match t2 {
                        PTok::Kw(Kw::Then) => Some(true),
                        PTok::Semi => Some(false),
                        _ => None,
                    })
                    .unwrap_or(false);
                if block {
                    depth += 1;
                }
            }
            _ => {}
        }
        prefix_run = match t {
            PTok::Kw(Kw::Not) | PTok::Plus | PTok::Minus => prefix_run + 1,
            _ => 0,
        };
        if depth > MAX_NESTING_DEPTH || prefix_run > MAX_NESTING_DEPTH {
            return Some(Diagnostic::error(
                sp(*s),
                format!(
                    "nesting is deeper than {MAX_NESTING_DEPTH} levels here — split the \
                     expression or statement into smaller parts"
                ),
            ));
        }
    }
    None
}

/// Run the chumsky parse on a thread with a big fixed stack, so deep (but
/// guard-approved) nesting cannot overflow. Falls back to the current thread
/// if the OS refuses a new one; a panicking parse (a bug, not expected)
/// becomes a diagnostic instead of taking the process down.
fn parse_with_big_stack<'s>(
    source_len: usize,
    toks: &[(PTok<'s>, SimpleSpan)],
) -> (Option<Module>, Vec<Diagnostic>) {
    std::thread::scope(|scope| {
        let builder = std::thread::Builder::new()
            .name("rapid-parse".to_owned())
            .stack_size(PARSE_STACK_BYTES);
        match builder.spawn_scoped(scope, || run_parse(source_len, toks)) {
            Ok(handle) => handle.join().unwrap_or_else(|_| {
                (
                    None,
                    vec![Diagnostic::error(
                        Span { start: 0, end: 0 },
                        "internal parser failure on this file — please report it as an \
                         OpenStation bug",
                    )],
                )
            }),
            Err(_) => run_parse(source_len, toks),
        }
    })
}

fn run_parse(
    source_len: usize,
    toks: &[(PTok<'_>, SimpleSpan)],
) -> (Option<Module>, Vec<Diagnostic>) {
    let eoi = SimpleSpan::from(source_len..source_len);
    let (module, errors) = module_parser()
        .parse(toks.split_token_span(eoi))
        .into_output_errors();
    let diagnostics = errors.iter().map(rich_to_diag).collect();
    (module, diagnostics)
}

// ---------------------------------------------------------------------------
// Diagnostics from chumsky errors
// ---------------------------------------------------------------------------

fn sp(s: SimpleSpan) -> Span {
    Span {
        start: s.start,
        end: s.end,
    }
}

fn rich_to_diag(e: &Rich<'_, PTok<'_>>) -> Diagnostic {
    if let RichReason::Custom(message) = e.reason() {
        return Diagnostic::error(sp(*e.span()), message.clone());
    }
    let found = e
        .found()
        .map_or_else(|| "end of file".to_owned(), |t| format!("'{t}'"));
    let mut expected: Vec<String> = e.expected().map(ToString::to_string).collect();
    expected.sort();
    expected.dedup();
    let message = if expected.is_empty() {
        format!("unexpected {found}")
    } else {
        let shown = expected.len().min(6);
        let mut list = expected.get(..shown).unwrap_or_default().join(", ");
        if expected.len() > shown {
            list.push_str(&format!(" (or {} more)", expected.len() - shown));
        }
        format!("expected {list}, found {found}")
    };
    Diagnostic::error(sp(*e.span()), message)
}

// ---------------------------------------------------------------------------
// Grammar
// ---------------------------------------------------------------------------

type PInput<'s> = MappedInput<'s, PTok<'s>, SimpleSpan, &'s [(PTok<'s>, SimpleSpan)]>;
type PExtra<'s> = extra::Err<Rich<'s, PTok<'s>, SimpleSpan>>;

/// Statement/declaration boundary tokens: error recovery never skips past
/// one, so a broken statement cannot swallow the rest of its block.
fn is_sync_token(t: &PTok<'_>) -> bool {
    matches!(
        t,
        PTok::Semi
            | PTok::Kw(
                Kw::Module
                    | Kw::Endmodule
                    | Kw::Local
                    | Kw::Alias
                    | Kw::Var
                    | Kw::Pers
                    | Kw::Const
                    | Kw::Proc
                    | Kw::Endproc
                    | Kw::Func
                    | Kw::Endfunc
                    | Kw::Trap
                    | Kw::Endtrap
                    | Kw::Record
                    | Kw::Endrecord
                    | Kw::Then
                    | Kw::Else
                    | Kw::Elseif
                    | Kw::Endif
                    | Kw::Endwhile
                    | Kw::Endfor
                    | Kw::Endtest
                    | Kw::Case
                    | Kw::Default
                    | Kw::Error
                    | Kw::Undo
                    | Kw::Backward
            )
    )
}

/// Where a missing token belonged: an empty span at the start of the token
/// found in its place.
fn missing_at(found: SimpleSpan) -> Span {
    Span {
        start: found.start,
        end: found.start,
    }
}

/// A statement list that began after an inserted token (a THEN, DO or ':'):
/// it opens with a `Stmt::Error` marker for the missing token.
fn prepend_missing(missing: Option<Span>, mut body: Vec<Stmt>) -> Vec<Stmt> {
    if let Some(span) = missing {
        body.insert(0, Stmt::Error { span });
    }
    body
}

/// A statement list closed by an inserted terminator ends with a
/// `Stmt::Error` marker for it.
fn append_missing(missing: Option<Span>, body: &mut Vec<Stmt>) {
    if let Some(span) = missing {
        body.push(Stmt::Error { span });
    }
}

// Stop predicates for the missing-token recoveries in the grammar. Each gets
// the keyword of the construct being recovered (`own`) and the token found.

/// Any token: a separator inside a construct is missing whatever follows.
fn any_token(_own: Kw, _t: &PTok<'_>) -> bool {
    true
}

/// `FOR i FROM a DO` / `FOR i FROM a STEP s DO`: the `TO <end value>` is
/// missing.
fn do_or_step(_own: Kw, t: &PTok<'_>) -> bool {
    matches!(t, PTok::Kw(Kw::Do | Kw::Step))
}

/// A block statement whose terminator `own` is not where it belongs has
/// been cut off when the token found ends the routine's statement list (the
/// routine's own terminator, a section, the next module item) or closes or
/// continues some *other* block (an enclosing one, most likely): its `own`
/// terminator is missing. A token that could continue this very block is
/// not taken as a cut-off.
fn closes_block_early(own: Kw, t: &PTok<'_>) -> bool {
    let PTok::Kw(k) = *t else {
        return false;
    };
    let continues_own = match own {
        Kw::Endif => matches!(k, Kw::Else | Kw::Elseif),
        Kw::Endtest => matches!(k, Kw::Case | Kw::Default),
        _ => false,
    };
    let ends_or_continues_a_block = matches!(
        k,
        Kw::Endif
            | Kw::Else
            | Kw::Elseif
            | Kw::Endwhile
            | Kw::Endfor
            | Kw::Endtest
            | Kw::Case
            | Kw::Default
            | Kw::Endproc
            | Kw::Endfunc
            | Kw::Endtrap
            | Kw::Backward
            | Kw::Error
            | Kw::Undo
            | Kw::Proc
            | Kw::Func
            | Kw::Trap
            | Kw::Record
            | Kw::Module
            | Kw::Endmodule
    );
    k != own && !continues_own && ends_or_continues_a_block
}

/// A routine whose terminator is not where it belongs has been cut off when
/// the token found can only begin the next module item or end the module.
/// Data keywords are left out: VAR after statements is a misplaced routine
/// declaration as often as a module one.
fn routine_cut_off(_own: Kw, t: &PTok<'_>) -> bool {
    matches!(
        t,
        PTok::Kw(
            Kw::Proc
                | Kw::Func
                | Kw::Trap
                | Kw::Record
                | Kw::Local
                | Kw::Alias
                | Kw::Module
                | Kw::Endmodule
        )
    )
}

fn bin_expr(op: BinOp, lhs: Expr, rhs: Expr) -> Expr {
    let span = Span {
        start: lhs.span().start,
        end: rhs.span().end,
    };
    Expr::Binary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        span,
    }
}

fn un_expr(op: UnOp, op_span: Span, operand: Expr) -> Expr {
    let span = Span {
        start: op_span.start,
        end: operand.span().end,
    };
    Expr::Unary {
        op,
        operand: Box::new(operand),
        span,
    }
}

/// The argument list of a call (procedure call or function call), over the
/// expression grammar `expr`: possibly empty, `head {, arg | switch}`.
///
/// `module_parser` builds it twice, once inside the expression grammar's
/// `recursive` (over the weak handle it is given) and once after it, so the
/// grammar holds no strong reference to itself and is freed after every
/// parse (docs/decisions.md, package M1-a7).
fn call_args_parser<'s>(
    ident: impl Parser<'s, PInput<'s>, Ident, PExtra<'s>> + Clone + 's,
    expr: impl Parser<'s, PInput<'s>, Expr, PExtra<'s>> + Clone + 's,
) -> Boxed<'s, 's, PInput<'s>, Vec<Arg>, PExtra<'s>> {
    // `\Name`, `\Name := expr` (optional argument) or `\Name ? param`
    // (conditional argument) — §3.11, §4.6.
    let switch_arg = just(PTok::Backslash)
        .ignore_then(ident.clone())
        .then(
            choice((
                just(PTok::Question)
                    .ignore_then(expr.clone())
                    .map(|param| (true, param)),
                just(PTok::Assign)
                    .ignore_then(expr.clone())
                    .map(|value| (false, value)),
            ))
            .or_not(),
        )
        .map_with(|(name, tail), e| match tail {
            Some((true, param)) => Arg::Conditional {
                name,
                param,
                span: sp(e.span()),
            },
            Some((false, value)) => Arg::Switch {
                name,
                value: Some(value),
                span: sp(e.span()),
            },
            None => Arg::Switch {
                name,
                value: None,
                span: sp(e.span()),
            },
        })
        .boxed();

    // Required arguments may carry their parameter's name: `name := expr`.
    let named_arg = ident
        .then_ignore(just(PTok::Assign))
        .then(expr.clone())
        .map_with(|(name, value), e| Arg::Named {
            name,
            value,
            span: sp(e.span()),
        });

    // VERIFIED (§3.11, §4.6): a comma precedes every required argument but
    // is optional before an optional/conditional one — both
    // `v1000 \V:=1200, z50` and `\Conc, p10` are legal.
    let first_arg = choice((switch_arg.clone(), named_arg, expr.map(Arg::Positional)));
    let next_arg = just(PTok::Comma)
        .ignore_then(first_arg.clone())
        .or(switch_arg);
    first_arg
        .then(next_arg.repeated().collect::<Vec<_>>())
        .map(|(head, tail)| {
            let mut args = Vec::with_capacity(1 + tail.len());
            args.push(head);
            args.extend(tail);
            args
        })
        .or_not()
        .map(Option::unwrap_or_default)
        .boxed()
}

#[allow(clippy::too_many_lines)] // one grammar, one place; splitting it would scatter the language definition
fn module_parser<'s>() -> impl Parser<'s, PInput<'s>, Module, PExtra<'s>> {
    let kw = |k: Kw| just(PTok::Kw(k));
    // Missing structural tokens. Without these, a statement missing (say)
    // its ENDIF fails as a whole and the report lands on a later recovery
    // artifact — it used to be reported at the IF's THEN. Each helper
    // reports "missing X — found Y" at the token found and carries on as if
    // X were there; the message is emitted only when that happens. The
    // helpers yield `Some(span)` for an inserted token, and the construct
    // records it as a `Stmt::Error` marker (see `prepend_missing`), so a
    // recovered parse still carries an error node and lowering refuses it
    // even when a caller ignores the diagnostics.
    //
    // `found_where` describes the token at the cursor — or the end of input
    // — without consuming it, for those messages. `stop` limits it to tokens
    // it accepts.
    let found_where = |stop: fn(Kw, &PTok<'_>) -> bool, own: Kw| {
        any()
            .filter(move |t: &PTok<'_>| stop(own, t))
            .map_with(|t, e| (format!("'{t}'"), e.span()))
            .rewind()
            .or(end().map_with(|(), e| ("end of file".to_owned(), e.span())))
    };
    // A separator inside a construct — the THEN of an ELSEIF, a DO, a CASE
    // ':' — is taken as missing whatever follows it. Never used where the
    // token decides between two forms: the THEN after IF separates block and
    // Compact IF (§4.16, §4.17).
    let require_kw = move |k: Kw, what: &'static str| {
        kw(k).to(None).or(found_where(any_token, k).validate(
            move |(found, span): (String, SimpleSpan), _, emitter| {
                emitter.emit(Rich::custom(span, format!("{what} — found {found}")));
                Some(missing_at(span))
            },
        ))
    };
    let require_colon = move |owner: Kw, what: &'static str| {
        just(PTok::Colon)
            .to(None)
            .or(found_where(any_token, owner).validate(
                move |(found, span): (String, SimpleSpan), _, emitter| {
                    emitter.emit(Rich::custom(span, format!("{what} — found {found}")));
                    Some(missing_at(span))
                },
            ))
    };
    // A terminator (ENDIF, ENDWHILE, ENDPROC, …) is taken as missing only
    // when the token found shows its scope is over (`stop`). Anything else in
    // its place — a stray ENDIF inside a WHILE — is left to statement and
    // declaration recovery, which report it where it stands instead of
    // inventing a missing terminator.
    let require_end = move |k: Kw, what: &'static str, stop: fn(Kw, &PTok<'_>) -> bool| {
        kw(k).to(None).or(found_where(stop, k).validate(
            move |(found, span): (String, SimpleSpan), _, emitter| {
                emitter.emit(Rich::custom(span, format!("{what} — found {found}")));
                Some(missing_at(span))
            },
        ))
    };

    let ident = select! {
        PTok::Ident(s) = e => Ident { text: s.to_owned(), span: sp(e.span()) },
    };

    // ---- expressions -----------------------------------------------------

    // A function call's arguments contain expressions, and expressions
    // contain function calls. The argument grammar is therefore built twice
    // from one helper (`call_args_parser`): inside `recursive`, over the
    // handle the closure receives — a weak reference, so the expression
    // grammar does not keep itself alive — and after it, over the finished
    // expression grammar, for procedure calls. A recursive parser declared
    // first and defined later would hold a strong handle to itself and leak
    // the whole grammar on every parse (docs/decisions.md, package M1-a7).
    let expr = recursive(|expr| {
        let number = select! {
            // The lexer validated the shape and range; `number_value`
            // handles every §2.5 form (hex/octal/binary included). NaN is
            // an unreachable fallback, never a silent zero.
            PTok::Num(s) = e => Expr::Num {
                value: lexer::number_value(s).unwrap_or(f64::NAN),
                span: sp(e.span()),
            },
        };
        let string = select! {
            PTok::Str(raw) = e => Expr::Str {
                value: decode_string(raw),
                span: sp(e.span()),
            },
        };
        let boolean = select! {
            PTok::Kw(Kw::True) = e => Expr::Bool { value: true, span: sp(e.span()) },
            PTok::Kw(Kw::False) = e => Expr::Bool { value: false, span: sp(e.span()) },
        };

        let aggregate = expr
            .clone()
            .separated_by(just(PTok::Comma))
            .at_least(1)
            .collect::<Vec<_>>()
            .delimited_by(just(PTok::LBracket), just(PTok::RBracket))
            .map_with(|items, e| Expr::Aggregate {
                items,
                span: sp(e.span()),
            });

        let paren = expr
            .clone()
            .delimited_by(just(PTok::LParen), just(PTok::RParen))
            .map_with(|inner, e| Expr::Paren {
                inner: Box::new(inner),
                span: sp(e.span()),
            });

        let func_call = ident
            .then(
                call_args_parser(ident, expr.clone())
                    .delimited_by(just(PTok::LParen), just(PTok::RParen)),
            )
            .map_with(|(name, args), e| Expr::Call {
                name,
                args,
                span: sp(e.span()),
            });

        let atom = choice((
            number,
            string,
            boolean,
            aggregate,
            paren,
            func_call,
            ident.map(Expr::Ref),
        ))
        .boxed();

        // Postfix: array element `{i, j}` and record component `.name`.
        enum Post {
            Index(Vec<Expr>, usize),
            Field(Ident),
        }
        let index = expr
            .clone()
            .separated_by(just(PTok::Comma))
            .at_least(1)
            .collect::<Vec<_>>()
            .delimited_by(just(PTok::LBrace), just(PTok::RBrace))
            .map_with(|indices, e| Post::Index(indices, sp(e.span()).end));
        let field = just(PTok::Dot).ignore_then(ident).map(Post::Field);
        let postfixed = atom
            .then(index.or(field).repeated().collect::<Vec<_>>())
            .map(|(base, posts)| {
                posts.into_iter().fold(base, |b, p| {
                    let start = b.span().start;
                    match p {
                        Post::Index(indices, end) => Expr::Index {
                            base: Box::new(b),
                            indices,
                            span: Span { start, end },
                        },
                        Post::Field(name) => {
                            let end = name.span.end;
                            Expr::Field {
                                base: Box::new(b),
                                name,
                                span: Span { start, end },
                            }
                        }
                    }
                })
            })
            .boxed();

        // Operator priority — VERIFIED, kernel §3.1 p. 51: rows are
        // (1) * / DIV MOD, (2) + -, (3) relational, (4) AND, (5) XOR OR NOT,
        // same row left to right. Gapped pratt strengths make each unary
        // operator bind strictly between its neighbouring rows, matching the
        // EBNF (`[NOT] <logical term> …`, `[<addop>] <term> …`): NOT takes
        // everything through AND (`NOT a AND b` = NOT(a AND b)) but not
        // OR/XOR (`NOT a OR b` = (NOT a) OR b); a sign takes * but not +
        // (`-a * b` = -(a * b), `-a + b` = (-a) + b). Prefix operators are
        // also accepted after a binary operator (`a AND NOT b`, `a * -b`):
        // the EBNF does not derive that, but ABB's own manual examples use
        // it (`reg1 > 20 AND NOT highvalue`, 3HAC16581-1 rev J).
        let mul_ops = choice((
            just(PTok::Star).to(BinOp::Mul),
            just(PTok::Slash).to(BinOp::Div),
            kw(Kw::Div).to(BinOp::IntDiv),
            kw(Kw::Mod).to(BinOp::Mod),
        ));
        let add_ops = choice((
            just(PTok::Plus).to(BinOp::Add),
            just(PTok::Minus).to(BinOp::Sub),
        ));
        let rel_ops = choice((
            just(PTok::Le).to(BinOp::Le),
            just(PTok::Ge).to(BinOp::Ge),
            just(PTok::Ne).to(BinOp::Ne),
            just(PTok::Lt).to(BinOp::Lt),
            just(PTok::Gt).to(BinOp::Gt),
            just(PTok::Eq).to(BinOp::Eq),
        ));
        let sign_ops = choice((
            just(PTok::Minus).to(UnOp::Neg),
            just(PTok::Plus).to(UnOp::Pos),
        ))
        .map_with(|op, e| (op, sp(e.span())));
        let not_op = kw(Kw::Not)
            .to(UnOp::Not)
            .map_with(|op, e| (op, sp(e.span())));

        postfixed
            .pratt((
                infix(left(10), mul_ops, |l, op, r, _| bin_expr(op, l, r)),
                prefix(9, sign_ops, |(op, s), r, _| un_expr(op, s, r)),
                infix(left(8), add_ops, |l, op, r, _| bin_expr(op, l, r)),
                infix(left(6), rel_ops, |l, op, r, _| bin_expr(op, l, r)),
                infix(left(4), kw(Kw::And).to(BinOp::And), |l, op, r, _| {
                    bin_expr(op, l, r)
                }),
                prefix(3, not_op, |(op, s), r, _| un_expr(op, s, r)),
                infix(
                    left(2),
                    choice((kw(Kw::Or).to(BinOp::Or), kw(Kw::Xor).to(BinOp::Xor))),
                    |l, op, r, _| bin_expr(op, l, r),
                ),
            ))
            .boxed()
    });

    // ---- argument lists ---------------------------------------------------

    // A procedure call's arguments; a function call's are built inside the
    // expression grammar above, from the same helper.
    let call_args = call_args_parser(ident, expr.clone());

    // ---- statements -------------------------------------------------------

    let semi = || just(PTok::Semi);

    let assign = expr
        .clone()
        .then_ignore(just(PTok::Assign))
        .then(expr.clone())
        .then_ignore(semi())
        .map_with(|(target, value), e| Stmt::Assign {
            target,
            value,
            span: sp(e.span()),
        });

    let proc_call = ident
        .then(call_args)
        .then_ignore(semi())
        .map_with(|(name, args), e| Stmt::Call {
            name,
            args,
            span: sp(e.span()),
        });

    let goto = kw(Kw::Goto)
        .ignore_then(ident)
        .then_ignore(semi())
        .map_with(|label, e| Stmt::Goto {
            label,
            span: sp(e.span()),
        });

    let ret = kw(Kw::Return)
        .ignore_then(expr.clone().or_not())
        .then_ignore(semi())
        .map_with(|value, e| Stmt::Return {
            value,
            span: sp(e.span()),
        });

    let raise = kw(Kw::Raise)
        .ignore_then(expr.clone().or_not())
        .then_ignore(semi())
        .map_with(|error, e| Stmt::Raise {
            error,
            span: sp(e.span()),
        });

    let brk = kw(Kw::Break)
        .ignore_then(semi())
        .map_with(|_, e| Stmt::Break { span: sp(e.span()) });
    let cont = kw(Kw::Continue)
        .ignore_then(semi())
        .map_with(|_, e| Stmt::Continue { span: sp(e.span()) });
    let retry = kw(Kw::Retry)
        .ignore_then(semi())
        .map_with(|_, e| Stmt::Retry { span: sp(e.span()) });
    let trynext = kw(Kw::Trynext)
        .ignore_then(semi())
        .map_with(|_, e| Stmt::TryNext { span: sp(e.span()) });
    let exit = kw(Kw::Exit)
        .ignore_then(semi())
        .map_with(|_, e| Stmt::Exit { span: sp(e.span()) });

    let connect = kw(Kw::Connect)
        .ignore_then(expr.clone())
        .then_ignore(kw(Kw::With))
        .then(ident)
        .then_ignore(semi())
        .map_with(|(interrupt, trap), e| Stmt::Connect {
            interrupt,
            trap,
            span: sp(e.span()),
        });

    // The kernel's <simple statement>s (§4.1) — exactly what a Compact IF
    // may govern (§4.17).
    let simple_stmt = choice((
        goto,
        ret.clone(),
        raise.clone(),
        brk,
        cont,
        retry,
        trynext,
        exit,
        connect.clone(),
        assign.clone(),
        proc_call.clone(),
    ))
    .boxed();

    let label = ident
        .then_ignore(just(PTok::Colon))
        .map_with(|name, e| Stmt::Label {
            name,
            span: sp(e.span()),
        });

    let stmt = recursive(|stmt| {
        let stmts = stmt.repeated().collect::<Vec<Stmt>>().boxed();

        let if_stmt = kw(Kw::If)
            .ignore_then(expr.clone())
            .then(choice((
                // Block form: IF c THEN … {ELSEIF c THEN …} [ELSE …] ENDIF
                kw(Kw::Then)
                    .ignore_then(stmts.clone())
                    .then(
                        kw(Kw::Elseif)
                            .ignore_then(expr.clone())
                            .then(require_kw(
                                Kw::Then,
                                "missing THEN after the ELSEIF condition (kernel §4.16)",
                            ))
                            .then(stmts.clone())
                            .map(|((cond, missing), body)| (cond, prepend_missing(missing, body)))
                            .repeated()
                            .collect::<Vec<_>>(),
                    )
                    .then(kw(Kw::Else).ignore_then(stmts.clone()).or_not())
                    .then(require_end(
                        Kw::Endif,
                        "missing ENDIF — an IF … THEN block ends with ENDIF (kernel §4.16)",
                        closes_block_early,
                    ))
                    .map(
                        |(((mut first_body, mut elseifs), mut else_body), missing_end)| {
                            // The marker closes the list the ENDIF should have.
                            let last = match (else_body.as_mut(), elseifs.last_mut()) {
                                (Some(body), _) => body,
                                (None, Some((_, body))) => body,
                                (None, None) => &mut first_body,
                            };
                            append_missing(missing_end, last);
                            (first_body, elseifs, else_body, false)
                        },
                    ),
                // Compact form: IF c <one simple statement>;
                simple_stmt
                    .clone()
                    .map(|s| (vec![s], Vec::new(), None, true)),
            )))
            .map_with(|(cond, (first_body, elseifs, else_body, compact)), e| {
                let mut arms = Vec::with_capacity(1 + elseifs.len());
                arms.push((cond, first_body));
                arms.extend(elseifs);
                Stmt::If {
                    arms,
                    else_body,
                    compact,
                    span: sp(e.span()),
                }
            });

        let while_stmt = kw(Kw::While)
            .ignore_then(expr.clone())
            .then(require_kw(
                Kw::Do,
                "missing DO after the WHILE condition (kernel §4.19)",
            ))
            .then(stmts.clone())
            .then(require_end(
                Kw::Endwhile,
                "missing ENDWHILE — a WHILE … DO loop ends with ENDWHILE (kernel §4.19)",
                closes_block_early,
            ))
            .map_with(|(((cond, missing_do), body), missing_end), e| {
                let mut body = prepend_missing(missing_do, body);
                append_missing(missing_end, &mut body);
                Stmt::While {
                    cond,
                    body,
                    span: sp(e.span()),
                }
            });

        // A missing `TO <end value>` — DO or STEP right after the FROM value —
        // becomes an Expr::Error placeholder, so the loop body still parses;
        // the diagnostic keeps the module from ever reaching the checker or
        // lowering.
        let for_end = kw(Kw::To)
            .ignore_then(expr.clone())
            .or(found_where(do_or_step, Kw::For).validate(
                |(found, span): (String, SimpleSpan), _, emitter| {
                    emitter.emit(Rich::custom(
                        span,
                        format!(
                            "missing TO <end value> after the FOR loop's FROM value (kernel §4.18) \
                     — found {found}"
                        ),
                    ));
                    Expr::Error {
                        span: missing_at(span),
                    }
                },
            ));
        let for_stmt = kw(Kw::For)
            .ignore_then(ident)
            .then_ignore(kw(Kw::From))
            .then(expr.clone())
            .then(for_end)
            .then(kw(Kw::Step).ignore_then(expr.clone()).or_not())
            .then(require_kw(
                Kw::Do,
                "missing DO after the FOR loop's range (kernel §4.18)",
            ))
            .then(stmts.clone())
            .then(require_end(
                Kw::Endfor,
                "missing ENDFOR — a FOR … DO loop ends with ENDFOR (kernel §4.18)",
                closes_block_early,
            ))
            .map_with(
                |((((((var, from), to), step), missing_do), body), missing_end), e| {
                    let mut body = prepend_missing(missing_do, body);
                    append_missing(missing_end, &mut body);
                    Stmt::For {
                        var,
                        from,
                        to,
                        step,
                        body,
                        span: sp(e.span()),
                    }
                },
            );

        let case_arm = kw(Kw::Case)
            .ignore_then(
                expr.clone()
                    .separated_by(just(PTok::Comma))
                    .at_least(1)
                    .collect::<Vec<_>>(),
            )
            .then(require_colon(
                Kw::Case,
                "missing ':' after the CASE values (kernel §4.20)",
            ))
            .then(stmts.clone())
            .map_with(|((values, missing), body), e| TestCase {
                values,
                body: prepend_missing(missing, body),
                span: sp(e.span()),
            });
        let test_stmt = kw(Kw::Test)
            .ignore_then(expr.clone())
            .then(case_arm.repeated().collect::<Vec<_>>())
            .then(
                kw(Kw::Default)
                    .ignore_then(require_colon(
                        Kw::Default,
                        "missing ':' after DEFAULT (kernel §4.20)",
                    ))
                    .then(stmts.clone())
                    .map(|(missing, body)| prepend_missing(missing, body))
                    .or_not(),
            )
            .then(require_end(
                Kw::Endtest,
                "missing ENDTEST — a TEST statement ends with ENDTEST (kernel §4.20)",
                closes_block_early,
            ))
            .map_with(|(((subject, mut cases), mut default), missing_end), e| {
                // The marker closes the list the ENDTEST should have.
                if let Some(span) = missing_end {
                    let marker = Stmt::Error { span };
                    if let Some(body) = default.as_mut() {
                        body.push(marker);
                    } else if let Some(case) = cases.last_mut() {
                        case.body.push(marker);
                    } else {
                        default = Some(vec![marker]);
                    }
                }
                Stmt::Test {
                    subject,
                    cases,
                    default,
                    span: sp(e.span()),
                }
            });

        // Recovery: a broken statement is skipped to its `;` (or to the next
        // sync token) and becomes Stmt::Error, so the block keeps parsing.
        let stmt_recovery = via_parser(
            choice((
                any()
                    .filter(|t: &PTok<'_>| !is_sync_token(t))
                    .repeated()
                    .at_least(1)
                    .then(semi().or_not())
                    .ignored(),
                semi().ignored(),
            ))
            .map_with(|(), e| Stmt::Error { span: sp(e.span()) }),
        );

        choice((label, if_stmt, while_stmt, for_stmt, test_stmt, simple_stmt))
            .recover_with(stmt_recovery)
            .boxed()
    });
    let stmts = stmt.repeated().collect::<Vec<Stmt>>().boxed();

    // ---- declarations -----------------------------------------------------

    // VERIFIED declaration grammar (§2.18, §2.22–§2.24): `[LOCAL]
    // VAR|PERS|CONST type name [{dims}] [:= init];` or `TASK VAR|PERS …`.
    // TASK is not a reserved word (§2.4), so it arrives as an identifier.
    // Initializer shapes (constant / literal expression) and where LOCAL,
    // TASK and PERS may appear are checked semantically (`check`).
    let data_kind = choice((
        kw(Kw::Var).to(DataKind::Var),
        kw(Kw::Pers).to(DataKind::Pers),
        kw(Kw::Const).to(DataKind::Const),
    ));
    let task_word = select! {
        PTok::Ident(s) if s.eq_ignore_ascii_case("task") => (),
    };
    let data_prefix = choice((
        kw(Kw::Local)
            .ignore_then(data_kind)
            .map(|kind| (true, false, kind)),
        task_word
            .ignore_then(choice((
                kw(Kw::Var).to(DataKind::Var),
                kw(Kw::Pers).to(DataKind::Pers),
            )))
            .map(|kind| (false, true, kind)),
        data_kind.map(|kind| (false, false, kind)),
    ));
    let dims = expr
        .clone()
        .separated_by(just(PTok::Comma))
        .at_least(1)
        .collect::<Vec<_>>()
        .delimited_by(just(PTok::LBrace), just(PTok::RBrace));
    let data_decl = data_prefix
        .then(ident)
        .then(ident)
        .then(dims.or_not())
        .then(just(PTok::Assign).ignore_then(expr.clone()).or_not())
        .then_ignore(semi())
        .map_with(
            |(((((local, task, kind), ty), name), dims), init), e| DataDecl {
                local,
                task,
                kind,
                ty,
                name,
                dims: dims.unwrap_or_default(),
                init,
                span: sp(e.span()),
            },
        )
        .boxed();

    // VERIFIED parameter grammar (§5.2): `[VAR|PERS|INOUT] type name
    // [{*,…}]`, optionals as `\p [| p …]`, the comma before `\` optional;
    // `switch` parameters are ordinary-looking here and their restrictions
    // (optional only, no mode, no dims) are checked semantically.

    let param_mode = choice((
        kw(Kw::Var).to(ParamMode::Var),
        kw(Kw::Pers).to(ParamMode::Pers),
        kw(Kw::Inout).to(ParamMode::Inout),
    ));
    let param_dims = just(PTok::Star)
        .to(())
        .separated_by(just(PTok::Comma))
        .at_least(1)
        .collect::<Vec<()>>()
        .delimited_by(just(PTok::LBrace), just(PTok::RBrace))
        .map(|stars| stars.len());
    let param = param_mode
        .or_not()
        .then(ident)
        .then(ident)
        .then(param_dims.or_not())
        .map_with(|(((mode, ty), name), dims), e| Param {
            mode,
            ty,
            name,
            dims,
            span: sp(e.span()),
        })
        .boxed();
    let optional_group = just(PTok::Backslash)
        .ignore_then(
            param
                .clone()
                .separated_by(just(PTok::Pipe))
                .at_least(1)
                .collect::<Vec<_>>(),
        )
        .map(ParamGroup::Optional);
    let first_group = optional_group
        .clone()
        .or(param.clone().map(ParamGroup::Required));
    let next_group = just(PTok::Comma)
        .ignore_then(first_group.clone())
        .or(optional_group);
    let param_list = first_group
        .then(next_group.repeated().collect::<Vec<_>>())
        .map(|(head, tail)| {
            let mut groups = Vec::with_capacity(1 + tail.len());
            groups.push(head);
            groups.extend(tail);
            groups
        })
        .or_not()
        .map(Option::unwrap_or_default)
        .delimited_by(just(PTok::LParen), just(PTok::RParen))
        .boxed();

    // Routine body: declarations first, then statements, then the optional
    // BACKWARD / ERROR / UNDO sections in that order.
    let decls_then_stmts = data_decl
        .clone()
        .repeated()
        .collect::<Vec<DataDecl>>()
        .then(stmts.clone());
    let error_section = kw(Kw::Error)
        .ignore_then(
            // VERIFIED (§7.2): optional parenthesised error-number list; the
            // item shapes (number literal or plain name) are checked
            // semantically.
            expr.clone()
                .separated_by(just(PTok::Comma))
                .at_least(1)
                .collect::<Vec<_>>()
                .delimited_by(just(PTok::LParen), just(PTok::RParen))
                .or_not(),
        )
        .then(stmts.clone())
        .map(|(numbers, body)| (numbers.unwrap_or_default(), body));
    let sections = kw(Kw::Backward)
        .ignore_then(stmts.clone())
        .or_not()
        .then(error_section.or_not())
        .then(kw(Kw::Undo).ignore_then(stmts.clone()).or_not());

    let routine_tail = decls_then_stmts.then(sections).boxed();

    let build_routine = |local: Option<PTok<'s>>,
                         kind: RoutineKind,
                         name: Ident,
                         params: Vec<ParamGroup>,
                         locals: Vec<DataDecl>,
                         body: Vec<Stmt>,
                         sections: SectionsTuple,
                         span: Span| {
        let ((backward, error), undo) = sections;
        RoutineDecl {
            local: local.is_some(),
            kind,
            name,
            params,
            locals,
            body,
            backward,
            error,
            undo,
            span,
        }
    };

    let proc_decl = kw(Kw::Local)
        .or_not()
        .then_ignore(kw(Kw::Proc))
        .then(ident)
        .then(param_list.clone())
        .then(routine_tail.clone())
        .then(require_end(
            Kw::Endproc,
            "missing ENDPROC — a procedure ends with ENDPROC (kernel §5.4)",
            routine_cut_off,
        ))
        .map_with(
            move |((((local, name), params), ((locals, mut body), sections)), missing_end), e| {
                append_missing(missing_end, &mut body);
                build_routine(
                    local,
                    RoutineKind::Proc,
                    name,
                    params,
                    locals,
                    body,
                    sections,
                    sp(e.span()),
                )
            },
        );

    let func_decl = kw(Kw::Local)
        .or_not()
        .then_ignore(kw(Kw::Func))
        .then(ident)
        .then(ident)
        .then(param_list)
        .then(routine_tail.clone())
        .then(require_end(
            Kw::Endfunc,
            "missing ENDFUNC — a function ends with ENDFUNC (kernel §5.5)",
            routine_cut_off,
        ))
        .map_with(
            move |(
                ((((local, ret), name), params), ((locals, mut body), sections)),
                missing_end,
            ),
                  e| {
                append_missing(missing_end, &mut body);
                build_routine(
                    local,
                    RoutineKind::Func { ret },
                    name,
                    params,
                    locals,
                    body,
                    sections,
                    sp(e.span()),
                )
            },
        );

    let trap_decl = kw(Kw::Local)
        .or_not()
        .then_ignore(kw(Kw::Trap))
        .then(ident)
        .then(routine_tail)
        .then(require_end(
            Kw::Endtrap,
            "missing ENDTRAP — a trap routine ends with ENDTRAP (kernel §5.6)",
            routine_cut_off,
        ))
        .map_with(
            move |(((local, name), ((locals, mut body), sections)), missing_end), e| {
                append_missing(missing_end, &mut body);
                build_routine(
                    local,
                    RoutineKind::Trap,
                    name,
                    Vec::new(),
                    locals,
                    body,
                    sections,
                    sp(e.span()),
                )
            },
        );

    let record_component = ident
        .then(ident)
        .then_ignore(semi())
        .map_with(|(ty, name), e| (ty, name, sp(e.span())));
    let record_decl = kw(Kw::Local)
        .or_not()
        .then_ignore(kw(Kw::Record))
        .then(ident)
        .then(record_component.repeated().collect::<Vec<_>>())
        .then_ignore(kw(Kw::Endrecord))
        .map_with(|((local, name), components), e| RecordDecl {
            local: local.is_some(),
            name,
            components,
            span: sp(e.span()),
        });

    // `[LOCAL] ALIAS <data type> <identifier>;` (§2.11, §2.15).
    let alias_decl = kw(Kw::Local)
        .or_not()
        .then_ignore(kw(Kw::Alias))
        .then(ident)
        .then(ident)
        .then_ignore(semi())
        .map_with(|((local, base), name), e| AliasDecl {
            local: local.is_some(),
            base,
            name,
            span: sp(e.span()),
        });

    // The module grammar orders type definitions, then data, then routines
    // (§9.2). The parser accepts any order so one misplaced declaration
    // yields one precise checker diagnostic instead of a parse cascade.
    let decl = choice((
        data_decl.map(Decl::Data),
        record_decl.map(Decl::Record),
        alias_decl.map(Decl::Alias),
        proc_decl.map(Decl::Routine),
        func_decl.map(Decl::Routine),
        trap_decl.map(Decl::Routine),
    ));

    // Recovery: a broken declaration skips to the next declaration starter.
    let decl_start = |t: &PTok<'_>| {
        matches!(
            t,
            PTok::Kw(
                Kw::Local
                    | Kw::Alias
                    | Kw::Var
                    | Kw::Pers
                    | Kw::Const
                    | Kw::Proc
                    | Kw::Func
                    | Kw::Trap
                    | Kw::Record
                    | Kw::Endmodule
            )
        )
    };
    // The first skipped token may itself be a declaration starter (a decl
    // that broke after its own keyword, like `VAR num := 5;`), but never
    // ENDMODULE — that must remain for the module wrapper to finish on.
    let decl_recovery = via_parser(
        any()
            .filter(|t: &PTok<'_>| !matches!(t, PTok::Kw(Kw::Endmodule)))
            .then(any().filter(move |t: &PTok<'_>| !decl_start(t)).repeated())
            .map_with(|_, e| Decl::Error(sp(e.span()))),
    );
    let decls = decl
        .recover_with(decl_recovery)
        .repeated()
        .collect::<Vec<Decl>>();

    // Module attributes: `(SYSMODULE, NOSTEPIN, …)` after the module name.
    let attr = select! {
        PTok::Kw(k @ (Kw::Sysmodule | Kw::Nostepin | Kw::Viewonly | Kw::Readonly | Kw::Noview)) = e =>
            Ident { text: format!("{k:?}").to_ascii_uppercase(), span: sp(e.span()) },
    };
    let attrs = attr
        .separated_by(just(PTok::Comma))
        .at_least(1)
        .collect::<Vec<_>>()
        .delimited_by(just(PTok::LParen), just(PTok::RParen));

    kw(Kw::Module)
        .ignore_then(ident)
        .then(attrs.or_not())
        .then(decls)
        .then_ignore(kw(Kw::Endmodule))
        .map_with(|((name, attributes), decls), e| Module {
            name,
            attributes: attributes.unwrap_or_default(),
            decls,
            span: sp(e.span()),
        })
        .then_ignore(end())
}

/// Shape of the parsed BACKWARD/ERROR/UNDO section tuple.
type SectionsTuple = (
    (Option<Vec<Stmt>>, Option<(Vec<Expr>, Vec<Stmt>)>),
    Option<Vec<Stmt>>,
);

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// Parse expecting zero diagnostics; renders them on failure.
    fn parse_ok(source: &str) -> Module {
        let out = parse_module(source);
        if !out.diagnostics.is_empty() {
            let index = crate::diag::LineIndex::new(source);
            let rendered: Vec<String> = out
                .diagnostics
                .iter()
                .map(|d| d.render("test.mod", source, &index))
                .collect();
            panic!("expected clean parse, got:\n{}", rendered.join("\n"));
        }
        out.module.expect("clean parse must yield a module")
    }

    /// Wrap statements in a minimal module/PROC and return that PROC's body.
    fn parse_body(stmts_src: &str) -> Vec<Stmt> {
        let src = format!("MODULE m\n  PROC p()\n{stmts_src}\n  ENDPROC\nENDMODULE\n");
        let module = parse_ok(&src);
        match module.decls.into_iter().next() {
            Some(Decl::Routine(r)) => r.body,
            other => panic!("expected one routine, got {other:?}"),
        }
    }

    /// Parse `x := <expr>;` and return the right-hand side.
    fn parse_expr(expr_src: &str) -> Expr {
        let body = parse_body(&format!("    x := {expr_src};"));
        match body.into_iter().next() {
            Some(Stmt::Assign { value, .. }) => value,
            other => panic!("expected one assignment, got {other:?}"),
        }
    }

    fn as_binary(e: &Expr) -> (BinOp, &Expr, &Expr) {
        match e {
            Expr::Binary { op, lhs, rhs, .. } => (*op, lhs, rhs),
            other => panic!("expected binary expr, got {other:?}"),
        }
    }

    fn as_unary(e: &Expr) -> (UnOp, &Expr) {
        match e {
            Expr::Unary { op, operand, .. } => (*op, operand),
            other => panic!("expected unary expr, got {other:?}"),
        }
    }

    fn ref_name(e: &Expr) -> &str {
        match e {
            Expr::Ref(id) => &id.text,
            other => panic!("expected variable reference, got {other:?}"),
        }
    }

    // ---- operator priority (A7, VERIFIED: kernel §3.1) ---------------------

    #[test]
    fn mul_binds_tighter_than_add() {
        let e = parse_expr("1 + 2 * 3");
        let (op, lhs, rhs) = as_binary(&e);
        assert_eq!(op, BinOp::Add);
        assert!(matches!(lhs, Expr::Num { value, .. } if *value == 1.0));
        let (op2, ..) = as_binary(rhs);
        assert_eq!(op2, BinOp::Mul);
    }

    #[test]
    fn div_and_mod_keywords_are_multiplicative() {
        let e = parse_expr("1 + 17 DIV 5");
        let (op, _, rhs) = as_binary(&e);
        assert_eq!(op, BinOp::Add);
        assert_eq!(as_binary(rhs).0, BinOp::IntDiv);
        let e = parse_expr("1 + 17 MOD 5");
        assert_eq!(as_binary(as_binary(&e).2).0, BinOp::Mod);
    }

    #[test]
    fn not_takes_and_but_not_or() {
        // NOT a AND b  ⇒  NOT (a AND b)
        let e = parse_expr("NOT a AND b");
        let (op, operand) = as_unary(&e);
        assert_eq!(op, UnOp::Not);
        assert_eq!(as_binary(operand).0, BinOp::And);
        // NOT a OR b  ⇒  (NOT a) OR b
        let e = parse_expr("NOT a OR b");
        let (op, lhs, _) = as_binary(&e);
        assert_eq!(op, BinOp::Or);
        assert_eq!(as_unary(lhs).0, UnOp::Not);
    }

    #[test]
    fn unary_minus_takes_mul_but_not_add() {
        // -a * b  ⇒  -(a * b)
        let e = parse_expr("-a * b");
        let (op, operand) = as_unary(&e);
        assert_eq!(op, UnOp::Neg);
        assert_eq!(as_binary(operand).0, BinOp::Mul);
        // -a + b  ⇒  (-a) + b
        let e = parse_expr("-a + b");
        let (op, lhs, _) = as_binary(&e);
        assert_eq!(op, BinOp::Add);
        assert_eq!(as_unary(lhs).0, UnOp::Neg);
    }

    #[test]
    fn same_level_operators_group_left() {
        // a - b + c ⇒ (a - b) + c
        let e = parse_expr("a - b + c");
        let (op, lhs, _) = as_binary(&e);
        assert_eq!(op, BinOp::Add);
        assert_eq!(as_binary(lhs).0, BinOp::Sub);
        // a OR b XOR c ⇒ (a OR b) XOR c
        let e = parse_expr("a OR b XOR c");
        let (op, lhs, _) = as_binary(&e);
        assert_eq!(op, BinOp::Xor);
        assert_eq!(as_binary(lhs).0, BinOp::Or);
        // a < b = c ⇒ (a < b) = c
        let e = parse_expr("a < b = c");
        let (op, lhs, _) = as_binary(&e);
        assert_eq!(op, BinOp::Eq);
        assert_eq!(as_binary(lhs).0, BinOp::Lt);
    }

    #[test]
    fn parens_and_postfix_chain() {
        let e = parse_expr("(a + b) * c");
        let (op, lhs, _) = as_binary(&e);
        assert_eq!(op, BinOp::Mul);
        assert!(matches!(lhs, Expr::Paren { .. }));

        let e = parse_expr("targets{i}.trans.x");
        let Expr::Field { base, name, .. } = &e else {
            panic!("expected field access, got {e:?}");
        };
        assert_eq!(name.text, "x");
        let Expr::Field { base: inner, .. } = base.as_ref() else {
            panic!("expected nested field access");
        };
        assert!(matches!(inner.as_ref(), Expr::Index { .. }));
    }

    #[test]
    fn function_call_arguments() {
        let e = parse_expr("RelTool(t1, 0, 0, 100 \\Rz:=45)");
        let Expr::Call { name, args, .. } = &e else {
            panic!("expected call, got {e:?}");
        };
        assert_eq!(name.text, "RelTool");
        assert_eq!(args.len(), 5);
        assert!(matches!(
            args.last(),
            Some(Arg::Switch {
                name,
                value: Some(_),
                ..
            }) if name.text == "Rz"
        ));
        // Switch first, then a comma'd positional.
        let e = parse_expr("EulerZYX(\\X, o1)");
        let Expr::Call { args, .. } = &e else {
            panic!("expected call");
        };
        assert!(matches!(
            args.first(),
            Some(Arg::Switch { name, value: None, .. }) if name.text == "X"
        ));
        assert!(matches!(args.get(1), Some(Arg::Positional(_))));
    }

    #[test]
    fn string_literals_are_decoded() {
        let e = parse_expr(r#""a""b\\c\0D""#);
        let Expr::Str { value, .. } = &e else {
            panic!("expected string, got {e:?}");
        };
        assert_eq!(value, "a\"b\\c\r");
    }

    // ---- statements -------------------------------------------------------

    #[test]
    fn compact_if_and_block_if() {
        let body = parse_body(
            "    IF n = 7 GOTO skip;\n    IF n < 0 THEN\n      x := 1;\n    ELSEIF n = 0 THEN\n      x := 2;\n    ELSE\n      x := 3;\n    ENDIF",
        );
        let Some(Stmt::If {
            arms,
            compact,
            else_body,
            ..
        }) = body.first()
        else {
            panic!("expected IF, got {:?}", body.first());
        };
        assert!(*compact);
        assert!(else_body.is_none());
        assert_eq!(arms.len(), 1);
        assert!(matches!(arms[0].1.as_slice(), [Stmt::Goto { .. }]));

        let Some(Stmt::If {
            arms,
            compact,
            else_body,
            ..
        }) = body.get(1)
        else {
            panic!("expected block IF, got {:?}", body.get(1));
        };
        assert!(!*compact);
        assert_eq!(arms.len(), 2, "IF arm plus one ELSEIF arm");
        assert!(else_body.is_some());
    }

    #[test]
    fn for_loop_with_and_without_step() {
        let body = parse_body(
            "    FOR i FROM 1 TO 10 DO\n      t := t + i;\n    ENDFOR\n    FOR k FROM 10 TO 0 STEP -2 DO\n      t := t - 1;\n    ENDFOR",
        );
        assert!(matches!(body.first(), Some(Stmt::For { step: None, .. })));
        let Some(Stmt::For {
            step: Some(step), ..
        }) = body.get(1)
        else {
            panic!("expected FOR with STEP");
        };
        assert_eq!(as_unary(step).0, UnOp::Neg);
    }

    #[test]
    fn test_statement_cases_and_default() {
        let body = parse_body(
            "    TEST n\n    CASE 1, 2, 3:\n      x := 1;\n    CASE 7:\n      x := 2;\n    DEFAULT:\n      x := 3;\n    ENDTEST",
        );
        let Some(Stmt::Test {
            cases,
            default,
            subject,
            ..
        }) = body.first()
        else {
            panic!("expected TEST, got {:?}", body.first());
        };
        assert_eq!(ref_name(subject), "n");
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].values.len(), 3);
        assert!(default.is_some());
    }

    #[test]
    fn while_connect_label_goto_exit() {
        let body = parse_body(
            "    WHILE n < 10 DO\n      n := n + 1;\n    ENDWHILE\n    CONNECT sensor_int WITH on_sensor;\n    skip:\n    GOTO skip;\n    EXIT;",
        );
        assert!(matches!(body.first(), Some(Stmt::While { .. })));
        let Some(Stmt::Connect {
            interrupt, trap, ..
        }) = body.get(1)
        else {
            panic!("expected CONNECT, got {:?}", body.get(1));
        };
        assert_eq!(ref_name(interrupt), "sensor_int");
        assert_eq!(trap.text, "on_sensor");
        assert!(matches!(body.get(2), Some(Stmt::Label { name, .. }) if name.text == "skip"));
        assert!(matches!(body.get(3), Some(Stmt::Goto { label, .. }) if label.text == "skip"));
        assert!(matches!(body.get(4), Some(Stmt::Exit { .. })));
    }

    #[test]
    fn proc_call_switch_args_with_and_without_comma() {
        let body = parse_body(
            "    MoveJ \\Conc, p10, v1000 \\V:=1200, z50 \\Z:=60, gripper \\WObj:=fixture1;",
        );
        let Some(Stmt::Call { name, args, .. }) = body.first() else {
            panic!("expected call, got {:?}", body.first());
        };
        assert_eq!(name.text, "MoveJ");
        let kinds: Vec<&'static str> = args
            .iter()
            .map(|a| match a {
                Arg::Positional(_) => "pos",
                Arg::Named { .. } => "named",
                Arg::Switch { .. } => "switch",
                Arg::Conditional { .. } => "cond",
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                "switch", "pos", "pos", "switch", "pos", "switch", "pos", "switch"
            ]
        );
    }

    #[test]
    fn named_and_conditional_arguments() {
        // Kernel §3.11 / §4.6 examples: named required arguments and the
        // conditional form `\name ? param`.
        let body = parse_body(
            "    move tool := t1, dest := pos2, movedata := mv;\n    \
             distance := dist(\\base ? b, p);\n    \
             MoveL p, v100, fine, t \\WObj?wobj;",
        );
        let Some(Stmt::Call { args, .. }) = body.first() else {
            panic!("expected call, got {:?}", body.first());
        };
        assert!(
            args.iter()
                .all(|a| matches!(a, Arg::Named { .. }) && a.is_required()),
            "{args:?}"
        );
        let Some(Stmt::Assign {
            value: Expr::Call { args, .. },
            ..
        }) = body.get(1)
        else {
            panic!("expected function call, got {:?}", body.get(1));
        };
        assert!(matches!(
            args.first(),
            Some(Arg::Conditional { name, param: Expr::Ref(p), .. })
                if name.text == "base" && p.text == "b"
        ));
        let Some(Stmt::Call { args, .. }) = body.get(2) else {
            panic!("expected call, got {:?}", body.get(2));
        };
        assert!(matches!(args.last(), Some(Arg::Conditional { .. })));
    }

    #[test]
    fn break_and_continue_are_simple_statements() {
        let body = parse_body(
            "    WHILE TRUE DO\n        IF reg1 > 2 BREAK;\n        CONTINUE;\n    ENDWHILE",
        );
        let Some(Stmt::While { body, .. }) = body.first() else {
            panic!("expected WHILE, got {:?}", body.first());
        };
        assert!(
            matches!(body.first(), Some(Stmt::If { compact: true, arms, .. })
                if matches!(arms.first(), Some((_, b)) if matches!(b.first(), Some(Stmt::Break { .. }))))
        );
        assert!(matches!(body.get(1), Some(Stmt::Continue { .. })));
    }

    #[test]
    fn prefixed_number_literals_carry_their_value() {
        let body = parse_body("    x := 0xFF + 0b101 + 0o17 + 0d12;");
        let Some(Stmt::Assign { value, .. }) = body.first() else {
            panic!("expected assignment");
        };
        let mut values = Vec::new();
        collect_nums(value, &mut values);
        assert_eq!(values, vec![255.0, 5.0, 15.0, 12.0]);
    }

    fn collect_nums(e: &Expr, out: &mut Vec<f64>) {
        match e {
            Expr::Num { value, .. } => out.push(*value),
            Expr::Binary { lhs, rhs, .. } => {
                collect_nums(lhs, out);
                collect_nums(rhs, out);
            }
            _ => {}
        }
    }

    #[test]
    fn over_long_identifier_is_reported_but_parsed() {
        let name = "a".repeat(33);
        let src = format!(
            "MODULE m\n  VAR num {name};\n  VAR num {};\nENDMODULE\n",
            "b".repeat(32)
        );
        let out = parse_module(&src);
        assert_eq!(out.diagnostics.len(), 1, "{:?}", out.diagnostics);
        assert!(out.diagnostics[0].message.contains("33 characters"));
        assert_eq!(out.module.map(|m| m.decls.len()), Some(2));
    }

    // ---- declarations ------------------------------------------------------

    #[test]
    fn parameter_groups_required_optional_alternatives() {
        let src = "MODULE m\n  PROC p(num a, \\num b | num c, \\switch s, INOUT num q)\n  ENDPROC\nENDMODULE\n";
        let module = parse_ok(src);
        let Some(Decl::Routine(r)) = module.decls.first() else {
            panic!("expected routine");
        };
        assert_eq!(r.params.len(), 4);
        assert!(matches!(&r.params[0], ParamGroup::Required(p) if p.name.text == "a"));
        let ParamGroup::Optional(alts) = &r.params[1] else {
            panic!("expected optional group");
        };
        assert_eq!(alts.len(), 2);
        assert_eq!(alts[0].name.text, "b");
        assert_eq!(alts[1].name.text, "c");
        let ParamGroup::Optional(sw) = &r.params[2] else {
            panic!("expected switch group");
        };
        assert_eq!(sw[0].ty.text, "switch");
        assert_eq!(sw[0].name.text, "s");
        assert!(
            matches!(&r.params[3], ParamGroup::Required(p) if p.mode == Some(ParamMode::Inout))
        );
    }

    #[test]
    fn alias_definitions_and_task_prefix_shapes() {
        // §2.15 example; TASK is contextual (§2.4) and VAR/PERS-only (§2.18).
        let module = parse_ok(
            "MODULE m\n  ALIAS num level;\n  LOCAL ALIAS string label;\n  \
             TASK VAR num tv;\n  VAR num task := 1;\nENDMODULE\n",
        );
        assert!(matches!(
            module.decls.first(),
            Some(Decl::Alias(a)) if !a.local && a.base.text == "num" && a.name.text == "level"
        ));
        assert!(matches!(module.decls.get(1), Some(Decl::Alias(a)) if a.local));
        assert!(matches!(module.decls.get(2), Some(Decl::Data(d)) if d.task && !d.local));
        // A data object may itself be named `task`.
        assert!(
            matches!(module.decls.get(3), Some(Decl::Data(d)) if !d.task && d.name.text == "task")
        );
        for bad in [
            "MODULE m\n  TASK CONST num c := 1;\nENDMODULE\n",
            "MODULE m\n  LOCAL TASK PERS num p := 1;\nENDMODULE\n",
        ] {
            assert!(!parse_module(bad).diagnostics.is_empty(), "accepted: {bad}");
        }
    }

    #[test]
    fn data_declarations_with_dims_and_init() {
        let src = "MODULE m\n  LOCAL VAR num internal := 7;\n  VAR num grid{3,4};\n  CONST num offsets{3} := [0, 12.5, 25];\n  TASK PERS num shared := 1;\nENDMODULE\n";
        let module = parse_ok(src);
        assert_eq!(module.decls.len(), 4);
        let Some(Decl::Data(d)) = module.decls.first() else {
            panic!("expected data decl");
        };
        assert!(d.local);
        assert_eq!(d.kind, DataKind::Var);
        let Some(Decl::Data(grid)) = module.decls.get(1) else {
            panic!();
        };
        assert_eq!(grid.dims.len(), 2);
        assert!(grid.init.is_none());
        let Some(Decl::Data(task_pers)) = module.decls.get(3) else {
            panic!();
        };
        assert!(task_pers.task);
        assert_eq!(task_pers.kind, DataKind::Pers);
    }

    #[test]
    fn record_declaration() {
        let src = "MODULE m\n  RECORD point\n    num x;\n    num y;\n  ENDRECORD\nENDMODULE\n";
        let module = parse_ok(src);
        let Some(Decl::Record(r)) = module.decls.first() else {
            panic!("expected record");
        };
        assert_eq!(r.name.text, "point");
        assert_eq!(r.components.len(), 2);
        assert_eq!(r.components[1].1.text, "y");
    }

    #[test]
    fn module_attributes() {
        let module = parse_ok("MODULE sys1 (SYSMODULE, NOSTEPIN)\nENDMODULE\n");
        let attrs: Vec<&str> = module.attributes.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(attrs, vec!["SYSMODULE", "NOSTEPIN"]);
    }

    #[test]
    fn func_with_locals_and_error_section() {
        let src = "MODULE m\n  FUNC num f(num a)\n    VAR num acc := 0;\n    RETURN acc;\n  ERROR\n    RAISE;\n  ENDFUNC\nENDMODULE\n";
        let module = parse_ok(src);
        let Some(Decl::Routine(r)) = module.decls.first() else {
            panic!("expected routine");
        };
        assert!(matches!(&r.kind, RoutineKind::Func { ret } if ret.text == "num"));
        assert_eq!(r.locals.len(), 1);
        assert_eq!(r.body.len(), 1);
        let Some((numbers, stmts)) = &r.error else {
            panic!("expected ERROR section");
        };
        assert!(numbers.is_empty());
        assert!(matches!(stmts.as_slice(), [Stmt::Raise { .. }]));
    }

    // ---- totality, recovery, guards ---------------------------------------

    #[test]
    fn broken_statement_recovers_and_rest_parses() {
        let src = "MODULE m\n  PROC p()\n    x := ;\n    y := 2;\n  ENDPROC\nENDMODULE\n";
        let out = parse_module(src);
        assert!(
            !out.diagnostics.is_empty(),
            "the bad assignment must be reported"
        );
        let module = out.module.expect("recovery must keep the module");
        let Some(Decl::Routine(r)) = module.decls.first() else {
            panic!("expected routine");
        };
        assert!(
            r.body.iter().any(|s| matches!(s, Stmt::Error { .. })),
            "broken statement becomes Stmt::Error: {:?}",
            r.body
        );
        assert!(
            r.body.iter().any(|s| matches!(s, Stmt::Assign { .. })),
            "the following good statement still parses: {:?}",
            r.body
        );
    }

    /// The one diagnostic of `src`, asserting there is exactly one, and the
    /// text at its start.
    fn only_diagnostic(src: &str) -> (String, &str) {
        let out = parse_module(src);
        assert_eq!(out.diagnostics.len(), 1, "{:?}", out.diagnostics);
        let d = &out.diagnostics[0];
        (d.message.clone(), &src[d.span.start..])
    }

    #[test]
    fn missing_terminators_are_reported_where_they_belong() {
        let cases = [
            ("IF a THEN\n      x := 1;\n", "missing ENDIF", "ENDPROC"),
            ("WHILE a DO\n      x := 1;\n", "missing ENDWHILE", "ENDPROC"),
            (
                "FOR i FROM 1 TO 3 DO\n      x := i;\n",
                "missing ENDFOR",
                "ENDPROC",
            ),
            (
                "TEST a\n    CASE 1:\n      x := 1;\n",
                "missing ENDTEST",
                "ENDPROC",
            ),
            // Cut off by an enclosing block's terminator.
            (
                "WHILE a DO\n      IF b THEN\n        x := 1;\n    ENDWHILE\n",
                "missing ENDIF",
                "ENDWHILE",
            ),
            (
                "IF a THEN\n      WHILE b DO\n        x := 1;\n    ELSE\n      x := 2;\n    ENDIF\n",
                "missing ENDWHILE",
                "ELSE",
            ),
        ];
        for (stmts, message, at) in cases {
            let src = format!("MODULE m\n  PROC p()\n    {stmts}  ENDPROC\nENDMODULE\n");
            let (got, rest) = only_diagnostic(&src);
            assert!(got.contains(message), "{stmts:?}: {got}");
            assert!(rest.starts_with(at), "{stmts:?}: reported at {rest:?}");
        }
    }

    #[test]
    fn missing_separators_are_reported_where_they_belong() {
        let cases = [
            (
                "IF a THEN\n  x := 1;\nELSEIF b\n  x := 2;\nENDIF\n",
                "missing THEN",
                "x := 2",
            ),
            ("WHILE a\n  x := 1;\nENDWHILE\n", "missing DO", "x := 1"),
            (
                "FOR i FROM 1 DO\n  x := i;\nENDFOR\n",
                "missing TO <end value>",
                "DO",
            ),
            (
                "TEST a\nCASE 1\n  x := 1;\nENDTEST\n",
                "missing ':' after the CASE",
                "x := 1",
            ),
            (
                "TEST a\nDEFAULT\n  x := 1;\nENDTEST\n",
                "missing ':' after DEFAULT",
                "x := 1",
            ),
        ];
        for (stmts, message, at) in cases {
            let src = format!("MODULE m\n  PROC p()\n{stmts}  ENDPROC\nENDMODULE\n");
            let (got, rest) = only_diagnostic(&src);
            assert!(got.contains(message), "{stmts:?}: {got}");
            assert!(rest.starts_with(at), "{stmts:?}: reported at {rest:?}");
        }
        let (got, rest) = only_diagnostic(
            "MODULE m\n  PROC a()\n    x := 1;\n  PROC b()\n  ENDPROC\nENDMODULE\n",
        );
        assert!(got.contains("missing ENDPROC"), "{got}");
        assert!(rest.starts_with("PROC b"), "reported at {rest:?}");
    }

    /// A stray terminator is reported where it stands, never taken for a
    /// missing one of the enclosing routine.
    #[test]
    fn stray_terminator_is_not_reported_as_a_missing_one() {
        let src = "MODULE m\n  PROC p()\n    x := 1;\n    ENDIF\n  ENDPROC\nENDMODULE\n";
        let out = parse_module(src);
        assert!(!out.diagnostics.is_empty());
        assert!(
            out.diagnostics
                .iter()
                .all(|d| !d.message.contains("missing")),
            "{:?}",
            out.diagnostics
        );
        assert!(
            out.diagnostics
                .iter()
                .any(|d| src[d.span.start..].starts_with("ENDIF")),
            "{:?}",
            out.diagnostics
        );
    }

    /// An inserted token leaves a `Stmt::Error` marker, so the recovered
    /// module still carries an error node for lowering to refuse.
    #[test]
    fn inserted_tokens_leave_error_markers() {
        let out = parse_module(
            "MODULE m\n  PROC p()\n    IF a THEN\n      x := 1;\n  ENDPROC\nENDMODULE\n",
        );
        let module = out.module.expect("recovered module");
        let Some(Decl::Routine(r)) = module.decls.first() else {
            panic!("expected routine");
        };
        let Some(Stmt::If { arms, .. }) = r.body.first() else {
            panic!("expected IF: {:?}", r.body);
        };
        assert!(
            matches!(arms[0].1.last(), Some(Stmt::Error { .. })),
            "{:?}",
            arms[0].1
        );
    }

    #[test]
    fn empty_input_reports_and_returns_none() {
        let out = parse_module("");
        assert!(out.module.is_none());
        assert_eq!(out.diagnostics.len(), 1);
    }

    #[test]
    fn depth_guard_rejects_absurd_nesting_without_crashing() {
        let deep = format!(
            "MODULE m\n  PROC p()\n    x := {}1{};\n  ENDPROC\nENDMODULE\n",
            "(".repeat(MAX_NESTING_DEPTH + 10),
            ")".repeat(MAX_NESTING_DEPTH + 10)
        );
        let out = parse_module(&deep);
        assert!(out.module.is_none());
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.message.contains("nesting")),
            "diagnostics: {:?}",
            out.diagnostics
        );
    }

    #[test]
    fn deep_but_reasonable_nesting_parses() {
        let depth = 64;
        let deep = format!(
            "MODULE m\n  PROC p()\n    x := {}1{};\n  ENDPROC\nENDMODULE\n",
            "(".repeat(depth),
            ")".repeat(depth)
        );
        let module = parse_ok(&deep);
        assert_eq!(module.decls.len(), 1);
    }

    #[test]
    fn lexer_errors_surface_as_diagnostics() {
        let out =
            parse_module("MODULE m\n  PROC p()\n    x := \"unterminated;\n  ENDPROC\nENDMODULE\n");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.message.contains("string is not closed")),
            "diagnostics: {:?}",
            out.diagnostics
        );
    }
}
