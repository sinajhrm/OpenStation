//! The simulated I/O the user sets up for the station or the opened
//! backup: the signal list, scripted inputs and the automatic answer, as
//! one model ([`IoModel`]) that every run uses and the `io.*` commands
//! change.
//!
//! - A station's signals are its own list. When the list is not empty it is
//!   the whole set: a program that names another signal does not run (a
//!   controller refuses to link it). Without a list every name is a
//!   digital signal starting at 0.
//! - An opened backup's signals are the rows of its `SYSPAR/EIO.cfg`
//!   (read-only here: their type is the backup's; only the value they
//!   start with can be set, [`IoModel::initial_overrides`]) and the rows
//!   the user adds. A name in neither is taken as a digital signal
//!   starting at 0, with a note in the run's log (a backup whose EIO.cfg
//!   was read only in part keeps running).
//! - Scripted inputs ([`IoRule`]) are the same for both.
//! - The automatic answer to waits: a station's is in the model
//!   ([`IoModel::answer_s`], off by default); a backup's is the backup's
//!   own setting ([`ImportedCell::response_s`], 0.5 s by default), the one
//!   the Run tab and station backups already keep.
//!
//! [`IoModel::setup_for_run`] turns the model into the virtual
//! controller's [`IoSetup`]; the station's runs, the backup's jobs and the
//! window's runs all call it, so headless and window runs use the same
//! I/O. The model is saved in the station file's optional `io` section
//! ([`to_json`], [`from_json`]) and every change to it is one undo step
//! ([`AppState::set_io`]).

use std::collections::BTreeMap;

use virtual_controller::exec::RunReport;
use virtual_controller::execlog::{LogKind, micros_of};
use virtual_controller::io::{
    IoRule, IoSetup, IoSource, Occurrence, SignalDef, SignalKind, Trigger, UnknownSignals,
};

use crate::imported::{self, ImportedCell};
use crate::jsonio::Json;
use crate::state::AppState;

/// The simulated I/O the user set up (see the module comment).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IoModel {
    /// Signals the user added: a station's whole list, or rows added to a
    /// backup's EIO.cfg signals.
    pub signals: Vec<SignalDef>,
    /// Scripted inputs, with their numbers.
    pub rules: Vec<IoRule>,
    /// A station's automatic answer to waits (s); `None`: off. A backup
    /// uses its own setting ([`ImportedCell::response_s`]).
    pub answer_s: Option<f64>,
    /// The number the next scripted input gets (numbers are not reused
    /// while the model lives).
    pub next_rule: u32,
    /// Values a backup's EIO.cfg signals start with instead of their
    /// configured ones, by name as EIO.cfg writes it (compared without
    /// case). EIO.cfg itself is never changed.
    pub initial_overrides: BTreeMap<String, f64>,
}

/// Where a signal of the list comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowSource {
    /// The opened backup's `SYSPAR/EIO.cfg` (read-only here but for its
    /// start value).
    Eio,
    /// Added by the user (`io.signal.add`), saved with the station.
    Station,
}

impl RowSource {
    /// The word `io.signals` shows.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Eio => "EIO.cfg",
            Self::Station => "station",
        }
    }
}

/// One signal of the merged list of the station or the opened backup.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalRow {
    /// The name as written where it comes from.
    pub name: String,
    /// Its kind; `None` for an EIO.cfg row of a type OpenStation does not
    /// simulate (the run then takes the name as a digital signal).
    pub kind: Option<SignalKind>,
    /// The type as EIO.cfg writes it, or the kind's short name.
    pub type_label: String,
    /// The value it starts with in the next run.
    pub initial: f64,
    /// An analog signal's lowest value.
    pub min: Option<f64>,
    /// An analog signal's highest value.
    pub max: Option<f64>,
    /// A group signal's width.
    pub bits: Option<u8>,
    /// Where it comes from.
    pub source: RowSource,
    /// An EIO.cfg row whose start value the user set
    /// ([`IoModel::initial_overrides`]).
    pub overridden: bool,
}

/// The kinds by the words commands and the station file use.
pub const KIND_WORDS: [&str; 6] = ["di", "do", "ai", "ao", "gi", "go"];

/// The kind a word names (`di`, `do`, `ai`, `ao`, `gi`, `go`; any case).
#[must_use]
pub fn kind_of_word(word: &str) -> Option<SignalKind> {
    match word.to_ascii_lowercase().as_str() {
        "di" => Some(SignalKind::Di),
        "do" => Some(SignalKind::Do),
        "ai" => Some(SignalKind::Ai),
        "ao" => Some(SignalKind::Ao),
        "gi" => Some(SignalKind::Gi),
        "go" => Some(SignalKind::Go),
        _ => None,
    }
}

/// The word of a kind (`di`, ...).
#[must_use]
pub fn word_of_kind(kind: SignalKind) -> &'static str {
    match kind {
        SignalKind::Di => "di",
        SignalKind::Do => "do",
        SignalKind::Ai => "ai",
        SignalKind::Ao => "ao",
        SignalKind::Gi => "gi",
        SignalKind::Go => "go",
    }
}

/// The virtual controller's kind of an EIO.cfg signal type.
fn vc_kind(kind: &imported::SignalKind) -> Option<SignalKind> {
    match kind {
        imported::SignalKind::Di => Some(SignalKind::Di),
        imported::SignalKind::Do => Some(SignalKind::Do),
        imported::SignalKind::Ai => Some(SignalKind::Ai),
        imported::SignalKind::Ao => Some(SignalKind::Ao),
        imported::SignalKind::Gi => Some(SignalKind::Gi),
        imported::SignalKind::Go => Some(SignalKind::Go),
        imported::SignalKind::Other(_) => None,
    }
}

/// Whether a signal of `kind` (without limits or a set width) can start at
/// `v`, by the virtual controller's own check.
fn holds(name: &str, kind: Option<SignalKind>, v: f64) -> bool {
    kind.is_some_and(|k| {
        IoSetup {
            signals: vec![SignalDef {
                initial: v,
                ..SignalDef::new(name, k)
            }],
            ..IoSetup::default()
        }
        .validate()
        .is_ok()
    })
}

/// A number as RAPID writes it: whole numbers without decimals, others
/// with up to six, trimmed.
#[must_use]
pub fn fmt_value(v: f64) -> String {
    crate::program::fmt_num(v)
}

/// "1st", "2nd", "3rd", "4th", ..., "11th", "12th", "13th", "21st".
fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// A scripted input in words: "at 2.000 s set diReady to 1", "when doTorch
/// becomes 1, 0.200 s later set diArcOk to 1 (from the 2nd time)".
#[must_use]
pub fn rule_text(rule: &IoRule) -> String {
    match &rule.trigger {
        Trigger::At { t } => format!(
            "at {t:.3} s set {} to {}",
            rule.signal,
            fmt_value(rule.value)
        ),
        Trigger::When {
            signal,
            becomes,
            after_s,
            occurrence,
        } => {
            let which = match occurrence {
                Occurrence::Every => String::new(),
                Occurrence::Nth(n) => format!(" (only the {} time)", ordinal(*n)),
                Occurrence::FromNth(n) => format!(" (from the {} time)", ordinal(*n)),
            };
            format!(
                "when {signal} becomes {}, {after_s:.3} s later set {} to {}{which}",
                fmt_value(*becomes),
                rule.signal,
                fmt_value(rule.value)
            )
        }
    }
}

/// Where a change of the trace came from, as `io.trace` and the golden
/// traces write it: `program`, `delayed`, `pulse`, `rule <n>`, `answer`,
/// `by hand` (a signal set on the controller while its program was loaded).
#[must_use]
pub fn source_word(source: IoSource) -> String {
    match source {
        IoSource::Program => "program".to_owned(),
        IoSource::Delayed => "delayed".to_owned(),
        IoSource::Pulse => "pulse".to_owned(),
        IoSource::Rule(n) => format!("rule {n}"),
        IoSource::Answer => "answer".to_owned(),
        IoSource::Forced => "by hand".to_owned(),
        // A source a later virtual controller adds.
        _ => "other".to_owned(),
    }
}

