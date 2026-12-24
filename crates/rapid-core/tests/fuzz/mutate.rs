//! The RAPID fuzzer's mutators.
//!
//! One call to [`mutate`] applies one to eight mutations, each chosen by
//! weight from five kinds:
//!
//! - **byte** and **line**: `fuzzkit::bytes` on the input's UTF-8 bytes,
//!   with the RAPID dictionary, then decoded again the way files are read;
//! - **token**: lex the input losslessly and delete, duplicate, swap or
//!   replace (by a dictionary entry) one token, then join the texts;
//! - **splice**: take a declaration, a statement or a routine body from a
//!   seed (found through the seed's syntax tree) and insert it after a `;`
//!   or a line end of the input, or put it in place of one statement;
//! - **depth**: wrap a statement in N `IF TRUE THEN … ENDIF`, or a name or
//!   number in N parentheses, N up to 600, around the parser's 512-level
//!   guard.
//!
//! In the input being mutated, "a statement" is found from its tokens (a
//! `;` with what precedes it on its line, [`statement_ranges`]), not by
//! parsing it: parsing every input again would cost a thread per mutation.

use fuzzkit::bytes::{self, Mutation, decode_lossy_latin1};
use fuzzkit::rng::SplitMix64;
use rapid_core::ast::{Decl, Stmt};
use rapid_core::lexer::{Span, TokenKind, lex};
use rapid_core::parser::{MAX_NESTING_DEPTH, parse_module};

/// The longest input the fuzzer makes (64 KiB).
pub const MAX_INPUT: usize = 64 * 1024;

/// The deepest nesting the depth mutation writes.
pub const MAX_DEPTH: usize = 600;

/// The longest piece a donor gives.
const MAX_PIECE: usize = 4 * 1024;

/// The byte-level mutations of `fuzzkit::bytes`.
const BYTE_MUTATIONS: &[Mutation] = &[
    Mutation::FlipBit,
    Mutation::SetByte,
    Mutation::InsertByte,
    Mutation::DeleteByte,
    Mutation::DeleteRange,
    Mutation::DuplicateRange,
    Mutation::InsertToken,
];

/// The line-level mutations of `fuzzkit::bytes`.
const LINE_MUTATIONS: &[Mutation] = &[
    Mutation::DeleteLine,
    Mutation::DuplicateLine,
    Mutation::SwapLines,
];

/// The five kinds of mutation, with their weights.
const KINDS: &[(Kind, u64)] = &[
    (Kind::Byte, 3),
    (Kind::Line, 2),
    (Kind::Token, 4),
    (Kind::Splice, 2),
    (Kind::Depth, 1),
];

/// A kind of mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Bytes.
    Byte,
    /// Whole lines.
    Line,
    /// Whole tokens.
    Token,
    /// Text from a seed's syntax tree.
    Splice,
    /// Deep nesting.
    Depth,
}

/// One change to the token list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenOp {
    /// Delete one token.
    Delete,
    /// Repeat one token right after itself.
    Duplicate,
    /// Swap two tokens.
    Swap,
    /// Replace one token by a dictionary entry.
    Replace,
}

impl TokenOp {
    /// Every operation.
    pub const ALL: [TokenOp; 4] = [
        TokenOp::Delete,
        TokenOp::Duplicate,
        TokenOp::Swap,
        TokenOp::Replace,
    ];
}

/// Pieces of RAPID text taken from the seeds' syntax trees: every
/// declaration, every statement (nested ones included) and every routine's
/// statement list.
#[derive(Debug, Clone, Default)]
pub struct Donors {
    pieces: Vec<String>,
}

impl Donors {
    /// The pieces of `texts`. A text that gives no module gives no piece.
    pub fn from_texts<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut pieces = Vec::new();
        for text in texts {
            pieces.extend(pieces_of(text));
        }
        Self { pieces }
    }

    /// The pieces.
    pub fn pieces(&self) -> &[String] {
        &self.pieces
    }
}

/// The pieces of one text.
pub fn pieces_of(text: &str) -> Vec<String> {
    let Some(module) = parse_module(text).module else {
        return Vec::new();
    };
    let mut spans = Vec::new();
    for decl in &module.decls {
        match decl {
            Decl::Data(d) => spans.push(d.span),
            Decl::Record(r) => spans.push(r.span),
            Decl::Alias(a) => spans.push(a.span),
            Decl::Routine(r) => {
                spans.push(r.span);
                spans.extend(r.locals.iter().map(|l| l.span));
                for list in [Some(&r.body), r.backward.as_ref(), r.undo.as_ref()]
                    .into_iter()
                    .flatten()
                    .chain(r.error.as_ref().map(|(_, body)| body))
                {
                    if let (Some(first), Some(last)) = (list.first(), list.last()) {
                        spans.push(Span {
                            start: first.span().start,
                            end: last.span().end,
                        });
                    }
                    statement_spans(list, &mut spans);
                }
            }
            _ => {}
        }
    }
    spans
        .into_iter()
        .filter_map(|s| text.get(s.start..s.end))
        .filter(|p| !p.is_empty() && p.len() <= MAX_PIECE)
        .map(str::to_owned)
        .collect()
}

