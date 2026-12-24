//! The execution log: every executed statement and every event of a run,
//! with its virtual time in integer microseconds and where it is in the
//! source, and its canonical text.
//!
//! A run writes one [`LogRecord`] per executed instruction (kind
//! [`LogKind::Exec`]; compiler jumps are not statements and are left out)
//! and one per line of the report log ([`RunReport::log`]): the start, the
//! moves, the signal changes, the waits, `TPWrite`, notes, errors and the
//! end. The report log stays what it was: it is the texts of the records
//! that are not `Exec` records, in order.
//!
//! # Canonical text
//!
//! [`ExecLog::canonical_text`] prints one line per record:
//!
//! ```text
//! {seconds}.{micros:06} {seq} {kind} {routine} {where}[ {text}]
//! ```
//!
//! `seq` numbers the records from 1 by position, `kind` is the kind in
//! lower case (`exec`, `move`, ...), `routine` the display name of the
//! routine the record belongs to (or `-`), and `where` is `Module:line:col`
//! through a [`SourceMap`] or `@<byte offset>` without one. The time is
//! printed from the integer microseconds with integer arithmetic. Nothing
//! that differs between two runs of the same program enters a line: no
//! wall clock, thread, frame time, pace, hash-map order, path or address.
//! The same program with the same options therefore gives the same bytes,
//! headless or in a window, however its time was cut into steps.
//!
//! # Volume
//!
//! [`ExecOptions::max_exec_records`] caps the `Exec` records of a run (by
//! count, so the cut is deterministic). When the cap is reached the run
//! goes on, its other records are still kept, and one [`LogKind::Note`]
//! record says from where `Exec` records are missing. That note is the one
//! record that is not in the report log.
//!
//! [`RunReport::log`]: crate::exec::RunReport::log
//! [`ExecOptions::max_exec_records`]: crate::exec::ExecOptions::max_exec_records

use std::fmt::Write as _;
use std::ops::Range;

use program_ir::ir::{ModuleIr, Span};

/// The default cap on `Exec` records in one run
/// ([`ExecOptions::max_exec_records`](crate::exec::ExecOptions::max_exec_records)).
/// A record takes 56 bytes on a 64-bit system (an `Exec` record has no
/// text of its own), so a full log of this many records takes about
/// 56 MB.
pub const DEFAULT_MAX_EXEC_RECORDS: u64 = 1_000_000;

/// What a record stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LogKind {
    /// The program started at its entry routine.
    Start,
    /// One executed instruction (every instruction but a compiler jump).
    Exec,
    /// A motion instruction's move ended (its duration is in the text).
    Move,
    /// A signal was set.
    Io,
    /// A wait ended (a timed wait, or a wait the simulated cell answered).
    Wait,
    /// Text written for the operator (`TPWrite`).
    Print,
    /// A remark about the run: a simplification, a limit, a closest
    /// approach to a singularity.
    Note,
    /// An action of the user that changes the run (a program pointer
    /// move, a speed override change). No run writes one yet.
    Control,
    /// An error: handled by an error handler, or the one that ended the
    /// run.
    Error,
    /// The program's end: its own end instruction, then the closing line.
    End,
    /// An interrupt: a trap routine starts or returns, or an interrupt
    /// waits in the queue because a trap routine runs.
    Interrupt,
}

impl LogKind {
    /// The kind's word in a canonical line.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Exec => "exec",
            Self::Move => "move",
            Self::Io => "io",
            Self::Wait => "wait",
            Self::Print => "print",
            Self::Note => "note",
            Self::Control => "control",
            Self::Error => "error",
            Self::End => "end",
            Self::Interrupt => "interrupt",
        }
    }
}

/// One record of an execution log.
///
/// There is no stored sequence number: records are kept in execution
/// order, and a canonical line numbers a record by its position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogRecord {
    /// Virtual time of the event in microseconds: the start of an executed
    /// instruction, the end of a move or a wait, the instant of anything
    /// else. Seconds are turned into microseconds by rounding to the
    /// nearest one ([`micros_of`]).
    pub t_us: u64,
    /// What the record stands for.
    pub kind: LogKind,
    /// The routine it belongs to, as an index into
    /// [`ModuleIr::routines`]: the routine of the instruction (of the move,
    /// for a move's records).
    pub routine: Option<u32>,
    /// The source range it belongs to, in the program's image.
    pub span: Span,
    /// The line of the report log; empty for an `Exec` record.
    pub text: Box<str>,
}