impl IoModel {
    /// Nothing set up: no signals, rules, start values or answer.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.signals.is_empty()
            && self.rules.is_empty()
            && self.answer_s.is_none()
            && self.initial_overrides.is_empty()
    }

    /// The start value set for an EIO.cfg signal, when there is one.
    #[must_use]
    pub fn override_of(&self, name: &str) -> Option<f64> {
        self.initial_overrides
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| *v)
    }

    /// The number the next scripted input gets: above every number in use.
    /// At the top of the range it stays at `u32::MAX`; adding a rule then
    /// refuses a number already in use.
    #[must_use]
    pub fn fresh_rule_id(&self) -> u32 {
        let above = self
            .rules
            .iter()
            .map(|r| r.id)
            .max()
            .map_or(1, |m| m.saturating_add(1));
        self.next_rule.max(above).max(1)
    }

    /// The merged signal list: a backup's EIO.cfg rows first (in file
    /// order), then the user's rows (in the order they were added).
    #[must_use]
    pub fn rows(&self, cell: Option<&ImportedCell>) -> Vec<SignalRow> {
        let mut out = Vec::new();
        if let Some(io) = cell.and_then(|c| c.io.as_ref()) {
            for s in &io.signals {
                let set = self.override_of(&s.name);
                let kind = vc_kind(&s.kind);
                // A configured value the signal cannot hold is not used
                // (`lines` reports it): the run starts it at 0.
                let configured = s.default.filter(|v| holds(&s.name, kind, *v));
                out.push(SignalRow {
                    name: s.name.clone(),
                    kind,
                    type_label: s.kind.label().to_owned(),
                    initial: set.or(configured).unwrap_or(0.0),
                    min: None,
                    max: None,
                    bits: None,
                    source: RowSource::Eio,
                    overridden: set.is_some(),
                });
            }
        }
        for s in &self.signals {
            out.push(SignalRow {
                name: s.name.clone(),
                kind: Some(s.kind),
                type_label: word_of_kind(s.kind).to_ascii_uppercase(),
                initial: s.initial,
                min: s.min,
                max: s.max,
                bits: s.bits,
                source: RowSource::Station,
                overridden: false,
            });
        }
        out
    }

    /// The run's I/O: the merged signal list (rows of a type OpenStation
    /// does not simulate are left out), the scripted inputs, what a name
    /// outside the list means and the automatic answer.
    ///
    /// A station with its own list refuses other names; a backup, and a
    /// station without a list, accept them (see the module comment).
    #[must_use]
    pub fn setup_for_run(&self, cell: Option<&ImportedCell>) -> IoSetup {
        let signals: Vec<SignalDef> = self
            .rows(cell)
            .into_iter()
            .filter_map(|r| {
                Some(SignalDef {
                    kind: r.kind?,
                    name: r.name,
                    initial: r.initial,
                    min: r.min,
                    max: r.max,
                    bits: r.bits,
                })
            })
            .collect();
        let unknown = if cell.is_none() && !self.signals.is_empty() {
            UnknownSignals::Refuse
        } else {
            UnknownSignals::Accept
        };
        IoSetup {
            signals,
            rules: self.rules.clone(),
            unknown,
            auto_answer_s: match cell {
                Some(c) => c.response_s,
                None => self.answer_s,
            },
        }
    }
}

// ---- Changes, one undo step each --------------------------------------------

impl AppState {
    /// Make `model` the I/O model, as one undo step labelled `label`.
    /// Returns whether anything changed (the same model is no step).
    pub fn set_io(&mut self, model: IoModel, label: impl Into<String>) -> bool {
        if model == self.io {
            return false;
        }
        let before = std::mem::replace(&mut self.io, model);
        self.journal
            .record(crate::journal::Step::Io(Box::new(before)), label, None);
        true
    }

    /// Give the opened backup this automatic answer to waits, as one undo
    /// step. Returns whether anything changed; `false` without a backup.
    pub fn set_cell_response(&mut self, response: Option<f64>, label: impl Into<String>) -> bool {
        let Some(cell) = self.cell.as_mut() else {
            return false;
        };
        if cell.response_s == response {
            return false;
        }
        let before = std::mem::replace(&mut cell.response_s, response);
        self.journal
            .record(crate::journal::Step::CellResponse(before), label, None);
        true
    }
}

// ---- Uses and problems -------------------------------------------------------

/// One instruction of the program that names a signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    /// The signal as written.
    pub signal: String,
    /// The instruction as written (`SetDO`, `WaitDI`, ...).
    pub instruction: String,
}

/// The signal instructions of what runs: the opened backup's task, or the
/// station's program (its RAPID code when it has one, else the code its
/// paths generate). Empty when the station has no robot or no program.
#[must_use]
pub fn uses(state: &AppState) -> Vec<Use> {
    let of = |b: &imported::CellBuild| -> Vec<Use> {
        b.signal_uses
            .iter()
            .map(|u| Use {
                signal: u.signal.clone(),
                instruction: u.instruction.clone(),
            })
            .collect()
    };
    if let Some(cell) = &state.cell {
        return of(&cell.build);
    }
    let Some(robot) = state.robot.as_ref() else {
        return Vec::new();
    };
    let text = match &state.rapid {
        Some(code) => code.text.clone(),
        None => {
            match crate::program::generate_source(&state.station, Some(robot), &state.program) {
                Ok(t) => t,
                Err(_) => return Vec::new(),
            }
        }
    };
    let target = rapid_core::target::Target::parse(&state.program.robotware).ok();
    let build = imported::build_texts(
        &[(format!("{}.mod", state.program.module_name), text)],
        target.as_ref(),
        &robot.model,
    );
    of(&build)
}

/// One line of `io.signals`: a listed signal, or a name the program uses
/// that is not listed.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalLine {
    /// The listed row; `None` for a name only the program writes.
    pub row: Option<SignalRow>,
    /// The name.
    pub name: String,
    /// The instructions that name it, as written, each once, in program
    /// order.
    pub used_by: Vec<String>,
    /// What is wrong, in words (empty: nothing).
    pub problems: Vec<String>,
}

/// Every signal of the station or the opened backup with what uses it and
/// what is wrong: a name the program uses that is not listed (a backup's
/// run takes it as a digital signal starting at 0; a station with a list
/// refuses it), an instruction on a signal of another type (the types of
/// [`imported::SignalKind::expected_by`]), an EIO.cfg type OpenStation does
/// not simulate, and a scripted input on a signal outside a station's list.
#[must_use]
pub fn lines(state: &AppState) -> Vec<SignalLine> {
    lines_with(state, &uses(state))
}

/// [`lines`] with the program's signal instructions already found
/// ([`uses`]): the I/O tab keeps them between frames, since finding them
/// in a station builds its RAPID code.
#[must_use]
pub fn lines_with(state: &AppState, uses: &[Use]) -> Vec<SignalLine> {
    let cell = state.cell.as_ref();
    let rows = state.io.rows(cell);
    let strict = cell.is_none() && !state.io.signals.is_empty();
    let mut out: Vec<SignalLine> = rows
        .iter()
        .map(|r| SignalLine {
            row: Some(r.clone()),
            name: r.name.clone(),
            used_by: Vec::new(),
            problems: match r.kind {
                None => vec![format!(
                    "EIO.cfg type '{}' is not one OpenStation simulates: a run takes it as a \
                     digital signal starting at 0",
                    r.type_label
                )],
                Some(k) => {
                    let configured = cell
                        .and_then(|c| c.io.as_ref())
                        .filter(|_| r.source == RowSource::Eio && !r.overridden)
                        .and_then(|io| io.signal(&r.name))
                        .and_then(|s| s.default);
                    match configured {
                        Some(v) if !holds(&r.name, Some(k), v) => vec![format!(
                            "EIO.cfg gives it the start value {}, which a {} cannot hold: a run \
                             starts it at 0 (io.signal.edit initial= sets one)",
                            fmt_value(v),
                            k.describe()
                        )],
                        _ => Vec::new(),
                    }
                }
            },
        })
        .collect();
    let find =
        |out: &[SignalLine], name: &str| out.iter().position(|l| l.name.eq_ignore_ascii_case(name));
    for u in uses {
        let i = match find(&out, &u.signal) {
            Some(i) => i,
            None => {
                let problem = if cell.is_some() {
                    Some(
                        "not in EIO.cfg or the added signals: a run takes it as a digital \
                         signal starting at 0"
                            .to_owned(),
                    )
                } else if strict {
                    Some(
                        "not in the station's signal list: a run refuses it (io.signal.add adds \
                         it)"
                        .to_owned(),
                    )
                } else {
                    None
                };
                out.push(SignalLine {
                    row: None,
                    name: u.signal.clone(),
                    used_by: Vec::new(),
                    problems: problem.into_iter().collect(),
                });
                out.len() - 1
            }
        };
        let Some(line) = out.get_mut(i) else {
            continue;
        };
        if !line.used_by.contains(&u.instruction) {
            line.used_by.push(u.instruction.clone());
        }
        let configured = line.row.as_ref().and_then(|r| r.kind);
        if let (Some(expected), Some(configured)) = (
            imported::SignalKind::expected_by(&u.instruction),
            configured,
        ) && vc_kind(&expected) != Some(configured)
        {
            let problem = format!(
                "{} works on a {} signal, {} is a {}",
                u.instruction,
                expected.label(),
                line.name,
                word_of_kind(configured).to_ascii_uppercase()
            );
            if !line.problems.contains(&problem) {
                line.problems.push(problem);
            }
        }
    }
    if strict {
        for r in &state.io.rules {
            let mut named = vec![r.signal.as_str()];
            if let Trigger::When { signal, .. } = &r.trigger {
                named.push(signal);
            }
            for n in named {
                if find(&out, n).is_none() {
                    out.push(SignalLine {
                        row: None,
                        name: n.to_owned(),
                        used_by: Vec::new(),
                        problems: vec![format!(
                            "scripted input {} names it, but it is not in the station's signal \
                             list: {REFUSES_SETUP}",
                            r.id
                        )],
                    });
                }
            }
        }
    }
    // Whatever else the next run would refuse (a rule on a signal whose
    // type was changed to an output, a value it cannot hold), in the run's
    // own sentence, on the signal it names (else on a line of its own).
    let unlisted_rule_named = out
        .iter()
        .any(|l| l.problems.iter().any(|p| p.ends_with(REFUSES_SETUP)));
    if let (Err(why), false) = (state.io.setup_for_run(cell).validate(), unlisted_rule_named) {
        let problem = format!("the next run refuses the I/O setup: {why}");
        let named = why
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|word| !word.is_empty())
            .find_map(|word| find(&out, word));
        match named.and_then(|i| out.get_mut(i)) {
            Some(line) => line.problems.push(problem),
            None => out.push(SignalLine {
                row: None,
                name: SETUP_LINE.to_owned(),
                used_by: Vec::new(),
                problems: vec![problem],
            }),
        }
    }
    out
}

