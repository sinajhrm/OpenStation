//! The RAPID fuzzer's oracle: what must hold for any input.
//!
//! [`run_one`] runs one text through every stage of the toolchain - lex,
//! parse, check, lower, format, task merge - for one RobotWare target and
//! checks these invariants, in order:
//!
//! - **I1** the lexer's tokens tile the input: contiguous from 0 to its
//!   length, none empty, their texts concatenate back to the input;
//! - **I2** every stage returns (a panic is caught by the engine that calls
//!   this - `fuzzkit::guard` in-process, the worker pool across processes -
//!   not here);
//! - **I3** every diagnostic of the parse, the check and the lowering points
//!   at real text (a range of whole characters inside the input), is not an
//!   internal-error message, has a one-line message without trailing white
//!   space, and renders as three lines;
//! - **I4** the round-trip property of `tests/format_roundtrip.rs`: an input
//!   that lexes clean parses to the same tree (spans aside,
//!   `rapid_core::ast::normalize`) and the same parse messages (the
//!   RobotWare 8 one-PERS-per-line rule aside) before and after formatting,
//!   stays error-free if it was; an input with a lexical error still has an
//!   error after formatting; for every input the formatted text is a
//!   fixpoint of the formatter;
//! - **I5** when lowering gives IR, `program_ir::validate` finds nothing
//!   wrong with it;
//! - **I6** the task merge returns and its segment table maps every copied
//!   stretch to the same text in the input.
//!
//! A parser panic never reaches the engine: the parse thread turns it into
//! the "internal parser failure" diagnostic, which I3 reports.
//!
//! This file uses only `rapid-core`, `program-ir` and the standard library,
//! so the cargo-fuzz targets in `crates/rapid-core/fuzz/` include it on its
//! own (M1-a3): `lex` checks [`run_lex`] (I1), `parse` [`run_parse`] (I1 to
//! I3 and I5), `roundtrip` [`run_one`] (all six). Keep it that way: those
//! targets are built only in nightly CI, so a new dependency here breaks
//! them where no local build sees it.

use std::collections::HashSet;
use std::fmt;

use rapid_core::ast::Module;
use rapid_core::ast::normalize::strip_spans;
use rapid_core::check::{check_module, check_module_for};
use rapid_core::diag::{Diagnostic, LineIndex, Severity};
use rapid_core::format::{format_source, format_source_for};
use rapid_core::lexer::{Token, TokenKind, lex, lex_with};
use rapid_core::lower::lower_module;
use rapid_core::parser::{ParseOutcome, parse_module, parse_module_for};
use rapid_core::target::Target;
use rapid_core::task::{TaskModule, merge};

/// Messages only a bug in OpenStation produces (`parser.rs`, `check.rs`,
/// `lower.rs`).
pub const INTERNAL_ERRORS: &[&str] = &[
    "internal parser failure",
    "internal checker failure",
    "internal lowering error",
];

/// The phrase of the one parse diagnostic that depends on layout: the
/// RobotWare 8 rule that a persistent declaration stands alone on its line
/// (`check_persistent_lines` in `src/target.rs`). Formatting puts each
/// declaration on its own line, so this diagnostic may go away.
pub const PERS_LINE_RULE: &str = "sharing its line with other code";

/// The targets the fuzzer rotates through, by tag: the union of the manuals
/// on file ("any RobotWare"), RobotWare 6.10.01 and RobotWare 8.3.
pub const TARGET_NAMES: [&str; 3] = ["any RobotWare", "6.10.01", "8.3"];

/// A broken invariant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// `I1` to `I6`.
    pub invariant: &'static str,
    /// One line that names the problem without quoting the input, so the
    /// same bug gives the same line on another input.
    pub what: String,
    /// The particulars: the diagnostic, the spans, the differing texts.
    pub detail: String,
}

impl Failure {
    fn new(invariant: &'static str, what: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            invariant,
            what: what.into(),
            detail: detail.into(),
        }
    }

    /// The failure as one text: `<invariant>: <what>` on the first line,
    /// then the detail. Its first line is what [`signature`] reads.
    pub fn record(&self) -> String {
        if self.detail.is_empty() {
            format!("{}: {}", self.invariant, self.what)
        } else {
            format!("{}: {}\n{}", self.invariant, self.what, self.detail)
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.record())
    }
}

/// What one input showed, for the fuzzer's novelty feedback: the shape of
/// every diagnostic message (names, numbers and quoted text replaced by
/// placeholders) and one line for how the parse went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Novelty {
    /// The input's features; an input with one not seen before is kept.
    pub features: Vec<String>,
}

