//! Simulated I/O: the signal list a run starts from, scripted inputs, and
//! the events of a run on the virtual clock.
//!
//! This module is neutral (decision of record D3): it knows signals,
//! values, rules and times, and no RAPID name. The RAPID instructions that
//! read and write signals (`SetDO`, `PulseDO`, `DInput`, ...) are spelled
//! in `rapid_sys.rs`; what an instruction does to the clock is in
//! `machine.rs`.
//!
//! A run is configured with an [`IoSetup`] ([`crate::exec::ExecOptions::io`]):
//! the signals with their kinds and start values, the scripted inputs
//! ([`IoRule`]: "at 2 s set diReady to 1", "0.2 s after doTorch becomes 1
//! set diArcOk to 1", with an occurrence filter), what a name outside the
//! list means ([`UnknownSignals`]) and the automatic answer of A30
//! ([`IoSetup::auto_answer_s`]). During the run every change that does not
//! come from an instruction (a scripted input, a delayed output, the end of
//! a pulse, an automatic answer), and every interrupt timer that runs out,
//! is an event in one queue ordered by time
//! and then by the order it was scheduled in, so the same setup gives the
//! same run every time.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use program_ir::ir::{
    ArgIr, Body, Callee, ExprIr, InstrKind, ModuleIr, Place, Projection, SlotRef,
};

/// The kind of a signal: digital, analog or group, input or output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignalKind {
    /// Digital input.
    Di,
    /// Digital output.
    Do,
    /// Analog input.
    Ai,
    /// Analog output.
    Ao,
    /// Group input (several digital signals read as one integer).
    Gi,
    /// Group output.
    Go,
}

impl SignalKind {
    /// Every kind, in declaration order.
    pub const ALL: [SignalKind; 6] = [
        SignalKind::Di,
        SignalKind::Do,
        SignalKind::Ai,
        SignalKind::Ao,
        SignalKind::Gi,
        SignalKind::Go,
    ];

    /// An input: the cell sets it, a program only reads it.
    #[must_use]
    pub fn is_input(self) -> bool {
        matches!(self, Self::Di | Self::Ai | Self::Gi)
    }

    /// A digital signal (0 or 1).
    #[must_use]
    pub fn is_digital(self) -> bool {
        matches!(self, Self::Di | Self::Do)
    }

    /// An analog signal (any number within its limits).
    #[must_use]
    pub fn is_analog(self) -> bool {
        matches!(self, Self::Ai | Self::Ao)
    }

    /// A group signal (a whole number of `bits` bits).
    #[must_use]
    pub fn is_group(self) -> bool {
        matches!(self, Self::Gi | Self::Go)
    }

    /// What the kind is called in messages: "digital input", ...
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Di => "digital input",
            Self::Do => "digital output",
            Self::Ai => "analog input",
            Self::Ao => "analog output",
            Self::Gi => "group input",
            Self::Go => "group output",
        }
    }
}

/// The width of a group signal when the list does not give one: 23 bits
/// (3HAC050948-001 rev AD p. 344, Number Of Bits: "The default value is
/// 23"; 3HAC050917-001 rev AC p. 713: a group of at most 23 signals when
/// its value is a `num`).
pub const DEFAULT_GROUP_BITS: u8 = 23;

/// One signal of the list a run starts from.
#[derive(Clone, Debug, PartialEq)]
pub struct SignalDef {
    /// The name as configured; names are compared without case.
    pub name: String,
    /// Digital, analog or group; input or output.
    pub kind: SignalKind,
    /// The value the signal has when the run starts. A controller
    /// initializes a signal with its Default Value, "The default value is
    /// 0" (3HAC050948-001 rev AD p. 330).
    pub initial: f64,
    /// The lowest value of an analog signal (its logical limit), when it
    /// has one.
    pub min: Option<f64>,
    /// The highest value of an analog signal, when it has one.
    pub max: Option<f64>,
    /// The width of a group signal, 1 to 32 bits; `None` is
    /// [`DEFAULT_GROUP_BITS`].
    pub bits: Option<u8>,
}

impl SignalDef {
    /// A signal of `kind` that starts at 0, without limits.
    #[must_use]
    pub fn new(name: impl Into<String>, kind: SignalKind) -> Self {
        Self {
            name: name.into(),
            kind,
            initial: 0.0,
            min: None,
            max: None,
            bits: None,
        }
    }
}

/// What a signal name outside the run's signal list means.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnknownSignals {
    /// The name is a digital signal starting at 0. When the run has a
    /// signal list, the log says so once per name (a backup whose EIO.cfg
    /// was read only in part keeps running; A-M4-U20). Without a list
    /// every name is taken this way silently.
    #[default]
    Accept,
    /// The name ends the run with an error: the run's list is the whole
    /// set of signals (a station with its own list), as a controller
    /// refuses to link a name it does not know.
    Refuse,
}

/// Which occurrences of a watched change a [`Trigger::When`] rule answers,
/// counted from 1 in each run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occurrence {
    /// Every time.
    Every,
    /// Only the n-th time.
    Nth(u32),
    /// The n-th time and every time after it.
    FromNth(u32),
}

impl Occurrence {
    /// Whether the `count`-th occurrence (1 for the first) is answered.
    #[must_use]
    pub fn answers(self, count: u32) -> bool {
        match self {
            Self::Every => true,
            Self::Nth(n) => count == n,
            Self::FromNth(n) => count >= n,
        }
    }
}

/// When a scripted input happens.
#[derive(Clone, Debug, PartialEq)]
pub enum Trigger {
    /// At this virtual time (s) after the start of the run.
    At {
        /// The time, in seconds.
        t: f64,
    },
    /// When `signal` changes to `becomes`, `after_s` seconds later, for the
    /// occurrences `occurrence` names.
    When {
        /// The watched signal.
        signal: String,
        /// The value it changes to.
        becomes: f64,
        /// How long after the change the input is set (s).
        after_s: f64,
        /// Which changes are answered.
        occurrence: Occurrence,
    },
}

/// A scripted input: when `trigger` happens, `signal` (an input) is set to
/// `value`.
#[derive(Clone, Debug, PartialEq)]
pub struct IoRule {
    /// The rule's number, unique in a setup; the trace and the log name it.
    pub id: u32,
    /// When the input is set.
    pub trigger: Trigger,
    /// The input that is set.
    pub signal: String,
    /// The value it is set to.
    pub value: f64,
}