/// The end of the problem of a scripted input on a signal outside a
/// station's list.
const REFUSES_SETUP: &str = "a run refuses the setup";

/// The name of the line that carries a problem of the whole I/O setup that
/// names no listed signal.
pub const SETUP_LINE: &str = "(scripted inputs)";

/// A line of `io.signals` as text.
#[must_use]
pub fn line_text(l: &SignalLine) -> String {
    let mut s = match &l.row {
        Some(r) => {
            let mut s = format!(
                "{}  {}  starts at {}",
                r.name,
                r.type_label,
                fmt_value(r.initial)
            );
            if r.overridden {
                s.push_str(" (set here)");
            }
            if r.min.is_some() || r.max.is_some() {
                let show = |v: Option<f64>| v.map_or_else(|| "-".to_owned(), fmt_value);
                s.push_str(&format!("  limits {}..{}", show(r.min), show(r.max)));
            }
            if let Some(b) = r.bits {
                s.push_str(&format!("  {b} bits"));
            }
            s.push_str("  ");
            s.push_str(r.source.word());
            s
        }
        None if l.name == SETUP_LINE => l.name.clone(),
        None => format!("{}  (not listed)", l.name),
    };
    if !l.used_by.is_empty() {
        s.push_str("  used by ");
        s.push_str(&l.used_by.join(", "));
    }
    for p in &l.problems {
        s.push_str("  problem: ");
        s.push_str(p);
    }
    s
}

// ---- The last run --------------------------------------------------------------

/// What became of the last run's interrupts that did not start their trap
/// routine when they came.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InterruptCounts {
    /// Interrupts that waited in the queue: interrupts were disabled
    /// (IDisable), or a trap routine was running.
    pub queued: usize,
    /// Interrupts generated while their interrupt slept (ISleep), and so
    /// dropped.
    pub ignored: usize,
}

/// How an interrupt that did not run its trap routine at once fared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Queued,
    Ignored,
}

/// The virtual controller's log records of interrupts that waited in the
/// queue or were ignored, as (time in s, the record's words without their
/// time, how): `interrupt 1 queued`, `interrupt 1 ignored: ISleep`.
fn held_interrupts(report: &RunReport) -> impl Iterator<Item = (f64, &str, Held)> {
    report
        .exec_log
        .records()
        .iter()
        .filter(|r| r.kind == LogKind::Interrupt && r.text.starts_with("interrupt "))
        .filter_map(|r| {
            let words = r.text.rsplit_once(" (t=").map_or(&*r.text, |(w, _)| w);
            let held = if words.ends_with(" queued") {
                Held::Queued
            } else if words.contains(" ignored") {
                Held::Ignored
            } else {
                return None;
            };
            // Integer microseconds to seconds: exact for any run's length.
            #[allow(clippy::cast_precision_loss)]
            let t = r.t_us as f64 / 1e6;
            Some((t, words, held))
        })
}

/// How many of the last run's interrupts waited in the queue, and how many
/// were ignored while asleep.
#[must_use]
pub fn interrupt_counts(report: &RunReport) -> InterruptCounts {
    let mut counts = InterruptCounts::default();
    for (_, _, held) in held_interrupts(report) {
        match held {
            Held::Queued => counts.queued += 1,
            Held::Ignored => counts.ignored += 1,
        }
    }
    counts
}

/// The last run's I/O trace, trap routines and the interrupts that did not
/// run their trap routine when they came, as lines, in time order:
/// `1.700 s  diArcOk = 1  (rule 1)`, `1.234 s  TRAP trEye for interrupt 1
/// (returned at 1.234 s)`, `2.500 s  interrupt 1 queued`, `3.000 s
/// interrupt 1 ignored: ISleep`.
#[must_use]
pub fn trace_lines(report: &RunReport) -> Vec<String> {
    let mut timed: Vec<(f64, String)> = report
        .io_trace
        .iter()
        .map(|e| {
            (
                e.t,
                format!(
                    "{:.3} s  {} = {}  ({})",
                    e.t,
                    e.name,
                    fmt_value(e.value),
                    source_word(e.source)
                ),
            )
        })
        .collect();
    for trap in &report.traps {
        let end = if trap.t_end.is_nan() {
            "did not return".to_owned()
        } else {
            format!("returned at {:.3} s", trap.t_end)
        };
        timed.push((
            trap.t_start,
            format!(
                "{:.3} s  TRAP {} for interrupt {} ({end})",
                trap.t_start, trap.trap, trap.intno
            ),
        ));
    }
    for (t, words, _) in held_interrupts(report) {
        timed.push((t, format!("{t:.3} s  {words}")));
    }
    // By the microsecond, as the execution log stamps its records (an
    // interrupt's record and the input that caused it are one instant),
    // and stable: at one instant the trace keeps its order, a trap
    // follows, then an interrupt that waited or was ignored.
    timed.sort_by_key(|(t, _)| micros_of(*t));
    timed.into_iter().map(|(_, l)| l).collect()
}

/// The value `name` had at `t` in the last run: the last change at or
/// before `t`, else the value it starts with in the list (`initial`).
/// Also says which change set it (`None`: none did).
#[must_use]
pub fn value_at<'a>(
    report: &'a RunReport,
    name: &str,
    t: f64,
    initial: f64,
) -> (f64, Option<&'a virtual_controller::exec::IoEvent>) {
    let last = report
        .io_trace
        .iter()
        .rev()
        .find(|e| e.t <= t && e.name.eq_ignore_ascii_case(name));
    (last.map_or(initial, |e| e.value), last)
}

// ---- The station file's `io` section --------------------------------------------

/// The `io` section of the station file, or `None` when there is nothing to
/// write (a station or backup with no I/O set up keeps its exact bytes).
///
/// `{"signals": [{"name","kind","initial","min","max","bits"}], "rules":
/// [{"id","at"|"when","becomes","after","nth"|"from","signal","value"}],
/// "answer": 0.5, "initial": {"<name>": <v>}}`; `answer` is seconds, or
/// `"off"` for a backup whose answer was turned off.
#[must_use]
pub fn to_json(state: &AppState) -> Option<Json> {
    let io = &state.io;
    let answer = match &state.cell {
        Some(c) if c.response_s != Some(imported::DEFAULT_RESPONSE_S) => Some(
            c.response_s
                .map_or_else(|| Json::Str("off".to_owned()), Json::Num),
        ),
        Some(_) => None,
        None => io.answer_s.map(Json::Num),
    };
    if io.signals.is_empty()
        && io.rules.is_empty()
        && io.initial_overrides.is_empty()
        && answer.is_none()
    {
        return None;
    }
    let mut fields = Vec::new();
    if !io.signals.is_empty() {
        let signals = io
            .signals
            .iter()
            .map(|s| {
                let mut f = vec![
                    ("name".to_owned(), Json::Str(s.name.clone())),
                    (
                        "kind".to_owned(),
                        Json::Str(word_of_kind(s.kind).to_owned()),
                    ),
                    ("initial".to_owned(), Json::Num(s.initial)),
                ];
                if let Some(v) = s.min {
                    f.push(("min".to_owned(), Json::Num(v)));
                }
                if let Some(v) = s.max {
                    f.push(("max".to_owned(), Json::Num(v)));
                }
                if let Some(b) = s.bits {
                    f.push(("bits".to_owned(), Json::Num(f64::from(b))));
                }
                Json::Obj(f)
            })
            .collect();
        fields.push(("signals".to_owned(), Json::Arr(signals)));
    }
    if !io.rules.is_empty() {
        let rules = io
            .rules
            .iter()
            .map(|r| {
                let mut f = vec![("id".to_owned(), Json::Num(f64::from(r.id)))];
                match &r.trigger {
                    Trigger::At { t } => f.push(("at".to_owned(), Json::Num(*t))),
                    Trigger::When {
                        signal,
                        becomes,
                        after_s,
                        occurrence,
                    } => {
                        f.push(("when".to_owned(), Json::Str(signal.clone())));
                        f.push(("becomes".to_owned(), Json::Num(*becomes)));
                        f.push(("after".to_owned(), Json::Num(*after_s)));
                        match occurrence {
                            Occurrence::Every => {}
                            Occurrence::Nth(n) => {
                                f.push(("nth".to_owned(), Json::Num(f64::from(*n))));
                            }
                            Occurrence::FromNth(n) => {
                                f.push(("from".to_owned(), Json::Num(f64::from(*n))));
                            }
                        }
                    }
                }
                f.push(("signal".to_owned(), Json::Str(r.signal.clone())));
                f.push(("value".to_owned(), Json::Num(r.value)));
                Json::Obj(f)
            })
            .collect();
        fields.push(("rules".to_owned(), Json::Arr(rules)));
    }
    if let Some(a) = answer {
        fields.push(("answer".to_owned(), a));
    }
    if !io.initial_overrides.is_empty() {
        fields.push((
            "initial".to_owned(),
            Json::Obj(
                io.initial_overrides
                    .iter()
                    .map(|(k, v)| (k.clone(), Json::Num(*v)))
                    .collect(),
            ),
        ));
    }
    Some(Json::Obj(fields))
}