/// The execution log of a run: its records in execution order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecLog {
    records: Vec<LogRecord>,
    /// How many `Exec` records the log keeps.
    exec_cap: u64,
    /// How many `Exec` records it has kept.
    exec_kept: u64,
    /// How many it has left out past the cap.
    exec_dropped: u64,
}

impl Default for ExecLog {
    /// An empty log with the default cap ([`DEFAULT_MAX_EXEC_RECORDS`]).
    fn default() -> Self {
        Self::new(DEFAULT_MAX_EXEC_RECORDS)
    }
}

/// Microseconds for a virtual time in seconds, rounded to the nearest one.
/// A negative time or one that is not a number gives 0, a time past what
/// the count holds gives `u64::MAX`.
#[must_use]
pub fn micros_of(seconds: f64) -> u64 {
    if seconds.is_nan() || seconds <= 0.0 {
        return 0;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positive; the cast saturates at u64::MAX"
    )]
    let us = (seconds * 1e6).round() as u64;
    us
}

impl ExecLog {
    /// An empty log that keeps at most `exec_cap` `Exec` records.
    #[must_use]
    pub fn new(exec_cap: u64) -> Self {
        Self {
            records: Vec::new(),
            exec_cap,
            exec_kept: 0,
            exec_dropped: 0,
        }
    }

    /// The records, in execution order.
    #[must_use]
    pub fn records(&self) -> &[LogRecord] {
        &self.records
    }

    /// How many records there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// How many `Exec` records were left out because the cap was reached.
    #[must_use]
    pub fn exec_dropped(&self) -> u64 {
        self.exec_dropped
    }

    /// Append an event record.
    pub(crate) fn push(&mut self, record: LogRecord) {
        self.records.push(record);
    }

    /// Append the `Exec` record of one executed instruction, or count it
    /// as left out past the cap. The first one left out writes the note
    /// that says so, at the same time and place.
    pub(crate) fn push_exec(&mut self, t_us: u64, routine: Option<u32>, span: Span) {
        if self.exec_kept < self.exec_cap {
            self.exec_kept += 1;
            self.records.push(LogRecord {
                t_us,
                kind: LogKind::Exec,
                routine,
                span,
                text: Box::default(),
            });
            return;
        }
        self.exec_dropped += 1;
        if self.exec_dropped == 1 {
            self.records.push(LogRecord {
                t_us,
                kind: LogKind::Note,
                routine,
                span,
                text: format!(
                    "note: the execution log keeps {} executed statements; from here on \
                     it records only the other events",
                    self.exec_cap
                )
                .into_boxed_str(),
            });
        }
    }

    /// The canonical lines of the log (see the module comment), one per
    /// record. `module` names the routines; `map`, when given, turns byte
    /// offsets into `Module:line:col`.
    #[must_use]
    pub fn canonical_lines(&self, module: &ModuleIr, map: Option<&SourceMap>) -> Vec<String> {
        self.records
            .iter()
            .enumerate()
            .map(|(i, r)| canonical_line(i + 1, r, module, map))
            .collect()
    }

    /// The canonical lines joined with `\n`, each line ended by one (empty
    /// for an empty log).
    #[must_use]
    pub fn canonical_text(&self, module: &ModuleIr, map: Option<&SourceMap>) -> String {
        let mut out = String::new();
        for (i, r) in self.records.iter().enumerate() {
            out.push_str(&canonical_line(i + 1, r, module, map));
            out.push('\n');
        }
        out
    }
}