/// The spans of `stmts` and of every statement nested in them. Seeds are
/// shallow, so the recursion is too.
fn statement_spans(stmts: &[Stmt], out: &mut Vec<Span>) {
    for s in stmts {
        out.push(s.span());
        match s {
            Stmt::If {
                arms, else_body, ..
            } => {
                for (_, body) in arms {
                    statement_spans(body, out);
                }
                if let Some(body) = else_body {
                    statement_spans(body, out);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => statement_spans(body, out),
            Stmt::Test { cases, default, .. } => {
                for case in cases {
                    statement_spans(&case.body, out);
                }
                if let Some(body) = default {
                    statement_spans(body, out);
                }
            }
            _ => {}
        }
    }
}

/// Apply one to eight mutations to `input`; returns the new text and the
/// names of the mutations applied, in order. The result is never longer
/// than [`MAX_INPUT`].
pub fn mutate(
    rng: &mut SplitMix64,
    input: &str,
    dict: &[String],
    donors: &Donors,
) -> (String, Vec<&'static str>) {
    let mut text = input.to_owned();
    cap(&mut text);
    let mut applied = Vec::new();
    let count = 1 + rng.below(8);
    for _ in 0..count {
        let kind = pick_kind(rng);
        let name = match kind {
            Kind::Byte | Kind::Line => {
                let list = if kind == Kind::Byte {
                    BYTE_MUTATIONS
                } else {
                    LINE_MUTATIONS
                };
                let mut data = text.clone().into_bytes();
                match rng.pick(list).copied() {
                    Some(m) if bytes::apply(m, rng, &mut data, dict, MAX_INPUT) => {
                        text = decode_lossy_latin1(&data);
                        Some(m.name())
                    }
                    _ => None,
                }
            }
            Kind::Token => {
                let op = rng.pick(&TokenOp::ALL).copied().unwrap_or(TokenOp::Delete);
                apply_token_op(op, rng, &text, dict).map(|t| {
                    text = t;
                    match op {
                        TokenOp::Delete => "token-delete",
                        TokenOp::Duplicate => "token-duplicate",
                        TokenOp::Swap => "token-swap",
                        TokenOp::Replace => "token-replace",
                    }
                })
            }
            Kind::Splice => {
                let replace = rng.chance(1, 3);
                splice(rng, &text, donors, replace).map(|t| {
                    text = t;
                    if replace {
                        "splice-replace"
                    } else {
                        "splice-insert"
                    }
                })
            }
            Kind::Depth => {
                let depth = pick_depth(rng);
                let (t, name) = if rng.chance(1, 2) {
                    (wrap_statement_in_ifs(rng, &text, depth), "depth-if")
                } else {
                    (wrap_operand_in_parens(rng, &text, depth), "depth-paren")
                };
                text = t;
                Some(name)
            }
        };
        cap(&mut text);
        if let Some(name) = name {
            applied.push(name);
        }
    }
    (text, applied)
}

fn pick_kind(rng: &mut SplitMix64) -> Kind {
    let total: u64 = KINDS.iter().map(|(_, w)| w).sum();
    let mut roll = rng.below(total);
    for (kind, weight) in KINDS {
        if roll < *weight {
            return *kind;
        }
        roll -= weight;
    }
    Kind::Token
}

/// A nesting depth: often one of the values around the guard, otherwise any
/// from 1 to [`MAX_DEPTH`].
fn pick_depth(rng: &mut SplitMix64) -> usize {
    let g = MAX_NESTING_DEPTH;
    let edges = [2, 8, 64, 256, 500, g - 1, g, g + 1, MAX_DEPTH];
    if rng.chance(1, 2) {
        rng.pick(&edges).copied().unwrap_or(2)
    } else {
        1 + rng.index(MAX_DEPTH)
    }
}

/// The texts of `text`'s tokens, trivia included: they join back to `text`.
pub fn token_texts(text: &str) -> Vec<&str> {
    lex(text).iter().map(|t| t.text(text)).collect()
}

/// Apply `op` to one randomly chosen token (two for [`TokenOp::Swap`]) of
/// `text`; `None` when it cannot apply (no token, one token for a swap, an
/// empty dictionary for a replace).
pub fn apply_token_op(
    op: TokenOp,
    rng: &mut SplitMix64,
    text: &str,
    dict: &[String],
) -> Option<String> {
    let mut tokens = token_texts(text);
    if tokens.is_empty() {
        return None;
    }
    let i = rng.index(tokens.len());
    match op {
        TokenOp::Delete => {
            tokens.remove(i);
        }
        TokenOp::Duplicate => {
            let t = *tokens.get(i)?;
            tokens.insert(i, t);
        }
        TokenOp::Swap => {
            if tokens.len() < 2 {
                return None;
            }
            let mut j = rng.index(tokens.len() - 1);
            if j >= i {
                j += 1;
            }
            tokens.swap(i, j);
        }
        TokenOp::Replace => {
            let entry = rng.pick(dict)?;
            *tokens.get_mut(i)? = entry.as_str();
        }
    }
    Some(tokens.concat())
}

/// The byte offsets of `text` where a piece may go: the start, the end, and
/// right after every `;` and line end.
pub fn insertion_points(text: &str) -> Vec<usize> {
    let mut points = vec![0];
    points.extend(
        text.bytes()
            .enumerate()
            .filter(|(_, b)| *b == b';' || *b == b'\n')
            .map(|(i, _)| i + 1),
    );
    if !text.is_empty() {
        points.push(text.len());
    }
    points
}

/// The statements of `text` as its tokens show them: every `;` with the
/// tokens before it on its line, back to the line's start or an earlier `;`
/// (a statement written over several lines gives only its last line).
pub fn statement_ranges(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for t in lex(text) {
        if t.kind == TokenKind::Newline {
            start = None;
        }
        if t.kind.is_trivia() {
            continue;
        }
        let s = *start.get_or_insert(t.span.start);
        if t.kind == TokenKind::Semi {
            out.push(Span {
                start: s,
                end: t.span.end,
            });
            start = None;
        }
    }
    out
}

/// Put a donor piece into `text`: after a `;` or line end, or (`replace`)
/// in place of one statement. `None` when there is no donor piece, or no
/// statement to replace.
pub fn splice(rng: &mut SplitMix64, text: &str, donors: &Donors, replace: bool) -> Option<String> {
    let piece = rng.pick(donors.pieces())?;
    if replace {
        let ranges = statement_ranges(text);
        let r = rng.pick(&ranges)?;
        let mut out = String::with_capacity(text.len() + piece.len());
        out.push_str(text.get(..r.start)?);
        out.push_str(piece);
        out.push_str(text.get(r.end..)?);
        Some(out)
    } else {
        let points = insertion_points(text);
        let at = rng.pick(&points).copied().unwrap_or(0);
        Some(insert_at(text, at, &format!("\n{piece}\n")))
    }
}

/// `text` with `piece` inserted at byte `at` (a character boundary).
pub fn insert_at(text: &str, at: usize, piece: &str) -> String {
    let at = if text.is_char_boundary(at) {
        at
    } else {
        text.len()
    };
    let (head, tail) = text.split_at(at);
    let mut out = String::with_capacity(text.len() + piece.len());
    out.push_str(head);
    out.push_str(piece);
    out.push_str(tail);
    out
}

/// `stmt` inside `depth` nested `IF TRUE THEN … ENDIF` blocks.
pub fn wrap_in_ifs(stmt: &str, depth: usize) -> String {
    let mut out = "IF TRUE THEN\n".repeat(depth);
    out.push_str(stmt);
    out.push_str(&"\nENDIF".repeat(depth));
    out
}

/// A whole module whose `main` holds `x := 1;` inside `depth` nested
/// `IF TRUE THEN … ENDIF` blocks.
pub fn nested_ifs_module(depth: usize) -> String {
    format!(
        "MODULE FuzzDepth\nPROC main()\n{}\nENDPROC\nENDMODULE\n",
        wrap_in_ifs("x := 1;", depth)
    )
}

/// Wrap one statement of `text` in `depth` IF blocks; with no statement,
/// insert a wrapped `x := 1;` at a line end.
fn wrap_statement_in_ifs(rng: &mut SplitMix64, text: &str, depth: usize) -> String {
    let ranges = statement_ranges(text);
    match rng.pick(&ranges).and_then(|r| {
        Some((
            text.get(..r.start)?,
            text.get(r.start..r.end)?,
            text.get(r.end..)?,
        ))
    }) {
        Some((head, stmt, tail)) => format!("{head}{}{tail}", wrap_in_ifs(stmt, depth)),
        None => {
            let points = insertion_points(text);
            let at = rng.pick(&points).copied().unwrap_or(0);
            insert_at(text, at, &format!("\n{}\n", wrap_in_ifs("x := 1;", depth)))
        }
    }
}

/// Wrap one name or number of `text` in `depth` parentheses; with none,
/// insert `x := (…(1)…);` at a line end.
fn wrap_operand_in_parens(rng: &mut SplitMix64, text: &str, depth: usize) -> String {
    let operands: Vec<Span> = lex(text)
        .iter()
        .filter(|t| matches!(t.kind, TokenKind::Ident | TokenKind::Number))
        .map(|t| t.span)
        .collect();
    let wrap = |inner: &str| format!("{}{inner}{}", "(".repeat(depth), ")".repeat(depth));
    match rng.pick(&operands).and_then(|s| {
        Some((
            text.get(..s.start)?,
            text.get(s.start..s.end)?,
            text.get(s.end..)?,
        ))
    }) {
        Some((head, operand, tail)) => format!("{head}{}{tail}", wrap(operand)),
        None => {
            let points = insertion_points(text);
            let at = rng.pick(&points).copied().unwrap_or(0);
            insert_at(text, at, &format!("\nx := {};\n", wrap("1")))
        }
    }
}

/// Cut `text` to at most [`MAX_INPUT`] bytes, at a character boundary.
pub fn cap(text: &mut String) {
    if text.len() > MAX_INPUT {
        let mut end = MAX_INPUT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
}