/// The features seen so far.
#[derive(Debug, Default)]
pub struct NoveltySet {
    seen: HashSet<String>,
}

impl NoveltySet {
    /// Record `novelty`'s features; true when at least one is new.
    pub fn observe(&mut self, novelty: &Novelty) -> bool {
        let mut new = false;
        for f in &novelty.features {
            if !self.seen.contains(f) {
                self.seen.insert(f.clone());
                new = true;
            }
        }
        new
    }

    /// How many different features were seen.
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// True before anything was seen.
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

/// The targets of [`TARGET_NAMES`], built once.
#[derive(Debug, Clone)]
pub struct Targets {
    rw6: Target,
    rw8: Target,
}

impl Targets {
    /// The fuzzer's targets.
    ///
    /// # Errors
    /// When a version text is not accepted (it is a constant here, so this
    /// means `Target::parse` changed).
    pub fn new() -> Result<Self, String> {
        let parse = |text: &str| {
            Target::parse(text).map_err(|e| format!("cannot build the target {text}: {e}"))
        };
        Ok(Self {
            rw6: parse(TARGET_NAMES[1])?,
            rw8: parse(TARGET_NAMES[2])?,
        })
    }

    /// The target of `tag` (taken modulo 3); `None` is the union.
    pub fn get(&self, tag: u8) -> Option<&Target> {
        match tag % 3 {
            1 => Some(&self.rw6),
            2 => Some(&self.rw8),
            _ => None,
        }
    }