/// One canonical line.
fn canonical_line(seq: usize, r: &LogRecord, module: &ModuleIr, map: Option<&SourceMap>) -> String {
    let mut line = String::with_capacity(48 + r.text.len());
    let _ = write!(
        line,
        "{}.{:06} {seq} {} ",
        r.t_us / 1_000_000,
        r.t_us % 1_000_000,
        r.kind.as_str()
    );
    match r
        .routine
        .and_then(|i| module.routines.get(usize::try_from(i).ok()?))
    {
        Some(routine) => line.push_str(&routine.name.display),
        None => line.push('-'),
    }
    line.push(' ');
    match map.and_then(|m| {
        let (module, l, c) = m.locate(r.span.start)?;
        Some((m.modules.get(module)?, l, c))
    }) {
        Some((module, l, c)) => {
            let _ = write!(line, "{}:{l}:{c}", module.name);
        }
        None => {
            let _ = write!(line, "@{}", r.span.start);
        }
    }
    if !r.text.is_empty() {
        line.push(' ');
        push_one_line(&mut line, &r.text);
    }
    line
}

/// Append `text` with its control characters written as `\xNN` and a
/// backslash as `\\`, so that a record is always one line (a `TPWrite` text
/// may hold a line break) and two different texts never give the same
/// line (the escaping can be undone).
fn push_one_line(out: &mut String, text: &str) {
    for c in text.chars() {
        if c == '\\' {
            out.push_str("\\\\");
        } else if c.is_control() && u32::from(c) < 0x100 {
            let _ = write!(out, "\\x{:02X}", u32::from(c));
        } else {
            out.push(c);
        }
    }
}

/// Turns byte offsets of a program image into module, line and column,
/// and back.
///
/// A program image is the text the program's spans point into: one
/// module's text, or several modules merged into one task image. Each
/// segment says where a stretch of one module's text lies in the image.
/// Lines and columns count from 1; a column counts bytes from the start of
/// its line.
// ASSUMPTION: A-M4-c3-1 - columns count bytes, not characters (OpenStation's
// choice; RAPID text is ASCII as a rule). RWS positions use line and column
// too (docs/plan/m4-services.md fact 5, S8); whether a controller counts
// characters is settled with M6's fixtures.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceMap {
    /// The modules, by the index the segments use.
    pub modules: Vec<MapModule>,
    /// Where each stretch of module text lies in the image.
    pub segments: Vec<MapSegment>,
}

/// One module of a [`SourceMap`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MapModule {
    /// The module's name, as it is printed in `Module:line:col`.
    pub name: String,
    /// The byte offset in the module's own text where each line starts
    /// (the first is 0): [`line_starts`].
    pub line_starts: Vec<usize>,
}

/// One stretch of a module's text in the program image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapSegment {
    /// The module, as an index into [`SourceMap::modules`].
    pub module: usize,
    /// Where the stretch lies in the image.
    pub merged: Range<usize>,
    /// Where it starts in the module's own text.
    pub local_start: usize,
}

/// The byte offset where each line of `text` starts: 0, then the offset
/// after each line feed. (A carriage return before the line feed belongs
/// to the line it ends.)
#[must_use]
pub fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}

impl SourceMap {
    /// The map of an image that is one module's text.
    #[must_use]
    pub fn single(name: &str, text: &str) -> Self {
        Self {
            modules: vec![MapModule {
                name: name.to_owned(),
                line_starts: line_starts(text),
            }],
            segments: vec![MapSegment {
                module: 0,
                merged: 0..text.len(),
                local_start: 0,
            }],
        }
    }

    /// The module (an index into [`modules`](Self::modules)), line and
    /// column (from 1) of byte `offset` of the image. The end of a
    /// segment counts as in it when no segment starts there. `None` for an
    /// offset outside every segment; a segment whose range is reversed
    /// holds no offset.
    #[must_use]
    pub fn locate(&self, offset: usize) -> Option<(usize, u32, u32)> {
        let segment = self
            .segments
            .iter()
            .find(|s| s.merged.contains(&offset))
            .or_else(|| {
                self.segments
                    .iter()
                    .find(|s| s.merged.start <= s.merged.end && s.merged.end == offset)
            })?;
        let module = self.modules.get(segment.module)?;
        let local = segment
            .local_start
            .checked_add(offset.checked_sub(segment.merged.start)?)?;
        let line = module
            .line_starts
            .partition_point(|&start| start <= local)
            .max(1);
        let line_start = module.line_starts.get(line - 1).copied().unwrap_or(0);
        let column = local.checked_sub(line_start)? + 1;
        Some((
            segment.module,
            u32::try_from(line).ok()?,
            u32::try_from(column).ok()?,
        ))
    }