/// The simulated I/O of a run: what the cell around the robot is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IoSetup {
    /// The signals and their start values. Empty: every name a program
    /// uses is a signal starting at 0.
    pub signals: Vec<SignalDef>,
    /// The scripted inputs.
    pub rules: Vec<IoRule>,
    /// What a name outside `signals` means.
    pub unknown: UnknownSignals,
    /// The automatic answer: when `Some(seconds)`, a wait on a signal that
    /// no rule sets is answered after this time, the signal taking the
    /// awaited value (recorded as a simulated input). `None`: such a wait
    /// waits for an event or ends the run as "would wait forever".
    // ASSUMPTION: A30 - a simulation convention, not controller behavior:
    // the real cell's devices answer in their own time (docs/decisions.md).
    pub auto_answer_s: Option<f64>,
}

impl IoSetup {
    /// Check the setup before a run: every number finite, times not
    /// negative, limits in order, group widths of 1 to 32 bits, start
    /// values the signals can hold, names listed once (without case),
    /// occurrence counts from 1, rule numbers unique, and rules that set
    /// inputs only (outputs are the program's), on listed signals when
    /// names outside the list are refused. The error says what to change.
    ///
    /// # Errors
    /// The first problem found, as a sentence.
    pub fn validate(&self) -> Result<(), String> {
        let mut by_name: HashMap<String, &SignalDef> = HashMap::new();
        for s in &self.signals {
            if s.name.trim().is_empty() {
                return Err("a signal in the list has no name".to_owned());
            }
            if by_name.insert(s.name.to_lowercase(), s).is_some() {
                return Err(format!(
                    "signal '{}' is listed twice (names are compared without case)",
                    s.name
                ));
            }
            check_def(s)?;
        }
        let mut ids = std::collections::BTreeSet::new();
        for r in &self.rules {
            if !ids.insert(r.id) {
                return Err(format!(
                    "two scripted inputs have the number {}: each needs its own",
                    r.id
                ));
            }
            if r.signal.trim().is_empty() {
                return Err(format!("scripted input {} names no signal to set", r.id));
            }
            if !r.value.is_finite() {
                return Err(format!(
                    "scripted input {} sets {} to a value that is not a number",
                    r.id, r.signal
                ));
            }
            match &r.trigger {
                Trigger::At { t } => {
                    if !(t.is_finite() && *t >= 0.0) {
                        return Err(format!(
                            "scripted input {}: its time must be 0 s or more",
                            r.id
                        ));
                    }
                }
                Trigger::When {
                    signal,
                    becomes,
                    after_s,
                    occurrence,
                } => {
                    if signal.trim().is_empty() {
                        return Err(format!("scripted input {} watches no signal", r.id));
                    }
                    if !becomes.is_finite() {
                        return Err(format!(
                            "scripted input {} watches {} for a value that is not a number",
                            r.id, signal
                        ));
                    }
                    if !(after_s.is_finite() && *after_s >= 0.0) {
                        return Err(format!(
                            "scripted input {}: its delay must be 0 s or more",
                            r.id
                        ));
                    }
                    if matches!(occurrence, Occurrence::Nth(0) | Occurrence::FromNth(0)) {
                        return Err(format!(
                            "scripted input {}: occurrences are counted from 1",
                            r.id
                        ));
                    }
                    if !by_name.contains_key(&signal.to_lowercase())
                        && self.unknown == UnknownSignals::Refuse
                    {
                        return Err(format!(
                            "scripted input {} watches {}, which is not in the signal list",
                            r.id, signal
                        ));
                    }
                }
            }
            match by_name.get(&r.signal.to_lowercase()) {
                Some(def) if !def.kind.is_input() => {
                    return Err(format!(
                        "scripted input {} sets {}, a {}: scripted inputs set inputs only \
                         (outputs are the program's)",
                        r.id,
                        def.name,
                        def.kind.describe()
                    ));
                }
                Some(def) => {
                    check_value(def, r.value).map_err(|why| {
                        format!(
                            "scripted input {} sets {} to {}: {why}",
                            r.id, def.name, r.value
                        )
                    })?;
                }
                None if self.unknown == UnknownSignals::Refuse => {
                    return Err(format!(
                        "scripted input {} sets {}, which is not in the signal list",
                        r.id, r.signal
                    ));
                }
                None => {}
            }
        }
        if let Some(s) = self.auto_answer_s
            && !(s.is_finite() && s >= 0.0)
        {
            return Err("the automatic answer time must be 0 s or more".to_owned());
        }
        Ok(())
    }
}

/// The limits of one listed signal and its start value.
fn check_def(s: &SignalDef) -> Result<(), String> {
    for (what, v) in [("lowest value", s.min), ("highest value", s.max)] {
        if let Some(v) = v {
            if !v.is_finite() {
                return Err(format!("signal '{}': its {what} is not a number", s.name));
            }
            if !s.kind.is_analog() {
                return Err(format!(
                    "signal '{}': only analog signals have a {what} (it is a {})",
                    s.name,
                    s.kind.describe()
                ));
            }
        }
    }
    if let (Some(min), Some(max)) = (s.min, s.max)
        && min > max
    {
        return Err(format!(
            "signal '{}': its lowest value {min} is above its highest value {max}",
            s.name
        ));
    }
    if let Some(bits) = s.bits {
        if !s.kind.is_group() {
            return Err(format!(
                "signal '{}': only group signals have a number of bits (it is a {})",
                s.name,
                s.kind.describe()
            ));
        }
        if !(1..=32).contains(&bits) {
            return Err(format!(
                "signal '{}': a group has 1 to 32 bits, not {bits}",
                s.name
            ));
        }
    }
    if !s.initial.is_finite() {
        return Err(format!(
            "signal '{}': its initial value is not a number",
            s.name
        ));
    }
    check_value(s, s.initial)
        .map_err(|why| format!("signal '{}': initial value {}: {why}", s.name, s.initial))
}

/// Whether a listed signal can hold `v`: 0 or 1 for a digital signal, a
/// value within the limits for an analog one, a whole number from 0 to
/// 2^bits - 1 for a group (3HAC050948-001 rev AD p. 330, the allowed
/// Default Values).
fn check_value(s: &SignalDef, v: f64) -> Result<(), String> {
    if s.kind.is_digital() && v != 0.0 && v != 1.0 {
        return Err("a digital signal is 0 or 1".to_owned());
    }
    if s.kind.is_analog() {
        if let Some(min) = s.min
            && v < min
        {
            return Err(format!("below the lowest value {min}"));
        }
        if let Some(max) = s.max
            && v > max
        {
            return Err(format!("above the highest value {max}"));
        }
    }
    if s.kind.is_group() && !group_holds(s.bits, v) {
        return Err(format!(
            "a group of {} bits holds a whole number from 0 to {}",
            s.bits.unwrap_or(DEFAULT_GROUP_BITS),
            group_max(s.bits)
        ));
    }
    Ok(())
}