    /// The oracle for the target of `tag`.
    ///
    /// # Errors
    /// The first invariant `text` breaks.
    pub fn run(&self, text: &str, tag: u8) -> Result<Novelty, Failure> {
        run_one(text, self.get(tag))
    }
}

/// How a target is named in failure records.
pub fn target_name(target: Option<&Target>) -> String {
    target.map_or_else(|| TARGET_NAMES[0].to_owned(), ToString::to_string)
}

/// Run `text` through every stage for `target` (`None`: the union) and check
/// the invariants of the module docs.
///
/// # Errors
/// The first invariant that does not hold.
pub fn run_one(text: &str, target: Option<&Target>) -> Result<Novelty, Failure> {
    let front = front_end(text, target)?;
    let in_target = |f: Failure| with_target(f, target);

    // I4: the round-trip property.
    let formatted = format(text, target);
    round_trip(&formatted, front.lex_clean, &front.parsed, target).map_err(in_target)?;

    // I6: the task merge returns and maps back to the input.
    check_merge(text).map_err(in_target)?;

    Ok(front.novelty)
}

/// I1 alone, the lexer (the cargo-fuzz target `lex`): the tokens of `text`
/// for `target` tile it. Returns whether the text lexes clean.
///
/// # Errors
/// The I1 failure.
pub fn run_lex(text: &str, target: Option<&Target>) -> Result<bool, Failure> {
    let tokens = lex_for(text, target);
    check_tiling(text, &tokens).map_err(|f| with_target(f, target))?;
    Ok(!tokens.iter().any(|t| matches!(t.kind, TokenKind::Error(_))))
}

/// I1, I2, I3 and I5, the front end (the cargo-fuzz target `parse`): lex,
/// parse, check and lower `text` for `target`, without the formatter and the
/// task merge that [`run_one`] adds.
///
/// # Errors
/// The first invariant that does not hold.
pub fn run_parse(text: &str, target: Option<&Target>) -> Result<Novelty, Failure> {
    front_end(text, target).map(|front| front.novelty)
}

/// What the front end leaves for the round trip.
struct FrontEnd {
    novelty: Novelty,
    lex_clean: bool,
    parsed: ParseOutcome,
}

/// `f` with the target named first in its detail.
fn with_target(mut f: Failure, target: Option<&Target>) -> Failure {
    let for_target = target_name(target);
    if f.detail.is_empty() {
        f.detail = format!("target: {for_target}");
    } else {
        f.detail = format!("target: {for_target}\n{}", f.detail);
    }
    f
}

fn lex_for(text: &str, target: Option<&Target>) -> Vec<Token> {
    match target {
        Some(t) => lex_with(text, t.reserved_words()),
        None => lex(text),
    }
}

/// I1, I2, I3 and I5 for [`run_one`] and [`run_parse`].
fn front_end(text: &str, target: Option<&Target>) -> Result<FrontEnd, Failure> {
    let for_target = target_name(target);
    let in_target = |f: Failure| with_target(f, target);
    let mut features = Vec::new();

    // I1: the lexer is total and lossless.
    let tokens = lex_for(text, target);
    check_tiling(text, &tokens).map_err(in_target)?;
    let lex_clean = !tokens.iter().any(|t| matches!(t.kind, TokenKind::Error(_)));
    let first_kind = tokens
        .iter()
        .find(|t| !t.kind.is_trivia())
        .map_or_else(|| "end".to_owned(), |t| format!("{:?}", t.kind));

    // I2 and I3: parse, check and lower, every diagnostic well formed.
    let parsed = parse(text, target);
    check_hygiene("parse", text, &parsed.diagnostics).map_err(in_target)?;
    let parse_error = has_error(&parsed.diagnostics);
    add_shapes(&mut features, "parse", &parsed.diagnostics);
    let mut outcome = format!(
        "{first_kind}|{}|{}",
        match (&parsed.module, parse_error) {
            (None, _) => "no-module",
            (Some(_), true) => "recovered",
            (Some(_), false) => "parsed",
        },
        for_target
    );
    if let Some(module) = &parsed.module {
        let checked = check(module, target);
        check_hygiene("check", text, &checked).map_err(in_target)?;
        add_shapes(&mut features, "check", &checked);
        outcome.push_str(if has_error(&checked) {
            "|check-error"
        } else {
            "|check-ok"
        });

        // Lowering is total on any tree, recovered ones included (they are
        // refused with diagnostics).
        let lowered = lower_module(module);
        check_hygiene("lower", text, &lowered.diagnostics).map_err(in_target)?;
        add_shapes(&mut features, "lower", &lowered.diagnostics);
        // I5: IR that lowering hands out is sound.
        if let Some(ir) = &lowered.module {
            let violations = program_ir::validate::validate(ir);
            if !violations.is_empty() {
                return Err(in_target(Failure::new(
                    "I5",
                    "lowering produced IR that program_ir::validate rejects",
                    violations.join("\n"),
                )));
            }
            outcome.push_str("|lowered");
        } else {
            outcome.push_str("|refused");
        }
    }
    features.push(format!("outcome:{outcome}"));

    Ok(FrontEnd {
        novelty: Novelty { features },
        lex_clean,
        parsed,
    })
}

/// I1: `tokens` tile `text`.
fn check_tiling(text: &str, tokens: &[Token]) -> Result<(), Failure> {
    let mut at = 0;
    let mut joined = String::with_capacity(text.len());
    for (i, t) in tokens.iter().enumerate() {
        if t.span.start != at {
            return Err(Failure::new(
                "I1",
                "the tokens leave a gap or overlap",
                format!(
                    "token {i} ({:?}) starts at {}, the previous one ended at {at}",
                    t.kind, t.span.start
                ),
            ));
        }
        if t.span.end <= t.span.start {
            return Err(Failure::new(
                "I1",
                "a token is empty",
                format!("token {i} ({:?}) at {}", t.kind, t.span.start),
            ));
        }
        let Some(piece) = text.get(t.span.start..t.span.end) else {
            return Err(Failure::new(
                "I1",
                "a token is not a range of whole characters of the input",
                format!(
                    "token {i} ({:?}) spans {}..{} of {} bytes",
                    t.kind,
                    t.span.start,
                    t.span.end,
                    text.len()
                ),
            ));
        };
        joined.push_str(piece);
        at = t.span.end;
    }
    if at != text.len() || joined != text {
        return Err(Failure::new(
            "I1",
            "the tokens do not cover the input",
            format!("they end at {at} of {} bytes", text.len()),
        ));
    }
    Ok(())
}

/// I3: every diagnostic of `stage` is well formed for `source`.
///
/// # Errors
/// The first diagnostic that is not.
pub fn check_hygiene(stage: &str, source: &str, diagnostics: &[Diagnostic]) -> Result<(), Failure> {
    let index = LineIndex::new(source);
    for d in diagnostics {
        let (start, end) = (d.span.start, d.span.end);
        let detail = || {
            format!(
                "{stage} diagnostic at {start}..{end} of {} bytes: {}: {:?}",
                source.len(),
                d.severity,
                d.message
            )
        };
        if !(start <= end
            && end <= source.len()
            && source.is_char_boundary(start)
            && source.is_char_boundary(end))
        {
            return Err(Failure::new(
                "I3",
                format!(
                    "a {stage} diagnostic's span is not a range of whole characters of the input"
                ),
                detail(),
            ));
        }
        if let Some(internal) = INTERNAL_ERRORS.iter().find(|i| d.message.contains(**i)) {
            return Err(Failure::new(
                "I3",
                format!("a {stage} diagnostic is an internal error ({internal})"),
                detail(),
            ));
        }
        if d.message.is_empty() {
            return Err(Failure::new(
                "I3",
                format!("a {stage} diagnostic has an empty message"),
                detail(),
            ));
        }
        if d.message.contains(['\n', '\r']) {
            return Err(Failure::new(
                "I3",
                format!("a {stage} diagnostic's message holds a line break"),
                detail(),
            ));
        }
        if d.message.ends_with(char::is_whitespace) {
            return Err(Failure::new(
                "I3",
                format!("a {stage} diagnostic's message ends with white space"),
                detail(),
            ));
        }
        let rendered = d.render("fuzz.mod", source, &index);
        let lines = rendered.split('\n').count();
        if lines != 3 {
            return Err(Failure::new(
                "I3",
                format!("a {stage} diagnostic renders as {lines} lines, not 3"),
                format!("{}\nrendered:\n{rendered}", detail()),
            ));
        }
    }
    Ok(())
}

/// I4 alone, with `formatted` standing for the formatter's text of `source`
/// (a check of the oracle itself: hand it a text the formatter would change
/// again and it must fail).
///
/// # Errors
/// The I4 failure.
pub fn check_round_trip(
    source: &str,
    formatted: &str,
    target: Option<&Target>,
) -> Result<(), Failure> {
    let tokens = lex_for(source, target);
    let lex_clean = !tokens.iter().any(|t| matches!(t.kind, TokenKind::Error(_)));
    round_trip(formatted, lex_clean, &parse(source, target), target)
}

/// I4 for an input whose parse is `before` and `formatted`, the formatter's
/// text of it; `lex_clean` says whether the input lexes without an error.
fn round_trip(
    formatted: &str,
    lex_clean: bool,
    before: &ParseOutcome,
    target: Option<&Target>,
) -> Result<(), Failure> {
    let after = parse(formatted, target);
    let show = || format!("formatted text:\n{formatted}");
    // Every input, lex errors included (`tests/format_roundtrip.rs` asks the
    // same of the corpus's lex-error files): formatting twice changes
    // nothing more.
    if format(formatted, target) != formatted {
        return Err(Failure::new(
            "I4",
            if lex_clean {
                "the formatted text of a lex-clean input is not a fixpoint of the formatter"
            } else {
                "the formatted text of an input with a lexical error is not a fixpoint of the \
                 formatter"
            },
            show(),
        ));
    }
    if !lex_clean {
        // An unterminated string legally takes the rest of its line, so the
        // trees are not compared; the error must not go away.
        if !has_error(&after.diagnostics) {
            return Err(Failure::new(
                "I4",
                "the input has a lexical error, but its formatted text parses without an error",
                show(),
            ));
        }
        return Ok(());
    }
    let (want, got) = (messages(&before.diagnostics), messages(&after.diagnostics));
    if want != got {
        return Err(Failure::new(
            "I4",
            "formatting changed the parse diagnostics of a lex-clean input",
            format!(
                "only before formatting: {:?}\nonly after formatting: {:?}\n{}",
                only_in(&want, &got),
                only_in(&got, &want),
                show()
            ),
        ));
    }
    if !has_error(&before.diagnostics) && has_error(&after.diagnostics) {
        return Err(Failure::new(
            "I4",
            "the input parses without an error, its formatted text does not",
            show(),
        ));
    }
    let (tree_before, tree_after) = (stripped(&before.module), stripped(&after.module));
    if tree_before != tree_after {
        return Err(Failure::new(
            "I4",
            "formatting changed the syntax tree of a lex-clean input",
            format!(
                "{}\n{}",
                tree_difference(tree_before.as_ref(), tree_after.as_ref()),
                show()
            ),
        ));
    }
    Ok(())
}

/// I6: merge `text` as the only module of a task.
fn check_merge(text: &str) -> Result<(), Failure> {
    let image = merge(&[TaskModule {
        name: "F.mod",
        source: text,
    }]);
    for (i, seg) in image.segments.iter().enumerate() {
        let merged = image.source.get(seg.merged.clone());
        let local = text.get(seg.local());
        match (merged, local) {
            (Some(m), Some(l)) if m == l => {}
            (Some(_), Some(_)) => {
                return Err(Failure::new(
                    "I6",
                    "a task-image segment does not copy the input's text",
                    format!(
                        "segment {i}: merged {:?}, local {:?}",
                        seg.merged,
                        seg.local()
                    ),
                ));
            }
            _ => {
                return Err(Failure::new(
                    "I6",
                    "a task-image segment is not a range of whole characters",
                    format!(
                        "segment {i}: merged {:?} of {} bytes, local {:?} of {} bytes",
                        seg.merged,
                        image.source.len(),
                        seg.local(),
                        text.len()
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn parse(text: &str, target: Option<&Target>) -> ParseOutcome {
    match target {
        Some(t) => parse_module_for(text, t),
        None => parse_module(text),
    }
}

fn check(module: &Module, target: Option<&Target>) -> Vec<Diagnostic> {
    match target {
        Some(t) => check_module_for(module, t),
        None => check_module(module),
    }
}

fn format(text: &str, target: Option<&Target>) -> String {
    match target {
        Some(t) => format_source_for(text, t),
        None => format_source(text),
    }
}

fn has_error(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|d| d.severity == Severity::Error)
}

/// The parse messages as a sorted multiset, the layout rule left out.
fn messages(diagnostics: &[Diagnostic]) -> Vec<String> {
    let mut out: Vec<String> = diagnostics
        .iter()
        .filter(|d| !d.message.contains(PERS_LINE_RULE))
        .map(|d| format!("{}: {}", d.severity, d.message))
        .collect();
    out.sort();
    out
}

/// The entries of `a` that `b` does not account for (multiset difference).
fn only_in(a: &[String], b: &[String]) -> Vec<String> {
    let mut rest = b.to_vec();
    let mut out = Vec::new();
    for m in a {
        match rest.iter().position(|r| r == m) {
            Some(i) => {
                rest.swap_remove(i);
            }
            None => out.push(m.clone()),
        }
    }
    out
}

fn stripped(module: &Option<Module>) -> Option<Module> {
    module.clone().map(|mut m| {
        strip_spans(&mut m);
        m
    })
}

/// Where two stripped trees first differ, read off their `Debug` text.
fn tree_difference(before: Option<&Module>, after: Option<&Module>) -> String {
    let (a, b) = (format!("{before:#?}"), format!("{after:#?}"));
    a.lines()
        .zip(b.lines())
        .enumerate()
        .find(|(_, (x, y))| x != y)
        .map_or_else(
            || "one tree is a prefix of the other".to_owned(),
            |(i, (x, y))| {
                format!(
                    "line {} of the tree: before {:?}, after {:?}",
                    i + 1,
                    x.trim(),
                    y.trim()
                )
            },
        )
}

fn add_shapes(features: &mut Vec<String>, stage: &str, diagnostics: &[Diagnostic]) {
    for d in diagnostics {
        features.push(format!("{stage}:{}:{}", d.severity, shape(&d.message)));
    }
}

/// The shape of a message: quoted text becomes `'_'`, digit runs `#`, and
/// words that look like names (holding a digit or an underscore, or mixed
/// case after the first letter) `_`, so two messages about different names
/// or numbers have one shape. Capped at 160 characters.
pub fn shape(message: &str) -> String {
    let mut out = String::new();
    let mut chars = message.chars().peekable();
    while let Some(c) = chars.next() {
        if out.chars().count() >= 160 {
            break;
        }
        match c {
            '\'' | '"' => {
                // Skip to the matching quote; an unmatched one stays as is.
                let rest: String = chars.clone().collect();
                match rest.find(c) {
                    Some(end) => {
                        out.push_str("'_'");
                        let skip = rest.get(..end).map_or(0, |s| s.chars().count()) + 1;
                        for _ in 0..skip {
                            chars.next();
                        }
                    }
                    None => out.push(c),
                }
            }
            c if c.is_ascii_digit() => {
                while chars.peek().is_some_and(char::is_ascii_digit) {
                    chars.next();
                }
                out.push('#');
            }
            c if c.is_alphabetic() || c == '_' => {
                let mut word = String::from(c);
                while let Some(&n) = chars.peek() {
                    if n.is_alphanumeric() || n == '_' {
                        word.push(n);
                        chars.next();
                    } else {
                        break;
                    }
                }
                let name_like = word.contains(|ch: char| ch.is_ascii_digit() || ch == '_')
                    || word.chars().skip(1).any(char::is_uppercase)
                        && word.chars().any(char::is_lowercase);
                if name_like {
                    out.push('_');
                } else {
                    out.push_str(&word);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The signature of a failure record, for telling crashes apart and for
/// keeping a minimised input on the same crash: its first line with the
/// leading label (`I3`, `panic`, `hang`, `died`) kept and the rest reduced
/// to its [`shape`] (so a panic message quoting an index or a length still
/// matches).
pub fn signature(record: &str) -> String {
    let first = record.lines().next().unwrap_or("");
    match first.split_once(": ") {
        Some((label, rest)) if !label.contains(' ') => format!("{label}: {}", shape(rest)),
        _ => shape(first),
    }
}