    /// The byte offset in the image of `line` and `column` (from 1) of the
    /// module named `module` (compared without regard to ASCII case, as
    /// RAPID names are). `None` when there is no such module, the position
    /// is not on that line, or that part of the module is not in the
    /// image.
    #[must_use]
    pub fn offset_of(&self, module: &str, line: u32, column: u32) -> Option<usize> {
        let index = self
            .modules
            .iter()
            .position(|m| m.name.eq_ignore_ascii_case(module))?;
        let starts = &self.modules[index].line_starts;
        let line = usize::try_from(line).ok()?.checked_sub(1)?;
        let column = usize::try_from(column).ok()?.checked_sub(1)?;
        let line_start = *starts.get(line)?;
        let local = line_start.checked_add(column)?;
        if let Some(&next) = starts.get(line + 1)
            && local >= next
        {
            return None;
        }
        let segment = self.segments.iter().find(|s| {
            s.module == index
                && local >= s.local_start
                && local - s.local_start < s.merged.end.saturating_sub(s.merged.start)
        })?;
        segment
            .merged
            .start
            .checked_add(local - segment.local_start)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn microseconds_round_to_the_nearest() {
        assert_eq!(micros_of(0.0), 0);
        assert_eq!(micros_of(1.5), 1_500_000);
        assert_eq!(micros_of(0.000_000_4), 0);
        assert_eq!(micros_of(0.000_000_6), 1);
        assert_eq!(micros_of(2.123_456_5), 2_123_457);
        assert_eq!(micros_of(-1.0), 0);
        assert_eq!(micros_of(f64::NAN), 0);
        assert_eq!(micros_of(f64::INFINITY), u64::MAX);
        assert_eq!(micros_of(1e300), u64::MAX);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn a_record_takes_56_bytes() {
        // The figure the cap's documentation gives.
        assert_eq!(std::mem::size_of::<LogRecord>(), 56);
    }

    #[test]
    fn line_starts_follow_line_feeds() {
        assert_eq!(line_starts(""), [0]);
        assert_eq!(line_starts("ab"), [0]);
        assert_eq!(line_starts("ab\ncd\r\n\nx"), [0, 3, 7, 8]);
    }

    #[test]
    fn control_characters_stay_on_one_line() {
        let mut out = String::new();
        push_one_line(&mut out, "a\nb\tc\u{7f}d é \\V");
        assert_eq!(out, "a\\x0Ab\\x09c\\x7Fd é \\\\V");
    }

    #[test]
    fn a_backslash_cannot_pass_for_an_escape() {
        // A line feed and the four characters `\x0A` give different lines.
        let mut feed = String::new();
        push_one_line(&mut feed, "a\nb");
        let mut written = String::new();
        push_one_line(&mut written, "a\\x0Ab");
        assert_eq!(feed, "a\\x0Ab");
        assert_eq!(written, "a\\\\x0Ab");
        assert_ne!(feed, written);
    }

    #[test]
    fn a_reversed_segment_locates_nothing() {
        let map = SourceMap {
            modules: vec![MapModule {
                name: "M".to_owned(),
                line_starts: vec![0],
            }],
            segments: vec![MapSegment {
                module: 0,
                // A builder's mistake: the range is reversed.
                merged: Range { start: 10, end: 5 },
                local_start: 0,
            }],
        };
        for offset in [0, 5, 7, 10] {
            assert_eq!(map.locate(offset), None, "offset {offset}");
        }
        assert_eq!(map.offset_of("M", 1, 1), None);
        // A start past what the count holds does not overflow either.
        let far = SourceMap {
            modules: map.modules.clone(),
            segments: vec![MapSegment {
                module: 0,
                merged: 0..4,
                local_start: usize::MAX,
            }],
        };
        assert_eq!(far.locate(2), None);
    }
}