/// The largest value a group of `bits` bits holds (`None`:
/// [`DEFAULT_GROUP_BITS`]).
pub(crate) fn group_max(bits: Option<u8>) -> f64 {
    let bits = u32::from(bits.unwrap_or(DEFAULT_GROUP_BITS).clamp(1, 32));
    #[allow(
        clippy::cast_precision_loss,
        reason = "at most 2^32 - 1, exact in an f64"
    )]
    let max = ((1_u64 << bits) - 1) as f64;
    max
}

/// Whether a group of `bits` bits holds `v`.
pub(crate) fn group_holds(bits: Option<u8>, v: f64) -> bool {
    v.fract() == 0.0 && v >= 0.0 && v <= group_max(bits)
}

/// Where a change in the I/O trace came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IoSource {
    /// An instruction of the program set it.
    Program,
    /// An output an instruction set with a delay, when the delay ran out.
    Delayed,
    /// The end of a pulse an instruction started (or its start).
    Pulse,
    /// The scripted input with this number.
    Rule(u32),
    /// The automatic answer to a wait (A30).
    Answer,
    /// Somebody set it by hand while the program was loaded (a controller's
    /// "set signal" service).
    Forced,
}

impl IoSource {
    /// Whether the simulated cell, not the program, set the value: a
    /// scripted input, an automatic answer or a value set by hand.
    #[must_use]
    pub fn is_simulated(self) -> bool {
        matches!(self, Self::Rule(_) | Self::Answer | Self::Forced)
    }
}

// ---- The state of a run --------------------------------------------------

/// A signal of a run, by its place in [`IoState::sigs`].
pub(crate) type SigId = usize;

/// The options of a wait (on a signal, or on a condition), read when the
/// wait begins. Neutral: what the options do, not how a language spells
/// them (the RAPID option names are read in `rapid_sys.rs`).
#[derive(Clone, Debug, Default)]
pub(crate) struct WaitOpts {
    /// The longest the wait may take (s); `None`: no limit.
    pub(crate) max_time: Option<f64>,
    /// A boolean variable that says whether the wait ran out of time;
    /// when one is given, running out of time is not an error.
    pub(crate) time_flag: Option<Place>,
    /// A variable that receives the error number when the wait ends
    /// without its condition (set to 0 when the wait begins); when one is
    /// given, the error goes there instead of to the error handler.
    pub(crate) error_number: Option<Place>,
    /// A digital output set to 0 when the wait begins and to 1 when it
    /// runs out of time; with its name as the program wrote it.
    pub(crate) timeout_signal: Option<(SigId, String)>,
    /// A group output set to 0 when the wait begins and to the value when
    /// it runs out of time; with its name as the program wrote it.
    pub(crate) timeout_group: Option<(SigId, String, f64)>,
    /// How often a condition is evaluated again (s), for a wait on a
    /// condition; `None`: the default period.
    pub(crate) poll_rate: Option<f64>,
}

/// One signal during a run.
#[derive(Clone, Debug)]
pub(crate) struct Sig {
    /// The name as configured, or as first written in the program.
    pub(crate) name: String,
    /// The kind, for a listed signal; `None` for a name taken in.
    pub(crate) kind: Option<SignalKind>,
    /// Analog limits of a listed signal.
    pub(crate) min: Option<f64>,
    pub(crate) max: Option<f64>,
    /// Group width of a listed signal.
    pub(crate) bits: Option<u8>,
    /// The value now.
    pub(crate) value: f64,
    /// In the run's signal list.
    pub(crate) listed: bool,
    /// Some rule sets it: the automatic answer leaves it to the rule.
    pub(crate) rule_target: bool,
    /// The token of the delayed output change that is still to come (0:
    /// none). A later change with a delay replaces it.
    pub(crate) pending_delay: u64,
    /// The token of the pulse end that is still to come (0: none).
    pub(crate) pending_pulse: u64,
    /// The token of the automatic answer still to come for the wait on
    /// this signal (0: none). The end of the wait clears it, so an answer
    /// whose wait something else ended never happens.
    pub(crate) pending_answer: u64,
    /// Where its last change came from.
    pub(crate) last_source: Option<IoSource>,
}

/// What an event of the queue does.
#[derive(Clone, Debug)]
pub(crate) enum EventKind {
    /// A scripted input.
    Input { sig: SigId, value: f64, rule: u32 },
    /// The automatic answer to a wait; `name` as the wait wrote it. It
    /// happens only while `token` is the signal's `pending_answer` (the
    /// wait it answers has not ended another way).
    Answer {
        sig: SigId,
        value: f64,
        token: u64,
        name: String,
    },
    /// An output change an instruction delayed; it happens only while
    /// `token` is the signal's `pending_delay`.
    DelayedSet {
        sig: SigId,
        value: f64,
        token: u64,
        name: String,
    },
    /// The end of a pulse; it happens only while `token` is the signal's
    /// `pending_pulse`.
    PulseEnd {
        sig: SigId,
        value: f64,
        token: u64,
        name: String,
    },
    /// The timer of interrupt `id` runs out; it counts only while `token`
    /// is the timer the interrupt is ordered with (`interrupts.rs`).
    Timer { id: u32, token: u64 },
}

/// One event of the queue: at virtual time `t`, the `seq`-th scheduled.
#[derive(Clone, Debug)]
pub(crate) struct Event {
    pub(crate) t: f64,
    seq: u64,
    pub(crate) kind: EventKind,
}