/// A whole number in 0..=`max` at `ctx`.
fn whole(v: Option<&Json>, ctx: &str, max: f64) -> Result<u32, String> {
    let n = v
        .and_then(Json::num)
        .ok_or_else(|| format!("{ctx} is missing or not a number"))?;
    if n.fract() != 0.0 || !(0.0..=max).contains(&n) {
        return Err(format!("{ctx} must be a whole number from 0 to {max}"));
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole number from 0 to max, checked above"
    )]
    let n = n as u32;
    Ok(n)
}

/// A number at `ctx`.
fn number(v: Option<&Json>, ctx: &str) -> Result<f64, String> {
    v.and_then(Json::num)
        .ok_or_else(|| format!("{ctx} is missing or not a number"))
}

/// A text at `ctx`.
fn text<'a>(v: Option<&'a Json>, ctx: &str) -> Result<&'a str, String> {
    v.and_then(Json::str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("{ctx} is missing or not a name"))
}

/// Read the station file's `io` section into `state` (its model, and for
/// an opened backup its automatic answer). A problem names the field
/// (`io.signals[2].kind`). `backup_linked`: the file links a backup; when
/// it did not open (`state.cell` is `None`), a saved answer was that
/// backup's and is left out, with a load note.
///
/// # Errors
/// A sentence naming the first field that cannot be read.
pub fn from_json(state: &mut AppState, doc: &Json, backup_linked: bool) -> Result<(), String> {
    if !matches!(doc, Json::Obj(_)) {
        return Err("io is not an object".to_owned());
    }
    let mut model = IoModel::default();
    for (i, s) in doc
        .get("signals")
        .map(|v| v.arr().ok_or_else(|| "io.signals is not a list".to_owned()))
        .transpose()?
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        let ctx = format!("io.signals[{i}]");
        let name = text(s.get("name"), &format!("{ctx}.name"))?;
        let word = text(s.get("kind"), &format!("{ctx}.kind"))?;
        let kind = kind_of_word(word).ok_or_else(|| {
            format!(
                "{ctx}.kind is {}, not one of {}",
                crate::jsonio::shown(word),
                KIND_WORDS.join(", ")
            )
        })?;
        let opt = |key: &str| -> Result<Option<f64>, String> {
            s.get(key)
                .map(|v| number(Some(v), &format!("{ctx}.{key}")))
                .transpose()
        };
        let bits = s
            .get("bits")
            .map(|v| whole(Some(v), &format!("{ctx}.bits"), 32.0))
            .transpose()?
            .map(|b| u8::try_from(b).unwrap_or(u8::MAX));
        model.signals.push(SignalDef {
            name: name.to_owned(),
            kind,
            initial: opt("initial")?.unwrap_or(0.0),
            min: opt("min")?,
            max: opt("max")?,
            bits,
        });
    }
    for (i, r) in doc
        .get("rules")
        .map(|v| v.arr().ok_or_else(|| "io.rules is not a list".to_owned()))
        .transpose()?
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        let ctx = format!("io.rules[{i}]");
        // Below u32::MAX, so a number is left for the next rule.
        let id = whole(r.get("id"), &format!("{ctx}.id"), f64::from(u32::MAX - 1))?;
        if let Some(j) = model.rules.iter().position(|o| o.id == id) {
            return Err(format!(
                "{ctx}.id is {id}, the number of io.rules[{j}] too: each scripted input needs \
                 its own"
            ));
        }
        let trigger = match (r.get("at"), r.get("when")) {
            (Some(t), None) => Trigger::At {
                t: number(Some(t), &format!("{ctx}.at"))?,
            },
            (None, Some(w)) => {
                let occurrence = match (r.get("nth"), r.get("from")) {
                    (None, None) => Occurrence::Every,
                    (Some(n), None) => {
                        Occurrence::Nth(whole(Some(n), &format!("{ctx}.nth"), f64::from(u32::MAX))?)
                    }
                    (None, Some(n)) => Occurrence::FromNth(whole(
                        Some(n),
                        &format!("{ctx}.from"),
                        f64::from(u32::MAX),
                    )?),
                    (Some(_), Some(_)) => {
                        return Err(format!("{ctx} has both nth and from: give one"));
                    }
                };
                Trigger::When {
                    signal: text(Some(w), &format!("{ctx}.when"))?.to_owned(),
                    becomes: number(r.get("becomes"), &format!("{ctx}.becomes"))?,
                    after_s: r
                        .get("after")
                        .map(|v| number(Some(v), &format!("{ctx}.after")))
                        .transpose()?
                        .unwrap_or(0.0),
                    occurrence,
                }
            }
            _ => return Err(format!("{ctx} needs at (a time) or when (a signal)")),
        };
        model.rules.push(IoRule {
            id,
            trigger,
            signal: text(r.get("signal"), &format!("{ctx}.signal"))?.to_owned(),
            value: number(r.get("value"), &format!("{ctx}.value"))?,
        });
    }
    if let Some(Json::Obj(members)) = doc.get("initial") {
        for (k, v) in members {
            let n = number(Some(v), &format!("io.initial.{}", crate::jsonio::shown(k)))?;
            model.initial_overrides.insert(k.clone(), n);
        }
    } else if doc.get("initial").is_some() {
        return Err("io.initial is not an object of names and values".to_owned());
    }
    let answer = match doc.get("answer") {
        None => None,
        Some(Json::Str(s)) if s == "off" => Some(None),
        Some(v) => Some(Some(number(Some(v), "io.answer")?)),
    };
    match (&mut state.cell, answer) {
        (Some(cell), Some(a)) => cell.response_s = a,
        // The file linked a backup that did not open: the answer was the
        // backup's, not the station's (stations answer no wait unless
        // their own answer is set).
        (None, Some(_)) if backup_linked => state.load_notes.push(
            "The saved automatic answer to waits belonged to the linked backup, which did not \
             open: the station's runs keep theirs off (io.answer sets one)."
                .to_owned(),
        ),
        (None, Some(a)) => model.answer_s = a,
        (_, None) => {}
    }
    model.next_rule = model.fresh_rule_id();
    state.io = model;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::api::{self, Call, Ctx};
    use crate::hook::AppAutomation;
    use automation_api::{AutomationHook, Probe, ProbeValue, SignalValue, StationOp};
    use std::path::PathBuf;

    /// A fresh folder of this test's own under the system temp folder.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-io-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn go(app: &mut AppAutomation, line: &str) -> api::Outcome {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
            .unwrap_or_else(|e| panic!("{line}: {}", e.message))
    }

    fn fails(app: &mut AppAutomation, line: &str) -> String {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        match api::run(&mut ctx, &Call::parse(line).unwrap()) {
            Ok(o) => panic!("{line} should fail, it said {}", o.message),
            Err(e) => e.message,
        }
    }

    /// The sample backup opened through the engine.
    fn backup(tag: &str) -> (PathBuf, AppAutomation) {
        let dir = scratch(tag);
        let cell = dir.join("cell");
        imported::write_sample_backup(&cell).unwrap();
        let mut app = AppAutomation::default();
        go(&mut app, &format!("open path=\"{}\"", cell.display()));
        assert!(app.state.cell.is_some());
        (dir, app)
    }

    fn station() -> AppAutomation {
        AppAutomation::new(AppState::demo())
    }

    #[test]
    fn io_model_round_trips_in_ostation() {
        let mut app = station();
        go(&mut app, "io.signal.add names=doTorch,doLamp type=do");
        go(&mut app, "io.signal.add names=diArcOk type=di initial=1");
        go(
            &mut app,
            "io.signal.add names=aoSpeed type=ao min=-10 max=10 initial=2.5",
        );
        go(
            &mut app,
            "io.signal.add names=goJob type=go bits=4 initial=3",
        );
        go(&mut app, "io.at t=1.25 signal=diArcOk value=0");
        go(
            &mut app,
            "io.react when=doTorch becomes=1 after=0.2 signal=diArcOk value=1 from=2",
        );
        go(
            &mut app,
            "io.react when=doLamp becomes=0 signal=diArcOk value=0 nth=3",
        );
        go(&mut app, "io.answer s=0.75");
        let text = crate::archive::save_text(&app.state).unwrap();
        let loaded = crate::archive::load_text(&text).unwrap();
        assert_eq!(loaded.io.signals, app.state.io.signals);
        assert_eq!(loaded.io.rules, app.state.io.rules);
        assert_eq!(loaded.io.answer_s, Some(0.75));
        assert_eq!(loaded.io, app.state.io);
        // Saved again, the same bytes.
        assert_eq!(crate::archive::save_text(&loaded).unwrap(), text);
        // The ids carry on above the saved ones.
        assert_eq!(loaded.io.fresh_rule_id(), 4);
        // A bad section names the field.
        let refused = |doc: &str| match crate::archive::load_text(doc) {
            Ok(_) => panic!("loaded a bad io section"),
            Err(e) => e.to_string(),
        };
        let err = refused(&text.replace("\"kind\":\"ao\"", "\"kind\":\"zz\""));
        assert!(err.contains("io.signals[3].kind"), "{err}");
        let err = refused(&text.replace("\"from\":2", "\"from\":2.5"));
        assert!(err.contains("io.rules[1].from"), "{err}");
        // A number at the very top of the range, or one used twice, is
        // refused with the field (it overflowed the next number before).
        assert!(text.contains("\"id\":1,\"at\""), "{text}");
        let err = refused(&text.replace("\"id\":1,\"at\"", "\"id\":4294967295,\"at\""));
        assert!(err.contains("io.rules[0].id"), "{err}");
        let err = refused(&text.replace("\"id\":2,", "\"id\":1,"));
        assert!(
            err.contains("io.rules[1].id") && err.contains("io.rules[0]"),
            "{err}"
        );
        // The highest number accepted leaves one for the next rule; past
        // that, adding a rule is refused, not given a number in use.
        let top =
            crate::archive::load_text(&text.replace("\"id\":1,\"at\"", "\"id\":4294967294,\"at\""))
                .unwrap();
        let mut top = AppAutomation::new(top);
        assert_eq!(top.state.io.fresh_rule_id(), u32::MAX);
        let said = go(&mut top, "io.at t=2 signal=diArcOk value=1").message;
        assert!(said.starts_with("scripted input 4294967295:"), "{said}");
        let err = fails(&mut top, "io.at t=3 signal=diArcOk value=1");
        assert!(err.contains("io.rule.delete ids=4294967295"), "{err}");
        assert_eq!(top.state.io.rules.len(), 4);
    }

    #[test]
    fn a_linked_backup_that_did_not_open_keeps_its_answer_off_the_station() {
        let (dir, mut app) = backup("lost-answer");
        go(&mut app, "io.answer s=1.5");
        go(&mut app, "io.signal.add names=diExtra type=di");
        let text = crate::archive::save_text(&app.state).unwrap();
        assert!(text.contains("\"answer\":1.5"), "{text}");
        // With the backup: its answer.
        let loaded = crate::archive::load_text(&text).unwrap();
        assert_eq!(loaded.cell.as_ref().unwrap().response_s, Some(1.5));
        assert_eq!(loaded.io.answer_s, None);
        // Without it: the station's answer stays off, with a note; the
        // rest of the section loads.
        std::fs::remove_dir_all(dir.join("cell")).unwrap();
        let loaded = crate::archive::load_text(&text).unwrap();
        assert!(loaded.cell.is_none());
        assert_eq!(loaded.io.answer_s, None);
        assert_eq!(loaded.io.signals.len(), 1);
        assert!(
            loaded
                .load_notes
                .iter()
                .any(|n| n.contains("automatic answer") && n.contains("linked backup")),
            "{:#?}",
            loaded.load_notes
        );
        // A station's own answer, with no backup linked, still loads.
        let mut station = station();
        go(&mut station, "io.answer s=0.25");
        let own = crate::archive::save_text(&station.state).unwrap();
        assert_eq!(
            crate::archive::load_text(&own).unwrap().io.answer_s,
            Some(0.25)
        );
    }

    #[test]
    fn io_signals_problems_lists_what_the_run_would_refuse() {
        // A rule on an input whose type is then changed to an output: the
        // edit goes through (decision 6), the check names it.
        let mut app = station();
        go(&mut app, "io.signal.add names=sA type=di");
        go(&mut app, "io.at t=1 signal=sA value=1");
        assert_eq!(go(&mut app, "io.signals problems=true").rows.len(), 0);
        go(&mut app, "io.signal.edit names=sA type=do");
        let run_says = app.state.io.setup_for_run(None).validate().unwrap_err();
        let out = go(&mut app, "io.signals problems=true");
        assert_eq!(out.rows.len(), 1, "{:#?}", out.rows);
        assert!(
            out.rows[0].starts_with("sA  DO") && out.rows[0].contains(&run_says),
            "{}",
            out.rows[0]
        );
        go(&mut app, "undo");
        assert_eq!(go(&mut app, "io.signals problems=true").rows.len(), 0);
        // A rule on a name outside the list (added before the list made the
        // station strict) is named once, not twice.
        let mut app = station();
        go(&mut app, "io.at t=2 signal=diGone value=1");
        go(&mut app, "io.signal.add names=sB type=di");
        assert!(app.state.io.setup_for_run(None).validate().is_err());
        let rows = go(&mut app, "io.signals problems=true").rows;
        assert_eq!(rows.len(), 1, "{rows:#?}");
        assert!(rows[0].starts_with("diGone  (not listed)"), "{}", rows[0]);
    }

    #[test]
    fn io_trace_lists_trap_routines_among_the_signal_changes() {
        // A station without a list: diEye rises at 0.5 s (a scripted
        // input), the interrupt's trap runs then, doLamp is set at 1 s.
        let mut app = station();
        go(&mut app, "io.at t=0.5 signal=diEye value=1");
        let text = "MODULE M\n  VAR intnum irEye;\n  VAR num hits := 0;\n  PROC main()\n    \
                    CONNECT irEye WITH trEye;\n    ISignalDI diEye, 1, irEye;\n    WaitTime 1;\n    \
                    SetDO doLamp, 1;\n  ENDPROC\n  TRAP trEye\n    hits := hits + 1;\n  ENDTRAP\n\
                    ENDMODULE\n";
        let robot = app.state.robot.as_ref().unwrap();
        let sim = crate::program::simulate_source_with(
            &app.state.station,
            robot,
            text.to_owned(),
            "6.10.01",
            "main",
            &crate::program::RunControls {
                io: app.state.io.setup_for_run(None),
                ..crate::program::RunControls::default()
            },
        )
        .unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        app.last_sim = Some(sim);
        let rows = go(&mut app, "io.trace").rows;
        assert_eq!(
            rows,
            [
                "0.500 s  diEye = 1  (rule 1)",
                "0.500 s  TRAP trEye for interrupt 1 (returned at 0.500 s)",
                "1.000 s  doLamp = 1  (program)",
            ]
        );
        // A trap still running when the run ended did not return.
        let report = RunReport {
            traps: vec![virtual_controller::exec::TrapRun {
                intno: 2,
                trap: "trStuck".to_owned(),
                t_start: 0.25,
                t_end: f64::NAN,
            }],
            ..RunReport::default()
        };
        assert_eq!(
            trace_lines(&report),
            ["0.250 s  TRAP trStuck for interrupt 2 (did not return)"]
        );
    }

    /// A program whose interrupt waits while interrupts are disabled and
    /// sleeps once: the eye rises at 0.25 s (disabled: queued, its trap
    /// routine runs at IEnable, 0.5 s) and at 1.25 s (asleep: ignored).
    const HELD: &str = "MODULE M\n  VAR intnum irEye;\n  PROC main()\n    CONNECT irEye WITH \
                        trEye;\n    ISignalDI diEye, 1, irEye;\n    IDisable;\n    WaitTime \
                        0.5;\n    IEnable;\n    WaitTime 0.5;\n    ISleep irEye;\n    WaitTime \
                        0.5;\n  ENDPROC\n  TRAP trEye\n    SetDO doLamp, 1;\n  ENDTRAP\nENDMODULE\n";

    #[test]
    fn io_trace_lists_interrupts_that_waited_or_were_ignored() {
        let mut app = station();
        for l in [
            "io.at t=0.25 signal=diEye value=1",
            "io.at t=0.5 signal=diEye value=0",
            "io.at t=1.25 signal=diEye value=1",
        ] {
            go(&mut app, l);
        }
        let robot = app.state.robot.as_ref().unwrap();
        let sim = crate::program::simulate_source_with(
            &app.state.station,
            robot,
            HELD.to_owned(),
            "6.10.01",
            "main",
            &crate::program::RunControls {
                io: app.state.io.setup_for_run(None),
                ..crate::program::RunControls::default()
            },
        )
        .unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        assert_eq!(
            interrupt_counts(&sim.report),
            InterruptCounts {
                queued: 1,
                ignored: 1
            }
        );
        app.last_sim = Some(sim);
        let out = go(&mut app, "io.trace");
        // Each where it happened: an interrupt's line right after the
        // input that caused it, the trap routine at IEnable.
        assert_eq!(
            out.rows,
            [
                "0.250 s  diEye = 1  (rule 1)",
                "0.250 s  interrupt 1 queued",
                "0.500 s  diEye = 0  (rule 2)",
                "0.500 s  doLamp = 1  (program)",
                "0.500 s  TRAP trEye for interrupt 1 (returned at 0.500 s)",
                "1.250 s  diEye = 1  (rule 3)",
                "1.250 s  interrupt 1 ignored: ISleep",
            ]
        );
        assert_eq!(
            out.message,
            "4 signal changes, 1 trap routine run, 1 interrupt queued and 1 interrupt ignored \
             while asleep in the last run (1.500 s)"
        );
        // A run with neither keeps the old words.
        let plain = RunReport {
            io_trace: vec![virtual_controller::exec::IoEvent {
                t: 0.5,
                name: "doLamp".to_owned(),
                value: 1.0,
                simulated: false,
                source: IoSource::Program,
            }],
            cycle_time_s: 1.0,
            ..RunReport::default()
        };
        assert_eq!(interrupt_counts(&plain), InterruptCounts::default());
        assert_eq!(trace_lines(&plain), ["0.500 s  doLamp = 1  (program)"]);
    }

    #[test]
    fn interrupt_instructions_are_signal_uses_for_station_and_backup() {
        // ISignalDI and ISignalDO name their signal: the I/O tab's "used
        // by" and its type check see them, in a station's code and in a
        // backup's task alike. CONNECT, ISleep and the rest name an
        // interrupt, not a signal.
        let text = "MODULE MainModule\n  VAR intnum irA;\n  VAR intnum irB;\n  PROC main()\n    \
                    CONNECT irA WITH trA;\n    ISignalDI diEye, 1, irA;\n    CONNECT irB WITH \
                    trA;\n    ISignalDO doLamp, edge, irB;\n    ISleep irA;\n  ENDPROC\n  TRAP \
                    trA\n  ENDTRAP\nENDMODULE\n";
        let mut st = AppAutomation::default();
        go(&mut st, "station.new robot=irb4600-40-2.55");
        let mut ctx = Ctx {
            app: &mut st,
            settings: None,
        };
        api::run(&mut ctx, &Call::new("rapid.write").with("text", text)).unwrap();
        go(&mut st, "io.signal.add names=diEye type=di");
        go(&mut st, "io.signal.add names=doLamp type=di");
        let rows = go(&mut st, "io.signals").rows;
        let row = |name: &str| {
            rows.iter()
                .find(|r| r.starts_with(name))
                .unwrap_or_else(|| panic!("{name} in {rows:#?}"))
                .clone()
        };
        assert!(
            row("diEye").contains("used by ISignalDI"),
            "{}",
            row("diEye")
        );
        // doLamp was listed as an input: ISignalDO works on an output.
        assert!(
            row("doLamp").contains("used by ISignalDO")
                && row("doLamp").contains("problem: ISignalDO works on a DO signal"),
            "{}",
            row("doLamp")
        );
        assert_eq!(uses(&st.state).len(), 2, "{:?}", uses(&st.state));

        // The same module as a backup's main module (its tool and work
        // object stay for the other modules): the same uses, and both
        // names are missing from its EIO.cfg.
        let (dir, mut bk) = backup("isignal-uses");
        let backup_text = text.replacen(
            "  VAR intnum irA;\n",
            "  PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];\n  \
             TASK PERS wobjdata wTable:=[FALSE,TRUE,\"\",[[1300,-250,500],[1,0,0,0]],[[0,0,0],\
             [1,0,0,0]]];\n  VAR intnum irA;\n",
            1,
        );
        let mut ctx = Ctx {
            app: &mut bk,
            settings: None,
        };
        api::run(
            &mut ctx,
            &Call::new("rapid.write")
                .with("module", "MainModule")
                .with("text", &backup_text),
        )
        .unwrap();
        let used: Vec<(String, String)> = uses(&bk.state)
            .into_iter()
            .filter(|u| u.instruction.starts_with("ISignal"))
            .map(|u| (u.signal, u.instruction))
            .collect();
        assert_eq!(
            used,
            [
                ("diEye".to_owned(), "ISignalDI".to_owned()),
                ("doLamp".to_owned(), "ISignalDO".to_owned()),
            ]
        );
        let problems = go(&mut bk, "io.signals problems=true").rows;
        for name in ["diEye", "doLamp"] {
            assert!(
                problems
                    .iter()
                    .any(|r| r.starts_with(&format!("{name}  (not listed)"))),
                "{name}: {problems:#?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn station_simulate_carries_the_station_io() {
        // A station path whose hook instructions set an output and wait
        // for an input that only a scripted input sets.
        let mut app = station();
        assert!(!app.state.program.paths.is_empty());
        let name = app.state.program.paths[0].name.clone();
        app.state.program.paths[0]
            .instructions
            .push(crate::program::PathInstruction {
                at: 0,
                text: "SetDO doA, 1;".to_owned(),
            });
        app.state.program.paths[0]
            .instructions
            .push(crate::program::PathInstruction {
                at: 0,
                text: "WaitDI diB, 1;".to_owned(),
            });
        // Without the rule the wait never ends.
        let err = fails(&mut app, "simulate");
        assert!(err.contains("diB"), "{err}");
        go(
            &mut app,
            "io.react when=doA becomes=1 after=0.25 signal=diB value=1",
        );
        go(&mut app, "simulate");
        let report = &app.last_sim.as_ref().unwrap().report;
        assert!(report.error.is_none(), "{:?}", report.error);
        let rule = report
            .io_trace
            .iter()
            .find(|e| e.name == "diB")
            .expect("the rule's change");
        assert_eq!(source_word(rule.source), "rule 1");
        let set = report.io_trace.iter().find(|e| e.name == "doA").unwrap();
        assert!((rule.t - set.t - 0.25).abs() < 1e-9, "{rule:?} {set:?}");
        // One path run alone gets the same I/O.
        let robot = app.state.robot.as_ref().unwrap();
        let controls = crate::program::RunControls {
            io: app.state.io.setup_for_run(None),
            ..crate::program::RunControls::default()
        };
        let alone = crate::program::simulate_path_with(
            &app.state.station,
            robot,
            &app.state.program,
            &name,
            &controls,
        )
        .unwrap();
        assert!(alone.report.error.is_none(), "{:?}", alone.report.error);
        assert!(alone.report.io_trace.iter().any(|e| e.name == "diB"));
        let without =
            crate::program::simulate_path(&app.state.station, robot, &app.state.program, &name)
                .unwrap();
        assert!(without.report.error.is_some());
    }

    #[test]
    fn old_station_without_io_loads_and_saves_identical() {
        let state = AppState::demo();
        let text = crate::archive::save_text(&state).unwrap();
        assert!(!text.contains("\"io\""), "no section without I/O");
        let loaded = crate::archive::load_text(&text).unwrap();
        assert!(loaded.io.is_empty());
        assert_eq!(crate::archive::save_text(&loaded).unwrap(), text);
    }

    #[test]
    fn io_section_does_not_change_the_version() {
        let version = |text: &str| {
            crate::jsonio::parse(text)
                .unwrap()
                .get("version")
                .and_then(Json::num)
                .unwrap()
        };
        let mut app = station();
        let before = version(&crate::archive::save_text(&app.state).unwrap());
        go(&mut app, "io.signal.add names=diPart type=di");
        go(&mut app, "io.at t=1 signal=diPart value=1");
        let after = crate::archive::save_text(&app.state).unwrap();
        assert!(after.contains("\"io\":{"), "{after}");
        assert_eq!(version(&after), before);
    }

    #[test]
    fn io_section_passes_through_a_station_backup() {
        let dir = scratch("osbackup");
        let mut app = station();
        go(&mut app, "io.signal.add names=diPart type=di");
        go(
            &mut app,
            "io.react when=diPart becomes=1 after=0.5 signal=diPart value=0",
        );
        let file = dir.join("s.osbackup");
        go(
            &mut app,
            &format!("backup.create path=\"{}\"", file.display()),
        );
        let restored = crate::station_backup::restore(&file, &dir.join("ws"), false).unwrap();
        let text = std::fs::read_to_string(&restored.station).unwrap();
        let loaded = crate::archive::load_text(&text).unwrap();
        assert_eq!(loaded.io, app.state.io);
        assert_eq!(
            text,
            crate::archive::save_text(&app.state).unwrap(),
            "the station file comes back byte for byte"
        );
    }

    #[test]
    fn eio_signals_are_read_only_rows() {
        let (_dir, mut app) = backup("eio-rows");
        let rows = app.state.io.rows(app.state.cell.as_ref());
        let names: Vec<(&str, RowSource, Option<SignalKind>)> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.source, r.kind))
            .collect();
        assert_eq!(
            names,
            [
                ("doTorch", RowSource::Eio, Some(SignalKind::Do)),
                ("diArcOk", RowSource::Eio, Some(SignalKind::Di)),
                ("doBeacon", RowSource::Eio, Some(SignalKind::Do)),
            ]
        );
        let out = go(&mut app, "io.signals");
        assert_eq!(out.rows.len(), 3, "{:?}", out.rows);
        assert!(out.rows[0].contains("EIO.cfg"), "{}", out.rows[0]);
        // Their type and the list are the backup's.
        assert!(fails(&mut app, "io.signal.edit names=doTorch type=di").contains("EIO.cfg"));
        assert!(fails(&mut app, "io.signal.delete names=doBeacon").contains("EIO.cfg"));
        assert!(fails(&mut app, "io.signal.add names=DOTORCH type=do").contains("already"));
        // A row added to them is the user's.
        go(&mut app, "io.signal.add names=diExtra type=di");
        let rows = app.state.io.rows(app.state.cell.as_ref());
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[3].source, RowSource::Station);
        // Every run of the backup has them, and takes other names.
        let setup = app.state.io.setup_for_run(app.state.cell.as_ref());
        assert_eq!(setup.signals.len(), 4);
        assert_eq!(setup.unknown, UnknownSignals::Accept);
        assert_eq!(setup.auto_answer_s, Some(imported::DEFAULT_RESPONSE_S));
    }

    #[test]
    fn commands_act_on_every_listed_signal() {
        let mut app = station();
        let steps = |a: &AppAutomation| a.state.journal.undo_len();
        let start = steps(&app);
        go(&mut app, "io.signal.add names=doA,doB,doC type=do");
        assert_eq!(steps(&app), start + 1, "three signals, one step");
        assert_eq!(app.state.io.signals.len(), 3);
        go(&mut app, "io.signal.edit names=do* initial=1");
        assert_eq!(steps(&app), start + 2);
        assert!(app.state.io.signals.iter().all(|s| s.initial == 1.0));
        go(&mut app, "io.signal.edit names=doA,doC type=di");
        let kinds: Vec<SignalKind> = app.state.io.signals.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [SignalKind::Di, SignalKind::Do, SignalKind::Di]);
        go(&mut app, "io.at t=1 signal=doA value=0");
        go(&mut app, "io.at t=2 signal=doC value=0");
        go(&mut app, "io.at t=3 signal=doC value=1");
        let ids: Vec<u32> = app.state.io.rules.iter().map(|r| r.id).collect();
        assert_eq!(ids, [1, 2, 3]);
        go(&mut app, "io.rule.delete ids=1,3");
        let ids: Vec<u32> = app.state.io.rules.iter().map(|r| r.id).collect();
        assert_eq!(ids, [2]);
        // Deleting a signal a rule uses asks for rules=true.
        let err = fails(&mut app, "io.signal.delete names=doA,doC");
        assert!(err.contains("scripted input 2"), "{err}");
        let before = steps(&app);
        go(&mut app, "io.signal.delete names=doA,doC rules=true");
        assert_eq!(steps(&app), before + 1);
        assert!(app.state.io.rules.is_empty());
        let names: Vec<&str> = app
            .state
            .io
            .signals
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, ["doB"]);
        // An unknown name names the list and the close names.
        let err = fails(&mut app, "io.signal.edit names=doBB initial=0");
        assert!(
            err.contains("doB") && err.contains("io.signal.add"),
            "{err}"
        );
        // A new rule number is never one in use before.
        go(&mut app, "io.signal.add names=diX type=di");
        go(&mut app, "io.at t=1 signal=diX value=1");
        assert_eq!(app.state.io.rules[0].id, 4);
        // Values the signal cannot hold are refused, nothing changes.
        let before = app.state.io.clone();
        assert!(fails(&mut app, "io.signal.edit names=doB initial=2").contains("0 or 1"));
        assert!(fails(&mut app, "io.at t=1 signal=doB value=1").contains("inputs only"));
        assert!(fails(&mut app, "io.at t=-1 signal=diX value=1").contains("0 s or more"));
        assert!(
            fails(
                &mut app,
                "io.react when=doB becomes=1 signal=diX value=1 nth=2 from=3"
            )
            .contains("nth= or from=")
        );
        assert_eq!(app.state.io, before);
    }

    #[test]
    fn io_signals_problems_lists_missing_and_wrong_type() {
        let (_dir, mut app) = backup("problems");
        assert_eq!(go(&mut app, "io.signals problems=true").rows.len(), 0);
        // A misspelt output and a wait on an output.
        let text = app.state.cell.as_ref().unwrap().modules[2]
            .text
            .replace("Reset doTorch;", "Reset doTorhc;")
            .replace("WaitDI diArcOk,1;", "WaitDI doTorch,1;");
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        api::run(
            &mut ctx,
            &Call::new("rapid.write")
                .with("module", "Service")
                .with("text", &text),
        )
        .unwrap();
        let out = go(&mut app, "io.signals problems=true");
        assert_eq!(out.rows.len(), 2, "{:#?}", out.rows);
        assert!(
            out.rows[0].starts_with("doTorch")
                && out.rows[0].contains("WaitDI works on a DI signal, doTorch is a DO"),
            "{}",
            out.rows[0]
        );
        assert!(
            out.rows[1].starts_with("doTorhc") && out.rows[1].contains("not in EIO.cfg"),
            "{}",
            out.rows[1]
        );
        // The whole list still has every row, with what uses it.
        let all = go(&mut app, "io.signals").rows;
        assert!(all.iter().any(|r| r.starts_with("doBeacon")));
        assert!(all[0].contains("used by Set, WaitDI"), "{}", all[0]);
    }

    #[test]
    fn station_list_refuses_unknown_names_backup_accepts_them() {
        // A station without a list takes every name.
        let mut app = station();
        assert_eq!(
            app.state.io.setup_for_run(None).unknown,
            UnknownSignals::Accept
        );
        go(&mut app, "io.signal.add names=doKnown type=do");
        let setup = app.state.io.setup_for_run(None);
        assert_eq!(setup.unknown, UnknownSignals::Refuse);
        // A station run that names another signal does not run.
        let robot = app.state.robot.as_ref().unwrap();
        let text = "MODULE M\n  PROC main()\n    SetDO doKnown, 1;\n    SetDO doOther, 1;\n  \
                    ENDPROC\nENDMODULE\n";
        let sim = crate::program::simulate_source_with(
            &app.state.station,
            robot,
            text.to_owned(),
            "6.10.01",
            "main",
            &crate::program::RunControls {
                io: setup,
                ..crate::program::RunControls::default()
            },
        )
        .unwrap();
        let err = sim.report.error.unwrap().message;
        assert!(
            err.contains("doOther") && err.contains("not in the signal list"),
            "{err}"
        );
        // A backup's run takes it, with a note.
        let (_dir, mut app) = backup("accept");
        let service = app.state.cell.as_ref().unwrap().modules[2].text.replace(
            "Reset doTorch;",
            "Reset doTorch;\n        SetDO doNotListed, 1;",
        );
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        api::run(
            &mut ctx,
            &Call::new("rapid.write")
                .with("module", "Service")
                .with("text", &service),
        )
        .unwrap();
        go(&mut app, "simulate entry=main");
        let report = &app.last_sim.as_ref().unwrap().report;
        assert!(report.error.is_none(), "{:?}", report.error);
        assert!(
            report
                .log
                .iter()
                .any(|l| l.contains("doNotListed") && l.contains("not in the signal list")),
            "{:#?}",
            report.log
        );
        // The check lists it, with the system procedure that uses it.
        let problems = go(&mut app, "io.signals problems=true").rows;
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].starts_with("doNotListed  (not listed)  used by SetDO")
                && problems[0].contains("not in EIO.cfg"),
            "{}",
            problems[0]
        );
    }

    #[test]
    fn eio_default_is_the_start_value() {
        let eio = imported::IoConfig::parse(
            "EIO:CFG_1.0:6:1::\nEIO_SIGNAL:\n\n      -Name \"diSeen\" -SignalType \"DI\" \
             -Default \"1\"\n\n      -Name \"aoLevel\" -SignalType \"AO\" -Default \"2.5\"\n\n      \
             -Name \"doPlain\" -SignalType \"DO\"\n",
        );
        let defaults: Vec<Option<f64>> = eio.signals.iter().map(|s| s.default).collect();
        assert_eq!(defaults, [Some(1.0), Some(2.5), None]);
        // In a backup: the configured start values, and one a digital
        // signal cannot hold reported and not used.
        let (_dir, mut app) = backup("eio-default");
        let cell = app.state.cell.as_mut().unwrap();
        let io = cell.io.as_mut().unwrap();
        io.signals[1].default = Some(1.0); // diArcOk
        io.signals[2].default = Some(3.0); // doBeacon: not 0 or 1
        let rows = app.state.io.rows(app.state.cell.as_ref());
        let initial: Vec<f64> = rows.iter().map(|r| r.initial).collect();
        assert_eq!(initial, [0.0, 1.0, 0.0]);
        let setup = app.state.io.setup_for_run(app.state.cell.as_ref());
        assert_eq!(setup.validate(), Ok(()));
        let problems = go(&mut app, "io.signals problems=true").rows;
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].starts_with("doBeacon") && problems[0].contains("start value 3"),
            "{}",
            problems[0]
        );
        // The instructions' signal types (the manual's data types).
        for (instruction, kind) in [
            ("SetDO", imported::SignalKind::Do),
            ("PulseDO", imported::SignalKind::Do),
            ("ISignalDO", imported::SignalKind::Do),
            ("ISignalDI", imported::SignalKind::Di),
            ("SetAO", imported::SignalKind::Ao),
            ("setgo", imported::SignalKind::Go),
            ("WaitDO", imported::SignalKind::Do),
        ] {
            assert_eq!(
                imported::SignalKind::expected_by(instruction),
                Some(kind),
                "{instruction}"
            );
        }
    }

    #[test]
    fn eio_initial_override_is_saved_and_used() {
        let (dir, mut app) = backup("override");
        go(&mut app, "io.signal.edit names=doBeacon initial=1");
        assert_eq!(app.state.io.override_of("DOBEACON"), Some(1.0));
        let row = app
            .state
            .io
            .rows(app.state.cell.as_ref())
            .into_iter()
            .find(|r| r.name == "doBeacon")
            .unwrap();
        assert_eq!((row.initial, row.overridden), (1.0, true));
        let setup = app.state.io.setup_for_run(app.state.cell.as_ref());
        let def = setup.signals.iter().find(|s| s.name == "doBeacon").unwrap();
        assert_eq!(def.initial, 1.0);
        // EIO.cfg itself is not touched.
        let eio = app.state.cell.as_ref().unwrap().io.clone().unwrap();
        assert_eq!(eio.signal("doBeacon").unwrap().default, None);
        // Saved with the station and back with its backup.
        let file = dir.join("s.ostation");
        go(&mut app, &format!("save path=\"{}\"", file.display()));
        let mut again = AppAutomation::default();
        go(&mut again, &format!("open path=\"{}\"", file.display()));
        assert_eq!(again.state.io.override_of("doBeacon"), Some(1.0));
        // A run reads it: a program that reads the beacon sees 1.
        let service = again.state.cell.as_ref().unwrap().modules[2].text.replace(
            "Reset doTorch;",
            "Reset doTorch;\n        TPWrite \"beacon \"\\Num:=DOutput(doBeacon);",
        );
        let mut ctx = Ctx {
            app: &mut again,
            settings: None,
        };
        api::run(
            &mut ctx,
            &Call::new("rapid.write")
                .with("module", "Service")
                .with("text", &service),
        )
        .unwrap();
        go(&mut again, "simulate entry=main");
        let log = &again.last_sim.as_ref().unwrap().report.log;
        assert!(log.iter().any(|l| l.contains("beacon 1")), "{log:#?}");
        // The backup's automatic answer is saved too when changed.
        go(&mut again, "io.answer off=true");
        let text = crate::archive::save_text(&again.state).unwrap();
        assert!(text.contains("\"answer\":\"off\""), "{text}");
    }

    #[test]
    fn undo_restores_the_io_model() {
        let mut app = station();
        go(&mut app, "io.signal.add names=diA,diB type=di");
        go(&mut app, "io.at t=1 signal=diA value=1");
        go(&mut app, "io.answer s=0.3");
        let full = app.state.io.clone();
        go(&mut app, "undo");
        assert_eq!(app.state.io.answer_s, None);
        go(&mut app, "undo");
        assert!(app.state.io.rules.is_empty());
        go(&mut app, "undo");
        assert!(app.state.io.is_empty());
        go(&mut app, "redo");
        go(&mut app, "redo");
        go(&mut app, "redo");
        assert_eq!(app.state.io, full);
        // A backup's automatic answer undoes too.
        let (_dir, mut app) = backup("undo");
        go(&mut app, "io.answer s=1.5");
        assert_eq!(app.state.cell.as_ref().unwrap().response_s, Some(1.5));
        go(&mut app, "undo");
        assert_eq!(
            app.state.cell.as_ref().unwrap().response_s,
            Some(imported::DEFAULT_RESPONSE_S)
        );
        // The same value again is no step.
        let n = app.state.journal.undo_len();
        go(&mut app, "io.answer s=0.5");
        assert_eq!(app.state.journal.undo_len(), n);
    }

    #[test]
    fn hook_set_signal_sets_the_initial_value_and_probe_reads_it() {
        let mut app = station();
        go(&mut app, "io.signal.add names=diGripperClosed type=di");
        go(&mut app, "io.signal.add names=aoLevel type=ao");
        app.perform(StationOp::SetSignal {
            name: "diGripperClosed".to_owned(),
            value: SignalValue::Digital(true),
        })
        .unwrap();
        app.perform(StationOp::SetSignal {
            name: "aoLevel".to_owned(),
            value: SignalValue::Analog(2.5),
        })
        .unwrap();
        // No run yet: the probe reads the value the signal starts with.
        assert_eq!(
            app.probe(&Probe::Signal("diGripperClosed".to_owned()))
                .unwrap(),
            ProbeValue::Signal(SignalValue::Digital(true))
        );
        assert_eq!(
            app.probe(&Probe::Signal("aolevel".to_owned())).unwrap(),
            ProbeValue::Signal(SignalValue::Analog(2.5))
        );
        // It is the next run's start value, one undo step each.
        assert_eq!(app.state.io.signals[0].initial, 1.0);
        go(&mut app, "undo");
        assert_eq!(app.state.io.signals[1].initial, 0.0);
    }

    #[test]
    fn hook_set_signal_on_an_unlisted_name_names_io_signal_add() {
        let mut app = station();
        let err = app
            .perform(StationOp::SetSignal {
                name: "diNowhere".to_owned(),
                value: SignalValue::Digital(true),
            })
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("diNowhere") && err.contains("io.signal.add"),
            "{err}"
        );
        // A probe of a name nothing lists nor drove stays an error.
        assert!(app.probe(&Probe::Signal("diNowhere".to_owned())).is_err());
        // One signal only: no list, pattern or @all.
        go(&mut app, "io.signal.add names=diA,diB type=di");
        for name in ["@all", " @ALL", "diA,diB", "di*"] {
            let err = app
                .perform(StationOp::SetSignal {
                    name: name.to_owned(),
                    value: SignalValue::Digital(true),
                })
                .unwrap_err()
                .to_string();
            assert!(err.contains("not one signal name"), "{name}: {err}");
        }
        assert!(app.state.io.signals.iter().all(|s| s.initial == 0.0));
    }

    #[test]
    fn rule_texts_and_ordinals_read_as_words() {
        let r = IoRule {
            id: 1,
            trigger: Trigger::When {
                signal: "doTorch".to_owned(),
                becomes: 1.0,
                after_s: 0.2,
                occurrence: Occurrence::FromNth(2),
            },
            signal: "diArcOk".to_owned(),
            value: 1.0,
        };
        assert_eq!(
            rule_text(&r),
            "when doTorch becomes 1, 0.200 s later set diArcOk to 1 (from the 2nd time)"
        );
        let names: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 101, 111]
            .iter()
            .map(|n| ordinal(*n))
            .collect();
        assert_eq!(
            names,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "23rd",
                "101st", "111th"
            ]
        );
    }
}