impl PartialEq for Event {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Event {}

impl PartialOrd for Event {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Event {
    fn cmp(&self, other: &Self) -> Ordering {
        self.t
            .total_cmp(&other.t)
            .then_with(|| self.seq.cmp(&other.seq))
    }
}

/// A [`Trigger::When`] rule, resolved for a run.
#[derive(Clone, Debug)]
struct WhenRule {
    id: u32,
    watch: SigId,
    becomes: f64,
    after_s: f64,
    occurrence: Occurrence,
    target: SigId,
    value: f64,
    /// How often the watched change has happened so far.
    count: u32,
}

/// The most events at one instant before the run stops as a loop of
/// scripted inputs.
pub(crate) const MAX_EVENTS_AT_ONE_INSTANT: u32 = 10_000;

/// One change the run made ahead of its observer, with what is needed to
/// take it back ([`IoState::rollback_to`]).
#[derive(Clone, Debug)]
enum Ahead {
    /// Signal `id` as it was before a change.
    Signal {
        id: SigId,
        value: f64,
        last_source: Option<IoSource>,
        pending_delay: u64,
        pending_pulse: u64,
        pending_answer: u64,
    },
    /// The rule at this place of the `When` rules counted one occurrence.
    Counted { rule: usize },
    /// The event with this sequence number joined the queue.
    Scheduled { seq: u64 },
    /// This event left the queue to be applied.
    Applied(Event),
}

/// What moving the program pointer does to the simulated I/O
/// ([`IoState::rollback_to`]).
#[derive(Debug, Default, PartialEq)]
pub(crate) struct IoRollback {
    /// How many changes made later than the cut were taken back.
    pub(crate) undone: usize,
    /// The pulses that were running at the cut: signal, the value each
    /// ends with, and its name as the program wrote it. The caller sets
    /// and logs them.
    pub(crate) pulses: Vec<(SigId, f64, String)>,
}

/// The simulated I/O while a program runs: the signals, the rules and the
/// queue of events.
#[derive(Debug, Default)]
pub(crate) struct IoState {
    /// Lower-case name to signal.
    index: HashMap<String, SigId>,
    pub(crate) sigs: Vec<Sig>,
    /// The setup has a signal list.
    pub(crate) listed: bool,
    /// Names outside the list end the run.
    pub(crate) refuse: bool,
    when: Vec<WhenRule>,
    /// [`IoSetup::auto_answer_s`].
    pub(crate) answer_s: Option<f64>,
    heap: BinaryHeap<Reverse<Event>>,
    seq: u64,
    next_token: u64,
    /// The instant of the last event applied, and how many were applied
    /// at it.
    instant: Option<(f64, u32)>,
    /// The interpreter's clock (s), kept in step with it by the time step
    /// (`machine.rs`): the time of every change made here.
    pub(crate) now: f64,
    /// How far the run's observer has been sent (s); `None` when nobody
    /// observes the run. What changes later than this is kept in `ahead`.
    pub(crate) observed_to: Option<f64>,
    /// The changes made later than `observed_to`, in order, each with its
    /// time. A run can only be ahead of its observer inside a function
    /// called in an expression, which runs to its return in one step, so
    /// this list is empty nearly always; a run nobody observes keeps
    /// none.
    ahead: Vec<(f64, Ahead)>,
}

impl IoState {
    /// The I/O of a run of `setup` (validated) for a program that names
    /// the signals `program` (lower-case identity to the name as first
    /// written, from [`signal_names`]). Scripted inputs with a time are
    /// queued here.
    pub(crate) fn new(setup: &IoSetup, program: &BTreeMap<String, String>) -> Self {
        let mut io = Self {
            listed: !setup.signals.is_empty(),
            refuse: setup.unknown == UnknownSignals::Refuse,
            answer_s: setup.auto_answer_s,
            ..Self::default()
        };
        for def in &setup.signals {
            let id = io.take_in(&def.name);
            if let Some(sig) = io.sigs.get_mut(id) {
                sig.name.clone_from(&def.name);
                sig.kind = Some(def.kind);
                sig.min = def.min;
                sig.max = def.max;
                sig.bits = def.bits;
                sig.value = def.initial;
                sig.listed = true;
            }
        }
        for rule in &setup.rules {
            let target = io.take_in(&rule.signal);
            if let Some(sig) = io.sigs.get_mut(target) {
                sig.rule_target = true;
            }
            match &rule.trigger {
                Trigger::At { t } => io.schedule(
                    *t,
                    EventKind::Input {
                        sig: target,
                        value: rule.value,
                        rule: rule.id,
                    },
                ),
                Trigger::When {
                    signal,
                    becomes,
                    after_s,
                    occurrence,
                } => {
                    let watch = io.take_in(signal);
                    io.when.push(WhenRule {
                        id: rule.id,
                        watch,
                        becomes: *becomes,
                        after_s: *after_s,
                        occurrence: *occurrence,
                        target,
                        value: rule.value,
                        count: 0,
                    });
                }
            }
        }
        for name in program.values() {
            io.take_in(name);
        }
        io
    }

    /// The signal `name` names, taken in (unlisted, at 0) when it is new.
    fn take_in(&mut self, name: &str) -> SigId {
        let key = name.to_lowercase();
        if let Some(id) = self.index.get(&key) {
            return *id;
        }
        let id = self.sigs.len();
        self.sigs.push(Sig {
            name: name.to_owned(),
            kind: None,
            min: None,
            max: None,
            bits: None,
            value: 0.0,
            listed: false,
            rule_target: false,
            pending_delay: 0,
            pending_pulse: 0,
            pending_answer: 0,
            last_source: None,
        });
        self.index.insert(key, id);
        id
    }

    /// The signal with this lower-case identity, when the run knows it.
    pub(crate) fn lookup(&self, identity: &str) -> Option<SigId> {
        self.index.get(identity).copied()
    }

    /// The signal `name` names, taken in when it is new (a name a program
    /// uses where the walk of [`signal_names`] does not look).
    pub(crate) fn resolve(&mut self, name: &str) -> SigId {
        self.take_in(name)
    }

    /// A signal by id.
    pub(crate) fn sig(&self, id: SigId) -> Option<&Sig> {
        self.sigs.get(id)
    }

    /// A signal by id, to change. (Ahead of the observer, the signal is
    /// remembered as it was first.)
    pub(crate) fn sig_mut(&mut self, id: SigId) -> Option<&mut Sig> {
        if self.is_ahead() {
            self.remember_signal(id);
        }
        self.sigs.get_mut(id)
    }

    /// Whether the run is ahead of its observer now: what changes is kept
    /// so that it can be taken back ([`rollback_to`](Self::rollback_to)).
    #[inline]
    fn is_ahead(&self) -> bool {
        self.observed_to.is_some_and(|seen| self.now > seen)
    }

    /// Keep signal `id` as it is, before a change ahead of the observer.
    fn remember_signal(&mut self, id: SigId) {
        if let Some(sig) = self.sigs.get(id) {
            let before = Ahead::Signal {
                id,
                value: sig.value,
                last_source: sig.last_source,
                pending_delay: sig.pending_delay,
                pending_pulse: sig.pending_pulse,
                pending_answer: sig.pending_answer,
            };
            self.ahead.push((self.now, before));
        }
    }

    /// The value of a signal now (0 for an id the run does not have).
    pub(crate) fn value(&self, id: SigId) -> f64 {
        self.sigs.get(id).map_or(0.0, |s| s.value)
    }

    /// Whether signal `id` can hold `v`, by the rules for the signal list
    /// ([`IoSetup::validate`]): 0 or 1 for a digital signal, a number
    /// within its limits for an analog one, a whole number its width holds
    /// for a group. A name outside the list is a digital signal (A-M4-U20).
    ///
    /// # Errors
    /// Why it cannot, as the end of a sentence.
    pub(crate) fn can_hold(&self, id: SigId, v: f64) -> Result<(), String> {
        let Some(sig) = self.sigs.get(id) else {
            return Err("the run does not have this signal".to_owned());
        };
        if !v.is_finite() {
            return Err("the value is not a number".to_owned());
        }
        check_value(
            &SignalDef {
                name: sig.name.clone(),
                kind: sig.kind.unwrap_or(SignalKind::Di),
                initial: 0.0,
                min: sig.min,
                max: sig.max,
                bits: sig.bits,
            },
            v,
        )
    }

    /// A new token for a delayed change, a pulse end or an automatic
    /// answer.
    pub(crate) fn token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    /// Queue an event at virtual time `t`.
    pub(crate) fn schedule(&mut self, t: f64, kind: EventKind) {
        self.seq += 1;
        if self.is_ahead() {
            self.ahead
                .push((self.now, Ahead::Scheduled { seq: self.seq }));
        }
        self.heap.push(Reverse(Event {
            t,
            seq: self.seq,
            kind,
        }));
    }

    /// The time of the next queued event.
    pub(crate) fn next_time(&self) -> Option<f64> {
        self.heap.peek().map(|Reverse(e)| e.t)
    }

    /// Whether an event is due at `clock` (its time is not later).
    pub(crate) fn has_due(&self, clock: f64) -> bool {
        self.heap.peek().is_some_and(|Reverse(e)| e.t <= clock)
    }

    /// The next event due at `clock`, out of the queue.
    pub(crate) fn pop_due(&mut self, clock: f64) -> Option<Event> {
        if self.has_due(clock) {
            let event = self.heap.pop().map(|Reverse(e)| e)?;
            if self.is_ahead() {
                self.ahead.push((self.now, Ahead::Applied(event.clone())));
            }
            Some(event)
        } else {
            None
        }
    }

    /// How many output changes the program ordered are still to come (a
    /// delayed change, the end of a pulse) and not replaced since.
    pub(crate) fn pending_outputs(&self) -> usize {
        self.heap
            .iter()
            .filter(|Reverse(e)| match &e.kind {
                EventKind::DelayedSet { sig, token, .. } => self
                    .sigs
                    .get(*sig)
                    .is_some_and(|s| s.pending_delay == *token),
                EventKind::PulseEnd { sig, token, .. } => self
                    .sigs
                    .get(*sig)
                    .is_some_and(|s| s.pending_pulse == *token),
                EventKind::Input { .. } | EventKind::Answer { .. } | EventKind::Timer { .. } => {
                    false
                }
            })
            .count()
    }

    /// Count an event applied at `t`: how many have been applied at that
    /// instant so far, this one included.
    pub(crate) fn count_at(&mut self, t: f64) -> u32 {
        let count = match self.instant {
            Some((at, n)) if at == t => n.saturating_add(1),
            _ => 1,
        };
        self.instant = Some((t, count));
        count
    }

    /// Set a signal's value. Returns whether the value changed.
    pub(crate) fn set(&mut self, id: SigId, value: f64, source: IoSource) -> bool {
        if self.is_ahead() {
            self.remember_signal(id);
        }
        let Some(sig) = self.sigs.get_mut(id) else {
            return false;
        };
        let changed = sig.value != value;
        sig.value = value;
        sig.last_source = Some(source);
        changed
    }

    /// Signal `id` has just changed to `value`: count the rules that watch
    /// for it, and return the scripted inputs to queue, as (delay, signal,
    /// value, rule number), in rule order.
    pub(crate) fn rules_for(&mut self, id: SigId, value: f64) -> Vec<(f64, SigId, f64, u32)> {
        let ahead = self.is_ahead();
        let mut out = Vec::new();
        for (at, rule) in self.when.iter_mut().enumerate() {
            if rule.watch == id && rule.becomes == value {
                rule.count = rule.count.saturating_add(1);
                if ahead {
                    self.ahead.push((self.now, Ahead::Counted { rule: at }));
                }
                if rule.occurrence.answers(rule.count) {
                    out.push((rule.after_s, rule.target, rule.value, rule.id));
                }
            }
        }
        out
    }

    /// The observer has reached `t`: what the run did up to then can no
    /// longer be taken back, and is forgotten.
    pub(crate) fn forget_up_to(&mut self, t: f64) {
        if !self.ahead.is_empty() {
            self.ahead.retain(|(at, _)| *at > t);
        }
    }

    /// The program pointer is moved at time `cut`: the simulated I/O goes
    /// back to what it was then, and what the abandoned program had
    /// ordered for later is cancelled.
    ///
    /// First every change made later than `cut` is taken back, the last
    /// one first: signal values (with where they came from and what was
    /// pending on them), the occurrence counts of the scripted inputs, the
    /// events queued since (they leave the queue) and the events applied
    /// since (they are queued again). A scripted input with a time of its
    /// own that was applied after the cut is thereby still to come.
    ///
    /// Then, of what is queued: output changes the program delayed and
    /// automatic answers to its waits are dropped, the timers of its
    /// interrupts are dropped, and a pulse that is running ends now (it
    /// is returned for the caller to set and log). Scripted inputs stay
    /// queued, those with a time of their own and those that answer a
    /// change made at or before the cut: they belong to the cell, not to
    /// the program.
    // ASSUMPTION: S15 (plan brief m4-services) - what a controller does to
    // delayed outputs, running pulses and the cell's pending reactions
    // when the program pointer is moved is not stated in the manuals read
    // (docs/decisions.md, package M4-c4).
    pub(crate) fn rollback_to(&mut self, cut: f64) -> IoRollback {
        let mut out = IoRollback::default();
        while self.ahead.last().is_some_and(|(at, _)| *at > cut) {
            let Some((_, change)) = self.ahead.pop() else {
                break;
            };
            match change {
                Ahead::Signal {
                    id,
                    value,
                    last_source,
                    pending_delay,
                    pending_pulse,
                    pending_answer,
                } => {
                    if let Some(sig) = self.sigs.get_mut(id) {
                        sig.value = value;
                        sig.last_source = last_source;
                        sig.pending_delay = pending_delay;
                        sig.pending_pulse = pending_pulse;
                        sig.pending_answer = pending_answer;
                        out.undone += 1;
                    }
                }
                Ahead::Counted { rule } => {
                    if let Some(rule) = self.when.get_mut(rule) {
                        rule.count = rule.count.saturating_sub(1);
                    }
                }
                Ahead::Scheduled { seq } => {
                    let mut events = std::mem::take(&mut self.heap).into_vec();
                    events.retain(|Reverse(e)| e.seq != seq);
                    self.heap = BinaryHeap::from(events);
                }
                Ahead::Applied(event) => self.heap.push(Reverse(event)),
            }
        }
        self.instant = None;
        // What the abandoned program ordered for later.
        let mut kept = Vec::with_capacity(self.heap.len());
        let mut queued = std::mem::take(&mut self.heap).into_sorted_vec();
        // `into_sorted_vec` of reversed events is latest first.
        queued.reverse();
        for Reverse(event) in queued {
            match &event.kind {
                EventKind::Input { .. } => kept.push(Reverse(event)),
                EventKind::PulseEnd {
                    sig,
                    value,
                    token,
                    name,
                } => {
                    if self
                        .sigs
                        .get(*sig)
                        .is_some_and(|s| s.pending_pulse == *token)
                    {
                        out.pulses.push((*sig, *value, name.clone()));
                    }
                }
                EventKind::DelayedSet { .. }
                | EventKind::Answer { .. }
                | EventKind::Timer { .. } => {}
            }
        }
        self.heap = BinaryHeap::from(kept);
        for sig in &mut self.sigs {
            sig.pending_delay = 0;
            sig.pending_pulse = 0;
            sig.pending_answer = 0;
        }
        out
    }
}

// ---- Which names are signals ---------------------------------------------

/// Where an argument stands in a call, for [`signal_names`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArgAt<'a> {
    /// The n-th positional argument (from 0).
    Positional(usize),
    /// An optional argument, by its lower-case name.
    Named(&'a str),
}

/// Every name a program uses as a signal, by lower-case identity, with the
/// name as first written: the signals of the I/O instructions of the IR
/// (set, invert, wait) and every argument of a call that
/// `is_signal_arg(callee, at)` says is a signal (the callee as a lower-case
/// identity; `""` for the options of the IR's own wait instruction), when
/// that argument is a plain name that is not the program's own data.
/// Routine bodies, error handlers and every expression are walked, so a
/// signal read before any instruction writes it is known from the start.
pub(crate) fn signal_names(
    module: &ModuleIr,
    is_signal_arg: impl Fn(&str, ArgAt<'_>) -> bool,
) -> BTreeMap<String, String> {
    let mut walk = Walk {
        names: BTreeMap::new(),
        is_signal_arg: &is_signal_arg,
    };
    for data in &module.data {
        walk.exprs(&data.dims);
        if let Some(init) = &data.init {
            walk.expr(init);
        }
    }
    for routine in &module.routines {
        for slot in &routine.slots {
            walk.exprs(&slot.dims);
            if let Some(init) = &slot.init {
                walk.expr(init);
            }
        }
        walk.body(&routine.body);
        if let Some(b) = &routine.backward {
            walk.body(b);
        }
        if let Some(h) = &routine.error_handler {
            walk.exprs(&h.filter);
            walk.body(&h.body);
        }
        if let Some(b) = &routine.undo {
            walk.body(b);
        }
    }
    walk.names
}

/// The plain external name an expression loads, when it is one.
pub(crate) fn plain_external(expr: &ExprIr) -> Option<&program_ir::ir::Name> {
    match expr {
        ExprIr::Load { place } if place.projections.is_empty() => match &place.base {
            SlotRef::External(name) => Some(name),
            _ => None,
        },
        _ => None,
    }
}

struct Walk<'f> {
    names: BTreeMap<String, String>,
    is_signal_arg: &'f dyn Fn(&str, ArgAt<'_>) -> bool,
}

impl Walk<'_> {
    fn signal(&mut self, expr: &ExprIr) {
        if let Some(name) = plain_external(expr) {
            self.names
                .entry(name.identity.clone())
                .or_insert_with(|| name.display.clone());
        }
    }

    fn body(&mut self, body: &Body) {
        for instr in &body.instrs {
            match &instr.kind {
                InstrKind::Assign { place, value } => {
                    self.place(place);
                    self.expr(value);
                }
                InstrKind::CallProcedure { callee, args } => self.call(callee, args),
                InstrKind::Motion(m) => {
                    self.expr(&m.target);
                    self.expr(&m.speed);
                    self.expr(&m.zone);
                    for e in [&m.via, &m.tool, &m.workobject].into_iter().flatten() {
                        self.expr(e);
                    }
                    self.args("", &m.extras, false);
                }
                InstrKind::SetSignal { signal, value } => {
                    self.signal(signal);
                    self.expr(value);
                }
                InstrKind::InvertSignal { signal } => self.signal(signal),
                InstrKind::WaitSignal {
                    signal,
                    expected,
                    extras,
                } => {
                    self.signal(signal);
                    self.expr(expected);
                    self.args("", extras, true);
                }
                InstrKind::WaitTime { seconds, extras } => {
                    self.expr(seconds);
                    self.args("", extras, true);
                }
                InstrKind::JumpIfNot { cond, .. } => self.expr(cond),
                InstrKind::Return { value } | InstrKind::RaiseError { code: value } => {
                    if let Some(e) = value {
                        self.expr(e);
                    }
                }
                InstrKind::BindInterrupt { interrupt, .. } => self.place(interrupt),
                InstrKind::Jump { .. }
                | InstrKind::RetryFailed
                | InstrKind::SkipFailed
                | InstrKind::ExitProgram => {}
            }
        }
    }

    fn call(&mut self, callee: &Callee, args: &[ArgIr]) {
        match callee {
            Callee::External(name) => self.args(&name.identity, args, true),
            Callee::Routine(_) => self.args("", args, false),
        }
    }

    /// The arguments of a call to `callee`; `signals` says whether its
    /// arguments are looked at as signals at all.
    fn args(&mut self, callee: &str, args: &[ArgIr], signals: bool) {
        let mut positional = 0;
        for arg in args {
            match arg {
                ArgIr::Positional(e) => {
                    if signals && (self.is_signal_arg)(callee, ArgAt::Positional(positional)) {
                        self.signal(e);
                    }
                    positional += 1;
                    self.expr(e);
                }
                ArgIr::Named {
                    name,
                    value: Some(e),
                    ..
                } => {
                    if signals && (self.is_signal_arg)(callee, ArgAt::Named(&name.identity)) {
                        self.signal(e);
                    }
                    self.expr(e);
                }
                ArgIr::Named { value: None, .. } | ArgIr::Conditional { .. } => {}
            }
        }
    }

    fn place(&mut self, place: &Place) {
        for proj in &place.projections {
            if let Projection::Index(exprs) = proj {
                self.exprs(exprs);
            }
        }
    }

    fn exprs(&mut self, exprs: &[ExprIr]) {
        for e in exprs {
            self.expr(e);
        }
    }

    fn expr(&mut self, expr: &ExprIr) {
        match expr {
            ExprIr::Lit { .. } => {}
            ExprIr::Load { place } => self.place(place),
            ExprIr::Unary { operand, .. } => self.expr(operand),
            ExprIr::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprIr::Aggregate { items, .. } => self.exprs(items),
            ExprIr::CallFunction { callee, args, .. } => self.call(callee, args),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn di(name: &str) -> SignalDef {
        SignalDef::new(name, SignalKind::Di)
    }

    fn rule(id: u32, trigger: Trigger, signal: &str, value: f64) -> IoRule {
        IoRule {
            id,
            trigger,
            signal: signal.to_owned(),
            value,
        }
    }

    fn setup(signals: Vec<SignalDef>, rules: Vec<IoRule>) -> IoSetup {
        IoSetup {
            signals,
            rules,
            ..IoSetup::default()
        }
    }

    fn refused(s: &IoSetup) -> String {
        s.validate().expect_err("the setup must be refused")
    }

    #[test]
    fn validate_accepts_a_plain_setup_and_refuses_each_problem() {
        let good = setup(
            vec![
                di("diReady"),
                SignalDef::new("doTorch", SignalKind::Do),
                SignalDef {
                    min: Some(-10.0),
                    max: Some(10.0),
                    initial: 2.5,
                    ..SignalDef::new("aoSpeed", SignalKind::Ao)
                },
                SignalDef {
                    bits: Some(4),
                    initial: 15.0,
                    ..SignalDef::new("goCode", SignalKind::Go)
                },
            ],
            vec![
                rule(1, Trigger::At { t: 0.0 }, "diReady", 1.0),
                rule(
                    2,
                    Trigger::When {
                        signal: "doTorch".to_owned(),
                        becomes: 1.0,
                        after_s: 0.2,
                        occurrence: Occurrence::FromNth(2),
                    },
                    "DIREADY",
                    0.0,
                ),
            ],
        );
        assert_eq!(good.validate(), Ok(()));
        assert_eq!(IoSetup::default().validate(), Ok(()));

        let mut twice = good.clone();
        twice.signals.push(di("DiReady"));
        assert!(refused(&twice).contains("listed twice"));

        let mut nan = good.clone();
        nan.signals[0].initial = f64::NAN;
        assert!(refused(&nan).contains("not a number"));

        let mut half = good.clone();
        half.signals[0].initial = 0.5;
        assert!(refused(&half).contains("0 or 1"));

        let mut limits = good.clone();
        limits.signals[2].min = Some(20.0);
        assert!(refused(&limits).contains("above its highest value"));

        let mut out_of_limits = good.clone();
        out_of_limits.signals[2].initial = 11.0;
        assert!(refused(&out_of_limits).contains("above the highest value"));

        let mut wide = good.clone();
        wide.signals[3].bits = Some(33);
        assert!(refused(&wide).contains("1 to 32 bits"));

        let mut too_big = good.clone();
        too_big.signals[3].initial = 16.0;
        assert!(refused(&too_big).contains("from 0 to 15"));

        let mut digital_limit = good.clone();
        digital_limit.signals[0].max = Some(1.0);
        assert!(refused(&digital_limit).contains("only analog"));

        let mut negative = good.clone();
        negative.rules[0].trigger = Trigger::At { t: -1.0 };
        assert!(refused(&negative).contains("0 s or more"));

        let mut zeroth = good.clone();
        zeroth.rules[1].trigger = Trigger::When {
            signal: "doTorch".to_owned(),
            becomes: 1.0,
            after_s: 0.0,
            occurrence: Occurrence::Nth(0),
        };
        assert!(refused(&zeroth).contains("counted from 1"));

        let mut output = good.clone();
        output.rules[0].signal = "doTorch".to_owned();
        assert!(refused(&output).contains("inputs only"));

        let mut same_id = good.clone();
        same_id.rules[1].id = 1;
        assert!(refused(&same_id).contains("the number 1"));

        let mut strict = good.clone();
        strict.unknown = UnknownSignals::Refuse;
        assert_eq!(strict.validate(), Ok(()));
        strict.rules[0].signal = "diOther".to_owned();
        assert!(refused(&strict).contains("not in the signal list"));

        let mut answer = good;
        answer.auto_answer_s = Some(f64::INFINITY);
        assert!(refused(&answer).contains("automatic answer"));
    }

    #[test]
    fn occurrences_count_from_one() {
        assert!(Occurrence::Every.answers(1) && Occurrence::Every.answers(7));
        assert!(!Occurrence::Nth(2).answers(1));
        assert!(Occurrence::Nth(2).answers(2));
        assert!(!Occurrence::Nth(2).answers(3));
        assert!(!Occurrence::FromNth(2).answers(1));
        assert!(Occurrence::FromNth(2).answers(2) && Occurrence::FromNth(2).answers(9));
    }

    #[test]
    fn events_leave_the_queue_by_time_then_by_order() {
        let mut io = IoState::default();
        for (t, value) in [(2.0, 1.0), (1.0, 2.0), (2.0, 3.0), (1.0, 4.0)] {
            io.schedule(
                t,
                EventKind::Input {
                    sig: 0,
                    value,
                    rule: 1,
                },
            );
        }
        assert_eq!(io.next_time(), Some(1.0));
        assert!(io.pop_due(0.5).is_none(), "nothing is due before 1 s");
        let mut order = Vec::new();
        while let Some(e) = io.pop_due(5.0) {
            if let EventKind::Input { value, .. } = e.kind {
                order.push((e.t, value));
            }
        }
        assert_eq!(order, [(1.0, 2.0), (1.0, 4.0), (2.0, 1.0), (2.0, 3.0)]);
    }

    /// An I/O state with the signals `doTorch`, `diArc` and `diGo`, an
    /// input `diGo := 1` at 1.5 s and the answer `diArc := 1` 0.2 s after
    /// `doTorch` becomes 1.
    fn observed_io() -> (IoState, SigId, SigId, SigId) {
        let s = setup(
            vec![
                SignalDef::new("doTorch", SignalKind::Do),
                di("diArc"),
                di("diGo"),
            ],
            vec![
                rule(1, Trigger::At { t: 1.5 }, "diGo", 1.0),
                rule(
                    2,
                    Trigger::When {
                        signal: "doTorch".to_owned(),
                        becomes: 1.0,
                        after_s: 0.2,
                        occurrence: Occurrence::Every,
                    },
                    "diArc",
                    1.0,
                ),
            ],
        );
        let io = IoState::new(&s, &BTreeMap::new());
        let id = |name: &str| io.lookup(name).expect("a listed signal");
        let ids = (id("dotorch"), id("diarc"), id("digo"));
        (io, ids.0, ids.1, ids.2)
    }

    /// The queue's events as (time, signal), in order.
    fn queued(io: &IoState) -> Vec<(f64, SigId)> {
        let mut events: Vec<&Event> = io.heap.iter().map(|Reverse(e)| e).collect();
        events.sort();
        events
            .iter()
            .map(|e| match &e.kind {
                EventKind::Input { sig, .. }
                | EventKind::Answer { sig, .. }
                | EventKind::DelayedSet { sig, .. }
                | EventKind::PulseEnd { sig, .. } => (e.t, *sig),
                EventKind::Timer { .. } => (e.t, usize::MAX),
            })
            .collect()
    }

    #[test]
    fn a_rollback_takes_back_what_was_done_ahead_of_the_observer() {
        let (mut io, torch, arc, go) = observed_io();
        // The observer is at 1 s. What the run does up to there is not
        // kept: it cannot be taken back.
        io.observed_to = Some(1.0);
        io.now = 0.5;
        assert!(io.set(torch, 1.0, IoSource::Program));
        for (after, target, value, id) in io.rules_for(torch, 1.0) {
            io.schedule(
                0.5 + after,
                EventKind::Input {
                    sig: target,
                    value,
                    rule: id,
                },
            );
        }
        assert_eq!(queued(&io), [(0.7, arc), (1.5, go)]);
        io.now = 0.7;
        let answer = io.pop_due(0.7).expect("the answer is due");
        assert!(matches!(answer.kind, EventKind::Input { sig, .. } if sig == arc));
        assert!(io.set(arc, 1.0, IoSource::Rule(2)));
        assert!(io.ahead.is_empty());

        // Ahead of the observer, at 2 s: the input at 1.5 s is applied, the
        // torch goes off and on again (the rule counts once more and its
        // answer is queued), and a pulse end is ordered.
        io.now = 2.0;
        let input = io.pop_due(2.0).expect("the input is due");
        assert_eq!(input.t, 1.5);
        assert!(io.set(go, 1.0, IoSource::Rule(1)));
        assert!(io.set(torch, 0.0, IoSource::Program));
        assert!(io.set(torch, 1.0, IoSource::Program));
        for (after, target, value, id) in io.rules_for(torch, 1.0) {
            io.schedule(
                2.0 + after,
                EventKind::Input {
                    sig: target,
                    value,
                    rule: id,
                },
            );
        }
        let token = io.token();
        io.sig_mut(arc).expect("a signal").pending_pulse = token;
        assert_eq!(io.when[0].count, 2);
        assert_eq!(queued(&io), [(2.2, arc)]);

        // The pointer is moved at 1 s: everything done at 2 s is undone.
        let back = io.rollback_to(1.0);
        assert_eq!(back.undone, 4, "three values and one pending token");
        assert!(back.pulses.is_empty());
        assert_eq!(
            (io.value(torch), io.value(arc), io.value(go)),
            (1.0, 1.0, 0.0)
        );
        assert_eq!(io.sig(go).and_then(|s| s.last_source), None);
        assert_eq!(io.sig(arc).map(|s| s.pending_pulse), Some(0));
        assert_eq!(io.when[0].count, 1);
        // The input with a time of its own is to come again; the answer
        // queued after the cut is gone.
        assert_eq!(queued(&io), [(1.5, go)]);
        assert!(io.ahead.is_empty());
    }

    #[test]
    fn a_rollback_cancels_what_the_program_ordered_for_later() {
        let (mut io, torch, arc, go) = observed_io();
        io.observed_to = Some(5.0);
        io.now = 1.0;
        // A delayed output, a pulse that runs, an automatic answer, a
        // pulse end that a later write made stale, and an interrupt timer.
        let delay = io.token();
        io.sig_mut(torch).expect("a signal").pending_delay = delay;
        io.schedule(
            4.0,
            EventKind::DelayedSet {
                sig: torch,
                value: 1.0,
                token: delay,
                name: "doTorch".to_owned(),
            },
        );
        let pulse = io.token();
        io.sig_mut(arc).expect("a signal").pending_pulse = pulse;
        io.schedule(
            3.0,
            EventKind::PulseEnd {
                sig: arc,
                value: 0.0,
                token: pulse,
                name: "diArc".to_owned(),
            },
        );
        io.schedule(
            3.5,
            EventKind::PulseEnd {
                sig: torch,
                value: 0.0,
                token: pulse + 100,
                name: "doTorch".to_owned(),
            },
        );
        let answer = io.token();
        io.sig_mut(go).expect("a signal").pending_answer = answer;
        io.schedule(
            2.0,
            EventKind::Answer {
                sig: go,
                value: 1.0,
                token: answer,
                name: "diGo".to_owned(),
            },
        );
        io.schedule(2.5, EventKind::Timer { id: 1, token: 1 });
        assert_eq!(io.pending_outputs(), 2);

        let back = io.rollback_to(1.0);
        // Nothing was ahead of the observer; the running pulse ends now.
        assert_eq!(back.undone, 0);
        assert_eq!(back.pulses, [(arc, 0.0, "diArc".to_owned())]);
        // Only the cell's input stays queued.
        assert_eq!(queued(&io), [(1.5, go)]);
        assert_eq!(io.pending_outputs(), 0);
        for id in [torch, arc, go] {
            let sig = io.sig(id).expect("a signal");
            assert_eq!(
                (sig.pending_delay, sig.pending_pulse, sig.pending_answer),
                (0, 0, 0)
            );
        }
    }

    #[test]
    fn group_limits_follow_the_width() {
        assert_eq!(group_max(None), 8_388_607.0);
        assert_eq!(group_max(Some(1)), 1.0);
        assert_eq!(group_max(Some(32)), 4_294_967_295.0);
        assert!(group_holds(Some(4), 15.0));
        assert!(!group_holds(Some(4), 16.0));
        assert!(!group_holds(Some(4), 1.5));
        assert!(!group_holds(Some(4), -1.0));
    }
}
