//! The execution engine: a tree-walking interpreter over `program-ir`
//! bodies with motion via `kine`, simulated I/O, deterministic virtual
//! time, and an execution log.
//!
//! This file holds what one instruction does (dispatch, motion, signals,
//! places, expressions) and what a run reports. The routines around the
//! instructions (the stack of activations, calls and returns, the error
//! handler rules, stepping, and the observer's clock) are in
//! [`crate::machine`]; [`execute`] runs a [`Machine`] to the end.
//!
//! Evaluation follows the ADR-008 contract: operands left to right, `AND`
//! and `OR` short-circuit, `XOR` is strict. Operator algebra is the RAPID
//! kernel's §3.12 table (3HAC050946-001 rev L p. 63): `+` on strings
//! concatenates, `pos` has vector arithmetic, `orient * orient` links
//! rotations, `=`/`<>` compare any two values deeply, and DIV/MOD demand
//! integer operands.
//!
//! Error recovery follows the kernel's §7.1: `RAISE` transfers control to
//! the routine's error handler (or propagates), `ERRNO` reads the current
//! error number, `RETRY`/`TRYNEXT`/`RETURN` leave the handler, and falling
//! off the handler's end reaches the system error handler, which reports
//! the error and stops execution. Runtime faults the errnum table names
//! (division by zero, DIV/MOD on non-integers, an array index out of
//! range, an absent optional parameter, a function without RETURN, a
//! RAISE number outside 1..90) raise their `ERR_*` error, so a handler
//! can catch them; the constants, their numbers (OpenStation's own,
//! A-M4-U1) and every other RAPID spelling of this error model are in
//! `rapid_sys.rs`. An error inside an error handler goes to the system
//! error handler, except a `RAISE` without a number, which passes the
//! handled error to the caller. The retry counter is one per run (the
//! manual's "internal system counter"): more than
//! [`ExecOptions::max_retries`] RETRYs raise `ERR_EXCRTYMAX` at the failed
//! instruction; `ResetRetryCount`, TRYNEXT, a RETURN from the handler and
//! the retried instruction completing reset it (A-M4-U4). TRYNEXT after an
//! error in a lowered condition (IF, WHILE, FOR, TEST) is an honest "not
//! supported yet" error: the next instruction would be the first of a
//! branch whose condition was never evaluated.
//!
//! Motion: `MoveL`/`MoveC` chains run through `kine::path` — trapezoidal
//! speed profiles, documented circular interpolation (3HAC050917-001
//! §1.145) and real fly-by corner zones (§3.102: the corner starts at the
//! `pzone_tcp` radius, and the tool turns from one move's orientation
//! into the next inside the reorientation zone, `pzone_ori` and
//! `zone_ori`; how it turns in there is OpenStation's model, A-M3-3).
//! Consecutive zoned cartesian moves are queued and planned as one
//! blended path; any instruction with an observable effect (I/O, waits,
//! logs, joint moves, program end) flushes the queue first.
//! Joint moves have a queue of their own: a `MoveJ` / `MoveAbsJ` with a
//! zone waits for the next instruction, and when that is another joint
//! move the two are rounded into each other at the point (the corner
//! starts where the TCP enters the `pzone_tcp` sphere; its shape in the
//! joints is OpenStation's model, A-M3-12, see `kine::motion`). A stop
//! point, a linear or circular move, an instruction with an observable
//! effect or the end of the program plays the queue. A zone between a
//! joint move and a linear or circular move is not blended: it runs as a
//! stop point, and the log says so once.
//! Where an axis would exceed its speed limit, a corner is tight or the
//! tool turns sharply, the path slows down on that stretch only; a move
//! an axis limit held back says so in its log line ("held back by joint
//! speed +0.84 s"). A zone the planner could not blend (the path turns
//! straight back there, A-M3-13) is logged as "zone run as a stop point",
//! not as "fly-by".
//!
//! Singularities: every executed `MoveL` / `MoveC` reports how close it
//! came to the wrist, shoulder and elbow singularities, and when
//! ([`RunReport::closest`], from `kine::path::PathPlan::closest`). A move
//! that came nearer than the default limits (2°, 50 mm, 2°; A-M3-6) gets
//! one note per kind in the log, for example "note: MoveL p20: near the
//! wrist singularity (axis 5 at 1.2°) at t=3.412 s". Joint moves are not
//! reported: interpolating the axes passes a singular posture without
//! trouble.
//!
//! Motion settings ([`crate::motion_settings`]): `AccSet` scales the
//! planning accelerations of the moves executed after it (its two ramp
//! values are kept, not modelled, A-M3-4); `ConfJ \Off` sends a `MoveJ`
//! to the nearest solution in the arm's current configuration (A-M3-9);
//! `VelSet`, `PathAccLim`, `SingArea \Wrist` and `SingArea \LockAxis4`
//! are recorded with a note in the log and the run goes on at the
//! defaults (A-M3-7); `ConfL` is recorded. These instructions run between
//! zoned moves without breaking the blend (A-M3-5). In a move
//! instruction, `\V` replaces the TCP speed of the speed data, `\T` sets
//! the time the move is to take and `\Z` replaces the TCP zone radius of
//! the zone data (3HAC050917-001 rev AC, MoveL p. 463).
//!
//! v1 boundaries, all reported honestly in the log or as errors (see
//! `docs/decisions.md` A15, A18–A28, A22, A23): a zone between a joint
//! move and a linear or circular move runs as a stop point (what is left
//! of A18; zones between two joint moves and between cartesian moves are
//! blended); speeddata caps joint moves via the TCP chord (A20), so a
//! zone between two joint moves that the speed data paces changes the
//! path and not the time; logic between zoned moves synchronizes with
//! the path instead of prefetching ahead of it (A28); a `MoveJ` goes to
//! its programmed configuration, but linear and circular moves are not
//! supervised for theirs (`ConfL` changes nothing); by-reference
//! parameters are copy-in / copy-out (a trap routine's write to data
//! the interrupted routine holds by reference is overwritten when that
//! routine returns, A-M4-U15); runtime
//! faults without an `ERR_*` constant (unreachable targets, unsupported
//! instructions, type errors) end the run; long-jump error recovery
//! (`LONG_JMP_ALL_ERR`) is not supported, and the error handler search goes
//! routine by routine up the call chain (a handler without a filter catches
//! an error before a recovery point higher up); the other interrupt
//! instructions (`ISignalAI`, `ISignalAO`, `ISignalGI`, `ISignalGO`,
//! `IError`, `IPers`, `IVarValue`) and a signal passed as a routine
//! parameter are honest "not supported yet" errors, and a trap routine may
//! not move the robot while it is still on the path the trap routine
//! interrupted; the display options of the waits (`\Visualize` and the
//! others, a message on the FlexPendant) are noted and not simulated.
//!
//! Simulated I/O ([`crate::io`], M4-a2a): a run starts from the signal
//! list and the scripted inputs of [`ExecOptions::io`]. Signals are read
//! in expressions (`IF di1 = 1`) and through `DInput` / `DOutput` /
//! `AInput` / `AOutput` / `GInput` / `GOutput`; `Set`, `Reset`,
//! `InvertDO`, `SetDO` (`\SDelay`, `\Sync`), `PulseDO` (`\High`,
//! `\PLength`), `SetAO` and `SetGO` write outputs and refuse inputs. A
//! wait, and the robot finishing a path, are blocked states of the
//! routine activation (`machine.rs`): the clock moves from one event to
//! the next, so scripted inputs, delayed outputs and pulse ends happen at
//! their own times, also while the robot moves. A `WaitDI` / `WaitDO` ends
//! at the time of the change it waits for; one that nothing can end is an
//! honest "would wait forever" error, unless the automatic answer (A30) is
//! on.
//!
//! Wait options and `WaitUntil` (M4-a2b): `\MaxTime` gives a wait a
//! deadline; running out of time raises `ERR_WAIT_MAXTIME` for the error
//! handler (a RETRY begins the wait again, with a new deadline), unless
//! `\ErrorNumber` receives the error number or `\TimeFlag` becomes TRUE;
//! `\TimeOutSignal` (and `\TimeOutGOSignal` with `\TimeOutGOValue`) is set
//! to 0 when the wait begins and to 1 (the value) when it runs out of
//! time. `WaitUntil` evaluates its condition at once, then every
//! `\PollRate` (0.1 s by default) and once more at its deadline, so it
//! ends at the first poll instant at or after the change; an error in the
//! condition goes to the error handler. The option names and their rules
//! are read in `rapid_sys.rs`, the waits in `machine.rs`.
//!
//! Interrupts (M4-b1a): `CONNECT` gives an interrupt variable a new
//! number (1, 2, ... per run; `ERR_ALRDYCNT`, `ERR_INOMAX` at 100),
//! `ISignalDI` / `ISignalDO` order it on a digital signal's edge (`low`,
//! `high`, `edge`; `\Single`), `ITimer` on a timer (once or cyclic), and
//! `IDelete` erases it. A generated interrupt waits in a queue (30 at the
//! most) and its trap routine starts at the next point the kernel allows:
//! before the next statement, or at once during a wait or a move. The trap
//! routine is an activation pushed on top of the one it interrupts
//! (`machine.rs`), which keeps its program counter and its wait; no other
//! trap routine starts while it runs; `INTNO` holds its number; an error
//! that leaves it, and any `RAISE` in it, reaches the system error
//! handler. The neutral parts are in `interrupts.rs`, the RAPID names in
//! `rapid_sys.rs`. Records of a trap routine that runs while the robot
//! moves carry the time of the interrupt, so the execution log's times go
//! back after the record of the move it interrupted (the order of the
//! log's records, and what a reader may rely on, is in the module comment
//! of `execlog.rs`).
//!
//! Interrupt control (M4-b1b): `ISleep` puts one interrupt to sleep (what
//! it generates is discarded, `ERR_INOISSAFE` for a `\SingleSafe` one) and
//! `IWatch` wakes it (`ERR_UNKINO` for an interrupt that is not connected
//! and ordered); `IDisable` holds every generated interrupt in the queue
//! and `IEnable` lets their trap routines run, first in first out, from
//! the next statement on. Interrupts are permitted when a run starts.
//! Interrupts still in the queue when the program ends are dropped with a
//! note (docs/decisions.md, package M4-b1b).

use glam::DVec3;
use kine::model::RobotModel;
use kine::motion::{self, JointLeg};
use kine::path::{self, ArcFlags, PathError, PathOptions, Segment};
use kine::{fk, ik};
use program_ir::ir::{
    ArgIr, BinOpIr, Callee, DataIr, ExprIr, Instr, InstrKind, LitIr, ModuleIr, MotionIr,
    MotionKind, Name, Optionality, PassMode, Place, Projection, RoutineKindIr, SlotIr, SlotOrigin,
    SlotRef, Span, Storage, TypeRef, UnOpIr,
};
use station_model::scene::Pose;

use crate::execlog::{DEFAULT_MAX_EXEC_RECORDS, ExecLog, LogKind, LogRecord, micros_of};
use crate::faults::Fault;
use crate::interrupts::{Generated, Interrupts, MAX_CONNECTED};
use crate::io::{
    Event, EventKind, IoSetup, IoSource, IoState, MAX_EVENTS_AT_ONE_INSTANT, SigId, SignalKind,
    WaitOpts,
};
use crate::machine::{Activation, Blocked, Machine, WaitKind};
use crate::motion_settings::{
    AccelError, MotionSettings, PathAccelRecord, SingMode, VelocityRecord,
};
use crate::rapid_sys;
use crate::rapid_sys::WaitOp;
use crate::sysdata;
use crate::value::{self, Value};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// How a run is configured.
#[derive(Clone, Debug)]
pub struct ExecOptions {
    /// Entry routine name (matched case-insensitively).
    pub entry: String,
    /// Hard cap on executed instructions (runaway-loop guard).
    pub max_instructions: u64,
    /// Hard cap on virtual time (seconds).
    pub max_virtual_s: f64,
    /// Trajectory sampling period (seconds).
    pub sample_dt: f64,
    /// Speed override in `(0, 1]`.
    pub speed_override: f64,
    /// The robot base pose in world coordinates.
    pub base_pose: Pose,
    /// Joints at program start (rad).
    pub start_joints: [f64; 6],
    /// The simulated I/O of the run: the signal list, the scripted inputs
    /// and the automatic answer to waits ([`IoSetup::auto_answer_s`]).
    /// The default has no list, no rules and no answer: every signal name
    /// starts at 0, and a wait nothing can end is an error.
    pub io: IoSetup,
    /// Set from another thread to stop the run: it ends at its next
    /// instruction with the error `stopped` (what ran so far is in the
    /// report). `None`: the run cannot be stopped from outside.
    pub stop: Option<Arc<AtomicBool>>,
    /// Written as the run goes: the virtual time reached, in milliseconds
    /// (for a progress display on another thread).
    pub progress_ms: Option<Arc<AtomicU64>>,
    /// How many RETRYs the run allows before the failed instruction
    /// raises `ERR_EXCRTYMAX`. The default 4 is the manual's "maximum
    /// number of retries (4 retries)" (3HAC050917-001 rev AC, RETRY
    /// p. 624); a controller reads it from the system parameter
    /// `NoOfRetry` (0 to 1000, 3HAC050948-001 rev AD p. 156).
    pub max_retries: u32,
    /// How many executed statements the execution log keeps
    /// ([`RunReport::exec_log`]); past that it records only the other
    /// events, and says so once. Counted, so the cut is the same every
    /// run.
    pub max_exec_records: u64,
}

/// The message of a run stopped through [`ExecOptions::stop`].
pub const STOPPED: &str = "stopped";

impl Default for ExecOptions {
    fn default() -> Self {
        Self {
            entry: "main".to_owned(),
            max_instructions: 2_000_000,
            max_virtual_s: 600.0,
            sample_dt: 0.02,
            speed_override: 1.0,
            base_pose: Pose::IDENTITY,
            start_joints: [0.0; 6],
            io: IoSetup::default(),
            stop: None,
            progress_ms: None,
            max_retries: 4,
            max_exec_records: DEFAULT_MAX_EXEC_RECORDS,
        }
    }
}

/// One trajectory sample (virtual time, joint vector in rad).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrajSample {
    /// Virtual time (s).
    pub t: f64,
    /// Joints (rad).
    pub joints: [f64; 6],
}

/// One TCP-trace sample (virtual time, TCP position in the robot base
/// frame, mm). For joint moves the traced point is the tool frame; before
/// the first motion it is the flange.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TcpSample {
    /// Virtual time (s).
    pub t: f64,
    /// TCP position (robot base frame, mm).
    pub pos: DVec3,
}

/// One I/O event.
#[derive(Clone, Debug, PartialEq)]
pub struct IoEvent {
    /// Virtual time (s).
    pub t: f64,
    /// Signal name as the instruction that set it wrote it (as the rule
    /// or the signal list writes it, for a scripted input).
    pub name: String,
    /// Driven value (digital signals use 0/1).
    pub value: f64,
    /// True when the simulated cell supplied this value: a scripted input
    /// or the automatic answer to a wait ([`IoSource::is_simulated`]);
    /// false for what the program set.
    pub simulated: bool,
    /// Where the change came from.
    pub source: IoSource,
}

/// One run of a trap routine: the response to an interrupt.
#[derive(Clone, Debug, PartialEq)]
pub struct TrapRun {
    /// The interrupt number it responded to (what `INTNO` read in it).
    pub intno: u32,
    /// The trap routine, as the program writes its name.
    pub trap: String,
    /// When it started (s): the time the interrupt was generated, or, for
    /// an interrupt that waited in the queue, the time it left the queue.
    pub t_start: f64,
    /// When it returned (s); not a number while it still runs. A trap
    /// routine whose error ended the run ends at the time of the error.
    pub t_end: f64,
}

/// When one instruction with a duration or an effect ran: motions, waits
/// and signal changes. Lets a viewer show which instruction is active at a
/// point of the played-back trajectory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExecMark {
    /// Virtual time the instruction started to take effect (s).
    pub t_start: f64,
    /// Virtual time it finished (s); equal to `t_start` for instant ones.
    pub t_end: f64,
    /// Source range of the instruction.
    pub span: Span,
    /// For a move: the speed override it was planned with, as a fraction
    /// (0.5 for 50 %): the one in force when its instruction was executed,
    /// which a later change does not touch, however long the move then
    /// waits in a chain or the robot takes to get to it. `None` for
    /// everything that is not a move.
    pub speed_override: Option<f64>,
}

/// How close one executed `MoveL` or `MoveC` came to each singularity:
/// for each kind, (smallest distance, virtual time in s). Distances as in
/// [`kine::ik::SingularityDistance`]: axis 5 from 0°/180° (rad), the wrist
/// centre from the axis-1 line (mm), the elbow from straight or folded
/// (rad).
#[derive(Clone, Debug, PartialEq)]
pub struct MoveClosest {
    /// Source range of the move instruction (the same span as its
    /// [`ExecMark`]).
    pub span: Span,
    /// "MoveL" or "MoveC".
    pub label: &'static str,
    /// The target as written in the program.
    pub target: String,
    /// Axis 5 from 0°/180° (rad), and when (s).
    pub wrist: (f64, f64),
    /// The wrist centre from the axis-1 line (mm), and when (s).
    pub shoulder: (f64, f64),
    /// The elbow from straight or folded (rad), and when (s).
    pub elbow: (f64, f64),
}

impl MoveClosest {
    /// (smallest distance, time) for one kind.
    #[must_use]
    pub fn of(&self, kind: ik::SingularityKind) -> (f64, f64) {
        match kind {
            ik::SingularityKind::Wrist => self.wrist,
            ik::SingularityKind::Shoulder => self.shoulder,
            ik::SingularityKind::Elbow => self.elbow,
        }
    }
}

/// The text of a singularity note after "note: <label> <target>: ", for a
/// minimum `distance` of `kind` (rad for the wrist and the elbow, mm for
/// the shoulder) and the posture at its time, which picks the variant: a
/// wrist minimum nearer to 180° than to 0°, an elbow nearer to folded flat
/// than to straight. Near 0° the wrist note gives axis 5 with its sign.
fn singularity_text(
    robot: &RobotModel,
    kind: ik::SingularityKind,
    distance: f64,
    joints: Option<&[f64; 6]>,
) -> String {
    let deg = distance.to_degrees();
    match kind {
        ik::SingularityKind::Wrist => {
            let axis5 = joints.map_or(0.0, |j| ik::wrap_angle(j[4]));
            if axis5.abs() > std::f64::consts::FRAC_PI_2 {
                format!("near the wrist singularity (axis 5 {deg:.1}° from 180°)")
            } else {
                // A value that prints as 0.0 gets no sign.
                let magnitude = format!("{deg:.1}");
                let sign = if axis5 < 0.0 && magnitude != "0.0" {
                    "-"
                } else {
                    ""
                };
                format!("near the wrist singularity (axis 5 at {sign}{magnitude}°)")
            }
        }
        ik::SingularityKind::Shoulder => {
            format!("near the shoulder singularity (wrist centre {distance:.0} mm from axis 1)")
        }
        ik::SingularityKind::Elbow => {
            let folded = joints
                .and_then(|j| ik::elbow_nearer_straight(robot, j))
                .is_some_and(|straight| !straight);
            if folded {
                format!("near the elbow singularity (arm nearly folded flat, {deg:.1}° from flat)")
            } else {
                format!(
                    "near the elbow singularity (arm nearly stretched, {deg:.1}° from straight)"
                )
            }
        }
    }
}

/// A runtime failure, pointing back into the source.
#[derive(Clone, Debug, PartialEq)]
pub struct RunError {
    /// What went wrong, in terms of the program.
    pub message: String,
    /// Source range of the instruction or expression at fault.
    pub span: Span,
}

/// Everything a run produces. `error` is `None` for a clean run; the other
/// fields are valid (partial) either way.
#[derive(Clone, Debug, Default)]
pub struct RunReport {
    /// Deterministic report log, one entry per line: the events of the
    /// run (start, moves, signals, waits, `TPWrite`, notes, errors, end).
    /// It is the text of every record of [`exec_log`](Self::exec_log)
    /// that is not an executed statement, in order.
    pub log: Vec<String>,
    /// The execution log: every executed statement and every event, with
    /// its virtual time in integer microseconds and its source range
    /// ([`crate::execlog`]).
    pub exec_log: ExecLog,
    /// Ordered I/O trace.
    pub io_trace: Vec<IoEvent>,
    /// Total virtual time (s).
    pub cycle_time_s: f64,
    /// Joints when the run ended (rad).
    pub final_joints: [f64; 6],
    /// Sampled joint trajectory over the whole run (starts at t = 0).
    pub trajectory: Vec<TrajSample>,
    /// Sampled TCP path over the whole run (robot base frame).
    pub tcp_trace: Vec<TcpSample>,
    /// Instructions executed.
    pub instructions: u64,
    /// Start/end times of motions, waits and signal changes, in order.
    pub marks: Vec<ExecMark>,
    /// How close each executed `MoveL` / `MoveC` came to each
    /// singularity, one entry per move in execution order. Joint moves
    /// have none: interpolating the axes passes a singular posture
    /// without trouble.
    pub closest: Vec<MoveClosest>,
    /// Every trap routine that ran, in the order they started. One that a
    /// move of the program pointer abandoned stays in the list and ends at
    /// the time of that move.
    pub traps: Vec<TrapRun>,
    /// Every change of the speed override during the run, in order: the
    /// observer's time of the change (µs) and the new value in percent.
    /// Before the first one, the override the run started with holds:
    /// [`ExecOptions::speed_override`], or the value set on the machine
    /// before its first start, which is not listed. A move keeps the
    /// override in force when its instruction was executed, which its
    /// mark carries ([`ExecMark::speed_override`]): a change does not
    /// reach the moves planned before it, though the robot may make them
    /// long after. Empty for a
    /// run nobody acted on. On a machine whose program is started again
    /// after its end, a change made between the two runs is listed at the
    /// time of that end.
    pub overrides: Vec<(u64, u8)>,
    /// The failure that ended the run, if any.
    pub error: Option<RunError>,
}

/// The joints at virtual time `t` (s) of a sampled trajectory: between two
/// samples in proportion, at or outside its ends the first or the last
/// sample. `None` for an empty trajectory.
#[must_use]
pub fn joints_at(trajectory: &[TrajSample], t: f64) -> Option<[f64; 6]> {
    let first = trajectory.first()?;
    let last = trajectory.last()?;
    if t <= first.t {
        return Some(first.joints);
    }
    if t >= last.t {
        return Some(last.joints);
    }
    let idx = trajectory.partition_point(|s| s.t <= t);
    let b = trajectory.get(idx)?;
    let a = trajectory.get(idx.checked_sub(1)?)?;
    let span = b.t - a.t;
    if span <= f64::EPSILON {
        return Some(b.joints);
    }
    let s = (t - a.t) / span;
    let mut joints = a.joints;
    for (j, bj) in joints.iter_mut().zip(&b.joints) {
        *j += s * (bj - *j);
    }
    Some(joints)
}

/// Run `module` on `robot` from start to end. Never panics; every failure
/// lands in [`RunReport::error`].
///
/// The program and the robot model are copied once for the run (a
/// [`Machine`] owns what it runs); a caller that already shares them
/// calls [`execute_shared`].
#[must_use]
pub fn execute(module: &ModuleIr, robot: &RobotModel, opts: &ExecOptions) -> RunReport {
    execute_shared(
        Arc::new(module.clone()),
        Arc::new(robot.clone()),
        opts.clone(),
    )
}

/// [`execute`] for a program and a robot model that are already shared:
/// nothing is copied.
#[must_use]
pub fn execute_shared(
    module: Arc<ModuleIr>,
    robot: Arc<RobotModel>,
    opts: ExecOptions,
) -> RunReport {
    let mut machine = Machine::new(module, robot, opts);
    machine.advance_to_end();
    machine.into_report()
}

/// Evaluate every module-level data initializer in declaration order,
/// without running any routine: the values a program starts with. A
/// declaration whose initializer cannot be evaluated yields `None`, as does
/// one that has neither an initializer nor a default.
#[must_use]
pub fn evaluate_module_data(module: &ModuleIr, robot: &RobotModel) -> Vec<Option<Value>> {
    evaluate_static(module, robot, &[]).0
}

/// [`evaluate_module_data`], then evaluate each of `exprs` against those
/// start values, outside any routine: what an operand such as
/// `Offs(p10, 0, 0, 50)` or `v500` denotes before the program runs. An
/// expression that needs a routine's parameters or locals, or fails,
/// yields `None`. Returns `(module data, expression values)`.
#[must_use]
pub fn evaluate_static(
    module: &ModuleIr,
    robot: &RobotModel,
    exprs: &[&ExprIr],
) -> (Vec<Option<Value>>, Vec<Option<Value>>) {
    let opts = ExecOptions::default();
    let mut engine = Engine::new(module, robot, &opts);
    engine.module_data = vec![None; module.data.len()];
    for i in 0..module.data.len() {
        let data = &module.data[i];
        let value = match &data.init {
            Some(expr) => engine.eval_outside_routine(expr).ok(),
            None => engine.default_for_data(data),
        };
        engine.module_data[i] = value;
    }
    let values = exprs
        .iter()
        .map(|e| engine.eval_outside_routine(e).ok())
        .collect();
    (engine.module_data, values)
}

/// Why execution left a routine early.
pub(crate) enum Flow {
    /// A runtime failure; ends the run.
    Fatal(RunError),
    /// A RAPID error looking for a handler up the call chain.
    Raised { errno: Option<f64>, span: Span },
    /// Graceful program stop (`EXIT`, `Stop`).
    Stop,
}

pub(crate) fn fatal(message: impl Into<String>, span: Span) -> Flow {
    Flow::Fatal(RunError {
        message: message.into(),
        span,
    })
}

/// A fault an error handler can catch: its `ERR_*` number looks for a
/// handler up the call chain like a `RAISE` does.
pub(crate) fn raise(fault: Fault, span: Span) -> Flow {
    Flow::Raised {
        errno: rapid_sys::fault_errno(fault),
        span,
    }
}

/// Whether the instruction at `pc` is the head of a lowered compound
/// statement: a conditional jump (the condition of an IF, ELSEIF, WHILE,
/// FOR or TEST case) or a write to a compiler slot (a FOR counter or
/// bound, a TEST subject). TRYNEXT cannot simply continue after such an
/// instruction (see the `Step::TryNext` arm of [`Engine::step_once`]).
pub(crate) fn is_compound_head(instrs: &[Instr], pc: usize, slots: &[SlotIr]) -> bool {
    match instrs.get(pc).map(|i| &i.kind) {
        Some(InstrKind::JumpIfNot { .. }) => true,
        Some(InstrKind::Assign { place, .. }) => match place.base {
            SlotRef::Slot(i) => slots
                .get(i)
                .is_some_and(|s| s.origin != SlotOrigin::Declared),
            _ => false,
        },
        _ => false,
    }
}

/// For each step of the path [`Engine::resolve_place`] makes of `place`,
/// whether it is an array index (true) or a record component (false).
fn index_steps(place: &Place) -> Vec<bool> {
    let mut steps = Vec::new();
    for proj in &place.projections {
        match proj {
            Projection::Index(exprs) => steps.extend(exprs.iter().map(|_| true)),
            Projection::Component(_) => steps.push(false),
        }
    }
    steps
}

/// The flow for a projection step that is out of range: an array index
/// raises `ERR_OUTOFBND`; a record component out of range is a value of
/// the wrong shape, which no error handler can mend.
fn out_of_range(index_steps: &[bool], step: usize, span: Span) -> Flow {
    if index_steps.get(step).copied().unwrap_or(false) {
        raise(Fault::IndexOutOfBounds, span)
    } else {
        fatal("component out of range", span)
    }
}

/// Whether two poses agree to a tolerance far below motion precision.
fn pose_close(a: &Pose, b: &Pose) -> bool {
    (a.translation - b.translation).length() < 1e-6 && a.rotation.angle_between(b.rotation) < 1e-9
}

/// Format a number the way RAPID users expect (integers without `.0`).
pub(crate) fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{n:.0}")
    } else {
        format!("{n}")
    }
}

/// The error of a wait on signal `name` (now `cur`) for the value `want`
/// that nothing in the run can end.
pub(crate) fn wait_forever(name: &str, cur: f64, want: f64) -> String {
    format!(
        "signal {name} is {} and nothing in this run can make it {} — the program would wait \
         forever (give it a scripted input in the I/O tab or with io.at or io.react, or turn on \
         the automatic answer)",
        fmt_num(cur),
        fmt_num(want)
    )
}

pub(crate) fn fmt_value(v: &Value) -> String {
    match v {
        Value::Num(n) => fmt_num(*n),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        Value::Str(s) => s.clone(),
        Value::Aggregate(items) => {
            let inner: Vec<String> = items.iter().map(fmt_value).collect();
            format!("[{}]", inner.join(", "))
        }
    }
}

/// One routine invocation's storage. `routine` indexes
/// [`ModuleIr::routines`] (`usize::MAX` for the module-init pseudo-frame).
pub(crate) struct Frame {
    pub(crate) routine: usize,
    pub(crate) params: Vec<Option<Value>>,
    pub(crate) slots: Vec<Option<Value>>,
}

/// Where a by-reference argument writes back to, resolved in the caller.
pub(crate) struct WriteBack {
    param: usize,
    target: PlaceTarget,
    path: Vec<usize>,
    /// [`index_steps`] of the argument's place.
    index_steps: Vec<bool>,
}

/// A storage cell, relative to one frame.
pub(crate) enum PlaceTarget {
    ModuleData(usize),
    Param(usize),
    Slot(usize),
}

/// What an executed instruction asks the routine loop
/// ([`Engine::step_once`]) to do next.
pub(crate) enum Step {
    Next,
    Jump(usize),
    /// Enter routine `routine` of the module with its parameters bound;
    /// when it returns, its by-reference parameters are written back and
    /// this instruction is complete.
    Call {
        routine: usize,
        params: Vec<Option<Value>>,
        writebacks: Vec<WriteBack>,
    },
    Return(Option<Value>),
    Retry,
    TryNext,
    /// The instruction waits: the activation is blocked on it, with its
    /// program counter left on the instruction, until the wait is over
    /// (boxed, so that every other step stays small).
    Block(Box<Blocked>),
}

/// What the records of the execution log written now belong to: the
/// instruction that runs (set by the routine loop), or the move whose
/// records a planned chain writes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RecordAt {
    /// The routine, as an index into [`ModuleIr::routines`].
    pub(crate) routine: Option<u32>,
    /// The source range.
    pub(crate) span: Span,
    /// The virtual time (s) of the records, when it is not the
    /// interpreter's clock: the end of the move a chain's records are
    /// about.
    pub(crate) t: Option<f64>,
}

/// A cartesian move waiting in the look-ahead queue (fly-by blending).
struct QueuedMove {
    seg: Segment,
    flags: Option<ArcFlags>,
    /// "MoveL" or "MoveC", for the log.
    label: &'static str,
    name: String,
    span: Span,
    /// The whole instruction, for the execution marks.
    instr_span: Span,
    /// Programmed end TCP pose — the next segment chains from it.
    end_tcp: Pose,
    /// The tool of this move; a chain must share one.
    tcp_to_flange: Pose,
    /// The singularity mode this move is interpolated with
    /// ([`MotionSettings::sing_interpolation`]); a chain must share one.
    sing: SingMode,
    /// The routine of the move instruction, for its log records.
    routine: Option<u32>,
    /// The speed override the move was planned with (a fraction), for its
    /// execution mark.
    speed_override: f64,
}

/// A joint move waiting in the joint queue (fly-by between joint moves).
struct QueuedJoint {
    /// Where it goes and how: target joints, speed override, acceleration
    /// setting, zone radius and the least time it is to take.
    leg: JointLeg,
    /// "MoveJ" or "MoveAbsJ", for the log.
    label: &'static str,
    name: String,
    /// The whole instruction, for the execution marks.
    span: Span,
    /// The tool of this move (the TCP frame in the flange frame). A
    /// chain must share one: a zone is measured at its TCP.
    tframe: Pose,
    /// The routine of the move instruction, for its log records.
    routine: Option<u32>,
}

/// The log note for a zone between a joint move and a linear or circular
/// move.
const MIXED_CORNER_NOTE: &str = "a zone between a joint move and a linear or circular move runs \
                                 as a stop point (OpenStation does not blend mixed corners)";

/// What sets the time of a joint move, beyond the axis limits.
#[derive(Clone, Copy)]
enum JointPace {
    /// The speed data: the move is stretched until the straight line
    /// between its end points respects these speeds (mm/s, rad/s; A20).
    Chord { v_tcp: f64, v_ori: f64 },
    /// A time given in the instruction (`\T`): the move takes at least
    /// this long (s).
    Timed(f64),
}

/// An optional argument of a system procedure call, as given.
pub(crate) enum OptValue<'a> {
    /// `\Name` alone.
    Switch,
    /// `\Name := expression`.
    Expr(&'a ExprIr),
    /// `\Name ? parameter` with the parameter present: its value.
    Passed(Value),
}

/// One optional argument that is present in a call.
pub(crate) struct OptArg<'a> {
    pub(crate) name: &'a Name,
    pub(crate) value: OptValue<'a>,
    pub(crate) span: Span,
}

/// The arguments of a system procedure call, split for reading: the
/// positional ones in order, and the optional ones that are present. A
/// conditional argument (`\Name ? parameter`) is present exactly when the
/// calling routine's parameter is.
pub(crate) fn split_call_args<'a>(
    args: &'a [ArgIr],
    frame: &Frame,
) -> (Vec<&'a ExprIr>, Vec<OptArg<'a>>) {
    let mut positional = Vec::new();
    let mut optional = Vec::new();
    for arg in args {
        match arg {
            ArgIr::Positional(e) => positional.push(e),
            ArgIr::Named { name, value, span } => optional.push(OptArg {
                name,
                value: match value {
                    Some(e) => OptValue::Expr(e),
                    None => OptValue::Switch,
                },
                span: *span,
            }),
            ArgIr::Conditional { name, param, span } => {
                if let Some(Some(v)) = frame.params.get(*param) {
                    optional.push(OptArg {
                        name,
                        value: OptValue::Passed(v.clone()),
                        span: *span,
                    });
                }
            }
        }
    }
    (positional, optional)
}

/// The error for an optional argument a system procedure does not have;
/// `takes` says what it does have ("only \FinePointRamp").
pub(crate) fn unknown_option(proc_name: &str, takes: &str, opt: &OptArg<'_>) -> Flow {
    fatal(
        format!(
            "{proc_name} has no argument \\{} (it takes {takes})",
            opt.name.display
        ),
        opt.span,
    )
}

/// A switch argument (`\On`, `\Wrist`) must come without a value.
pub(crate) fn switch_only(proc_name: &str, opt: &OptArg<'_>) -> Result<(), Flow> {
    if matches!(opt.value, OptValue::Expr(_)) {
        return Err(fatal(
            format!("{proc_name} \\{} takes no value", opt.name.display),
            opt.span,
        ));
    }
    Ok(())
}

/// Whether `identity` (a lower-case procedure name) is one of the
/// instructions that only change the motion settings. They run between
/// zoned moves without ending the blend.
// ASSUMPTION: A-M3-5 — the new values apply from the next move queued;
// whether a real controller turns the point before such an instruction
// into a stop point is not documented (docs/decisions.md).
fn is_motion_setting(identity: &str) -> bool {
    matches!(
        identity,
        "accset" | "velset" | "pathacclim" | "singarea" | "confj" | "confl"
    )
}

/// Whether an instruction plays the motion queue before it runs. Anything
/// with an observable effect synchronizes with the queued moves first.
/// Pure logic (assignments, jumps, calls into the module) runs between
/// zoned moves without breaking the blend: the real controller even runs
/// it ahead of the motion (A28). The motion settings change what the
/// next queued move gets; the moves already queued keep theirs (A-M3-5).
/// A motion instruction decides for itself (see [`Engine::exec_motion`]).
pub(crate) fn flushes_first(kind: &InstrKind) -> bool {
    match kind {
        InstrKind::Assign { .. }
        | InstrKind::Jump { .. }
        | InstrKind::JumpIfNot { .. }
        | InstrKind::Return { .. }
        | InstrKind::Motion(_)
        | InstrKind::RetryFailed
        | InstrKind::SkipFailed
        | InstrKind::BindInterrupt { .. }
        | InstrKind::CallProcedure {
            callee: Callee::Routine(_),
            ..
        } => false,
        InstrKind::CallProcedure {
            callee: Callee::External(name),
            ..
        } => !is_motion_setting(&name.identity),
        _ => true,
    }
}

/// The interpreter's state for one loaded program: its data, the robot's
/// planned motion, the virtual clock and everything a run reports. The
/// stack of routine activations is not here: [`crate::machine`] steps
/// one, and a function called in an expression runs on one of its own.
///
/// It shares the program and the robot model and owns its options, so a
/// [`Machine`] can outlive the caller's borrows and move to another
/// thread.
pub(crate) struct Engine {
    pub(crate) module: Arc<ModuleIr>,
    pub(crate) robot: Arc<RobotModel>,
    pub(crate) opts: ExecOptions,
    pub(crate) module_data: Vec<Option<Value>>,
    /// The simulated I/O: signals, rules and the queue of events.
    pub(crate) io: IoState,
    /// Where the robot is at the end of the moves planned so far.
    pub(crate) joints: [f64; 6],
    /// The interpreter's time (s): the time the program is at. It moves
    /// with the instructions that take time (waits, the robot finishing a
    /// path) one event at a time (`machine.rs`).
    pub(crate) clock: f64,
    /// The end of the moves planned so far (s): when the robot is still on
    /// them, later than the clock.
    pub(crate) motion_until: f64,
    /// Most recent handled error number (RAPID `ERRNO`, kernel §7.1).
    pub(crate) errno: Option<f64>,
    /// The report log. Written only through [`Engine::record`], which
    /// keeps it and the execution log in step.
    pub(crate) log: Vec<String>,
    /// The execution log ([`crate::execlog`]).
    pub(crate) exec_log: ExecLog,
    /// What the records written now belong to.
    pub(crate) at: RecordAt,
    pub(crate) io_trace: Vec<IoEvent>,
    pub(crate) trajectory: Vec<TrajSample>,
    pub(crate) tcp_trace: Vec<TcpSample>,
    /// Queued zoned cartesian moves, blended into one path on flush.
    pending: Vec<QueuedMove>,
    /// Queued zoned joint moves, planned as one chain on flush. At most
    /// one of the two queues holds moves at any time: a move of the other
    /// kind plays the queue first.
    pending_joints: Vec<QueuedJoint>,
    /// The motion settings in force; the defaults when a run starts.
    pub(crate) settings: MotionSettings,
    pub(crate) instructions: u64,
    warned: Vec<String>,
    pub(crate) marks: Vec<ExecMark>,
    /// The marks of the motion instructions alone, in the order the moves
    /// start: what a motion pointer reads (the instruction the robot is
    /// executing, as distinct from the one the interpreter is at).
    pub(crate) motion_marks: Vec<ExecMark>,
    /// Singularity minima of the executed cartesian moves.
    pub(crate) closest: Vec<MoveClosest>,
    /// When each move of `closest` begins (s), entry for entry: a move of
    /// the program pointer keeps the moves the robot had begun
    /// (`machine.rs`).
    pub(crate) closest_from: Vec<f64>,
    /// The system retry counter: RETRYs since it was last reset. One per
    /// run, not one per handler ("an internal system counter",
    /// 3HAC050917-001 rev AC p. 620).
    pub(crate) retries: u32,
    /// The next number `BookErrNo` hands out.
    pub(crate) next_booked: f64,
    /// Empty stacks kept for the functions that expressions call
    /// ([`Engine::call_function`]): each call takes one and gives it back.
    pub(crate) spare_stacks: Vec<Vec<Activation>>,
    /// How many functions called in expressions are running inside one
    /// another on the thread's stack right now ([`Engine::call_function`]).
    pub(crate) fn_nest: usize,
    /// Whether this nest already runs on the thread of its own that a deep
    /// nest moves to (it holds the whole call depth: no second move).
    pub(crate) on_nest_stack: bool,
    /// The routines whose calls moved to a thread of their own in the
    /// current outermost evaluation: their later calls in it move at once
    /// (`Engine::call_function`). Emptied when the outermost call returns.
    pub(crate) nest_moved: Vec<usize>,
    /// How many threads deep nests have moved to in this run.
    #[cfg(test)]
    pub(crate) nest_threads: u32,
    /// The interrupts the program connected and ordered, and the queue of
    /// interrupts waiting for their trap routine (`interrupts.rs`).
    pub(crate) interrupts: Interrupts,
    /// The trap routines that ran, for the report.
    pub(crate) traps: Vec<TrapRun>,
    /// Every move runs as a stop point: the run is being stepped
    /// (`machine.rs`).
    pub(crate) stop_points: bool,
    /// An UNDO handler runs (the program pointer is being moved): no trap
    /// routine starts, and a motion instruction is refused (`machine.rs`).
    pub(crate) undoing: bool,
    /// How many instructions had been executed, and where the clock stood
    /// (s), when the run in progress began: the limits of
    /// [`ExecOptions::max_instructions`] and [`ExecOptions::max_virtual_s`]
    /// count from there. Both 0 for the first run of a program, so a run
    /// nobody acts on is limited as it always was (`machine.rs`).
    pub(crate) budget_from: u64,
    pub(crate) time_from: f64,
    /// The program's own temporary stop instruction stops the run (somebody
    /// is there to start it again); without it the instruction only writes
    /// its note (`machine.rs`).
    pub(crate) program_stops: bool,
    /// Such an instruction ran: the run stops before the next statement.
    pub(crate) stop_requested: bool,
}

impl Engine {
    /// An engine for a program the caller keeps: the program, the robot
    /// model and the options are copied.
    fn new(module: &ModuleIr, robot: &RobotModel, opts: &ExecOptions) -> Self {
        Self::shared(
            Arc::new(module.clone()),
            Arc::new(robot.clone()),
            opts.clone(),
        )
    }

    /// An engine for a shared program and robot model.
    pub(crate) fn shared(module: Arc<ModuleIr>, robot: Arc<RobotModel>, opts: ExecOptions) -> Self {
        let start_joints = opts.start_joints;
        let start_pos = fk::flange_pose(&robot, &start_joints).translation;
        let exec_log = ExecLog::new(opts.max_exec_records);
        let at = RecordAt {
            routine: None,
            span: module.span,
            t: None,
        };
        Self {
            module,
            robot,
            opts,
            module_data: Vec::new(),
            io: IoState::default(),
            joints: start_joints,
            clock: 0.0,
            motion_until: 0.0,
            errno: None,
            log: Vec::new(),
            exec_log,
            at,
            io_trace: Vec::new(),
            trajectory: vec![TrajSample {
                t: 0.0,
                joints: start_joints,
            }],
            tcp_trace: vec![TcpSample {
                t: 0.0,
                pos: start_pos,
            }],
            pending: Vec::new(),
            pending_joints: Vec::new(),
            settings: MotionSettings::default(),
            instructions: 0,
            warned: Vec::new(),
            marks: Vec::new(),
            motion_marks: Vec::new(),
            closest: Vec::new(),
            closest_from: Vec::new(),
            retries: 0,
            next_booked: rapid_sys::FIRST_BOOKED_ERRNO,
            spare_stacks: Vec::new(),
            fn_nest: 0,
            on_nest_stack: false,
            nest_moved: Vec::new(),
            #[cfg(test)]
            nest_threads: 0,
            interrupts: Interrupts::default(),
            traps: Vec::new(),
            stop_points: false,
            undoing: false,
            budget_from: 0,
            time_from: 0.0,
            program_stops: false,
            stop_requested: false,
        }
    }

    /// The virtual time (s) the run in progress may not pass: its time
    /// limit, counted from where the run began (for a first run, the limit
    /// itself, to the last bit).
    pub(crate) fn virtual_limit(&self) -> f64 {
        self.time_from + self.opts.max_virtual_s
    }

    /// How many moves wait in the look-ahead queues.
    pub(crate) fn queued_moves(&self) -> usize {
        self.pending.len() + self.pending_joints.len()
    }

    /// Forget the moves that wait in the look-ahead queues: the program
    /// pointer is moved, and the robot never starts them.
    pub(crate) fn drop_queued_moves(&mut self) {
        self.pending.clear();
        self.pending_joints.clear();
    }

    pub(crate) fn warn_once(&mut self, note: &str) {
        if !self.warned.iter().any(|w| w == note) {
            self.warned.push(note.to_owned());
            self.record(LogKind::Note, format!("note: {note}"));
        }
    }

    /// Write one line of the report log, and the same event into the
    /// execution log: at the interpreter's clock (or the time the record
    /// context names), for the routine and source range of the context.
    /// Every line of the report log goes through here.
    ///
    /// Without a time in the context a record is where the instruction
    /// that writes it is done ([`instruction_time`](Self::instruction_time)).
    pub(crate) fn record(&mut self, kind: LogKind, text: String) {
        let RecordAt { routine, span, t } = self.at;
        self.exec_log.push(LogRecord {
            t_us: micros_of(t.unwrap_or_else(|| self.instruction_time())),
            kind,
            routine,
            span,
            text: text.as_str().into(),
        });
        self.log.push(text);
    }

    /// [`record`](Self::record) at the clock, whatever the context says:
    /// an event of this instant.
    pub(crate) fn record_now(&mut self, kind: LogKind, text: String) {
        let context = self.at;
        self.at.t = Some(self.clock);
        self.record(kind, text);
        self.at = context;
    }

    /// Where the instruction that runs now is done: the end of what is
    /// planned, that is the clock or, for an instruction that has played a
    /// path (a note about its own target), the end of that path. A trap
    /// routine that runs while the robot is still on a path it did not
    /// plan is the exception: its instructions are done at the clock, the
    /// time of the interrupt (the path's end is later).
    pub(crate) fn instruction_time(&self) -> f64 {
        if self.interrupts.in_trap > 0 && self.motion_until <= self.interrupts.motion_at_trap {
            self.clock
        } else {
            self.planned_end()
        }
    }

    /// [`record`](Self::record) for an event at `span`: a run's error,
    /// which may point into another routine than the instruction that
    /// ran last (an error that came up from a function).
    pub(crate) fn record_at_span(&mut self, kind: LogKind, span: Span, text: String) {
        let context = self.at;
        let inside = |idx: Option<u32>| {
            let routine = self.module.routines.get(usize::try_from(idx?).ok()?)?;
            (routine.span.start <= span.start && span.end <= routine.span.end).then_some(idx)
        };
        let routine = inside(context.routine).unwrap_or_else(|| {
            self.module
                .routines
                .iter()
                .position(|r| r.span.start <= span.start && span.end <= r.span.end)
                .and_then(|i| u32::try_from(i).ok())
                .or(context.routine)
        });
        self.at = RecordAt {
            routine,
            span,
            t: context.t,
        };
        self.record(kind, text);
        self.at = context;
    }

    /// The `Exec` record of the instruction the context names, which
    /// starts to run now.
    pub(crate) fn record_exec(&mut self) {
        let RecordAt { routine, span, t } = self.at;
        self.exec_log
            .push_exec(micros_of(t.unwrap_or(self.clock)), routine, span);
    }

    /// Count one instruction and check what may end the run before it:
    /// the stop flag, the instruction budget and the time limit. Also
    /// publishes the clock for a progress display.
    pub(crate) fn budget(&mut self, span: Span) -> Result<(), Flow> {
        self.instructions += 1;
        if let Some(stop) = &self.opts.stop
            && stop.load(Ordering::Relaxed)
        {
            return Err(fatal(STOPPED.to_owned(), span));
        }
        if let Some(p) = &self.opts.progress_ms {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a progress display; the clock is finite and non-negative"
            )]
            p.store((self.clock.max(0.0) * 1000.0) as u64, Ordering::Relaxed);
        }
        if self.instructions - self.budget_from > self.opts.max_instructions {
            return Err(fatal(
                format!(
                    "instruction budget exceeded ({} instructions) — runaway loop?",
                    self.opts.max_instructions
                ),
                span,
            ));
        }
        if self.clock > self.virtual_limit() {
            return Err(fatal(
                format!(
                    "virtual time limit exceeded ({} s)",
                    self.opts.max_virtual_s
                ),
                span,
            ));
        }
        Ok(())
    }

    pub(crate) fn dim_size(
        &mut self,
        dim: &ExprIr,
        frame: &mut Frame,
        depth: usize,
    ) -> Option<usize> {
        let n = self.eval(dim, frame, depth).ok()?.as_num().ok()?;
        if n.fract() != 0.0 || n < 1.0 || n > 1e6 {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some(n as usize)
    }

    // ---- Instruction dispatch ------------------------------------------

    /// Run one instruction of the routine `frame` belongs to. The motion
    /// queue has been played first where the instruction asks for it
    /// ([`flushes_first`]; the routine loop does that as a step of its
    /// own). A call into the module is not run here: its arguments are
    /// bound and the loop is asked to enter the routine ([`Step::Call`]).
    /// `module` is the engine's program.
    pub(crate) fn exec_instr(
        &mut self,
        module: &ModuleIr,
        instr: &Instr,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<Step, Flow> {
        let span = instr.span;
        match &instr.kind {
            InstrKind::Assign { place, value } => {
                let v = self.eval(value, frame, depth)?;
                self.write_place(place, frame, v, depth)?;
                Ok(Step::Next)
            }
            InstrKind::Jump { to } => Ok(Step::Jump(*to)),
            InstrKind::JumpIfNot { cond, to } => {
                let c = self
                    .eval(cond, frame, depth)?
                    .as_bool()
                    .map_err(|e| fatal(e, cond.span()))?;
                Ok(if c { Step::Next } else { Step::Jump(*to) })
            }
            InstrKind::Return { value } => {
                let v = match value {
                    Some(e) => Some(self.eval(e, frame, depth)?),
                    None => None,
                };
                Ok(Step::Return(v))
            }
            InstrKind::CallProcedure { callee, args } => match callee {
                Callee::Routine(idx) => {
                    let (params, writebacks) =
                        self.bind_call(module, *idx, args, frame, depth, span)?;
                    Ok(Step::Call {
                        routine: *idx,
                        params,
                        writebacks,
                    })
                }
                Callee::External(name) => {
                    // A wait on a condition blocks the activation; every
                    // other system procedure completes at once.
                    if rapid_sys::is_waituntil(&name.identity) {
                        return self.exec_waituntil(args, frame, depth, span);
                    }
                    self.call_external_proc(name, args, frame, depth, span)?;
                    Ok(Step::Next)
                }
            },
            InstrKind::Motion(m) => {
                self.exec_motion(m, frame, depth, span)?;
                Ok(Step::Next)
            }
            InstrKind::SetSignal { signal, value } => {
                let (id, name) =
                    self.signal_ref(signal, rapid_sys::SET_RESET, &[SignalKind::Do])?;
                let v = match self.eval(value, frame, depth)? {
                    Value::Bool(b) => f64::from(u8::from(b)),
                    other => other.as_num().map_err(|e| fatal(e, value.span()))?,
                };
                self.program_write(id, &name, v);
                self.marks.push(ExecMark {
                    t_start: self.clock,
                    t_end: self.clock,
                    span,
                    speed_override: None,
                });
                Ok(Step::Next)
            }
            InstrKind::InvertSignal { signal } => {
                let (id, name) =
                    self.signal_ref(signal, rapid_sys::INVERT_DO, &[SignalKind::Do])?;
                let v = if self.io.value(id) == 0.0 { 1.0 } else { 0.0 };
                self.program_write(id, &name, v);
                // Like every other instruction that changes a signal, it
                // marks when it did (it did not before M4-a2a).
                self.marks.push(ExecMark {
                    t_start: self.clock,
                    t_end: self.clock,
                    span,
                    speed_override: None,
                });
                Ok(Step::Next)
            }
            InstrKind::WaitSignal {
                signal,
                expected,
                extras,
            } => {
                // The IR has one wait for both RAPID instructions (WaitDI
                // on a signaldi, WaitDO on a signaldo), so either digital
                // kind is accepted here.
                let (id, name) = self.signal_ref(
                    signal,
                    rapid_sys::WAIT_DI_DO,
                    &[SignalKind::Di, SignalKind::Do],
                )?;
                let want = match self.eval(expected, frame, depth)? {
                    Value::Bool(b) => f64::from(u8::from(b)),
                    other => other.as_num().map_err(|e| fatal(e, expected.span()))?,
                };
                // \MaxTime, \TimeFlag, \ErrorNumber, \TimeOutSignal, ...
                // (rapid_sys.rs reads them; machine.rs does what running
                // out of time means).
                let opts = self.wait_options(WaitOp::Signal, extras, frame, depth, span)?;
                if self.begin_wait(WaitOp::Signal, &opts, frame, depth, span)? {
                    return Ok(Step::Next);
                }
                if (self.io.value(id) - want).abs() < 1e-9 {
                    self.wait_met_now(&opts, frame, depth)?;
                    return Ok(Step::Next);
                }
                // The automatic answer (A30), for a signal no scripted
                // input sets: the simulated cell gives the awaited value
                // after its response time. A value a digital signal does
                // not take (0 or 1, io::check_value) gets no answer: the
                // simulated cell never writes a value its signal cannot
                // hold.
                let digital = want == 0.0 || want == 1.0;
                let answer_after = match self.io.answer_s {
                    Some(delay) if !self.io.sig(id).is_some_and(|s| s.rule_target) => {
                        if digital {
                            let delay = if delay.is_finite() {
                                delay.max(0.0)
                            } else {
                                0.0
                            };
                            let token = self.io.token();
                            if let Some(sig) = self.io.sig_mut(id) {
                                sig.pending_answer = token;
                            }
                            self.io.schedule(
                                self.clock + delay,
                                EventKind::Answer {
                                    sig: id,
                                    value: want,
                                    token,
                                    name: name.clone(),
                                },
                            );
                            Some(delay)
                        } else {
                            self.warn_once(&format!(
                                "the wait on {name} for {} gets no simulated answer: a digital \
                                 signal is 0 or 1",
                                fmt_num(want)
                            ));
                            None
                        }
                    }
                    _ => None,
                };
                let deadline = self.wait_deadline(&opts);
                Ok(Step::Block(Box::new(Blocked {
                    kind: WaitKind::Signal {
                        sig: id,
                        want,
                        name,
                        answer_after,
                    },
                    since: self.clock,
                    deadline,
                    span,
                    due: false,
                    opts,
                })))
            }
            InstrKind::WaitTime { seconds, extras } => {
                for extra in extras {
                    if let ArgIr::Named { name, .. } = extra {
                        // \InPos: the robot stands still already, as
                        // every wait plays the motion queue and waits for
                        // the robot first.
                        if !rapid_sys::is_in_pos(&name.identity) {
                            self.warn_once(&format!(
                                "wait option \\{} is ignored (v1)",
                                name.display
                            ));
                        }
                    }
                }
                let s = self
                    .eval(seconds, frame, depth)?
                    .as_num()
                    .map_err(|e| fatal(e, seconds.span()))?;
                if !s.is_finite() || s < 0.0 {
                    return Err(fatal("WaitTime needs a non-negative time", span));
                }
                self.marks.push(ExecMark {
                    t_start: self.clock,
                    t_end: self.clock + s,
                    span,
                    speed_override: None,
                });
                Ok(Step::Block(Box::new(Blocked {
                    kind: WaitKind::Time { seconds: s },
                    since: self.clock,
                    deadline: self.clock + s,
                    span,
                    due: false,
                    opts: WaitOpts::default(),
                })))
            }
            InstrKind::RaiseError { code } => {
                let errno = match code {
                    Some(e) => {
                        let n = self
                            .eval(e, frame, depth)?
                            .as_num()
                            .map_err(|err| fatal(err, e.span()))?;
                        if !self.raisable(n) {
                            // Kernel p. 74: the number "must represent an
                            // integer value ... in the range from 1 to 90";
                            // RAISE p. 581: ERR_ILLRAISE "Error number in
                            // RAISE is out of range."
                            return Err(raise(Fault::IllegalRaise, span));
                        }
                        Some(n)
                    }
                    None => None,
                };
                Err(Flow::Raised { errno, span })
            }
            InstrKind::RetryFailed => Ok(Step::Retry),
            InstrKind::SkipFailed => Ok(Step::TryNext),
            InstrKind::ExitProgram => {
                self.record(LogKind::End, "EXIT".to_owned());
                Err(Flow::Stop)
            }
            InstrKind::BindInterrupt { interrupt, handler } => {
                self.connect_interrupt(module, interrupt, handler, frame, depth, span)?;
                Ok(Step::Next)
            }
        }
    }

    /// Connect a new interrupt number to a trap routine and write it into
    /// the interrupt variable (the kernel's connect statement,
    /// 3HAC050946-001 rev L p. 78: it "allocates an interrupt number,
    /// assigns it to a variable or parameter (connect target) and connects
    /// it to a trap routine"). A variable that holds a connected number
    /// already is `ERR_ALRDYCNT`, and a connection past the most numbers
    /// connected at one time is `ERR_INOMAX` (3HAC050917-001 rev AC
    /// pp. 163-164, intnum p. 1688: "limited to 100").
    fn connect_interrupt(
        &mut self,
        module: &ModuleIr,
        interrupt: &Place,
        handler: &Callee,
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let trap = match handler {
            Callee::Routine(idx) => match module.routines.get(*idx) {
                Some(r) if matches!(r.kind, RoutineKindIr::EventHandler) => *idx,
                Some(r) => {
                    return Err(fatal(rapid_sys::connect_not_a_trap(&r.name.display), span));
                }
                None => return Err(fatal("call to a routine that does not exist", span)),
            },
            Callee::External(name) => {
                return Err(fatal(
                    rapid_sys::connect_trap_not_found(&name.display),
                    span,
                ));
            }
        };
        let held = self
            .read_place(interrupt, frame, depth)?
            .as_num()
            .map_err(|e| fatal(rapid_sys::connect_target_not_a_number(&e), interrupt.span))?;
        if self.interrupts.connected(held).is_some() {
            return Err(raise(Fault::InterruptAlreadyConnected, span));
        }
        if self.interrupts.connected_count() >= MAX_CONNECTED {
            return Err(raise(Fault::NoMoreInterrupts, span));
        }
        // ASSUMPTION: A-M4-U8 - the numbers are 1, 2, 3, ... in the order
        // of the connections of a run, and a deleted one is not given out
        // again (the manuals give no scheme; docs/decisions.md, package
        // M4-b1a).
        let Some(id) = self.interrupts.connect(trap) else {
            return Err(raise(Fault::NoMoreInterrupts, span));
        };
        if let Err(flow) = self.write_place(interrupt, frame, Value::Num(f64::from(id)), depth) {
            self.interrupts.delete(f64::from(id));
            return Err(flow);
        }
        Ok(())
    }

    // ---- Calls -----------------------------------------------------------

    /// Bind the arguments of a call to routine `idx` of `module` (the
    /// engine's program) in the caller's frame: the callee's parameter
    /// values, and where its by-reference parameters write back to when
    /// it returns ([`Self::write_back`]).
    pub(crate) fn bind_call(
        &mut self,
        module: &ModuleIr,
        idx: usize,
        args: &[ArgIr],
        caller: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(Vec<Option<Value>>, Vec<WriteBack>), Flow> {
        let Some(routine) = module.routines.get(idx) else {
            return Err(fatal("call to a routine that does not exist", span));
        };
        if matches!(routine.kind, RoutineKindIr::EventHandler) {
            return Err(fatal(
                format!("'{}' is a TRAP and cannot be called", routine.name.display),
                span,
            ));
        }
        let mut params: Vec<Option<Value>> = vec![None; routine.params.len()];
        let mut writebacks: Vec<WriteBack> = Vec::new();
        let mut positional = args.iter().filter_map(|a| match a {
            ArgIr::Positional(e) => Some(e),
            _ => None,
        });
        for (p_idx, param) in routine.params.iter().enumerate() {
            let arg_expr: Option<&ExprIr> = match param.optionality {
                Optionality::Required => {
                    let Some(e) = positional.next() else {
                        return Err(fatal(
                            format!(
                                "missing required argument '{}' for '{}'",
                                param.name.display, routine.name.display
                            ),
                            span,
                        ));
                    };
                    Some(e)
                }
                Optionality::Optional { .. } => {
                    let mut found: Option<Option<&ExprIr>> = None;
                    for a in args {
                        match a {
                            ArgIr::Named { name, value, .. }
                                if name.identity == param.name.identity =>
                            {
                                found = Some(value.as_ref());
                            }
                            ArgIr::Conditional {
                                name, param: src, ..
                            } if name.identity == param.name.identity => {
                                if caller.params.get(*src).is_some_and(Option::is_some) {
                                    params[p_idx] = caller.params[*src].clone();
                                }
                                found = Some(None);
                            }
                            _ => {}
                        }
                    }
                    match found {
                        None => None,
                        Some(None) => {
                            if params[p_idx].is_none() && matches!(param.ty, TypeRef::Flag) {
                                params[p_idx] = Some(Value::Bool(true));
                            }
                            None
                        }
                        Some(Some(e)) => Some(e),
                    }
                }
            };
            if let Some(expr) = arg_expr {
                let v = self.eval(expr, caller, depth)?;
                if param.mode == PassMode::ByRef {
                    // By-ref needs a data object; remember where to copy
                    // back. ASSUMPTION: A22 — copy-in/copy-out, not true
                    // aliasing (docs/decisions.md).
                    let ExprIr::Load { place } = expr else {
                        return Err(fatal(
                            format!(
                                "argument for by-reference parameter '{}' must be a data \
                                 object",
                                param.name.display
                            ),
                            expr.span(),
                        ));
                    };
                    if let SlotRef::ModuleData(di) = &place.base
                        && let Some(d) = module.data.get(*di)
                        && d.storage == Storage::Constant
                    {
                        return Err(fatal(
                            format!(
                                "CONST '{}' cannot be passed to by-reference parameter '{}'",
                                d.name.display, param.name.display
                            ),
                            expr.span(),
                        ));
                    }
                    let (target, path) = self.resolve_place(place, caller, depth)?;
                    writebacks.push(WriteBack {
                        param: p_idx,
                        target,
                        path,
                        index_steps: index_steps(place),
                    });
                }
                params[p_idx] = Some(v);
            }
        }
        Ok((params, writebacks))
    }

    /// A called routine has returned with the parameter values
    /// `final_params`: copy its by-reference parameters back into the
    /// caller's data (A22). `span` is the call.
    pub(crate) fn write_back(
        &mut self,
        writebacks: &[WriteBack],
        final_params: &[Option<Value>],
        caller: &mut Frame,
        span: Span,
    ) -> Result<(), Flow> {
        for wb in writebacks {
            if let Some(Some(v)) = final_params.get(wb.param) {
                self.write_resolved(
                    &wb.target,
                    &wb.path,
                    &wb.index_steps,
                    v.clone(),
                    caller,
                    span,
                )?;
            }
        }
        Ok(())
    }

    /// Whether a program may `RAISE` the number `n`: an integer from 1 to
    /// 90 (kernel p. 74), or a number `BookErrNo` booked in this run
    /// ("It is also possible to book an error number outside the range
    /// 1-90 with the instruction BookErrNo", RAISE p. 580).
    pub(crate) fn raisable(&self, n: f64) -> bool {
        n.fract() == 0.0
            && ((rapid_sys::RAISE_MIN..=rapid_sys::RAISE_MAX).contains(&n)
                || (rapid_sys::FIRST_BOOKED_ERRNO..self.next_booked).contains(&n))
    }

    fn call_external_proc(
        &mut self,
        name: &Name,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        if let Some(proc) = rapid_sys::sys_proc(&name.identity) {
            return self.call_sys_proc(proc, args, frame, depth, span);
        }
        match name.identity.as_str() {
            // The motion settings (keep this list equal to
            // `is_motion_setting`): the instruction spelling and the
            // argument reading are here, the state and its rules in
            // `motion_settings`.
            "accset" => self.exec_accset(args, frame, depth, span),
            "velset" => self.exec_velset(args, frame, depth, span),
            "pathacclim" => self.exec_pathacclim(args, frame, depth, span),
            "singarea" => self.exec_singarea(args, frame, span),
            "confj" => self.exec_conf("ConfJ", args, frame, span),
            "confl" => self.exec_conf("ConfL", args, frame, span),
            other => Err(fatal(
                format!("procedure '{other}' is not available in the virtual controller yet"),
                span,
            )),
        }
    }

    // ---- Motion settings -------------------------------------------------

    /// A required numeric argument of a system procedure; `what` names it
    /// in the error.
    pub(crate) fn num_arg(
        &mut self,
        e: &ExprIr,
        what: &str,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<f64, Flow> {
        self.eval(e, frame, depth)?
            .as_num()
            .map_err(|err| fatal(format!("{what}: {err}"), e.span()))
    }

    /// A required boolean argument of a system procedure.
    fn bool_arg(
        &mut self,
        e: &ExprIr,
        what: &str,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<bool, Flow> {
        self.eval(e, frame, depth)?
            .as_bool()
            .map_err(|err| fatal(format!("{what}: {err}"), e.span()))
    }

    /// The number an optional argument carries; `what` names it in the
    /// error (for example `AccSet \FinePointRamp`).
    pub(crate) fn opt_num(
        &mut self,
        arg: &OptArg<'_>,
        what: &str,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<f64, Flow> {
        let (value, span) = match &arg.value {
            OptValue::Expr(e) => (self.eval(e, frame, depth)?, e.span()),
            OptValue::Passed(v) => (v.clone(), arg.span),
            OptValue::Switch => {
                return Err(fatal(
                    format!(
                        "{what} needs a number (write \\{}:=<number>)",
                        arg.name.display
                    ),
                    arg.span,
                ));
            }
        };
        value
            .as_num()
            .map_err(|err| fatal(format!("{what}: {err}"), span))
    }

    /// `AccSet Acc Ramp [\FinePointRamp]` (3HAC050917-001 rev AC
    /// pp. 27–28): the acceleration of the moves executed from here on.
    fn exec_accset(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        let [acc, ramp] = positional.as_slice() else {
            return Err(fatal(
                "AccSet takes two numbers, Acc and Ramp (percent), and the optional \
                 \\FinePointRamp",
                span,
            ));
        };
        let acc = self.num_arg(acc, "AccSet Acc", frame, depth)?;
        let ramp = self.num_arg(ramp, "AccSet Ramp", frame, depth)?;
        let mut fine_point_ramp = None;
        for opt in &optional {
            if opt.name.identity != "finepointramp" {
                return Err(unknown_option("AccSet", "only \\FinePointRamp", opt));
            }
            fine_point_ramp = Some(self.opt_num(opt, "AccSet \\FinePointRamp", frame, depth)?);
        }
        let adjusted = self
            .settings
            .set_acceleration(acc, ramp, fine_point_ramp)
            .map_err(|e| {
                let message = match e {
                    AccelError::Accel(v) => format!("AccSet Acc must be a number, got {v}"),
                    AccelError::Ramp(v) => format!("AccSet Ramp must be a number, got {v}"),
                    AccelError::FinePointRamp(v) => format!(
                        "AccSet \\FinePointRamp must be above 0 and at most 100 (percent), \
                         got {}",
                        fmt_num(v)
                    ),
                };
                fatal(message, span)
            })?;
        if adjusted.accel_raised {
            self.warn_once("AccSet: an Acc below 20 is used as 20 (percent)");
        }
        if adjusted.ramp_raised {
            self.warn_once("AccSet: a Ramp below 10 is used as 10 (percent)");
        }
        if adjusted.lowered_to_100 {
            self.warn_once("AccSet: a value above 100 is used as 100 (percent, A-M3-4)");
        }
        if !self.settings.ramps_are_default() {
            self.warn_once(
                "AccSet Ramp / FinePointRamp are recorded but not modelled (no jerk limit, \
                 A-M3-4)",
            );
        }
        Ok(())
    }

    /// `VelSet Override Max` (p. 1022). Recorded, not modelled: the run
    /// goes on at the programmed speeds, and the log says so.
    fn exec_velset(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        if let Some(opt) = optional.first() {
            return Err(unknown_option("VelSet", "no optional arguments", opt));
        }
        let [override_pct, max_tcp] = positional.as_slice() else {
            return Err(fatal(
                "VelSet takes two numbers, Override (percent) and Max (mm/s)",
                span,
            ));
        };
        let override_pct = self.num_arg(override_pct, "VelSet Override", frame, depth)?;
        let max_tcp = self.num_arg(max_tcp, "VelSet Max", frame, depth)?;
        self.settings.recorded.velocity = Some(VelocityRecord {
            override_pct,
            max_tcp,
        });
        self.warn_once("VelSet is recorded but not modelled: speeds run as programmed");
        Ok(())
    }

    /// `PathAccLim AccLim [\AccMax] DecelLim [\DecelMax]` (pp. 517–519).
    /// Recorded, not modelled: the path acceleration stays at the planning
    /// value, and the log says so when a limit was asked for.
    fn exec_pathacclim(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        let [limit_accel, limit_decel] = positional.as_slice() else {
            return Err(fatal(
                "PathAccLim takes AccLim and DecelLim (TRUE or FALSE), each with an \
                 optional limit in m/s2 (\\AccMax, \\DecelMax)",
                span,
            ));
        };
        let limit_accel = self.bool_arg(limit_accel, "PathAccLim AccLim", frame, depth)?;
        let limit_decel = self.bool_arg(limit_decel, "PathAccLim DecelLim", frame, depth)?;
        let mut accel_max = None;
        let mut decel_max = None;
        for opt in &optional {
            match opt.name.identity.as_str() {
                "accmax" => {
                    accel_max = Some(self.opt_num(opt, "PathAccLim \\AccMax", frame, depth)?);
                }
                "decelmax" => {
                    decel_max = Some(self.opt_num(opt, "PathAccLim \\DecelMax", frame, depth)?);
                }
                _ => {
                    return Err(unknown_option(
                        "PathAccLim",
                        "only \\AccMax and \\DecelMax",
                        opt,
                    ));
                }
            }
        }
        let record = PathAccelRecord {
            limit_accel,
            accel_max,
            limit_decel,
            decel_max,
        };
        self.settings.recorded.path_accel = Some(record);
        // `PathAccLim FALSE, FALSE` is the default state, which is what
        // runs: nothing to report.
        if record.limits_anything() {
            self.warn_once(
                "PathAccLim is recorded but not modelled: path acceleration runs at the \
                 planning value",
            );
        }
        Ok(())
    }

    /// `SingArea [\Wrist] | [\LockAxis4] | [\Off]` (pp. 733–734). "If none
    /// of the arguments are specified the system will be set to \Off."
    /// `\Wrist` and `\LockAxis4` are recorded and run as `\Off` (A-M3-7).
    fn exec_singarea(&mut self, args: &[ArgIr], frame: &Frame, span: Span) -> Result<(), Flow> {
        const FORMS: &str = "one of \\Wrist, \\LockAxis4 or \\Off";
        let (positional, optional) = split_call_args(args, frame);
        if !positional.is_empty() || optional.len() > 1 {
            return Err(fatal(format!("SingArea takes {FORMS}"), span));
        }
        let mode = match optional.first() {
            None => SingMode::Off,
            Some(opt) => {
                switch_only("SingArea", opt)?;
                match opt.name.identity.as_str() {
                    "off" => SingMode::Off,
                    "wrist" => SingMode::Wrist,
                    "lockaxis4" => SingMode::LockAxis4,
                    _ => return Err(unknown_option("SingArea", FORMS, opt)),
                }
            }
        };
        self.settings.sing = mode;
        match mode {
            SingMode::Off => {}
            SingMode::Wrist => self.warn_once(
                "SingArea \\Wrist is recorded; linear and circular moves are interpolated \
                 as \\Off (A-M3-7)",
            ),
            SingMode::LockAxis4 => self.warn_once(
                "SingArea \\LockAxis4 is recorded; linear and circular moves are \
                 interpolated as \\Off (A-M3-7)",
            ),
        }
        Ok(())
    }

    /// `ConfJ [\On] | [\Off]` and `ConfL [\On] | [\Off]` (pp. 158–161).
    /// `ConfJ` decides how a `MoveJ` picks its solution; `ConfL` is
    /// recorded (linear and circular moves are not supervised here).
    fn exec_conf(
        &mut self,
        proc_name: &str,
        args: &[ArgIr],
        frame: &Frame,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        if !positional.is_empty() || optional.len() > 1 {
            return Err(fatal(format!("{proc_name} takes \\On or \\Off"), span));
        }
        let on = match optional.first() {
            // ConfL: "If the argument \On (or no argument) is used"
            // (p. 160).
            // ASSUMPTION: A-M3-15 — ConfJ without an argument is read the
            // same way, as \On; the pages on file do not say it for ConfJ
            // (docs/decisions.md).
            None => true,
            Some(opt) => {
                switch_only(proc_name, opt)?;
                match opt.name.identity.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err(unknown_option(proc_name, "\\On or \\Off", opt)),
                }
            }
        };
        if proc_name == "ConfJ" {
            self.settings.conf_joint = on;
        } else {
            self.settings.conf_linear = on;
        }
        Ok(())
    }

    /// The joints of a `MoveJ` target with the configuration control off
    /// (`ConfJ \Off`): "the robot cannot switch main axis configuration -
    /// it will search for a solution with the same main axis configuration
    /// as the current one, but it moves to the closest wrist configuration
    /// for axes 4 and 6" (3HAC050917-001 rev AC pp. 158–159). `None` when
    /// the pose has no in-limit solution at all.
    // ASSUMPTION: A-M3-9 — the manual does not define "main axis
    // configuration". Taken as the two arm bits of cfx: the wrist centre
    // in front of or behind axis 1 (4) and the elbow (2), as
    // `ik::conf_data` numbers them (A17). Among the in-limit solutions
    // that keep both, the one nearest the current axes is used; when none
    // keeps them, the nearest solution of all, with a note in the log
    // (docs/decisions.md).
    fn solve_keeping_the_arm(&mut self, flange: &Pose) -> Result<Option<[f64; 6]>, ik::IkError> {
        const ARM_BITS: i32 = 0b110;
        // The axes the move starts from: the end of the joint move queued
        // before it, if one is waiting.
        let seed = self.joint_queue_end();
        let Some(current) = ik::conf_data(&self.robot, &seed) else {
            // A robot family without configuration numbering: nearest.
            return Ok(ik::nearest_to_seed(&self.robot, flange, &seed)?.map(|s| s.joints));
        };
        let all = ik::solve_flange_seeded(&self.robot, flange, Some(&seed))?;
        let mut best: Option<(f64, [f64; 6])> = None;
        for sol in &all.solutions {
            if sol.conf.cfx & ARM_BITS != current.cfx & ARM_BITS {
                continue;
            }
            // The solver returns axes 4 and 6 within half a turn of zero;
            // the closest wrist can be a whole turn further.
            for k4 in [-1.0, 0.0, 1.0] {
                for k6 in [-1.0, 0.0, 1.0] {
                    let mut joints = sol.joints;
                    joints[3] += k4 * std::f64::consts::TAU;
                    joints[5] += k6 * std::f64::consts::TAU;
                    if !self.robot.limits[3].contains(joints[3])
                        || !self.robot.limits[5].contains(joints[5])
                    {
                        continue;
                    }
                    let dist: f64 = joints
                        .iter()
                        .zip(seed.iter())
                        .map(|(a, b)| (a - b) * (a - b))
                        .sum();
                    if best.as_ref().is_none_or(|(d, _)| dist < *d) {
                        best = Some((dist, joints));
                    }
                }
            }
        }
        if let Some((_, joints)) = best {
            return Ok(Some(joints));
        }
        let nearest = ik::nearest_to_seed(&self.robot, flange, &seed)?;
        if nearest.is_some() {
            self.warn_once(
                "ConfJ \\Off: no solution of a MoveJ target keeps the arm's current \
                 configuration; the nearest one was used",
            );
        }
        Ok(nearest.map(|s| s.joints))
    }

    // ---- Motion ----------------------------------------------------------
    /// How many cartesian moves may queue before a forced flush.
    const LOOKAHEAD: usize = 50;

    #[allow(clippy::too_many_lines)]
    fn exec_motion(
        &mut self,
        m: &MotionIr,
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        // Speed, time and zone given in the instruction itself (`\V`, `\T`,
        // `\Z`; 3HAC050917-001 rev AC, MoveL p. 463). Every other option
        // is passed over with a note.
        let (_, options) = split_call_args(&m.extras, frame);
        let mut opt_v = None;
        let mut opt_t = None;
        let mut opt_z = None;
        for opt in &options {
            match opt.name.identity.as_str() {
                "v" => {
                    let v = self.opt_num(opt, "\\V", frame, depth)?;
                    if !(v.is_finite() && v > 0.0) {
                        return Err(fatal(
                            format!("\\V must be a TCP speed above 0 mm/s, got {}", fmt_num(v)),
                            opt.span,
                        ));
                    }
                    opt_v = Some(v);
                }
                "t" => {
                    let t = self.opt_num(opt, "\\T", frame, depth)?;
                    if !(t.is_finite() && t > 0.0) {
                        return Err(fatal(
                            format!("\\T must be a time above 0 s, got {}", fmt_num(t)),
                            opt.span,
                        ));
                    }
                    opt_t = Some(t);
                }
                "z" => {
                    let z = self.opt_num(opt, "\\Z", frame, depth)?;
                    if !(z.is_finite() && z >= 0.0) {
                        return Err(fatal(
                            format!(
                                "\\Z must be a zone radius of 0 mm or more, got {}",
                                fmt_num(z)
                            ),
                            opt.span,
                        ));
                    }
                    opt_z = Some(z);
                }
                _ => {
                    if !matches!(opt.value, OptValue::Passed(_)) {
                        self.warn_once(&format!(
                            "motion option \\{} is ignored (v1)",
                            opt.name.display
                        ));
                    }
                }
            }
        }
        // The syntax allows one of the two: `Speed [\V] | [\T]` (p. 466).
        if opt_v.is_some() && opt_t.is_some() {
            return Err(fatal(
                "a move takes \\V or \\T, not both (\\V gives the TCP speed, \\T the time of \
                 the whole move)",
                span,
            ));
        }
        // Tool: default tool0.
        let tool_value = match &m.tool {
            Some(e) => self.eval(e, frame, depth)?,
            None => sysdata::lookup("tool0").unwrap_or(Value::Aggregate(Vec::new())),
        };
        let tool =
            value::decode_tooldata(&tool_value).map_err(|e| fatal(format!("tool: {e}"), span))?;
        if !tool.robhold {
            return Err(fatal(
                "stationary tools are not supported yet (robhold FALSE)",
                span,
            ));
        }
        // Work object: default wobj0.
        let wobj_value = match &m.workobject {
            Some(e) => self.eval(e, frame, depth)?,
            None => sysdata::lookup("wobj0").unwrap_or(Value::Aggregate(Vec::new())),
        };
        let wobj = value::decode_wobjdata(&wobj_value)
            .map_err(|e| fatal(format!("work object: {e}"), span))?;
        if wobj.robhold {
            return Err(fatal(
                "robot-held work objects are not supported yet (robhold TRUE)",
                span,
            ));
        }
        if !wobj.ufprog {
            return Err(fatal(
                "coordinated (movable) user frames are not supported yet (ufprog FALSE)",
                span,
            ));
        }
        // Speed and zone.
        let speed_value = self.eval(&m.speed, frame, depth)?;
        let speed = value::decode_speeddata(&speed_value)
            .map_err(|e| fatal(format!("speed: {e}"), m.speed.span()))?;
        let ovr = self.opts.speed_override.clamp(1e-3, 1.0);
        // `\V` "is then substituted for the corresponding velocity
        // specified in the speed data" (p. 463); the run's speed override
        // applies to it as to the speed data.
        let v_tcp = opt_v.unwrap_or(speed.v_tcp) * ovr;
        let v_ori = speed.v_ori_deg.to_radians() * ovr;
        // `\T`: the time of the whole move, stretched by the override
        // like the speeds.
        let timed = opt_t.map(|t| t / ovr);
        // A timed move takes at least its time, so one that cannot end
        // inside the run's time limit is refused here, before a path that
        // long is planned and sampled (a time of days would otherwise be
        // sampled in full first and only then run into the limit). Joint
        // moves that wait in the queue come before it and take at least
        // their own times.
        if let Some(t) = timed
            && self.clock + self.queued_joint_time() + t > self.virtual_limit()
        {
            return Err(fatal(
                format!(
                    "virtual time limit exceeded ({} s): this move is timed to take {} s (\\T)",
                    self.opts.max_virtual_s,
                    fmt_num(t)
                ),
                span,
            ));
        }
        let zone_value = self.eval(&m.zone, frame, depth)?;
        let zone = match opt_z {
            // `\Z` is "substituted for the corresponding zone specified
            // in the zone data" (p. 463): the TCP zone radius. The
            // reorientation radius the zone data writes is then kept at
            // or above it (A-M3-14).
            Some(z) => value::decode_zonedata_with_tcp_zone(&zone_value, z),
            None => value::decode_zonedata(&zone_value),
        }
        .map_err(|e| fatal(format!("zone: {e}"), m.zone.span()))?;
        if opt_z.is_some() && zone.fine {
            self.warn_once(
                "\\Z on a stop point changes nothing: the point stays a stop point (A-M3-14)",
            );
        }
        // The acceleration setting in force when the instruction is
        // executed (AccSet) goes with the move.
        let accel_scale = self.settings.accel_scale();
        let pace = match timed {
            Some(t) => JointPace::Timed(t),
            None => JointPace::Chord { v_tcp, v_ori },
        };
        let target_name = expr_display_name(&m.target, &self.module);

        match m.kind {
            MotionKind::JointAbsolute | MotionKind::Joint => {
                // A joint move ends a chain of linear and circular moves:
                // a zone on the last of them is a mixed corner and runs
                // as a stop point.
                if self.pending.last().is_some_and(|q| q.seg.zone_mm > 0.0) {
                    self.warn_once(MIXED_CORNER_NOTE);
                }
                self.flush_cartesian()?;
                // A chain of joint moves shares one tool (a zone is
                // measured at its TCP); another tool plays the queue
                // first, as it does for linear moves.
                if let Some(last) = self.pending_joints.last()
                    && !pose_close(&last.tframe, &tool.tframe)
                {
                    self.flush_joints()?;
                }
                let (to, label) = if matches!(m.kind, MotionKind::JointAbsolute) {
                    let to = self.jointtarget_joints(&m.target, frame, depth, &target_name)?;
                    (to, "MoveAbsJ")
                } else {
                    let (tcp, robconf) = self.motion_target(&m.target, frame, depth, &wobj)?;
                    let flange = tcp.compose(tool.tframe.inverse());
                    let to =
                        self.robtarget_joints(&flange, robconf, &target_name, m.target.span())?;
                    (to, "MoveJ")
                };
                // The move starts where the queue ends: at the fly-by
                // point of the joint move before it, or where the robot
                // is.
                let from = self.joint_queue_end();
                let zone_mm = if zone.fine { 0.0 } else { zone.pzone_tcp };
                self.pending_joints.push(QueuedJoint {
                    leg: JointLeg {
                        to,
                        speed_scale: ovr,
                        accel_scale,
                        zone_mm,
                        stretch_to: Some(self.joint_move_time(&from, &to, pace)),
                    },
                    label,
                    name: target_name,
                    span,
                    tframe: tool.tframe,
                    routine: self.at.routine,
                });
                // A stop point plays the queue. A fly-by point waits for
                // the next instruction: only another joint move can be
                // blended into it (A-M3-12). While the run is stepped,
                // every move is played at once, as a stop point.
                if zone_mm <= 0.0
                    || self.pending_joints.len() >= Self::LOOKAHEAD
                    || self.stop_points
                {
                    self.flush_joints()?;
                }
            }
            MotionKind::Linear | MotionKind::Circular => {
                // A linear or circular move ends a chain of joint moves:
                // the zone on the last of them is a mixed corner and
                // runs as a stop point.
                if !self.pending_joints.is_empty() {
                    self.warn_once(MIXED_CORNER_NOTE);
                    self.flush_joints()?;
                }
                let tcp_to_flange = tool.tframe.inverse();
                // A chain shares one tool and one singularity mode;
                // a change of either flushes first. (Every mode is
                // interpolated as off today, A-M3-7, so the mode never
                // differs yet.)
                let sing = self.settings.sing_interpolation();
                if let Some(last) = self.pending.last()
                    && (!pose_close(&last.tcp_to_flange, &tcp_to_flange) || last.sing != sing)
                {
                    self.flush_motion()?;
                }
                let to_tcp = self.motion_tcp_target(&m.target, frame, depth, &wobj)?;
                let start_tcp = match self.pending.last() {
                    Some(q) => q.end_tcp,
                    None => path::tcp_pose(&self.robot, &self.joints, &tcp_to_flange),
                };
                let zone_mm = if zone.fine { 0.0 } else { zone.pzone_tcp };
                // The tool turns in the reorientation zone of the point
                // (§3.102: `pzone_ori`, `zone_ori`); a stop point has
                // none (its sizes decode as 0).
                let ori_zone = (zone.pzone_ori, zone.zone_ori_deg.to_radians());
                let (seg, flags, label) = match m.kind {
                    MotionKind::Linear => (
                        Segment::line(&start_tcp, &to_tcp, v_tcp, v_ori, zone_mm)
                            .with_reorientation_zone(ori_zone.0, ori_zone.1),
                        None,
                        "MoveL",
                    ),
                    _ => {
                        let Some(via) = &m.via else {
                            return Err(fatal("MoveC without a circle point", span));
                        };
                        let cir_tcp = self.motion_tcp_target(via, frame, depth, &wobj)?;
                        let (seg, flags) =
                            Segment::arc(&start_tcp, &cir_tcp, &to_tcp, v_tcp, v_ori, zone_mm)
                                .map_err(|e| {
                                    fatal(format!("MoveC {target_name}: {e}"), m.target.span())
                                })?;
                        (
                            seg.with_reorientation_zone(ori_zone.0, ori_zone.1),
                            Some(flags),
                            "MoveC",
                        )
                    }
                };
                let mut seg = seg.with_accel_scale(accel_scale);
                // A zero-length move (same point, new orientation) cannot
                // blend; it runs as its own path.
                let length = seg.geometry.length();
                let zero_len = length < 0.01;
                if let Some(t) = timed {
                    // `\T`: "The speed data is computed under the
                    // assumption that the speed is constant during the
                    // movement" (p. 463): the programmed length and the
                    // tool's turn, each over the time. With ramps the
                    // move then takes a little longer than the time
                    // given, as the manual says it does from or to a
                    // stop point. A move without length keeps its TCP
                    // speed (there is nothing for it to act on), and one
                    // without a turn its reorientation speed.
                    if !zero_len {
                        seg.v_tcp = length / t;
                    }
                    let turn = seg.turned_angle();
                    if turn > 1e-9 {
                        seg.v_ori = turn / t;
                    }
                }
                if zero_len {
                    self.flush_motion()?;
                }
                self.pending.push(QueuedMove {
                    seg,
                    flags,
                    label,
                    name: target_name,
                    span: m.target.span(),
                    instr_span: span,
                    end_tcp: to_tcp,
                    tcp_to_flange,
                    sing,
                    routine: self.at.routine,
                    speed_override: ovr,
                });
                // ASSUMPTION: S5 (plan brief m4-services) - while the run
                // is stepped, every move runs as a stop point; how fly-by
                // points behave in step mode is not stated in the manuals
                // read (docs/decisions.md, package M4-c4).
                if zone.fine
                    || zero_len
                    || self.pending.len() >= Self::LOOKAHEAD
                    || self.stop_points
                {
                    self.flush_motion()?;
                }
            }
        }
        Ok(())
    }

    /// Play every queued move: the robot finishes what it was told to do
    /// before anything with an observable effect happens. At most one of
    /// the two queues holds moves.
    pub(crate) fn flush_motion(&mut self) -> Result<(), Flow> {
        self.flush_cartesian()?;
        self.flush_joints()
    }

    /// The joints a `MoveAbsJ` goes to (rad), each inside its working
    /// range.
    fn jointtarget_joints(
        &mut self,
        target: &ExprIr,
        frame: &mut Frame,
        depth: usize,
        target_name: &str,
    ) -> Result<[f64; 6], Flow> {
        let tv = self.eval(target, frame, depth)?;
        let deg = value::decode_jointtarget(&tv)
            .map_err(|e| fatal(format!("target: {e}"), target.span()))?;
        let mut to = [0.0; 6];
        for (i, d) in deg.iter().enumerate() {
            let rad = d.to_radians();
            if !self.robot.limits[i].contains(rad) {
                return Err(fatal(
                    format!(
                        "{target_name}: axis {} at {}° is outside its working range",
                        i + 1,
                        fmt_num(*d)
                    ),
                    target.span(),
                ));
            }
            to[i] = rad;
        }
        Ok(to)
    }

    /// The joints a `MoveJ` to the flange pose `flange` goes to (rad):
    /// the programmed configuration `robconf` with `ConfJ \On`, the
    /// arm's own with `ConfJ \Off`. The axes the solutions are compared
    /// with are the ones the move starts from ([`Self::joint_queue_end`]).
    fn robtarget_joints(
        &mut self,
        flange: &Pose,
        robconf: [f64; 4],
        target_name: &str,
        span: Span,
    ) -> Result<[f64; 6], Flow> {
        if self.settings.conf_joint {
            // A joint move goes to the programmed configuration
            // (3HAC050917-001 §3.20); linear and circular moves keep the
            // arm's current one along the path.
            #[allow(clippy::cast_possible_truncation)]
            let want = ik::ConfData {
                cf1: robconf[0].round() as i32,
                cf4: robconf[1].round() as i32,
                cf6: robconf[2].round() as i32,
                cfx: robconf[3].round() as i32,
            };
            let seed = self.joint_queue_end();
            let sol = ik::solve_with_conf(&self.robot, flange, &seed, want)
                .map_err(|e| fatal(format!("{target_name}: {e}"), span))?;
            let Some((sol, matched)) = sol else {
                return Err(self.reach_error(flange, target_name, span));
            };
            match matched {
                ik::ConfMatch::Exact => {}
                ik::ConfMatch::Arm => self.warn_once(
                    "a MoveJ target's axis-4/axis-6 quadrant could not be matched; \
                     the arm configuration (cfx, cf1) is as programmed",
                ),
                ik::ConfMatch::Nearest => self.warn_once(
                    "a MoveJ target's programmed configuration has no in-limit \
                     solution in this model; the nearest configuration was used",
                ),
            }
            Ok(sol.joints)
        } else {
            // ConfJ \Off: the programmed configuration is not used; the
            // arm keeps the one it is in.
            let sol = self
                .solve_keeping_the_arm(flange)
                .map_err(|e| fatal(format!("{target_name}: {e}"), span))?;
            let Some(joints) = sol else {
                return Err(self.reach_error(flange, target_name, span));
            };
            Ok(joints)
        }
    }

    /// The axes the next joint move starts from: the target of the last
    /// queued joint move (its fly-by point, which the robot only passes
    /// near), or where the robot is.
    fn joint_queue_end(&self) -> [f64; 6] {
        self.pending_joints.last().map_or(self.joints, |q| q.leg.to)
    }

    /// The least time the queued joint moves take together (s).
    fn queued_joint_time(&self) -> f64 {
        self.pending_joints
            .iter()
            .filter_map(|q| q.leg.stretch_to)
            .sum()
    }

    /// The least time a joint move from `from` to `to` is to take (s):
    /// what the speed data asks for over the straight line between its
    /// end points (A20), or the time given in the instruction (`\T`).
    /// The axis limits and `AccSet` keep the last word: "If the robot
    /// cannot keep this speed during the whole movement … the actual
    /// movement time will be larger than the programmed time"
    /// (3HAC050917-001 rev AC p. 463). In a chain of zoned joint moves
    /// the time holds for each move, from the middle of one corner to
    /// the middle of the next (A-M3-16, `kine::motion`).
    fn joint_move_time(&self, from: &[f64; 6], to: &[f64; 6], pace: JointPace) -> f64 {
        match pace {
            JointPace::Chord { v_tcp, v_ori } => {
                let from_pose = fk::flange_pose(&self.robot, from);
                let to_pose = fk::flange_pose(&self.robot, to);
                let dist = (to_pose.translation - from_pose.translation).length();
                let angle = from_pose.rotation.angle_between(to_pose.rotation);
                (dist / v_tcp).max(angle / v_ori)
            }
            JointPace::Timed(t) => t,
        }
    }

    /// Plan and play every queued joint move as one chain
    /// ([`motion::plan_joint_chain`]): synchronized joint moves with
    /// their trapezoid profiles, axis accelerations scaled by each move's
    /// acceleration setting (`AccSet`), each taking at least its time
    /// ([`Self::joint_move_time`]). A fly-by point between two of them is
    /// rounded (A-M3-12); the last move ends in a stop. One move alone is
    /// the plain synchronized move.
    fn flush_joints(&mut self) -> Result<(), Flow> {
        if self.pending_joints.is_empty() {
            return Ok(());
        }
        let moves = std::mem::take(&mut self.pending_joints);
        let legs: Vec<JointLeg> = moves.iter().map(|q| q.leg).collect();
        let tframe = moves[0].tframe;
        let chain = motion::plan_joint_chain(
            &self.robot,
            &self.joints,
            &legs,
            tframe.translation,
            self.opts.sample_dt,
        )
        .map_err(|e| {
            // The planner refuses a chain as a whole and does not say for
            // which move. The move at fault is the first whose own
            // numbers it cannot take: a least time that is not finite (a
            // speed so low that the time of the move overflows) or a
            // target that is not. Where no move stands out, the first one
            // stands for the chain.
            let at_fault = moves
                .iter()
                .find(|q| {
                    !(q.leg.to.iter().all(|j| j.is_finite())
                        && q.leg.stretch_to.is_none_or(f64::is_finite))
                })
                .unwrap_or(&moves[0]);
            fatal(
                format!("{} {}: {e}", at_fault.label, at_fault.name),
                at_fault.span,
            )
        })?;
        // The chain starts where the robot is free: at the clock, or at
        // the end of a path played before it in the same instruction.
        let start = self.planned_end();
        for s in chain.samples.iter().skip(1) {
            self.trajectory.push(TrajSample {
                t: start + s.t,
                joints: s.joints,
            });
            self.tcp_trace.push(TcpSample {
                t: start + s.t,
                pos: fk::flange_pose(&self.robot, &s.joints)
                    .compose(tframe)
                    .translation,
            });
        }
        if let Some(last) = moves.last() {
            self.joints = last.leg.to;
        }
        // The robot is on this chain until its end; the clock gets there
        // through the activation's wait for the robot (`machine.rs`).
        self.motion_until = start + chain.duration;
        let context = self.at;
        let mut prev_t = 0.0;
        for (i, q) in moves.iter().enumerate() {
            let end_t = chain
                .seg_end_times
                .get(i)
                .copied()
                .unwrap_or(chain.duration);
            // The move's records: when it ends, at its instruction.
            self.at = RecordAt {
                routine: q.routine,
                span: q.span,
                t: Some(start + end_t),
            };
            let mark = ExecMark {
                t_start: start + prev_t,
                t_end: start + end_t,
                span: q.span,
                speed_override: Some(q.leg.speed_scale),
            };
            self.marks.push(mark);
            self.motion_marks.push(mark);
            let mut line = format!(
                "{} {}: {:.3} s (t={:.3} s)",
                q.label,
                q.name,
                end_t - prev_t,
                start + end_t
            );
            // As for linear moves: a zone into a following joint move is
            // a fly-by point when the planner rounded it, and is logged
            // as a stop when it left no corner (the TCP hardly moves on
            // one of the two moves).
            let zoned = q.leg.zone_mm > 0.0 && i + 1 < moves.len();
            let stopped = chain.stop_after.get(i).copied().unwrap_or(true);
            if zoned && !stopped {
                line.push_str(", fly-by");
            } else if zoned {
                line.push_str(", zone run as a stop point");
            }
            self.record(LogKind::Move, line);
            prev_t = end_t;
        }
        self.at = context;
        Ok(())
    }

    /// Plan and play every queued cartesian move as one blended path.
    fn flush_cartesian(&mut self) -> Result<(), Flow> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let moves = std::mem::take(&mut self.pending);
        let segments: Vec<Segment> = moves.iter().map(|q| q.seg).collect();
        let mut opts = PathOptions::new(&self.robot, self.opts.sample_dt);
        opts.tcp_to_flange = moves[0].tcp_to_flange;
        let plan = path::plan_path(&self.robot, self.joints, &segments, &opts).map_err(|e| {
            let seg_idx = match e {
                PathError::PointsTooClose { segment }
                | PathError::Unreachable { segment, .. }
                | PathError::NoInLimitSolution { segment, .. } => segment,
                PathError::Invalid => 0,
                _ => 0,
            };
            let q = &moves[seg_idx.min(moves.len() - 1)];
            fatal(format!("{} {}: {e}", q.label, q.name), q.span)
        })?;
        let start = self.planned_end();
        for s in plan.samples.iter().skip(1) {
            self.trajectory.push(TrajSample {
                t: start + s.t,
                joints: s.joints,
            });
        }
        for (s, p) in plan.samples.iter().zip(&plan.tcp).skip(1) {
            self.tcp_trace.push(TcpSample {
                t: start + s.t,
                pos: *p,
            });
        }
        if let Some(last) = plan.samples.last() {
            self.joints = last.joints;
        }
        self.motion_until = start + plan.duration;
        let context = self.at;
        let mut prev_t = 0.0;
        for (i, q) in moves.iter().enumerate() {
            let end_t = plan.seg_end_times.get(i).copied().unwrap_or(plan.duration);
            // The move's records (its line and its notes): when it ends,
            // at its instruction.
            self.at = RecordAt {
                routine: q.routine,
                span: q.instr_span,
                t: Some(start + end_t),
            };
            let mark = ExecMark {
                t_start: start + prev_t,
                t_end: start + end_t,
                span: q.instr_span,
                speed_override: Some(q.speed_override),
            };
            self.marks.push(mark);
            self.motion_marks.push(mark);
            // A zone into a following move is a fly-by point only when the
            // planner blended it; one it had to plan as a stop (the path
            // turns straight back there, A-M3-13) is logged as that.
            let zoned = q.seg.zone_mm > 0.0 && i + 1 < moves.len();
            let stopped = plan.stop_after.get(i).copied().unwrap_or(true);
            let mut line = format!(
                "{} {}: {:.3} s (t={:.3} s)",
                q.label,
                q.name,
                end_t - prev_t,
                start + end_t
            );
            if zoned && !stopped {
                line.push_str(", fly-by");
            } else if zoned {
                line.push_str(", zone run as a stop point");
            }
            // An axis at its speed limit slows the stretch where it binds,
            // so the note belongs to that move alone (to every move when
            // the whole path had to be slowed). Below 5 ms it would print
            // as "+0.00 s" and is left out.
            if let Some(delay) = plan.joint_speed_delay(i)
                && delay >= 0.005
            {
                line.push_str(&format!(", held back by joint speed +{delay:.2} s"));
            }
            self.record(LogKind::Move, line);
            if let Some(c) = plan.closest.get(i) {
                self.report_closest(q, c, &plan.samples, start);
                self.closest_from.push(mark.t_start);
            }
            if let Some(flags) = &q.flags {
                if flags.collinear {
                    self.record(
                        LogKind::Note,
                        format!(
                            "note: MoveC {}: collinear points — executed as a linear \
                             movement (3HAC050917-001 §1.145)",
                            q.name
                        ),
                    );
                } else {
                    if flags.sweep.to_degrees() > 240.0 {
                        self.warn_once(
                            "a MoveC sweeps more than 240° — a controller with 'Restrict \
                             placing of circle points' = Yes would refuse it",
                        );
                    }
                    if flags.cir_fraction < 0.25 || flags.cir_fraction > 0.75 {
                        self.warn_once(
                            "a MoveC circle point lies outside 25–75% of the arc — a \
                             controller with 'Restrict placing of circle points' = Yes \
                             would refuse it, and accuracy suffers near the limits",
                        );
                    }
                }
            }
            prev_t = end_t;
        }
        self.at = context;
        Ok(())
    }

    /// Keep how close the executed move `q` came to each singularity
    /// (`c`, times from the path start `start`), and write a note for
    /// each kind it came nearer than the default limits
    /// ([`ik::SingularityLimits`]: 2°, 50 mm, 2°).
    fn report_closest(
        &mut self,
        q: &QueuedMove,
        c: &path::SegmentClosest,
        samples: &[kine::motion::LinearSample],
        start: f64,
    ) {
        let absolute = |(d, t): (f64, f64)| (d, start + t);
        let entry = MoveClosest {
            span: q.instr_span,
            label: q.label,
            target: q.name.clone(),
            wrist: absolute(c.wrist),
            shoulder: absolute(c.shoulder),
            elbow: absolute(c.elbow),
        };
        let limits = ik::SingularityLimits::default();
        for kind in ik::SingularityKind::ALL {
            let (distance, local_t) = c.of(kind);
            if !limits.is_near(kind, distance) {
                continue;
            }
            // The posture at the minimum's time words the note.
            let joints = path::joints_at(samples, local_t);
            let what = singularity_text(&self.robot, kind, distance, joints.as_ref());
            self.record(
                LogKind::Note,
                format!(
                    "note: {} {}: {what} at t={:.3} s",
                    q.label,
                    q.name,
                    start + local_t
                ),
            );
        }
        self.closest.push(entry);
    }

    /// The TCP pose (robot base frame) for a cartesian motion target.
    fn motion_tcp_target(
        &mut self,
        target: &ExprIr,
        frame: &mut Frame,
        depth: usize,
        wobj: &value::Wobj,
    ) -> Result<Pose, Flow> {
        self.motion_target(target, frame, depth, wobj)
            .map(|(pose, _)| pose)
    }

    /// The TCP pose (robot base frame) and the programmed `robconf` of a
    /// cartesian motion target.
    fn motion_target(
        &mut self,
        target: &ExprIr,
        frame: &mut Frame,
        depth: usize,
        wobj: &value::Wobj,
    ) -> Result<(Pose, [f64; 4]), Flow> {
        let tv = self.eval(target, frame, depth)?;
        let rt = value::decode_robtarget(&tv)
            .map_err(|e| fatal(format!("target: {e}"), target.span()))?;
        let target_world = wobj.object_frame.compose(rt.pose());
        Ok((
            self.opts.base_pose.inverse().compose(target_world),
            rt.robconf,
        ))
    }

    fn reach_error(&self, flange: &Pose, target: &str, span: Span) -> Flow {
        let p = flange.translation;
        match ik::solve_flange(&self.robot, flange) {
            Ok(report) if report.reachable => fatal(
                format!(
                    "{target}: no configuration within joint limits reaches \
                     ({:.1}, {:.1}, {:.1}) mm",
                    p.x, p.y, p.z
                ),
                span,
            ),
            Ok(_) => fatal(
                format!(
                    "{target}: out of reach at ({:.1}, {:.1}, {:.1}) mm",
                    p.x, p.y, p.z
                ),
                span,
            ),
            Err(e) => fatal(format!("{target}: {e}"), span),
        }
    }

    // ---- Signals ---------------------------------------------------------

    /// The end of the moves planned so far: where a new path starts.
    pub(crate) fn planned_end(&self) -> f64 {
        self.clock.max(self.motion_until)
    }

    /// The signal an I/O instruction names: a plain signal name of one of
    /// the kinds `want` lists (a name outside the signal list has no kind
    /// and is taken for any). `op` names the instruction in messages.
    /// Returns the signal and its name as the instruction wrote it.
    pub(crate) fn signal_ref(
        &mut self,
        expr: &ExprIr,
        op: &str,
        want: &[SignalKind],
    ) -> Result<(SigId, String), Flow> {
        let ExprIr::Load { place } = expr else {
            return Err(fatal(
                format!("{op}: the signal must be a signal name"),
                expr.span(),
            ));
        };
        let SlotRef::External(name) = &place.base else {
            // A routine parameter that holds a signal, or the program's own
            // data: a signal variable connected to a signal at run time
            // (AliasIO).
            let message = if matches!(place.base, SlotRef::Param(_)) {
                rapid_sys::param_signal_not_yet(op)
            } else {
                rapid_sys::alias_signal_not_yet(op)
            };
            return Err(fatal(message, expr.span()));
        };
        if !place.projections.is_empty() {
            return Err(fatal(
                format!(
                    "{op}: signal {} has no components and is not an array",
                    name.display
                ),
                place.span,
            ));
        }
        let id = self.signal_named(name, place.span)?;
        if let Some(kind) = self.io.sig(id).and_then(|s| s.kind)
            && !want.contains(&kind)
        {
            return Err(fatal(
                rapid_sys::wrong_signal_kind(op, &name.display, kind, want),
                place.span,
            ));
        }
        Ok((id, name.display.clone()))
    }

    /// The signal `name` stands for, by the run's rule for names outside
    /// the signal list: refused, taken in with one note per name (the run
    /// has a list), or taken in silently (it has none).
    fn signal_named(&mut self, name: &Name, span: Span) -> Result<SigId, Flow> {
        let id = match self.io.lookup(&name.identity) {
            Some(id) => id,
            None => self.io.resolve(&name.display),
        };
        let Some(sig) = self.io.sig(id) else {
            return Err(fatal(
                format!("internal: signal {} has no state", name.display),
                span,
            ));
        };
        if !sig.listed {
            if self.io.refuse {
                return Err(fatal(
                    format!(
                        "signal {} is not in the signal list (add it to the signals, or check \
                         the spelling)",
                        name.display
                    ),
                    span,
                ));
            }
            if self.io.listed {
                // ASSUMPTION: A-M4-U20 - a name the list does not have is
                // taken as a digital signal starting at 0, so that a backup
                // whose EIO.cfg was read only in part keeps running
                // (docs/decisions.md, package M4-a2a).
                let note = format!(
                    "signal {} is not in the signal list: taken as a digital signal starting \
                     at 0",
                    sig.name
                );
                self.warn_once(&note);
            }
        }
        Ok(id)
    }

    /// A number or a boolean (TRUE is 1) for a signal value; `what` names
    /// it in the error.
    pub(crate) fn signal_value(
        &mut self,
        e: &ExprIr,
        what: &str,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<f64, Flow> {
        match self.eval(e, frame, depth)? {
            Value::Bool(b) => Ok(f64::from(u8::from(b))),
            other => {
                let v = other
                    .as_num()
                    .map_err(|err| fatal(format!("{what}: {err}"), e.span()))?;
                if v.is_finite() {
                    Ok(v)
                } else {
                    Err(fatal(format!("{what} is not a number"), e.span()))
                }
            }
        }
    }

    /// An instruction of the program sets signal `id` (`name` as it writes
    /// it) to `v`, now. Every such write is in the trace and the log, also
    /// one that leaves the value as it was (as before signals had a
    /// list); the scripted inputs that watch the signal answer a change
    /// only.
    pub(crate) fn program_write(&mut self, id: SigId, name: &str, v: f64) {
        // ASSUMPTION: A-M4-U5 - a write cancels the end of a pulse still
        // running on the signal. A-M4-U6 - it does not cancel a delayed
        // SetDO change: the manual names only "a new SetDO" for that
        // (docs/decisions.md, package M4-a2a).
        if let Some(sig) = self.io.sig_mut(id) {
            sig.pending_pulse = 0;
        }
        let changed = self.io.set(id, v, IoSource::Program);
        self.io_trace.push(IoEvent {
            t: self.clock,
            name: name.to_owned(),
            value: v,
            simulated: false,
            source: IoSource::Program,
        });
        self.record(
            LogKind::Io,
            format!("Set {name} := {} (t={:.3} s)", fmt_num(v), self.clock),
        );
        if changed {
            self.react(id, v);
        }
    }

    /// Somebody sets signal `id` to `v` by hand, now: the value, its entry
    /// in the trace (`name` as the signal is listed) and what the cell does
    /// in answer (the scripted inputs that watch the signal). The caller
    /// writes the record of the action. With `interrupts`, the interrupts
    /// ordered on the signal's edge are generated too. Returns whether the
    /// value changed; a value the signal has already changes nothing and
    /// is not traced.
    pub(crate) fn hand_write(&mut self, id: SigId, name: &str, v: f64, interrupts: bool) -> bool {
        if !self.io.set(id, v, IoSource::Forced) {
            return false;
        }
        self.io_trace.push(IoEvent {
            t: self.clock,
            name: name.to_owned(),
            value: v,
            simulated: IoSource::Forced.is_simulated(),
            source: IoSource::Forced,
        });
        for (after, target, value, rule) in self.io.rules_for(id, v) {
            self.io.schedule(
                self.clock + after,
                EventKind::Input {
                    sig: target,
                    value,
                    rule,
                },
            );
        }
        if interrupts && !self.interrupts.is_empty() {
            let generated = self.interrupts.on_change(id, v, self.clock);
            for (intno, what) in generated {
                self.note_generated(intno, what);
            }
        }
        true
    }

    /// An instruction sets `id` to `v` `delay` seconds from now, and the
    /// program goes on. A later delayed change of the same signal replaces
    /// this one.
    pub(crate) fn delayed_write(&mut self, id: SigId, name: &str, v: f64, delay: f64) {
        let token = self.io.token();
        if let Some(sig) = self.io.sig_mut(id) {
            sig.pending_delay = token;
        }
        self.io.schedule(
            self.clock + delay,
            EventKind::DelayedSet {
                sig: id,
                value: v,
                token,
                name: name.to_owned(),
            },
        );
    }

    /// Drop the delayed change still to come on `id`, if there is one.
    pub(crate) fn cancel_delayed(&mut self, id: SigId) {
        if let Some(sig) = self.io.sig_mut(id) {
            sig.pending_delay = 0;
        }
    }

    /// A pulse of `length` seconds on `id`: the signal is 1 from now and
    /// back to 0 at the end (a pulse already running ends at the new end
    /// instead). Returns whether the signal rose now.
    pub(crate) fn pulse(&mut self, id: SigId, name: &str, length: f64) -> bool {
        let token = self.io.token();
        if let Some(sig) = self.io.sig_mut(id) {
            sig.pending_pulse = token;
        }
        let rose = self.io.value(id) != 1.0;
        if rose {
            self.io.set(id, 1.0, IoSource::Pulse);
            self.io_trace.push(IoEvent {
                t: self.clock,
                name: name.to_owned(),
                value: 1.0,
                simulated: false,
                source: IoSource::Pulse,
            });
            self.record(
                LogKind::Io,
                format!(
                    "Set {name} := 1 (pulse of {} s, t={:.3} s)",
                    fmt_num(length),
                    self.clock
                ),
            );
            self.react(id, 1.0);
        }
        self.io.schedule(
            self.clock + length,
            EventKind::PulseEnd {
                sig: id,
                value: 0.0,
                token,
                name: name.to_owned(),
            },
        );
        rose
    }

    /// Signal `id` has changed to `v` now: queue the scripted inputs that
    /// answer the change, and generate the interrupts ordered on its edge.
    fn react(&mut self, id: SigId, v: f64) {
        for (after, target, value, rule) in self.io.rules_for(id, v) {
            self.io.schedule(
                self.clock + after,
                EventKind::Input {
                    sig: target,
                    value,
                    rule,
                },
            );
        }
        if !self.interrupts.is_empty() {
            // "The signal is edge-triggered upon changeover to 0 or 1"
            // (3HAC050917-001 rev AC pp. 322-324): only a change generates one.
            let generated = self.interrupts.on_change(id, v, self.clock);
            for (intno, what) in generated {
                self.note_generated(intno, what);
            }
        }
    }

    /// The log line of an interrupt just generated, when it does not start
    /// its trap routine at once: it waits in the queue because a trap
    /// routine runs ("Interrupts are always disabled during the evaluation
    /// of a trap routine", 3HAC050946-001 rev L p. 116) or interrupts are
    /// disabled (IDisable), or it is discarded because it sleeps (ISleep).
    fn note_generated(&mut self, intno: u32, what: Generated) {
        let line = match what {
            Generated::Queued if self.interrupts.in_trap > 0 || !self.interrupts.enabled => {
                rapid_sys::interrupt_queued_line(intno, self.clock)
            }
            Generated::Asleep => rapid_sys::interrupt_asleep_line(intno, self.clock),
            Generated::Queued | Generated::Nothing => return,
        };
        self.record_now(LogKind::Interrupt, line);
    }

    /// The hold sample at the end of a wait: from the clock on the robot
    /// stands where its planned moves end. Left out while the robot is
    /// still on a path (a wait inside a trap routine that interrupted a
    /// move): the path's own samples are there, and the trajectory's times
    /// never go back.
    pub(crate) fn hold_sample(&mut self) {
        if self.trajectory.last().is_none_or(|s| self.clock >= s.t) {
            self.trajectory.push(TrajSample {
                t: self.clock,
                joints: self.joints,
            });
        }
    }

    /// A change that no instruction makes now (an event): traced and
    /// logged only when the value really changes. `text` is the log line
    /// (none for the automatic answer, whose wait writes the line).
    fn event_change(
        &mut self,
        id: SigId,
        name: &str,
        v: f64,
        source: IoSource,
        text: Option<String>,
    ) {
        if !self.io.set(id, v, source) {
            return;
        }
        self.io_trace.push(IoEvent {
            t: self.clock,
            name: name.to_owned(),
            value: v,
            simulated: source.is_simulated(),
            source,
        });
        if let Some(text) = text {
            self.record(LogKind::Io, text);
        }
        self.react(id, v);
    }

    /// Apply one event of the queue, at the clock (its records are at the
    /// clock too, also while the robot is still on a path).
    pub(crate) fn apply_event(&mut self, event: Event) -> Result<(), Flow> {
        let context = self.at;
        self.at.t = Some(self.clock);
        let applied = self.apply_event_now(event);
        self.at = context;
        applied
    }

    fn apply_event_now(&mut self, event: Event) -> Result<(), Flow> {
        if self.io.count_at(event.t) > MAX_EVENTS_AT_ONE_INSTANT {
            return Err(fatal(
                format!(
                    "scripted inputs loop at t={:.3} s: more than {MAX_EVENTS_AT_ONE_INSTANT} \
                     signal changes at one instant (do two scripted inputs answer each other \
                     without a delay?)",
                    event.t
                ),
                self.at.span,
            ));
        }
        let t = self.clock;
        match event.kind {
            EventKind::Input { sig, value, rule } => {
                let name = self
                    .io
                    .sig(sig)
                    .map_or_else(String::new, |s| s.name.clone());
                let text = format!(
                    "Input {name} := {} (rule {rule}, t={t:.3} s)",
                    fmt_num(value)
                );
                self.event_change(sig, &name, value, IoSource::Rule(rule), Some(text));
            }
            EventKind::Answer {
                sig,
                value,
                token,
                name,
            } => {
                // Only the answer of the wait still waiting: a wait that a
                // delayed change, a pulse end or a scripted input ended
                // has cleared its token, and its answer does nothing.
                if let Some(s) = self.io.sig_mut(sig)
                    && s.pending_answer == token
                {
                    s.pending_answer = 0;
                    self.event_change(sig, &name, value, IoSource::Answer, None);
                }
            }
            EventKind::DelayedSet {
                sig,
                value,
                token,
                name,
            } => {
                if self.io.sig(sig).is_some_and(|s| s.pending_delay == token) {
                    self.cancel_delayed(sig);
                    let text = format!("Set {name} := {} (delayed, t={t:.3} s)", fmt_num(value));
                    self.event_change(sig, &name, value, IoSource::Delayed, Some(text));
                }
            }
            EventKind::PulseEnd {
                sig,
                value,
                token,
                name,
            } => {
                if let Some(s) = self.io.sig_mut(sig)
                    && s.pending_pulse == token
                {
                    s.pending_pulse = 0;
                    let text = format!("Set {name} := {} (pulse end, t={t:.3} s)", fmt_num(value));
                    self.event_change(sig, &name, value, IoSource::Pulse, Some(text));
                }
            }
            EventKind::Timer { id, token } => {
                // A timer of an interrupt deleted (or ordered anew) since it
                // started does nothing.
                if let Some(fired) = self.interrupts.on_timer(id, token, event.t) {
                    if let Some((next, token)) = fired.next {
                        self.io.schedule(next, EventKind::Timer { id, token });
                    }
                    self.note_generated(id, fired.generated);
                }
            }
        }
        Ok(())
    }

    /// A pulse on signal `id` (`name` as the program wrote it) that was
    /// running when the program pointer was moved ends now, with the
    /// value `v` its end would have given it.
    pub(crate) fn end_pulse_now(&mut self, id: SigId, v: f64, name: &str) {
        let text = format!(
            "Set {name} := {} (pulse ended by the program pointer move, t={:.3} s)",
            fmt_num(v),
            self.clock
        );
        self.event_change(id, name, v, IoSource::Pulse, Some(text));
    }

    /// A timed wait is over: the hold sample and the log line.
    pub(crate) fn end_wait_time(&mut self, seconds: f64) {
        self.hold_sample();
        self.record(
            LogKind::Wait,
            format!("WaitTime {} s (t={:.3} s)", fmt_num(seconds), self.clock),
        );
    }

    /// A wait on a signal that began at `since` is over (the signal has the
    /// awaited value): the hold sample, the mark and the log line, which
    /// says whether the automatic answer gave the value (A30).
    pub(crate) fn end_wait_signal(
        &mut self,
        sig: SigId,
        want: f64,
        name: &str,
        answer_after: Option<f64>,
        since: f64,
        span: Span,
    ) {
        self.hold_sample();
        self.marks.push(ExecMark {
            t_start: since,
            t_end: self.clock,
            span,
            speed_override: None,
        });
        // The wait is over, whatever ended it: its automatic answer, if it
        // has not come yet, never comes. An answer happens only while its
        // wait waits, so a last change by an answer is this wait's.
        let answered = match self.io.sig_mut(sig) {
            Some(s) => {
                s.pending_answer = 0;
                s.last_source == Some(IoSource::Answer)
            }
            None => false,
        };
        match answer_after {
            Some(delay) if answered => {
                self.warn_once(
                    "waits on inputs are answered by the simulated cell after its response \
                     time (A30)",
                );
                self.record(
                    LogKind::Wait,
                    format!(
                        "{}: simulated input after {} s (t={:.3} s)",
                        rapid_sys::wait_signal_label(name, want),
                        fmt_num(delay),
                        self.clock
                    ),
                );
            }
            _ => self.record(
                LogKind::Wait,
                format!(
                    "{}: {:.3} s (t={:.3} s)",
                    rapid_sys::wait_signal_label(name, want),
                    self.clock - since,
                    self.clock
                ),
            ),
        }
    }

    /// A note for every listed signal whose name is also predefined data:
    /// in an expression that name reads the data, "if other data with the
    /// same name is defined then these signals cannot be used"
    /// (3HAC050917-001 rev AC p. 1759).
    pub(crate) fn note_signal_names(&mut self) {
        let clashes: Vec<String> = self
            .io
            .sigs
            .iter()
            .filter(|s| {
                let identity = s.name.to_lowercase();
                s.listed
                    && (sysdata::lookup(&identity).is_some()
                        || rapid_sys::predefined(&identity).is_some())
            })
            .map(|s| s.name.clone())
            .collect();
        for name in clashes {
            self.warn_once(&format!(
                "signal {name} has the name of predefined data: in an expression the name reads \
                 the predefined data, not the signal"
            ));
        }
    }

    // ---- Places ----------------------------------------------------------

    /// Resolve a place to its storage cell and projection path (evaluated
    /// indices, component positions). Externals are rejected (they are
    /// read-only; reads go through [`Engine::read_place`]).
    fn resolve_place(
        &mut self,
        place: &Place,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<(PlaceTarget, Vec<usize>), Flow> {
        let module: &ModuleIr = &self.module;
        let routine = module.routines.get(frame.routine);
        let (target, mut ty): (PlaceTarget, TypeRef) = match &place.base {
            SlotRef::ModuleData(i) => {
                let Some(d) = module.data.get(*i) else {
                    return Err(fatal("reference to missing module data", place.span));
                };
                (PlaceTarget::ModuleData(*i), d.ty.clone())
            }
            SlotRef::Param(i) => {
                let ty = routine
                    .and_then(|r| r.params.get(*i))
                    .map_or(TypeRef::Unknown, |p| p.ty.clone());
                (PlaceTarget::Param(*i), ty)
            }
            SlotRef::Slot(i) => {
                let ty = routine
                    .and_then(|r| r.slots.get(*i))
                    .map_or(TypeRef::Unknown, |s| s.ty.clone());
                (PlaceTarget::Slot(*i), ty)
            }
            SlotRef::External(name) => {
                return Err(fatal(
                    format!(
                        "'{}' cannot be written or passed by reference (predefined or \
                         unknown data)",
                        name.display
                    ),
                    place.span,
                ));
            }
        };
        let mut path = Vec::new();
        for proj in &place.projections {
            match proj {
                Projection::Index(exprs) => {
                    for e in exprs {
                        let idx = self
                            .eval(e, frame, depth)?
                            .as_num()
                            .map_err(|err| fatal(err, e.span()))?;
                        if idx.fract() != 0.0 || !idx.is_finite() {
                            return Err(fatal(
                                format!("array index must be a positive integer, got {idx}"),
                                e.span(),
                            ));
                        }
                        if idx < 1.0 {
                            // Below the first element: out of the array's
                            // bounds, like an index past its end.
                            return Err(raise(Fault::IndexOutOfBounds, e.span()));
                        }
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        path.push(idx as usize - 1);
                    }
                }
                Projection::Component(comp) => {
                    let (pos, next_ty) = self
                        .component_index(&ty, comp)
                        .map_err(|e| fatal(e, place.span))?;
                    path.push(pos);
                    ty = next_ty;
                }
            }
        }
        Ok((target, path))
    }

    /// Component position and type within a (possibly aliased) record type.
    fn component_index(&self, ty: &TypeRef, comp: &Name) -> Result<(usize, TypeRef), String> {
        let module: &ModuleIr = &self.module;
        let mut name = match ty {
            TypeRef::Named(n) => n.clone(),
            TypeRef::Unknown => {
                return Err(format!(
                    "component '.{}' on a value whose type is not known here",
                    comp.display
                ));
            }
            other => {
                return Err(format!(
                    "component '.{}' on a non-record value ({other:?})",
                    comp.display
                ));
            }
        };
        for _ in 0..8 {
            if let Some(alias) = module.aliases.iter().find(|a| a.name.identity == name) {
                match &alias.target {
                    TypeRef::Named(n) => name = n.clone(),
                    other => {
                        return Err(format!(
                            "component '.{}' on alias to non-record {other:?}",
                            comp.display
                        ));
                    }
                }
            } else {
                break;
            }
        }
        if let Some(rec) = module.records.iter().find(|r| r.name.identity == name) {
            let Some(pos) = rec
                .components
                .iter()
                .position(|c| c.name.identity == comp.identity)
            else {
                return Err(format!(
                    "record '{}' has no component '{}'",
                    rec.name.display, comp.display
                ));
            };
            return Ok((pos, rec.components[pos].ty.clone()));
        }
        if let Some(shape) = value::builtin_record(&name) {
            let Some((pos, ty_name)) = shape.component(&comp.identity) else {
                return Err(format!("'{name}' has no component '{}'", comp.display));
            };
            return Ok((pos, TypeRef::Named(ty_name.to_owned())));
        }
        Err(format!("unknown record type '{name}'"))
    }

    pub(crate) fn read_place(
        &mut self,
        place: &Place,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<Value, Flow> {
        // Externals resolve against predefined system data, in this order:
        // ERRNO, INTNO, LONG_JMP_ALL_ERR (not supported), the motion data of
        // `sysdata`, the error and dionum constants of `rapid_sys`, then
        // the run's signals (predefined data wins: "if other data with the
        // same name is defined then these signals cannot be used",
        // 3HAC050917-001 rev AC p. 1759). Any other name is unknown, so a
        // misspelt variable never reads as a signal at 0.
        if let SlotRef::External(name) = &place.base {
            // ERRNO: the most recent error number (kernel §7.1).
            if name.identity == "errno" {
                if !place.projections.is_empty() {
                    return Err(fatal("ERRNO has no components", place.span));
                }
                let Some(n) = self.errno else {
                    return Err(fatal(
                        "ERRNO is not set (no error has been handled in this run)",
                        place.span,
                    ));
                };
                return Ok(Value::Num(n));
            }
            // INTNO: the number of the most recent interrupt (Kernel p. 117,
            // read only).
            if name.identity == rapid_sys::INTNO {
                if !place.projections.is_empty() {
                    return Err(fatal(rapid_sys::INTNO_HAS_NO_COMPONENTS, place.span));
                }
                let Some(n) = self.interrupts.intno else {
                    return Err(fatal(rapid_sys::INTNO_BEFORE_ANY_INTERRUPT, place.span));
                };
                return Ok(Value::Num(f64::from(n)));
            }
            if name.identity == rapid_sys::LONG_JMP_ALL_ERR {
                return Err(fatal(rapid_sys::LONG_JMP_NOT_YET, place.span));
            }
            let (v, type_name) = if let Some(v) = sysdata::lookup(&name.identity) {
                (v, sysdata::type_of(&name.identity).unwrap_or("num"))
            } else if let Some((v, type_name)) = rapid_sys::predefined(&name.identity) {
                if let Some(proj) = place.projections.first() {
                    let what = match proj {
                        Projection::Index(_) => "is not an array",
                        Projection::Component(_) => "has no components",
                    };
                    return Err(fatal(
                        format!("'{}' ({type_name}) {what}", name.display),
                        place.span,
                    ));
                }
                (v, type_name)
            } else if self.io.lookup(&name.identity).is_some() {
                // A signal in value context: its current value (p. 1759,
                // "the possibility to retrieve the value directly in the
                // program, if used in value context").
                let id = self.signal_named(name, place.span)?;
                if !place.projections.is_empty() {
                    return Err(fatal(
                        format!(
                            "signal {} has no components and is not an array",
                            name.display
                        ),
                        place.span,
                    ));
                }
                return Ok(Value::Num(self.io.value(id)));
            } else {
                return Err(fatal(
                    format!(
                        "unknown name '{}' — not module data and not predefined system data",
                        name.display
                    ),
                    place.span,
                ));
            };
            let mut ty = TypeRef::Named(type_name.to_owned());
            let mut cur = v;
            for proj in &place.projections {
                match proj {
                    Projection::Index(_) => {
                        return Err(fatal(
                            format!("'{}' is not an array", name.display),
                            place.span,
                        ));
                    }
                    Projection::Component(comp) => {
                        let (pos, next_ty) = self
                            .component_index(&ty, comp)
                            .map_err(|e| fatal(e, place.span))?;
                        let items = cur.as_aggregate().map_err(|e| fatal(e, place.span))?;
                        let Some(item) = items.get(pos) else {
                            return Err(fatal("component out of range", place.span));
                        };
                        cur = item.clone();
                        ty = next_ty;
                    }
                }
            }
            return Ok(cur);
        }
        let (target, path) = self.resolve_place(place, frame, depth)?;
        self.materialize(&target, frame, place.span)?;
        let root: &Value = match &target {
            PlaceTarget::ModuleData(i) => match self.module_data.get(*i).and_then(Option::as_ref) {
                Some(v) => v,
                None => return Err(fatal("missing module data", place.span)),
            },
            PlaceTarget::Param(i) => match frame.params.get(*i).and_then(Option::as_ref) {
                Some(v) => v,
                None => return Err(raise(Fault::ArgumentNotPresent, place.span)),
            },
            PlaceTarget::Slot(i) => match frame.slots.get(*i).and_then(Option::as_ref) {
                Some(v) => v,
                None => {
                    return Err(fatal(
                        "value is used before it has been given one",
                        place.span,
                    ));
                }
            },
        };
        let steps = index_steps(place);
        let mut cur = root;
        for (k, step) in path.iter().enumerate() {
            let items = cur.as_aggregate().map_err(|e| fatal(e, place.span))?;
            let Some(next) = items.get(*step) else {
                return Err(out_of_range(&steps, k, place.span));
            };
            cur = next;
        }
        Ok(cur.clone())
    }

    /// Give module data its default when it has none yet (lazy, so that
    /// unresolvable types only fail if actually used).
    fn materialize(
        &mut self,
        target: &PlaceTarget,
        _frame: &Frame,
        span: Span,
    ) -> Result<(), Flow> {
        if let PlaceTarget::ModuleData(i) = target
            && self.module_data.get(*i).is_some_and(Option::is_none)
        {
            // The declaration is read while the engine evaluates its
            // array sizes, so the program is held on its own here.
            let module = Arc::clone(&self.module);
            let Some(d) = module.data.get(*i) else {
                return Err(fatal("missing module data", span));
            };
            if let Some(v) = self.default_for_data(d) {
                self.module_data[*i] = Some(v);
            } else {
                return Err(fatal(
                    format!(
                        "'{}' is used before it has a value and its type has no default \
                         here",
                        d.name.display
                    ),
                    span,
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn write_place(
        &mut self,
        place: &Place,
        frame: &mut Frame,
        value: Value,
        depth: usize,
    ) -> Result<(), Flow> {
        match &place.base {
            SlotRef::ModuleData(i) => {
                if let Some(d) = self.module.data.get(*i)
                    && d.storage == Storage::Constant
                {
                    return Err(fatal(
                        format!("cannot assign to CONST '{}'", d.name.display),
                        place.span,
                    ));
                }
            }
            SlotRef::Slot(i) => {
                if let Some(s) = self
                    .module
                    .routines
                    .get(frame.routine)
                    .and_then(|r| r.slots.get(*i))
                    && s.storage == Storage::Constant
                {
                    return Err(fatal(
                        format!("cannot assign to CONST '{}'", s.name.display),
                        place.span,
                    ));
                }
            }
            _ => {}
        }
        let (target, path) = self.resolve_place(place, frame, depth)?;
        if path.is_empty() {
            // Whole-cell write: no need for an existing value.
            match &target {
                PlaceTarget::ModuleData(i) => {
                    if self.module_data.get(*i).is_none() {
                        return Err(fatal("missing module data", place.span));
                    }
                    self.module_data[*i] = Some(value);
                }
                PlaceTarget::Param(i) => {
                    // An optional parameter that was not passed cannot be
                    // written either: ERR_NOTPRES, as for a read (the
                    // assignment must not make it present).
                    let optional = self
                        .module
                        .routines
                        .get(frame.routine)
                        .and_then(|r| r.params.get(*i))
                        .is_some_and(|p| matches!(p.optionality, Optionality::Optional { .. }));
                    let Some(slot) = frame.params.get_mut(*i) else {
                        return Err(fatal("missing parameter", place.span));
                    };
                    if optional && slot.is_none() {
                        return Err(raise(Fault::ArgumentNotPresent, place.span));
                    }
                    *slot = Some(value);
                }
                PlaceTarget::Slot(i) => {
                    let Some(slot) = frame.slots.get_mut(*i) else {
                        return Err(fatal("missing routine slot", place.span));
                    };
                    *slot = Some(value);
                }
            }
            return Ok(());
        }
        self.materialize(&target, frame, place.span)?;
        let steps = index_steps(place);
        self.write_resolved(&target, &path, &steps, value, frame, place.span)
    }

    /// Write through a resolved (target, path), which must already exist.
    /// `steps` tells array indices from record components
    /// ([`index_steps`]).
    fn write_resolved(
        &mut self,
        target: &PlaceTarget,
        path: &[usize],
        steps: &[bool],
        value: Value,
        frame: &mut Frame,
        span: Span,
    ) -> Result<(), Flow> {
        let root: &mut Value = match target {
            PlaceTarget::ModuleData(i) => {
                match self.module_data.get_mut(*i).and_then(Option::as_mut) {
                    Some(v) => v,
                    None => return Err(fatal("missing module data", span)),
                }
            }
            PlaceTarget::Param(i) => match frame.params.get_mut(*i).and_then(Option::as_mut) {
                Some(v) => v,
                None => return Err(raise(Fault::ArgumentNotPresent, span)),
            },
            PlaceTarget::Slot(i) => match frame.slots.get_mut(*i).and_then(Option::as_mut) {
                Some(v) => v,
                None => {
                    return Err(fatal(
                        "value is written through before it has been given one",
                        span,
                    ));
                }
            },
        };
        let mut cur = root;
        for (k, step) in path.iter().enumerate() {
            let Value::Aggregate(items) = cur else {
                return Err(fatal("projection into a non-aggregate value", span));
            };
            let Some(next) = items.get_mut(*step) else {
                return Err(out_of_range(steps, k, span));
            };
            cur = next;
        }
        *cur = value;
        Ok(())
    }

    // ---- Defaults --------------------------------------------------------

    pub(crate) fn default_for_data(&mut self, data: &DataIr) -> Option<Value> {
        let mut sizes = Vec::new();
        for dim in &data.dims {
            let mut frame = Frame {
                routine: usize::MAX,
                params: Vec::new(),
                slots: Vec::new(),
            };
            let n = self.dim_size(dim, &mut frame, 0)?;
            sizes.push(n);
        }
        self.default_for_ty(&data.ty, &sizes)
    }

    pub(crate) fn default_for_ty(&self, ty: &TypeRef, dims: &[usize]) -> Option<Value> {
        if let Some((first, rest)) = dims.split_first() {
            let inner = self.default_for_ty(ty, rest)?;
            return Some(Value::Aggregate(vec![inner; *first]));
        }
        match ty {
            TypeRef::Num => Some(Value::Num(0.0)),
            TypeRef::Bool | TypeRef::Flag => Some(Value::Bool(false)),
            TypeRef::Str => Some(Value::Str(String::new())),
            TypeRef::Unknown => None,
            TypeRef::Named(name) => self.default_for_named(name, 0),
        }
    }

    fn default_for_named(&self, name: &str, depth: usize) -> Option<Value> {
        if depth > 8 {
            return None;
        }
        let module: &ModuleIr = &self.module;
        let mut name = name.to_owned();
        for _ in 0..8 {
            if let Some(alias) = module.aliases.iter().find(|a| a.name.identity == name) {
                match &alias.target {
                    TypeRef::Named(n) => name = n.clone(),
                    other => return self.default_for_ty(other, &[]),
                }
            } else {
                break;
            }
        }
        if let Some(rec) = module.records.iter().find(|r| r.name.identity == name) {
            let mut items = Vec::with_capacity(rec.components.len());
            for c in &rec.components {
                items.push(match &c.ty {
                    TypeRef::Named(n) => self.default_for_named(n, depth + 1)?,
                    other => self.default_for_ty(other, &[])?,
                });
            }
            return Some(Value::Aggregate(items));
        }
        // `errnum` and `dionum` are aliases of num (rapid_sys).
        if rapid_sys::num_alias(&name) {
            return Some(Value::Num(0.0));
        }
        if let Some(shape) = value::builtin_record(&name) {
            let mut items = Vec::with_capacity(shape.components.len());
            for (_, ty_name) in shape.components {
                items.push(match *ty_name {
                    "num" => Value::Num(0.0),
                    "bool" => Value::Bool(false),
                    "string" => Value::Str(String::new()),
                    nested => self.default_for_named(nested, depth + 1)?,
                });
            }
            return Some(Value::Aggregate(items));
        }
        None
    }

    // ---- Expressions -----------------------------------------------------

    /// Evaluate an expression with no routine frame (module-data
    /// initializers, array dimensions).
    pub(crate) fn eval_outside_routine(&mut self, e: &ExprIr) -> Result<Value, Flow> {
        let mut frame = Frame {
            routine: usize::MAX,
            params: Vec::new(),
            slots: Vec::new(),
        };
        self.eval(e, &mut frame, 0)
    }

    pub(crate) fn eval(
        &mut self,
        e: &ExprIr,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<Value, Flow> {
        match e {
            ExprIr::Lit { value, .. } => Ok(match value {
                LitIr::Num(n) => Value::Num(*n),
                LitIr::Bool(b) => Value::Bool(*b),
                LitIr::Str(s) => Value::Str(s.clone()),
            }),
            ExprIr::Load { place } => self.read_place(place, frame, depth),
            ExprIr::Aggregate { items, .. } => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.eval(item, frame, depth)?);
                }
                Ok(Value::Aggregate(out))
            }
            ExprIr::Unary { op, operand, span } => {
                let v = self.eval(operand, frame, depth)?;
                match op {
                    UnOpIr::Neg => match v {
                        Value::Num(n) => Ok(Value::Num(-n)),
                        Value::Aggregate(items) if items.len() == 3 => {
                            let p = value::decode_pos(&Value::Aggregate(items))
                                .map_err(|err| fatal(err, *span))?;
                            Ok(pos_value(-p))
                        }
                        other => Err(fatal(format!("cannot negate a {}", other.kind()), *span)),
                    },
                    UnOpIr::Not => {
                        let b = v.as_bool().map_err(|err| fatal(err, *span))?;
                        Ok(Value::Bool(!b))
                    }
                }
            }
            ExprIr::Binary { op, lhs, rhs, span } => {
                self.eval_binary(*op, lhs, rhs, *span, frame, depth)
            }
            ExprIr::CallFunction { callee, args, span } => match callee {
                Callee::Routine(idx) => {
                    let is_fn = self
                        .module
                        .routines
                        .get(*idx)
                        .is_some_and(|r| matches!(r.kind, RoutineKindIr::Function(_)));
                    if !is_fn {
                        return Err(fatal("call target is not a function", *span));
                    }
                    let v = self.call_function(*idx, args, frame, depth, *span)?;
                    // ASSUMPTION: A-M4-U22 - ERR_FNCNORET is raised at the
                    // call, in the caller, where the missing value is needed
                    // (the manual does not say whose handler sees it).
                    v.ok_or_else(|| raise(Fault::FunctionWithoutReturn, *span))
                }
                Callee::External(name) => self.call_builtin_fn(name, args, frame, depth, *span),
            },
        }
    }

    #[allow(clippy::too_many_lines)]
    fn eval_binary(
        &mut self,
        op: BinOpIr,
        lhs: &ExprIr,
        rhs: &ExprIr,
        span: Span,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<Value, Flow> {
        // Short-circuit forms first (ADR-008 evaluation contract).
        if matches!(op, BinOpIr::And | BinOpIr::Or) {
            let l = self
                .eval(lhs, frame, depth)?
                .as_bool()
                .map_err(|e| fatal(e, lhs.span()))?;
            let decided = match op {
                BinOpIr::And => !l,
                _ => l,
            };
            if decided {
                return Ok(Value::Bool(l));
            }
            let r = self
                .eval(rhs, frame, depth)?
                .as_bool()
                .map_err(|e| fatal(e, rhs.span()))?;
            return Ok(Value::Bool(r));
        }
        let l = self.eval(lhs, frame, depth)?;
        let r = self.eval(rhs, frame, depth)?;
        let num_pair = |a: &Value, b: &Value| -> Option<(f64, f64)> {
            match (a, b) {
                (Value::Num(x), Value::Num(y)) => Some((*x, *y)),
                _ => None,
            }
        };
        match op {
            BinOpIr::And | BinOpIr::Or => Err(fatal("internal: short-circuit fell through", span)),
            BinOpIr::Xor => {
                let a = l.as_bool().map_err(|e| fatal(e, lhs.span()))?;
                let b = r.as_bool().map_err(|e| fatal(e, rhs.span()))?;
                Ok(Value::Bool(a ^ b))
            }
            BinOpIr::Add => match (&l, &r) {
                (Value::Num(a), Value::Num(b)) => Ok(Value::Num(a + b)),
                (Value::Str(a), Value::Str(b)) => Ok(Value::Str(format!("{a}{b}"))),
                (Value::Aggregate(_), Value::Aggregate(_)) => {
                    let a = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                    let b = value::decode_pos(&r).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(a + b))
                }
                _ => Err(fatal(
                    format!("cannot add {} and {}", l.kind(), r.kind()),
                    span,
                )),
            },
            BinOpIr::Sub => match (&l, &r) {
                (Value::Num(a), Value::Num(b)) => Ok(Value::Num(a - b)),
                (Value::Aggregate(_), Value::Aggregate(_)) => {
                    let a = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                    let b = value::decode_pos(&r).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(a - b))
                }
                _ => Err(fatal(
                    format!("cannot subtract {} from {}", r.kind(), l.kind()),
                    span,
                )),
            },
            BinOpIr::Mul => match (&l, &r) {
                (Value::Num(a), Value::Num(b)) => Ok(Value::Num(a * b)),
                (Value::Num(a), Value::Aggregate(_)) => {
                    let p = value::decode_pos(&r).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(*a * p))
                }
                (Value::Aggregate(_), Value::Num(b)) => {
                    let p = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(p * *b))
                }
                (Value::Aggregate(a), Value::Aggregate(b)) => {
                    // pos * pos is the vector (cross) product; orient *
                    // orient links rotations (kernel §3.12).
                    if a.len() == 3 && b.len() == 3 {
                        let x = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                        let y = value::decode_pos(&r).map_err(|e| fatal(e, span))?;
                        Ok(pos_value(x.cross(y)))
                    } else if a.len() == 4 && b.len() == 4 {
                        let x = value::decode_orient(&l).map_err(|e| fatal(e, span))?;
                        let y = value::decode_orient(&r).map_err(|e| fatal(e, span))?;
                        Ok(orient_value((x * y).normalize()))
                    } else {
                        Err(fatal("cannot multiply these aggregates", span))
                    }
                }
                _ => Err(fatal(
                    format!("cannot multiply {} and {}", l.kind(), r.kind()),
                    span,
                )),
            },
            BinOpIr::Div => match (&l, &r) {
                (Value::Num(a), Value::Num(b)) => {
                    if *b == 0.0 {
                        Err(raise(Fault::DivisionByZero, span))
                    } else {
                        Ok(Value::Num(a / b))
                    }
                }
                (Value::Aggregate(_), Value::Num(b)) => {
                    if *b == 0.0 {
                        return Err(raise(Fault::DivisionByZero, span));
                    }
                    let p = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(p / *b))
                }
                _ => Err(fatal(
                    format!("cannot divide {} by {}", l.kind(), r.kind()),
                    span,
                )),
            },
            BinOpIr::IntDiv | BinOpIr::Mod => {
                let Some((a, b)) = num_pair(&l, &r) else {
                    return Err(fatal("DIV and MOD work on num operands", span));
                };
                // Kernel §3.12 footnote: operands must represent integers.
                if a.fract() != 0.0 || b.fract() != 0.0 {
                    return Err(raise(Fault::NotInteger, span));
                }
                if b == 0.0 {
                    return Err(raise(Fault::DivisionByZero, span));
                }
                let q = (a / b).trunc();
                // ASSUMPTION: A23 — remainder carries the dividend's sign
                // (truncating division); the manual states "integer modulo;
                // remainder" without a negative-operand example
                // (docs/decisions.md).
                if op == BinOpIr::IntDiv {
                    Ok(Value::Num(q))
                } else {
                    Ok(Value::Num(a - b * q))
                }
            }
            BinOpIr::Lt | BinOpIr::Le | BinOpIr::Gt | BinOpIr::Ge => {
                let Some((a, b)) = num_pair(&l, &r) else {
                    return Err(fatal("ordering comparisons work on num operands", span));
                };
                Ok(Value::Bool(match op {
                    BinOpIr::Lt => a < b,
                    BinOpIr::Le => a <= b,
                    BinOpIr::Gt => a > b,
                    _ => a >= b,
                }))
            }
            BinOpIr::Eq | BinOpIr::Ne => {
                if std::mem::discriminant(&l) != std::mem::discriminant(&r) {
                    return Err(fatal(
                        format!("cannot compare {} with {}", l.kind(), r.kind()),
                        span,
                    ));
                }
                let eq = l == r;
                Ok(Value::Bool(if op == BinOpIr::Eq { eq } else { !eq }))
            }
        }
    }

    fn call_builtin_fn(
        &mut self,
        name: &Name,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<Value, Flow> {
        let positional: Vec<&ExprIr> = args
            .iter()
            .filter_map(|a| match a {
                ArgIr::Positional(e) => Some(e),
                _ => None,
            })
            .collect();
        match name.identity.as_str() {
            "abs" => {
                let [e] = positional.as_slice() else {
                    return Err(fatal("Abs takes one num", span));
                };
                let n = self
                    .eval(e, frame, depth)?
                    .as_num()
                    .map_err(|err| fatal(err, e.span()))?;
                Ok(Value::Num(n.abs()))
            }
            "offs" => {
                // Offs(robtarget, dx, dy, dz): displace trans in the
                // target's work-object frame (3HAC050917-001 §2.75).
                let [rt, dx, dy, dz] = positional.as_slice() else {
                    return Err(fatal("Offs takes a robtarget and three nums", span));
                };
                let base = self.eval(rt, frame, depth)?;
                let mut items = match base {
                    Value::Aggregate(items) if items.len() == 4 => items,
                    other => {
                        return Err(fatal(
                            format!("Offs: expected a robtarget, got a {}", other.kind()),
                            rt.span(),
                        ));
                    }
                };
                let d = [
                    self.eval(dx, frame, depth)?
                        .as_num()
                        .map_err(|e| fatal(e, dx.span()))?,
                    self.eval(dy, frame, depth)?
                        .as_num()
                        .map_err(|e| fatal(e, dy.span()))?,
                    self.eval(dz, frame, depth)?
                        .as_num()
                        .map_err(|e| fatal(e, dz.span()))?,
                ];
                let trans = value::decode_pos(&items[0]).map_err(|e| fatal(e, rt.span()))?;
                items[0] = pos_value(trans + DVec3::from_array(d));
                Ok(Value::Aggregate(items))
            }
            "present" => {
                let [e] = positional.as_slice() else {
                    return Err(fatal("Present takes one parameter name", span));
                };
                let ExprIr::Load { place } = e else {
                    return Err(fatal("Present needs an optional parameter", e.span()));
                };
                let SlotRef::Param(i) = &place.base else {
                    return Err(fatal("Present needs an optional parameter", e.span()));
                };
                Ok(Value::Bool(
                    frame.params.get(*i).is_some_and(Option::is_some),
                ))
            }
            other => {
                // The functions that read a signal's current value.
                if let Some((label, kinds)) = rapid_sys::signal_function(other) {
                    let [e] = positional.as_slice() else {
                        return Err(fatal(format!("{label} takes one signal"), span));
                    };
                    let (id, _) = self.signal_ref(e, label, kinds)?;
                    return Ok(Value::Num(self.io.value(id)));
                }
                Err(fatal(
                    format!("function '{other}' is not available in the virtual controller yet"),
                    span,
                ))
            }
        }
    }
}

fn pos_value(p: DVec3) -> Value {
    Value::Aggregate(vec![Value::Num(p.x), Value::Num(p.y), Value::Num(p.z)])
}

fn orient_value(q: glam::DQuat) -> Value {
    Value::Aggregate(vec![
        Value::Num(q.w),
        Value::Num(q.x),
        Value::Num(q.y),
        Value::Num(q.z),
    ])
}

/// A display name for a motion target expression.
fn expr_display_name(expr: &ExprIr, module: &ModuleIr) -> String {
    if let ExprIr::Load { place } = expr
        && place.projections.is_empty()
    {
        match &place.base {
            SlotRef::ModuleData(i) => {
                if let Some(d) = module.data.get(*i) {
                    return d.name.display.clone();
                }
            }
            SlotRef::External(n) => return n.display.clone(),
            _ => {}
        }
    }
    "<computed target>".to_owned()
}

/// Golden files of run reports, shared with the integration tests.
#[cfg(test)]
#[path = "../tests/common/golden.rs"]
mod golden;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::machine::{MachineState, Progress};
    use program_ir::ir::{Body, ErrorHandlerIr, ParamIr, RoutineIr, SlotIr, SlotOrigin};

    /// Every run of these tests goes through here: this function stands
    /// in front of the engine's `execute` that `use super::*` brings in.
    /// The report is pinned by the running test's golden file,
    /// `tests/golden/exec/<test>.txt` ([`golden::check_unit_run`]), and
    /// the same program run in steps of one display frame must give the
    /// same report.
    fn execute(module: &ModuleIr, robot: &RobotModel, opts: &ExecOptions) -> RunReport {
        let report = super::execute(module, robot, opts);
        golden::check_unit_run(&report);
        assert_log_is_the_event_records(&report);
        // A stop flag is another thread's to set: when the run ends is
        // then not the program's doing, and it is not repeated.
        if opts.stop.is_none() {
            let stepped = run_in_frames(module, robot, opts);
            golden::assert_same_report(&stepped, &report, "in steps of 16 667 µs");
            assert_eq!(
                stepped.exec_log.canonical_text(module, None),
                report.exec_log.canonical_text(module, None),
                "the execution log in steps of 16 667 µs"
            );
        }
        report
    }

    /// The report log is the text of the execution log's records that are
    /// not executed statements, in order; and in the runs of these tests
    /// the records' times never go back (nothing happens in them while the
    /// robot is on a path; where something does, the times go back after
    /// the lines of that path's moves: the module comment of `execlog.rs`).
    #[track_caller]
    fn assert_log_is_the_event_records(report: &RunReport) {
        let events: Vec<&str> = report
            .exec_log
            .records()
            .iter()
            .filter(|r| r.kind != LogKind::Exec)
            .map(|r| &*r.text)
            .collect();
        assert_eq!(events, report.log, "the report log and the execution log");
        let times: Vec<u64> = report.exec_log.records().iter().map(|r| r.t_us).collect();
        assert!(
            times.is_sorted(),
            "record times go back: {:#?}",
            report.exec_log.records()
        );
    }

    /// Run a program with the observer's time advanced in steps of 16 667
    /// µs (a display frame at 60 Hz). Where the interpreter is far ahead
    /// (a long move or wait), the steps skip to one frame before its
    /// clock, so that a wait of hours does not take millions of steps.
    fn run_in_frames(module: &ModuleIr, robot: &RobotModel, opts: &ExecOptions) -> RunReport {
        const FRAME_US: u64 = 16_667;
        let mut machine = Machine::new(
            Arc::new(module.clone()),
            Arc::new(robot.clone()),
            opts.clone(),
        );
        let mut t_us = 0;
        while !matches!(machine.state(), MachineState::Ended { .. }) {
            machine.advance_to_us(t_us);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let ahead_us = (machine.clock_s() * 1e6) as u64;
            t_us = t_us
                .saturating_add(FRAME_US)
                .max(ahead_us.saturating_sub(FRAME_US));
        }
        machine.into_report()
    }

    impl Engine {
        /// A whole run on a bare engine, for the tests that read the
        /// engine's state afterwards: the steps a [`Machine`] takes to the
        /// end of a program, without its report.
        fn run(&mut self) -> Result<(), Flow> {
            let module = Arc::clone(&self.module);
            let mut stack = Vec::new();
            let ran = self.begin(&module, &mut stack).and_then(|()| {
                loop {
                    if let Progress::Finished { .. } = self.step_once(&module, &mut stack)? {
                        break Ok(());
                    }
                }
            });
            match ran {
                // The program ended: the robot finishes any queued path.
                Ok(()) | Err(Flow::Stop) => self.flush_motion(),
                Err(other) => Err(other),
            }
        }
    }

    #[test]
    fn runs_of_these_tests_are_pinned_by_golden_files() {
        // The golden file of a run is found by the name of the test that
        // makes it, which is the name the test harness gives the test's
        // thread. Without that name no run would be compared.
        assert_eq!(
            golden::current_test().as_deref(),
            Some("runs_of_these_tests_are_pinned_by_golden_files")
        );
        // A report that differs in one number is told from its golden
        // text, and the message names the line.
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![instr(InstrKind::WaitTime {
                    seconds: lit(0.5),
                    extras: Vec::new(),
                })],
            )],
        );
        let report = run(&m);
        let pinned = golden::report_text(&report);
        assert!(pinned.contains("cycle_time_s: 0.5\n"), "{pinned}");
        assert_eq!(golden::golden_difference(&pinned, &pinned), None);
        let mut later = report.clone();
        later.cycle_time_s = 0.500_000_000_000_000_1;
        later.trajectory[1].joints[2] = 1e-300;
        let difference = golden::golden_difference(&pinned, &golden::report_text(&later))
            .expect("a changed report differs from its golden text");
        assert!(
            difference.starts_with("first difference at line 2:"),
            "{difference}"
        );
        later.cycle_time_s = report.cycle_time_s;
        let difference = golden::golden_difference(&pinned, &golden::report_text(&later))
            .expect("one changed sample differs from its golden text");
        assert!(difference.contains("trajectory: 2 samples"), "{difference}");
    }

    #[test]
    fn every_run_of_a_golden_file_is_made_by_its_test() {
        use std::collections::BTreeMap;
        // The rule: a test that passed must have made the last run of its
        // file; a failing test is left to fail on its own; a file without
        // its test is reported.
        let outcomes = golden::test_outcomes(
            "running 4 tests\n\
             test exec::tests::all_made ... ok\n\
             test exec::tests::short ... ok\n\
             test exec::tests::broken ... FAILED\n\
             test exec::tests::panics - should panic ... ok\n\
             \n\
             test result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n",
        );
        assert_eq!(
            outcomes,
            BTreeMap::from([
                ("all_made".to_owned(), true),
                ("broken".to_owned(), false),
                ("panics".to_owned(), true),
                ("short".to_owned(), true),
            ])
        );
        let made = golden::runs_made("all_made 1\nshort 1\nall_made 3\nall_made 2\nbroken 1\n");
        assert_eq!(made.get("all_made"), Some(&3));
        let wanted = BTreeMap::from([
            ("all_made".to_owned(), 3),
            ("broken".to_owned(), 4),
            ("gone".to_owned(), 1),
            ("panics".to_owned(), 0),
            ("short".to_owned(), 2),
        ]);
        assert_eq!(
            golden::missing_runs(&wanted, &made, &outcomes),
            [
                "gone.txt: no test of that name ran (a test left out with #[ignore], or a golden \
                 file without its test?)",
                "short.txt: the test made 1 of the file's 2 run(s); nothing was compared with \
                 the rest",
            ]
        );

        // The tests of this module, run once more and counted.
        golden::assert_every_golden_run_is_made(
            "exec::tests::",
            "every_run_of_a_golden_file_is_made_by_its_test",
        );
    }

    fn irb4600_40_255() -> RobotModel {
        RobotModel::irb4600_40_255()
    }

    fn sp() -> Span {
        Span::new(0, 0)
    }

    fn nm(s: &str) -> Name {
        Name::new(s.to_lowercase(), s)
    }

    fn lit(v: f64) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Num(v),
            span: sp(),
        }
    }

    fn lit_str(v: &str) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Str(v.to_owned()),
            span: sp(),
        }
    }

    fn lit_bool(v: bool) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Bool(v),
            span: sp(),
        }
    }

    fn agg(items: Vec<ExprIr>) -> ExprIr {
        ExprIr::Aggregate { items, span: sp() }
    }

    fn place_of(base: SlotRef) -> Place {
        Place {
            base,
            projections: Vec::new(),
            span: sp(),
        }
    }

    fn load(base: SlotRef) -> ExprIr {
        ExprIr::Load {
            place: place_of(base),
        }
    }

    fn data(i: usize) -> SlotRef {
        SlotRef::ModuleData(i)
    }

    fn ext(name: &str) -> SlotRef {
        SlotRef::External(nm(name))
    }

    fn bin(op: BinOpIr, l: ExprIr, r: ExprIr) -> ExprIr {
        ExprIr::Binary {
            op,
            lhs: Box::new(l),
            rhs: Box::new(r),
            span: sp(),
        }
    }

    fn instr(kind: InstrKind) -> Instr {
        Instr { kind, span: sp() }
    }

    fn assign(place: Place, value: ExprIr) -> Instr {
        instr(InstrKind::Assign { place, value })
    }

    fn tpwrite(e: ExprIr) -> Instr {
        instr(InstrKind::CallProcedure {
            callee: Callee::External(nm("TPWrite")),
            args: vec![ArgIr::Positional(e)],
        })
    }

    fn var_num(name: &str, init: Option<f64>) -> DataIr {
        DataIr {
            name: nm(name),
            local: false,
            task: false,
            storage: Storage::Variable,
            ty: TypeRef::Num,
            dims: Vec::new(),
            init: init.map(lit),
            span: sp(),
        }
    }

    fn procedure(name: &str, instrs: Vec<Instr>) -> RoutineIr {
        RoutineIr {
            name: nm(name),
            local: false,
            kind: RoutineKindIr::Procedure,
            params: Vec::new(),
            slots: Vec::new(),
            body: Body { instrs },
            backward: None,
            error_handler: None,
            undo: None,
            span: sp(),
        }
    }

    fn module(data: Vec<DataIr>, routines: Vec<RoutineIr>) -> ModuleIr {
        ModuleIr {
            name: nm("TestModule"),
            attributes: Vec::new(),
            aliases: Vec::new(),
            records: Vec::new(),
            data,
            routines,
            span: sp(),
        }
    }

    fn run(module: &ModuleIr) -> RunReport {
        let robot = irb4600_40_255();
        execute(module, &robot, &ExecOptions::default())
    }

    #[track_caller]
    fn assert_clean(report: &RunReport) {
        assert!(
            report.error.is_none(),
            "run failed: {:?}\nlog: {:#?}",
            report.error,
            report.log
        );
    }

    #[track_caller]
    fn assert_logged(report: &RunReport, line: &str) {
        assert!(
            report.log.iter().any(|l| l == line),
            "missing {line:?} in {:#?}",
            report.log
        );
    }

    fn tp_lines(report: &RunReport) -> Vec<&str> {
        report
            .log
            .iter()
            .filter(|l| l.starts_with("TPWrite"))
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn while_loop_computes_factorial() {
        // VAR num n := 5; f := 1; i := 1; WHILE i <= n: f := f*i; i := i+1.
        let body = vec![
            instr(InstrKind::JumpIfNot {
                cond: bin(BinOpIr::Le, load(data(2)), load(data(0))),
                to: 4,
            }),
            assign(
                place_of(data(1)),
                bin(BinOpIr::Mul, load(data(1)), load(data(2))),
            ),
            assign(
                place_of(data(2)),
                bin(BinOpIr::Add, load(data(2)), lit(1.0)),
            ),
            instr(InstrKind::Jump { to: 0 }),
            tpwrite(load(data(1))),
        ];
        let m = module(
            vec![
                var_num("n", Some(5.0)),
                var_num("f", Some(1.0)),
                var_num("i", Some(1.0)),
            ],
            vec![procedure("main", body)],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_logged(&report, "TPWrite: 120");
    }

    #[test]
    fn by_ref_parameters_write_back_to_the_caller() {
        // PROC bump(VAR num x) x := x + 2; called twice on v = 40 -> 44.
        let bump = RoutineIr {
            params: vec![ParamIr {
                name: nm("x"),
                ty: TypeRef::Num,
                mode: PassMode::ByRef,
                optionality: Optionality::Required,
                dims: None,
                span: sp(),
            }],
            body: Body {
                instrs: vec![assign(
                    place_of(SlotRef::Param(0)),
                    bin(BinOpIr::Add, load(SlotRef::Param(0)), lit(2.0)),
                )],
            },
            ..procedure("bump", Vec::new())
        };
        let call = instr(InstrKind::CallProcedure {
            callee: Callee::Routine(1),
            args: vec![ArgIr::Positional(load(data(0)))],
        });
        let main = procedure("main", vec![call.clone(), call, tpwrite(load(data(0)))]);
        let m = module(vec![var_num("v", Some(40.0))], vec![main, bump]);
        let report = run(&m);
        assert_clean(&report);
        assert_logged(&report, "TPWrite: 44");
    }

    #[test]
    fn functions_return_values_and_slot_inits_run_at_entry() {
        // FUNC num twice(num k): VAR num local := k * 2; RETURN local.
        let twice = RoutineIr {
            kind: RoutineKindIr::Function(TypeRef::Num),
            params: vec![ParamIr {
                name: nm("k"),
                ty: TypeRef::Num,
                mode: PassMode::ByValue,
                optionality: Optionality::Required,
                dims: None,
                span: sp(),
            }],
            slots: vec![SlotIr {
                name: nm("local"),
                storage: Storage::Variable,
                ty: TypeRef::Num,
                dims: Vec::new(),
                init: Some(bin(BinOpIr::Mul, load(SlotRef::Param(0)), lit(2.0))),
                origin: SlotOrigin::Declared,
                span: sp(),
            }],
            body: Body {
                instrs: vec![instr(InstrKind::Return {
                    value: Some(load(SlotRef::Slot(0))),
                })],
            },
            ..procedure("twice", Vec::new())
        };
        let call = ExprIr::CallFunction {
            callee: Callee::Routine(1),
            args: vec![ArgIr::Positional(lit(21.0))],
            span: sp(),
        };
        let m = module(
            Vec::new(),
            vec![procedure("main", vec![tpwrite(call)]), twice],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_logged(&report, "TPWrite: 42");
    }

    #[test]
    fn operator_semantics_follow_the_kernel_table() {
        // Kernel §3.12: string +, DIV/MOD on integers, deep equality.
        let checks = vec![
            tpwrite(bin(BinOpIr::Add, lit_str("ab"), lit_str("cd"))),
            tpwrite(bin(BinOpIr::IntDiv, lit(7.0), lit(2.0))),
            tpwrite(bin(BinOpIr::Mod, lit(7.0), lit(3.0))),
            tpwrite(bin(BinOpIr::Mod, lit(-7.0), lit(3.0))),
            tpwrite(bin(
                BinOpIr::Eq,
                agg(vec![lit(1.0), lit(2.0)]),
                agg(vec![lit(1.0), lit(2.0)]),
            )),
        ];
        let m = module(Vec::new(), vec![procedure("main", checks)]);
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec![
                "TPWrite: abcd",
                "TPWrite: 3",
                "TPWrite: 1",
                "TPWrite: -1",
                "TPWrite: TRUE",
            ]
        );
    }

    #[test]
    fn and_or_short_circuit() {
        // FALSE AND x / TRUE OR x never evaluate x (here: 1 DIV 0).
        let explosive = bin(
            BinOpIr::Eq,
            bin(BinOpIr::IntDiv, lit(1.0), lit(0.0)),
            lit(1.0),
        );
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    tpwrite(bin(BinOpIr::And, lit_bool(false), explosive.clone())),
                    tpwrite(bin(BinOpIr::Or, lit_bool(true), explosive)),
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: FALSE", "TPWrite: TRUE"]);
    }

    #[test]
    fn declarations_without_init_get_kernel_defaults() {
        // Kernel p. 47: num 0, composites element-wise.
        let mut p_decl = var_num("p", None);
        p_decl.ty = TypeRef::Named("pos".to_owned());
        let m = module(
            vec![var_num("a", None), p_decl],
            vec![procedure(
                "main",
                vec![tpwrite(load(data(0))), tpwrite(load(data(1)))],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: 0", "TPWrite: [0, 0, 0]"]);
    }

    #[test]
    fn component_and_index_projections_read_and_write() {
        // VAR pos p := [1,2,3]; p.z := 9. VAR num arr{3}; arr{2} := 7.
        let mut p_decl = var_num("p", None);
        p_decl.ty = TypeRef::Named("pos".to_owned());
        p_decl.init = Some(agg(vec![lit(1.0), lit(2.0), lit(3.0)]));
        let mut arr = var_num("arr", None);
        arr.dims = vec![lit(3.0)];
        let p_z = Place {
            base: data(0),
            projections: vec![Projection::Component(nm("z"))],
            span: sp(),
        };
        let arr_2 = Place {
            base: data(1),
            projections: vec![Projection::Index(vec![lit(2.0)])],
            span: sp(),
        };
        let m = module(
            vec![p_decl, arr],
            vec![procedure(
                "main",
                vec![
                    assign(p_z.clone(), lit(9.0)),
                    tpwrite(ExprIr::Load { place: p_z }),
                    assign(arr_2.clone(), lit(7.0)),
                    tpwrite(ExprIr::Load { place: arr_2 }),
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: 9", "TPWrite: 7"]);
    }

    #[test]
    fn io_trace_is_ordered_on_the_virtual_clock() {
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    instr(InstrKind::SetSignal {
                        signal: load(ext("do_weld")),
                        value: lit(1.0),
                    }),
                    instr(InstrKind::WaitTime {
                        seconds: lit(0.5),
                        extras: Vec::new(),
                    }),
                    instr(InstrKind::InvertSignal {
                        signal: load(ext("do_weld")),
                    }),
                    instr(InstrKind::WaitSignal {
                        signal: load(ext("do_weld")),
                        expected: lit(0.0),
                        extras: Vec::new(),
                    }),
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(report.io_trace.len(), 2);
        assert_eq!(report.io_trace[0].name, "do_weld");
        assert!((report.io_trace[0].value - 1.0).abs() < 1e-12);
        assert!(report.io_trace[0].t.abs() < 1e-9);
        assert!(report.io_trace[1].value.abs() < 1e-12);
        assert!((report.io_trace[1].t - 0.5).abs() < 1e-9);
        assert!((report.cycle_time_s - 0.5).abs() < 1e-9);
    }

    #[test]
    fn an_unmet_wait_is_an_honest_error() {
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![instr(InstrKind::WaitSignal {
                    signal: load(ext("di_part_ready")),
                    expected: lit(1.0),
                    extras: Vec::new(),
                })],
            )],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("wait forever"), "{}", err.message);
    }

    #[test]
    fn a_simulated_cell_answers_waits_after_its_response_time() {
        let wait = || {
            instr(InstrKind::WaitSignal {
                signal: load(ext("di_arc_ok")),
                expected: lit(1.0),
                extras: Vec::new(),
            })
        };
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    instr(InstrKind::SetSignal {
                        signal: load(ext("do_torch")),
                        value: lit(1.0),
                    }),
                    wait(),
                    // Already at the awaited value: no second delay.
                    wait(),
                ],
            )],
        );
        let opts = ExecOptions {
            io: IoSetup {
                auto_answer_s: Some(0.4),
                ..IoSetup::default()
            },
            ..ExecOptions::default()
        };
        let report = execute(&m, &irb4600_40_255(), &opts);
        assert_clean(&report);
        assert!((report.cycle_time_s - 0.4).abs() < 1e-9);
        assert_eq!(report.io_trace.len(), 2);
        assert!(!report.io_trace[0].simulated);
        assert_eq!(report.io_trace[1].name, "di_arc_ok");
        assert!(report.io_trace[1].simulated);
        assert!((report.io_trace[1].t - 0.4).abs() < 1e-9);
        // Marks: the Set (instant) and the answered wait (0 s to 0.4 s).
        assert_eq!(report.marks.len(), 2);
        assert!((report.marks[0].t_end - report.marks[0].t_start).abs() < 1e-12);
        assert!((report.marks[1].t_end - report.marks[1].t_start - 0.4).abs() < 1e-9);
        assert!(report.log.iter().any(|l| l.contains("simulated input")));
    }

    fn robtarget_expr(p: DVec3, q: glam::DQuat) -> ExprIr {
        agg(vec![
            agg(vec![lit(p.x), lit(p.y), lit(p.z)]),
            agg(vec![lit(q.w), lit(q.x), lit(q.y), lit(q.z)]),
            agg(vec![lit(0.0); 4]),
            agg(vec![lit(9e9); 6]),
        ])
    }

    fn motion(kind: MotionKind, target: ExprIr, speed: &str, zone: &str) -> Instr {
        instr(InstrKind::Motion(Box::new(MotionIr {
            kind,
            via: None,
            target,
            speed: load(ext(speed)),
            zone: load(ext(zone)),
            tool: None,
            workobject: None,
            extras: Vec::new(),
        })))
    }

    #[test]
    fn a_motion_program_moves_the_robot_and_takes_time() {
        let robot = irb4600_40_255();
        let goal_joints = [0.0, 0.3, -0.2, 0.0, 0.5, 0.0];
        let goal = fk::flange_pose(&robot, &goal_joints);
        let jt = agg(vec![
            agg(vec![
                lit(10.0),
                lit(15.0),
                lit(-20.0),
                lit(0.0),
                lit(30.0),
                lit(0.0),
            ]),
            agg(vec![lit(9e9); 6]),
        ]);
        let down = goal.translation - DVec3::new(0.0, 0.0, 50.0);
        let body = vec![
            motion(MotionKind::JointAbsolute, jt, "v1000", "fine"),
            motion(
                MotionKind::Joint,
                robtarget_expr(goal.translation, goal.rotation),
                "v1000",
                "fine",
            ),
            motion(
                MotionKind::Linear,
                robtarget_expr(down, goal.rotation),
                "v100",
                "fine",
            ),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        assert!(report.cycle_time_s > 0.5, "cycle {}", report.cycle_time_s);
        for w in report.trajectory.windows(2) {
            assert!(w[1].t >= w[0].t - 1e-9, "time went backwards");
        }
        let last = report.trajectory.last().unwrap();
        assert!((last.t - report.cycle_time_s).abs() < 1e-6);
        assert_eq!(last.joints, report.final_joints);
        let fin = fk::flange_pose(&robot, &report.final_joints);
        assert!(
            (fin.translation - down).length() < 0.1,
            "flange at {:?}, wanted {down:?}",
            fin.translation
        );
        assert!(fin.rotation.angle_between(goal.rotation) < 1e-3);
        assert!(report.log.iter().any(|l| l.starts_with("MoveAbsJ")));
        assert!(report.log.iter().any(|l| l.starts_with("MoveJ")));
        assert!(report.log.iter().any(|l| l.starts_with("MoveL")));
    }

    #[test]
    fn movec_without_a_circle_point_is_an_error() {
        let target = robtarget_expr(DVec3::new(1500.0, 0.0, 1500.0), glam::DQuat::IDENTITY);
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![motion(MotionKind::Circular, target, "v1000", "fine")],
            )],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("circle point"), "{}", err.message);
    }

    fn motion_c(via: ExprIr, target: ExprIr, speed: &str, zone: &str) -> Instr {
        instr(InstrKind::Motion(Box::new(MotionIr {
            kind: MotionKind::Circular,
            via: Some(via),
            target,
            speed: load(ext(speed)),
            zone: load(ext(zone)),
            tool: None,
            workobject: None,
            extras: Vec::new(),
        })))
    }

    #[test]
    fn movec_runs_on_the_documented_circle() {
        let robot = irb4600_40_255();
        // Half circle of radius 200 around (1500, 0, 1300), flange Z
        // along world +X throughout.
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let center = DVec3::new(1500.0, 0.0, 1300.0);
        let start = DVec3::new(1500.0, -200.0, 1300.0);
        let via = DVec3::new(1700.0, 0.0, 1300.0);
        let to = DVec3::new(1500.0, 200.0, 1300.0);
        let body = vec![
            motion(MotionKind::Joint, robtarget_expr(start, q), "v1000", "fine"),
            motion_c(
                robtarget_expr(via, q),
                robtarget_expr(to, q),
                "v500",
                "fine",
            ),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        // Once the TCP reaches the arc's start, every later sample stays
        // on the circle (radius 200, plane z = 1300).
        let mut on_arc = false;
        let mut checked = 0;
        for s in &report.trajectory {
            let p = fk::flange_pose(&robot, &s.joints).translation;
            if !on_arc && (p - start).length() < 0.5 {
                on_arc = true;
            }
            if on_arc {
                let r = ((p - center) * DVec3::new(1.0, 1.0, 0.0)).length();
                assert!((r - 200.0).abs() < 1.0, "radius {r} at t={}", s.t);
                assert!((p.z - 1300.0).abs() < 1.0, "z {} at t={}", p.z, s.t);
                checked += 1;
            }
        }
        assert!(checked > 10, "only {checked} samples on the arc");
        let fin = fk::flange_pose(&robot, &report.final_joints).translation;
        assert!((fin - to).length() < 0.1, "ended at {fin:?}");
        assert!(report.log.iter().any(|l| l.starts_with("MoveC")));
        // The TCP trace covers the whole run and ends on the target too.
        let last = report.tcp_trace.last().unwrap();
        assert!((last.pos - to).length() < 0.1);
    }

    #[test]
    fn zoned_moves_blend_and_never_attain_the_via_point() {
        let robot = irb4600_40_255();
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let a = DVec3::new(1500.0, -250.0, 1300.0);
        let via = DVec3::new(1500.0, 0.0, 1300.0);
        let c = DVec3::new(1500.0, 0.0, 1550.0);
        let body = vec![
            motion(MotionKind::Joint, robtarget_expr(a, q), "v1000", "fine"),
            motion(MotionKind::Linear, robtarget_expr(via, q), "v500", "z50"),
            motion(MotionKind::Linear, robtarget_expr(c, q), "v500", "fine"),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        // The corner cuts inside the 50 mm zone: closest approach to the
        // via point is strictly between 0 and 50 mm (fly-by, §3.102).
        let mut min_d = f64::INFINITY;
        for s in &report.trajectory {
            let p = fk::flange_pose(&robot, &s.joints).translation;
            min_d = min_d.min((p - via).length());
        }
        assert!(min_d > 2.0, "via point was attained ({min_d} mm)");
        assert!(min_d < 50.0, "no corner cut ({min_d} mm)");
        let fin = fk::flange_pose(&robot, &report.final_joints).translation;
        assert!((fin - c).length() < 0.1);
        assert!(
            report.log.iter().any(|l| l.contains("fly-by")),
            "log: {:?}",
            report.log
        );
    }

    #[test]
    fn zoned_movel_reorients_inside_the_reorientation_zone() {
        // MoveL p2 with a zone, then MoveL p3, which turns the tool 30°
        // over its 400 mm; the move to p2 does not turn it. The tool
        // keeps its orientation until the TCP enters the reorientation
        // zone of p2, and is back on the second move's own interpolation
        // when it leaves it (§3.102, A-M3-3):
        //   z50 = [50 mm, 75 mm, 7.5°]: min(75, 7.5°/30° of 400) = 75 mm;
        //   z20 = [20 mm, 30 mm, 3°]:   min(30, 3°/30° of 400)   = 30 mm.
        let robot = irb4600_40_255();
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let turn = 30f64.to_radians();
        let q3 = q * glam::DQuat::from_rotation_z(turn);
        let p1 = DVec3::new(1500.0, -400.0, 1300.0);
        let p2 = DVec3::new(1500.0, 0.0, 1300.0);
        let p3 = DVec3::new(1500.0, 0.0, 1700.0);
        // Exact for small angles (unlike `angle_between`).
        let angle = |a: glam::DQuat, b: glam::DQuat| -> f64 {
            let d = (a.inverse() * b).normalize();
            2.0 * DVec3::new(d.x, d.y, d.z).length().atan2(d.w.abs())
        };
        for (zone, zone_ori) in [("z50", 75.0), ("z20", 30.0)] {
            let pzone_tcp = if zone == "z50" { 50.0 } else { 20.0 };
            let body = vec![
                motion(MotionKind::Joint, robtarget_expr(p1, q), "v1000", "fine"),
                motion(MotionKind::Linear, robtarget_expr(p2, q), "v200", zone),
                motion(MotionKind::Linear, robtarget_expr(p3, q3), "v200", "fine"),
            ];
            let m = module(Vec::new(), vec![procedure("main", body)]);
            let opts = ExecOptions {
                sample_dt: 0.004,
                ..ExecOptions::default()
            };
            let report = execute(&m, &robot, &opts);
            assert_clean(&report);
            let linear_from = report.marks[1].t_start;
            let (mut still, mut turning_in, mut turning_out, mut own) = (0, 0, 0, 0);
            for s in report.trajectory.iter().filter(|s| s.t >= linear_from) {
                let tcp = fk::flange_pose(&robot, &s.joints);
                let p = tcp.translation;
                let in_plane = (p.x - 1500.0).abs() < 1e-6;
                // Distance from p2 along the first line.
                if in_plane && (p.z - 1300.0).abs() < 1e-6 && p.y < 0.0 {
                    let d = -p.y;
                    let turned = angle(q, tcp.rotation);
                    if d >= zone_ori + 1e-6 {
                        assert!(
                            turned < 1e-9,
                            "{zone}: turned {turned} rad, {d} mm before p2"
                        );
                        still += 1;
                    } else if d > pzone_tcp && d <= zone_ori - 5.0 {
                        assert!(turned > 1e-4, "{zone}: only {turned} rad at {d} mm");
                        turning_in += 1;
                    }
                }
                // Distance from p2 along the second line, and where the
                // second move alone has the tool there.
                if in_plane && p.y.abs() < 1e-6 && p.z > 1300.0 {
                    let d = p.z - 1300.0;
                    let alone = q.slerp(q3, d / 400.0);
                    let off = angle(alone, tcp.rotation);
                    if d >= zone_ori + 1e-6 {
                        assert!(off < 1e-9, "{zone}: {off} rad off, {d} mm after p2");
                        own += 1;
                    } else if d > pzone_tcp && d <= zone_ori - 5.0 {
                        assert!(off > 1e-5, "{zone}: only {off} rad off at {d} mm");
                        turning_out += 1;
                    }
                }
            }
            assert!(still > 100 && own > 100, "{zone}: {still} and {own}");
            assert!(
                turning_in > 3 && turning_out > 3,
                "{zone}: {turning_in} and {turning_out}"
            );
            let fin = fk::flange_pose(&robot, &report.final_joints);
            assert!((fin.translation - p3).length() < 0.1);
            assert!(angle(q3, fin.rotation) < 1e-9);
            assert!(
                report.log.iter().any(|l| l.contains("fly-by")),
                "log: {:?}",
                report.log
            );
        }
    }

    /// A module-level robtarget named `name` (so the log names the move).
    fn named_target(name: &str, p: DVec3, q: glam::DQuat) -> DataIr {
        let mut data = var_num(name, None);
        data.ty = TypeRef::Named("robtarget".to_owned());
        data.init = Some(robtarget_expr(p, q));
        data
    }

    #[test]
    fn near_singular_move_in_a_chain_is_held_back_alone() {
        // Three zoned MoveLs at v1000 z10 with one tool orientation, as
        // in scenario SC-M3-10. B is the plan's near-singular move:
        // 200 mm along world x through the pose of a posture with axis 5
        // at 0.5°. A and C (600 mm along world y) lead in and out at
        // right angles. Only the stretch near the wrist singularity
        // slows down, so only B's log line says an axis held it back,
        // and A and C reach their programmed speed. (The whole chain
        // used to be stretched by one factor, reported on the last
        // move.)
        let robot = irb4600_40_255();
        let near = [-0.5, 0.0, -0.2, 2.6, 0.5f64.to_radians(), 0.2];
        let mid = fk::flange_pose(&robot, &near);
        let q = mid.rotation;
        let b0 = mid.translation - 100.0 * DVec3::X;
        let b1 = mid.translation + 100.0 * DVec3::X;
        let a0 = b0 - 600.0 * DVec3::Y;
        let c1 = b1 + 600.0 * DVec3::Y;
        // Walk the arm back from the near-singular posture to A's start,
        // so the run starts in the same configuration.
        let mut start = near;
        for (from, to, steps) in [(mid.translation, b0, 100), (b0, a0, 300)] {
            for k in 1..=steps {
                let flange = Pose {
                    translation: from.lerp(to, f64::from(k) / f64::from(steps)),
                    rotation: q,
                };
                start = ik::nearest_to_seed(&robot, &flange, &start)
                    .unwrap()
                    .expect("the lead-in must be reachable")
                    .joints;
            }
        }
        let jt = agg(vec![
            agg(start.iter().map(|j| lit(j.to_degrees())).collect()),
            agg(vec![lit(9e9); 6]),
        ]);
        let body = vec![
            motion(MotionKind::JointAbsolute, jt, "v1000", "fine"),
            motion(MotionKind::Linear, load(data(0)), "v1000", "z10"),
            motion(MotionKind::Linear, load(data(1)), "v1000", "z10"),
            motion(MotionKind::Linear, load(data(2)), "v1000", "fine"),
        ];
        let m = module(
            vec![
                named_target("pA", b0, q),
                named_target("pB", b1, q),
                named_target("pC", c1, q),
            ],
            vec![procedure("main", body)],
        );
        let report = run(&m);
        assert_clean(&report);
        let line = |name: &str| -> &str {
            report
                .log
                .iter()
                .find(|l| l.starts_with(&format!("MoveL {name}:")))
                .unwrap_or_else(|| panic!("no log line for {name}: {:#?}", report.log))
        };
        assert!(
            line("pB").contains(", held back by joint speed +"),
            "{}",
            line("pB")
        );
        for other in ["pA", "pC"] {
            assert!(!line(other).contains("held back"), "{}", line(other));
        }
        assert!(
            !report.log.iter().any(|l| l.contains("joint-speed limited")),
            "{:#?}",
            report.log
        );
        // Both corners are real fly-by points.
        for zoned in ["pA", "pB"] {
            assert!(line(zoned).contains(", fly-by"), "{}", line(zoned));
        }
        // The time in the note is what B takes over a free run: 200 mm
        // at 1000 mm/s is 0.2 s, and slowing for its two z10 corners
        // costs it less than 0.15 s more.
        let note = line("pB");
        let delay: f64 = note
            .split("held back by joint speed +")
            .nth(1)
            .and_then(|rest| rest.strip_suffix(" s"))
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("unreadable note: {note}"));
        let b_mark = &report.marks[2];
        let b_time = b_mark.t_end - b_mark.t_start;
        assert!(delay > 0.1, "{note}");
        let free = b_time - delay;
        assert!(free > 0.2 && free < 0.35, "{b_time} s; {note}");
        // B passes within 0.5° of the wrist singularity.
        let closest = report
            .trajectory
            .iter()
            .filter(|s| s.t > b_mark.t_start && s.t < b_mark.t_end)
            .map(|s| s.joints[4].abs())
            .fold(f64::INFINITY, f64::min);
        assert!(closest <= 0.5f64.to_radians() + 1e-6, "{closest} rad");
        // A and C take well under a second each (600 mm at 1000 mm/s,
        // a ramp and a slowed corner), and each reaches the programmed
        // 1000 mm/s within 1 %.
        for i in [1, 3] {
            let mark = &report.marks[i];
            let time = mark.t_end - mark.t_start;
            assert!(time > 0.6 && time < 0.75, "move {i} took {time} s");
            let mut peak = 0.0f64;
            for w in report.tcp_trace.windows(2) {
                let dt = w[1].t - w[0].t;
                if dt > 1e-9 && w[0].t >= mark.t_start && w[1].t <= mark.t_end {
                    peak = peak.max((w[1].pos - w[0].pos).length() / dt);
                }
            }
            assert!((peak / 1000.0 - 1.0).abs() < 0.01, "move {i}: {peak} mm/s");
        }
        // No axis runs over its speed limit.
        for w in report.trajectory.windows(2) {
            let dt = w[1].t - w[0].t;
            if dt <= 1e-9 {
                continue;
            }
            for ((new, old), lim) in w[1].joints.iter().zip(&w[0].joints).zip(&robot.limits) {
                assert!((new - old).abs() / dt <= lim.max_speed * (1.0 + 1e-6));
            }
        }
    }

    /// The log lines that report a singularity.
    fn singularity_notes(report: &RunReport) -> Vec<&str> {
        report
            .log
            .iter()
            .filter(|l| l.starts_with("note: ") && l.contains("singularity"))
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn near_singular_move_logs_one_note() {
        // The plan's near-singular move alone: 200 mm along world x
        // through the pose of a posture with axis 5 at 0.5°, from a stop.
        let robot = irb4600_40_255();
        let near = [-0.5, 0.0, -0.2, 2.6, 0.5f64.to_radians(), 0.2];
        let mid = fk::flange_pose(&robot, &near);
        let q = mid.rotation;
        let b0 = mid.translation - 100.0 * DVec3::X;
        let b1 = mid.translation + 100.0 * DVec3::X;
        let mut start = near;
        for k in 1..=100 {
            let flange = Pose {
                translation: mid.translation.lerp(b0, f64::from(k) / 100.0),
                rotation: q,
            };
            start = ik::nearest_to_seed(&robot, &flange, &start)
                .unwrap()
                .expect("the line's start must be reachable")
                .joints;
        }
        let jt = agg(vec![
            agg(start.iter().map(|j| lit(j.to_degrees())).collect()),
            agg(vec![lit(9e9); 6]),
        ]);
        let body = vec![
            motion(MotionKind::JointAbsolute, jt, "v1000", "fine"),
            motion(MotionKind::Linear, load(data(0)), "v500", "fine"),
        ];
        let m = module(
            vec![named_target("pB", b1, q)],
            vec![procedure("main", body)],
        );
        let report = run(&m);
        assert_clean(&report);

        // One entry, for the MoveL, within 0.5° of the wrist singularity;
        // shoulder and elbow far.
        assert_eq!(report.closest.len(), 1, "{:?}", report.closest);
        let c = &report.closest[0];
        assert_eq!((c.label, c.target.as_str()), ("MoveL", "pB"));
        assert!(c.wrist.0 <= 0.5f64.to_radians() + 1e-6, "{c:?}");
        let limits = ik::SingularityLimits::default();
        assert!(c.shoulder.0 > limits.shoulder_mm && c.elbow.0 > limits.elbow_rad);
        let mark = &report.marks[1];
        assert!(
            c.wrist.1 > mark.t_start && c.wrist.1 <= mark.t_end,
            "{c:?} {mark:?}"
        );

        // One note, for that move and that kind, with the entry's numbers.
        let notes = singularity_notes(&report);
        let expected = format!(
            "note: MoveL pB: near the wrist singularity (axis 5 at {:.1}°) at t={:.3} s",
            c.wrist.0.to_degrees(),
            c.wrist.1
        );
        assert_eq!(notes, [expected.as_str()], "{:#?}", report.log);
        assert!(expected.contains("(axis 5 at 0."), "{expected}");
        // It follows the move's own line.
        let at = |prefix: &str| report.log.iter().position(|l| l.starts_with(prefix));
        assert_eq!(at("note: MoveL pB:"), at("MoveL pB:").map(|i| i + 1));
        // The old one-time warning is gone.
        assert!(
            !report
                .log
                .iter()
                .any(|l| l.contains("path passes the wrist")),
            "{:#?}",
            report.log
        );
    }

    #[test]
    fn joint_moves_are_not_reported() {
        // Joint moves into and out of the home posture, where axis 5 is
        // at 0° (on the wrist singularity), and a MoveJ to home's pose.
        let robot = irb4600_40_255();
        let posture = |deg: [f64; 6]| {
            agg(vec![
                agg(deg.iter().map(|d| lit(*d)).collect()),
                agg(vec![lit(9e9); 6]),
            ])
        };
        let away = [10.0, 15.0, -20.0, 0.0, 30.0, 0.0];
        let home = fk::flange_pose(&robot, &[0.0; 6]);
        let body = vec![
            motion(MotionKind::JointAbsolute, posture(away), "v1000", "fine"),
            motion(
                MotionKind::JointAbsolute,
                posture([0.0; 6]),
                "v1000",
                "fine",
            ),
            motion(MotionKind::JointAbsolute, posture(away), "v1000", "fine"),
            motion(
                MotionKind::Joint,
                robtarget_expr(home.translation, home.rotation),
                "v1000",
                "fine",
            ),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(report.marks.len(), 4);
        // The run did pass the singular posture.
        assert!(
            report.trajectory.iter().any(|s| s.joints[4].abs() < 1e-9),
            "never at axis 5 = 0"
        );
        assert!(report.closest.is_empty(), "{:?}", report.closest);
        assert!(singularity_notes(&report).is_empty(), "{:#?}", report.log);
    }

    #[test]
    fn run_report_has_one_closest_per_cartesian_move() {
        // MoveJ, MoveL (zoned), MoveC (zoned), MoveL (stop), MoveJ: three
        // entries, for the cartesian moves, in order, each read from the
        // run's own postures inside that move's time span.
        let robot = irb4600_40_255();
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let s = DVec3::new(1500.0, -200.0, 1300.0);
        let a = DVec3::new(1500.0, -200.0, 1500.0);
        let via = DVec3::new(1500.0, 0.0, 1700.0);
        let b = DVec3::new(1500.0, 200.0, 1500.0);
        let c = DVec3::new(1500.0, 200.0, 1300.0);
        let body = vec![
            motion(MotionKind::Joint, load(data(0)), "v1000", "fine"),
            motion(MotionKind::Linear, load(data(1)), "v500", "z10"),
            motion_c(robtarget_expr(via, q), load(data(2)), "v500", "z10"),
            motion(MotionKind::Linear, load(data(3)), "v500", "fine"),
            motion(MotionKind::Joint, load(data(0)), "v1000", "fine"),
        ];
        let m = module(
            vec![
                named_target("ps", s, q),
                named_target("pa", a, q),
                named_target("pb", b, q),
                named_target("pc", c, q),
            ],
            vec![procedure("main", body)],
        );
        let opts = ExecOptions {
            sample_dt: 0.004,
            ..ExecOptions::default()
        };
        let report = execute(&m, &robot, &opts);
        assert_clean(&report);
        assert_eq!(report.marks.len(), 5);
        let got: Vec<(&str, &str)> = report
            .closest
            .iter()
            .map(|c| (c.label, c.target.as_str()))
            .collect();
        assert_eq!(got, [("MoveL", "pa"), ("MoveC", "pb"), ("MoveL", "pc")]);
        let wrist_of = |j: &[f64; 6]| ik::singularity_distance(&robot, j).unwrap();
        for (entry, mark) in report.closest.iter().zip(&report.marks[1..4]) {
            assert_eq!(entry.span, mark.span);
            for kind in ik::SingularityKind::ALL {
                let (distance, t) = entry.of(kind);
                assert!(
                    t >= mark.t_start - 1e-9 && t <= mark.t_end + 1e-9,
                    "{} {kind:?} at {t}, move {}..{}",
                    entry.target,
                    mark.t_start,
                    mark.t_end
                );
                // A sample of the run at that time has that distance …
                let sample = report
                    .trajectory
                    .iter()
                    .find(|s| (s.t - t).abs() < 1e-9)
                    .unwrap_or_else(|| panic!("no sample at {t}"));
                assert!((wrist_of(&sample.joints).of(kind) - distance).abs() < 1e-12);
                // … and none inside the move comes closer.
                let inside = report
                    .trajectory
                    .iter()
                    .filter(|s| s.t > mark.t_start + 1e-9 && s.t < mark.t_end - 1e-9)
                    .map(|s| wrist_of(&s.joints).of(kind))
                    .fold(f64::INFINITY, f64::min);
                assert!(
                    distance <= inside + 1e-12,
                    "{kind:?}: {distance} > {inside}"
                );
            }
        }
    }

    #[test]
    fn singularity_texts_cover_every_variant() {
        let robot = irb4600_40_255();
        let chi = robot.offset_wrist_params().unwrap().chi();
        let r = f64::to_radians;
        let wrist = |a5: f64| [0.0, 0.0, 0.0, 0.0, a5, 0.0];
        let elbow = |a3: f64| [0.0, 0.0, a3, 0.0, 0.5, 0.0];
        let text = |kind, distance, joints: [f64; 6]| {
            singularity_text(&robot, kind, distance, Some(&joints))
        };
        use ik::SingularityKind::{Elbow, Shoulder, Wrist};
        assert_eq!(
            text(Wrist, r(1.2), wrist(r(1.2))),
            "near the wrist singularity (axis 5 at 1.2°)"
        );
        // Axis 5 with its sign; no sign on a value that prints as 0.0.
        assert_eq!(
            text(Wrist, r(0.5), wrist(r(-0.5))),
            "near the wrist singularity (axis 5 at -0.5°)"
        );
        assert_eq!(
            text(Wrist, r(0.01), wrist(r(-0.01))),
            "near the wrist singularity (axis 5 at 0.0°)"
        );
        assert_eq!(
            text(Wrist, r(1.2), wrist(r(178.8))),
            "near the wrist singularity (axis 5 1.2° from 180°)"
        );
        assert_eq!(
            text(Wrist, r(1.2), wrist(r(-178.8))),
            "near the wrist singularity (axis 5 1.2° from 180°)"
        );
        assert_eq!(
            text(Shoulder, 31.2, wrist(0.0)),
            "near the shoulder singularity (wrist centre 31 mm from axis 1)"
        );
        assert_eq!(
            text(Elbow, r(1.4), elbow(r(1.4) - chi)),
            "near the elbow singularity (arm nearly stretched, 1.4° from straight)"
        );
        assert_eq!(
            text(Elbow, r(1.2), elbow(std::f64::consts::PI - chi - r(1.2))),
            "near the elbow singularity (arm nearly folded flat, 1.2° from flat)"
        );
        // Without a posture: the near-0°, stretched wording.
        assert_eq!(
            singularity_text(&robot, Elbow, r(1.4), None),
            "near the elbow singularity (arm nearly stretched, 1.4° from straight)"
        );
    }

    /// A run of one `MoveL` named `pX`: a MoveAbsJ to the posture whose
    /// flange is `half` mm back along `dir` from the flange of `through`
    /// (same orientation), then the line to `half` mm forward, from stop
    /// to stop, sampled every 4 ms.
    fn one_line_through(through: [f64; 6], dir: DVec3, half: f64) -> RunReport {
        let robot = irb4600_40_255();
        let mid = fk::flange_pose(&robot, &through);
        let q = mid.rotation;
        let b0 = mid.translation - half * dir;
        let b1 = mid.translation + half * dir;
        let mut start = through;
        for k in 1..=100 {
            let flange = Pose {
                translation: mid.translation.lerp(b0, f64::from(k) / 100.0),
                rotation: q,
            };
            start = ik::nearest_to_seed(&robot, &flange, &start)
                .unwrap()
                .expect("the line's start must be reachable")
                .joints;
        }
        let jt = agg(vec![
            agg(start.iter().map(|j| lit(j.to_degrees())).collect()),
            agg(vec![lit(9e9); 6]),
        ]);
        let body = vec![
            motion(MotionKind::JointAbsolute, jt, "v1000", "fine"),
            motion(MotionKind::Linear, load(data(0)), "v500", "fine"),
        ];
        let m = module(
            vec![named_target("pX", b1, q)],
            vec![procedure("main", body)],
        );
        let opts = ExecOptions {
            sample_dt: 0.004,
            ..ExecOptions::default()
        };
        execute(&m, &robot, &opts)
    }

    /// The one note of `kind` ("wrist", "shoulder", "elbow") in a run of
    /// [`one_line_through`], checked against the run's own entry.
    fn the_note_of<'a>(report: &'a RunReport, kind: &str) -> &'a str {
        assert_clean(report);
        assert_eq!(report.closest.len(), 1, "{:?}", report.closest);
        let notes: Vec<&str> = singularity_notes(report)
            .into_iter()
            .filter(|n| n.contains(&format!("near the {kind} singularity")))
            .collect();
        assert_eq!(notes.len(), 1, "{:#?}", report.log);
        notes[0]
    }

    #[test]
    fn a_move_near_the_shoulder_singularity_logs_its_note() {
        // A line along world y whose wrist centre passes 30 mm from the
        // axis-1 line (the SC-M3-13 recipe): axis 2 leans back until the
        // wrist centre of [0, a2, -1, 0, 0.5, 0] is at x = 30 mm.
        let robot = irb4600_40_255();
        let posture = |a2: f64| [0.0, a2, -1.0, 0.0, 0.5, 0.0];
        let x = |a2: f64| fk::wrist_center(&robot, &posture(a2)).unwrap().x - 30.0;
        let (mut lo, mut hi) = (-1.5f64, 0.5f64);
        assert!(x(lo) * x(hi) < 0.0, "{} {}", x(lo), x(hi));
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if x(lo) * x(mid) <= 0.0 {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let through = posture(0.5 * (lo + hi));
        assert!(robot.within_limits(&through), "{through:?}");
        let report = one_line_through(through, DVec3::Y, 60.0);
        let note = the_note_of(&report, "shoulder");
        let c = &report.closest[0];
        assert!(c.shoulder.0 > 29.5 && c.shoulder.0 < 30.5, "{c:?}");
        let mark = &report.marks[1];
        assert!(c.shoulder.1 > mark.t_start && c.shoulder.1 <= mark.t_end);
        assert_eq!(
            note,
            format!(
                "note: MoveL pX: near the shoulder singularity (wrist centre 30 mm from axis 1) at t={:.3} s",
                c.shoulder.1
            )
        );
    }

    #[test]
    fn a_move_near_the_stretched_arm_logs_its_note() {
        // A 10 mm line along world y with the arm 1.5° from stretched in
        // its middle (the ends only a little nearer to stretched).
        let robot = irb4600_40_255();
        let chi = robot.offset_wrist_params().unwrap().chi();
        let through = [0.0, 0.5, 1.5f64.to_radians() - chi, 0.0, 0.6, 0.0];
        assert!(robot.within_limits(&through), "{through:?}");
        let report = one_line_through(through, DVec3::Y, 5.0);
        let note = the_note_of(&report, "elbow");
        let c = &report.closest[0];
        assert!(
            c.elbow.0 > 1f64.to_radians() && c.elbow.0 <= 1.5f64.to_radians() + 1e-6,
            "{c:?}"
        );
        assert_eq!(
            note,
            format!(
                "note: MoveL pX: near the elbow singularity (arm nearly stretched, {:.1}° from straight) at t={:.3} s",
                c.elbow.0.to_degrees(),
                c.elbow.1
            )
        );
    }

    #[test]
    fn a_zone_on_a_straight_reversal_is_logged_as_a_stop() {
        // MoveL p1 with z20, then straight back to p0. The corner zone
        // has no length there, so the planner stops 20 mm before p1
        // (A-M3-13). The log must say so and not call p1 a fly-by point.
        let robot = irb4600_40_255();
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let p0 = DVec3::new(1500.0, -200.0, 1300.0);
        let p1 = DVec3::new(1500.0, 0.0, 1300.0);
        let body = vec![
            motion(MotionKind::Joint, load(data(0)), "v1000", "fine"),
            motion(MotionKind::Linear, load(data(1)), "v400", "z20"),
            motion(MotionKind::Linear, load(data(0)), "v400", "fine"),
        ];
        let m = module(
            vec![named_target("p0", p0, q), named_target("p1", p1, q)],
            vec![procedure("main", body)],
        );
        let report = run(&m);
        assert_clean(&report);
        let line = report
            .log
            .iter()
            .find(|l| l.starts_with("MoveL p1:"))
            .unwrap_or_else(|| panic!("no log line for p1: {:#?}", report.log));
        assert!(!line.contains("fly-by"), "{line}");
        assert!(line.ends_with(", zone run as a stop point"), "{line}");
        // The TCP turned 20 mm short of p1 and came back to p0. (The
        // sample next to the turn can be a fraction of a millimetre
        // before it.)
        let out = &report.marks[1];
        let furthest = report
            .tcp_trace
            .iter()
            .filter(|s| s.t >= out.t_start)
            .map(|s| s.pos.y)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            furthest <= -20.0 + 1e-6,
            "went past the zone: y = {furthest}"
        );
        assert!(furthest > -20.5, "turned at y = {furthest}");
        let fin = fk::flange_pose(&robot, &report.final_joints).translation;
        assert!((fin - p0).length() < 0.1, "ended at {fin:?}");
    }

    #[test]
    fn logic_between_zoned_moves_flushes_the_queue_in_order() {
        // A Set between two zoned MoveLs synchronizes with the path
        // (A28): the I/O fires after the first move's path time, and the
        // log keeps motion before the Set.
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let a = DVec3::new(1500.0, -200.0, 1300.0);
        let b = DVec3::new(1500.0, 0.0, 1300.0);
        let c = DVec3::new(1500.0, 200.0, 1300.0);
        let body = vec![
            motion(MotionKind::Joint, robtarget_expr(a, q), "v1000", "fine"),
            motion(MotionKind::Linear, robtarget_expr(b, q), "v500", "z50"),
            instr(InstrKind::SetSignal {
                signal: load(ext("do_cut")),
                value: lit(1.0),
            }),
            motion(MotionKind::Linear, robtarget_expr(c, q), "v500", "fine"),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        let set = report
            .io_trace
            .first()
            .expect("the Set must be in the trace");
        assert!(set.t > 0.2, "Set fired at t={}", set.t);
        assert!(set.t < report.cycle_time_s);
        // The flush kept the move's log line ahead of the Set's.
        let i_move = report
            .log
            .iter()
            .position(|l| l.starts_with("MoveL"))
            .unwrap();
        let i_set = report
            .log
            .iter()
            .position(|l| l.starts_with("Set do_cut"))
            .unwrap();
        assert!(i_move < i_set);
    }

    #[test]
    fn zero_length_move_reorients_in_place() {
        let robot = irb4600_40_255();
        let q0 = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let p = DVec3::new(1500.0, 0.0, 1300.0);
        let q1 = q0 * glam::DQuat::from_rotation_z(0.8);
        let body = vec![
            motion(MotionKind::Joint, robtarget_expr(p, q0), "v1000", "fine"),
            motion(MotionKind::Linear, robtarget_expr(p, q1), "v1000", "fine"),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        let fin = fk::flange_pose(&robot, &report.final_joints);
        assert!((fin.translation - p).length() < 0.05);
        assert!(fin.rotation.angle_between(q1) < 1e-3);
    }

    #[test]
    fn out_of_reach_motion_names_the_target() {
        let mut far = var_num("Target_far", None);
        far.ty = TypeRef::Named("robtarget".to_owned());
        far.init = Some(robtarget_expr(
            DVec3::new(9000.0, 0.0, 1000.0),
            glam::DQuat::IDENTITY,
        ));
        let m = module(
            vec![far],
            vec![procedure(
                "main",
                vec![motion(MotionKind::Joint, load(data(0)), "v1000", "fine")],
            )],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("Target_far"), "{}", err.message);
        assert!(err.message.contains("out of reach"), "{}", err.message);
    }

    #[test]
    fn const_data_cannot_be_assigned() {
        let mut c = var_num("c", Some(5.0));
        c.storage = Storage::Constant;
        let m = module(
            vec![c],
            vec![procedure("main", vec![assign(place_of(data(0)), lit(6.0))])],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("CONST"), "{}", err.message);
    }

    #[test]
    fn runaway_loops_hit_the_instruction_budget() {
        let m = module(
            Vec::new(),
            vec![procedure("main", vec![instr(InstrKind::Jump { to: 0 })])],
        );
        let robot = irb4600_40_255();
        let opts = ExecOptions {
            max_instructions: 10_000,
            ..ExecOptions::default()
        };
        let report = execute(&m, &robot, &opts);
        let err = report.error.expect("must fail");
        assert!(
            err.message.contains("instruction budget"),
            "{}",
            err.message
        );
        assert_eq!(report.instructions, 10_001);
    }

    #[test]
    fn a_run_stops_when_asked() {
        // A loop that never ends on its own.
        let m = module(
            Vec::new(),
            vec![procedure("main", vec![instr(InstrKind::Jump { to: 0 })])],
        );
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicU64::new(u64::MAX));
        let opts = ExecOptions {
            stop: Some(Arc::clone(&stop)),
            progress_ms: Some(Arc::clone(&progress)),
            max_instructions: u64::MAX,
            ..ExecOptions::default()
        };
        let robot = irb4600_40_255();
        let report = std::thread::scope(|s| {
            let run = s.spawn(|| execute(&m, &robot, &opts));
            std::thread::sleep(std::time::Duration::from_millis(50));
            stop.store(true, Ordering::Relaxed);
            run.join().expect("the run returns")
        });
        let err = report.error.expect("stopped");
        assert_eq!(err.message, STOPPED);
        assert!(report.instructions > 1);
        // The clock was reported (no time passes in this loop).
        assert_eq!(progress.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn error_handlers_catch_raise_and_trynext_continues() {
        // RAISE 42 -> handler (filter 42) logs, TRYNEXT resumes after.
        let risky = RoutineIr {
            body: Body {
                instrs: vec![
                    instr(InstrKind::RaiseError {
                        code: Some(lit(42.0)),
                    }),
                    tpwrite(lit_str("after")),
                ],
            },
            error_handler: Some(ErrorHandlerIr {
                filter: vec![lit(42.0)],
                body: Body {
                    instrs: vec![
                        tpwrite(lit_str("caught")),
                        tpwrite(load(ext("ERRNO"))),
                        instr(InstrKind::SkipFailed),
                    ],
                },
                span: sp(),
            }),
            ..procedure("risky", Vec::new())
        };
        let main = procedure(
            "main",
            vec![
                instr(InstrKind::CallProcedure {
                    callee: Callee::Routine(1),
                    args: Vec::new(),
                }),
                tpwrite(lit_str("done")),
            ],
        );
        let m = module(Vec::new(), vec![main, risky]);
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec![
                "TPWrite: caught",
                "TPWrite: 42",
                "TPWrite: after",
                "TPWrite: done"
            ]
        );
    }

    #[test]
    fn handler_fall_through_reaches_the_system_error_handler() {
        // Kernel §7.1 p. 98: the end of an error handler reports the error
        // and stops execution — it does not return normally.
        let risky = RoutineIr {
            body: Body {
                instrs: vec![
                    instr(InstrKind::RaiseError {
                        code: Some(lit(9.0)),
                    }),
                    tpwrite(lit_str("never")),
                ],
            },
            error_handler: Some(ErrorHandlerIr {
                filter: Vec::new(),
                body: Body {
                    instrs: vec![tpwrite(lit_str("handling"))],
                },
                span: sp(),
            }),
            ..procedure("risky", Vec::new())
        };
        let main = procedure(
            "main",
            vec![instr(InstrKind::CallProcedure {
                callee: Callee::Routine(1),
                args: Vec::new(),
            })],
        );
        let m = module(Vec::new(), vec![main, risky]);
        let report = run(&m);
        let err = report.error.as_ref().expect("must fail");
        assert!(err.message.contains("not recovered"), "{}", err.message);
        assert!(err.message.contains('9'), "{}", err.message);
        assert_eq!(tp_lines(&report), vec!["TPWrite: handling"]);
    }

    #[test]
    fn unhandled_raise_ends_the_run() {
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![instr(InstrKind::RaiseError {
                    code: Some(lit(7.0)),
                })],
            )],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("unhandled error 7"), "{}", err.message);
    }

    // ---- Error model (M4-a1) ---------------------------------------------

    fn errno_expr() -> ExprIr {
        load(ext("ERRNO"))
    }

    /// A predefined name such as `ERR_DIVZERO` or `high`.
    fn predefined(name: &str) -> ExprIr {
        load(ext(name))
    }

    fn eq(l: ExprIr, r: ExprIr) -> ExprIr {
        bin(BinOpIr::Eq, l, r)
    }

    fn plus_one(place: SlotRef) -> Instr {
        assign(
            place_of(place.clone()),
            bin(BinOpIr::Add, load(place), lit(1.0)),
        )
    }

    fn call(idx: usize) -> Instr {
        instr(InstrKind::CallProcedure {
            callee: Callee::Routine(idx),
            args: Vec::new(),
        })
    }

    /// A call of a RAPID system procedure (`BookErrNo`, `ResetRetryCount`).
    fn sys_call(name: &str, args: Vec<ArgIr>) -> Instr {
        instr(InstrKind::CallProcedure {
            callee: Callee::External(nm(name)),
            args,
        })
    }

    fn raise_code(code: Option<ExprIr>) -> Instr {
        instr(InstrKind::RaiseError { code })
    }

    fn retry() -> Instr {
        instr(InstrKind::RetryFailed)
    }

    fn trynext() -> Instr {
        instr(InstrKind::SkipFailed)
    }

    fn if_not(cond: ExprIr, to: usize) -> Instr {
        instr(InstrKind::JumpIfNot { cond, to })
    }

    /// `x := 1 / divisor` into module data `x`.
    fn divide_into(x: usize, divisor: ExprIr) -> Instr {
        assign(place_of(data(x)), bin(BinOpIr::Div, lit(1.0), divisor))
    }

    fn with_handler(routine: RoutineIr, filter: Vec<ExprIr>, instrs: Vec<Instr>) -> RoutineIr {
        RoutineIr {
            error_handler: Some(ErrorHandlerIr {
                filter,
                body: Body { instrs },
                span: sp(),
            }),
            ..routine
        }
    }

    fn tpwrite_num(text: &str, num: ExprIr) -> Instr {
        instr(InstrKind::CallProcedure {
            callee: Callee::External(nm("TPWrite")),
            args: vec![
                ArgIr::Positional(lit_str(text)),
                ArgIr::Named {
                    name: nm("Num"),
                    value: Some(num),
                    span: sp(),
                },
            ],
        })
    }

    /// The log's "error ... handled in ..." lines.
    fn handled(report: &RunReport) -> Vec<&str> {
        report
            .log
            .iter()
            .filter(|l| l.starts_with("error ") && l.contains(" handled in "))
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn err_names_resolve_in_expressions() {
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    tpwrite(predefined("ERR_DIVZERO")),
                    tpwrite(predefined("err_wait_maxtime")),
                    tpwrite(predefined("ERR_MAXINTVAL")),
                    // dionum constants (3HAC050917-001 rev AC p. 1659).
                    tpwrite(predefined("low")),
                    tpwrite(predefined("high")),
                    tpwrite(predefined("edge")),
                    tpwrite(eq(predefined("ERR_DIVZERO"), predefined("ERR_DIVZERO"))),
                    tpwrite(eq(predefined("ERR_DIVZERO"), predefined("ERR_NOTPRES"))),
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec![
                "TPWrite: 1050",
                "TPWrite: 1179",
                "TPWrite: 1183",
                "TPWrite: 0",
                "TPWrite: 1",
                "TPWrite: 2",
                "TPWrite: TRUE",
                "TPWrite: FALSE",
            ]
        );

        // An error constant has no components; an unknown ERR_ name is
        // still an unknown name.
        let component = ExprIr::Load {
            place: Place {
                base: ext("ERR_DIVZERO"),
                projections: vec![Projection::Component(nm("x"))],
                span: sp(),
            },
        };
        let report = run(&module(
            Vec::new(),
            vec![procedure("main", vec![tpwrite(component)])],
        ));
        assert_eq!(
            error_of(&report),
            "'ERR_DIVZERO' (errnum) has no components"
        );
        let report = run(&module(
            Vec::new(),
            vec![procedure("main", vec![tpwrite(predefined("ERR_NOPE"))])],
        ));
        assert!(error_of(&report).starts_with("unknown name 'ERR_NOPE'"));
    }

    #[test]
    fn divzero_is_handled_with_err_divzero_and_retry() {
        // VAR num d := 0; x := 1 / d; TPWrite x;
        // ERROR IF ERRNO = ERR_DIVZERO THEN d := 4; RETRY; ENDIF
        let main = with_handler(
            procedure(
                "main",
                vec![divide_into(1, load(data(0))), tpwrite(load(data(1)))],
            ),
            Vec::new(),
            vec![
                if_not(eq(errno_expr(), predefined("ERR_DIVZERO")), 3),
                assign(place_of(data(0)), lit(4.0)),
                retry(),
                tpwrite(lit_str("not ERR_DIVZERO")),
            ],
        );
        let m = module(
            vec![var_num("d", Some(0.0)), var_num("x", Some(0.0))],
            vec![main],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: 0.25"]);
        assert_eq!(
            handled(&report),
            vec!["error ERR_DIVZERO handled in main (t=0.000 s)"]
        );
        // Without a handler the run ends with the constant's name and what
        // it means.
        let m = module(
            vec![var_num("d", Some(0.0)), var_num("x", Some(0.0))],
            vec![procedure("main", vec![divide_into(1, load(data(0)))])],
        );
        let report = run(&m);
        assert_eq!(
            error_of(&report),
            "unhandled error ERR_DIVZERO (division by zero)"
        );
        assert_logged(
            &report,
            "error: unhandled error ERR_DIVZERO (division by zero)",
        );
    }

    #[test]
    fn faults_raise_their_err_constants() {
        // DIV on a non-integer, MOD by zero, a function without RETURN:
        // each reaches the handler with its constant in ERRNO.
        let no_return = RoutineIr {
            kind: RoutineKindIr::Function(TypeRef::Num),
            ..procedure("f", Vec::new())
        };
        let call_f = ExprIr::CallFunction {
            callee: Callee::Routine(1),
            args: Vec::new(),
            span: sp(),
        };
        let main = with_handler(
            procedure(
                "main",
                vec![
                    tpwrite(bin(BinOpIr::IntDiv, lit(2.5), lit(1.0))),
                    tpwrite(bin(BinOpIr::Mod, lit(3.0), lit(0.0))),
                    tpwrite(call_f),
                    tpwrite(lit_str("end")),
                ],
            ),
            Vec::new(),
            vec![tpwrite(errno_expr()), trynext()],
        );
        let report = run(&module(Vec::new(), vec![main, no_return]));
        assert_clean(&report);
        let names: Vec<&str> = handled(&report)
            .iter()
            .map(|l| l.split(' ').nth(1).unwrap_or(""))
            .collect();
        assert_eq!(names, vec!["ERR_NOTINTVAL", "ERR_DIVZERO", "ERR_FNCNORET"]);
        assert_eq!(tp_lines(&report).last(), Some(&"TPWrite: end"));
    }

    #[test]
    fn out_of_bounds_index_raises_err_outofbnd() {
        // VAR num a{3}; x := a{5}; a{0} := 1; a{4} := 1; each one caught.
        let mut array = var_num("a", None);
        array.dims = vec![lit(3.0)];
        let at = |i: f64| Place {
            base: data(0),
            projections: vec![Projection::Index(vec![lit(i)])],
            span: sp(),
        };
        let main = with_handler(
            procedure(
                "main",
                vec![
                    assign(place_of(data(1)), ExprIr::Load { place: at(5.0) }),
                    tpwrite(lit_str("after read")),
                    assign(at(0.0), lit(1.0)),
                    tpwrite(lit_str("after write 0")),
                    assign(at(4.0), lit(1.0)),
                    tpwrite(lit_str("after write 4")),
                    assign(at(3.0), lit(7.0)),
                    tpwrite(ExprIr::Load { place: at(3.0) }),
                ],
            ),
            Vec::new(),
            vec![
                tpwrite(eq(errno_expr(), predefined("ERR_OUTOFBND"))),
                trynext(),
            ],
        );
        let report = run(&module(vec![array, var_num("x", Some(0.0))], vec![main]));
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec![
                "TPWrite: TRUE",
                "TPWrite: after read",
                "TPWrite: TRUE",
                "TPWrite: after write 0",
                "TPWrite: TRUE",
                "TPWrite: after write 4",
                "TPWrite: 7",
            ]
        );
    }

    #[test]
    fn missing_optional_parameter_raises_err_notpres() {
        // PROC p(\num opt) TPWrite opt; ... ERROR caught, TRYNEXT.
        let p = with_handler(
            RoutineIr {
                params: vec![ParamIr {
                    name: nm("opt"),
                    ty: TypeRef::Num,
                    mode: PassMode::ByValue,
                    optionality: Optionality::Optional { group: 0 },
                    dims: None,
                    span: sp(),
                }],
                ..procedure(
                    "p",
                    vec![tpwrite(load(SlotRef::Param(0))), tpwrite(lit_str("after"))],
                )
            },
            Vec::new(),
            vec![
                tpwrite(eq(errno_expr(), predefined("ERR_NOTPRES"))),
                trynext(),
            ],
        );
        let report = run(&module(
            Vec::new(),
            vec![procedure("main", vec![call(1)]), p],
        ));
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: TRUE", "TPWrite: after"]);
        assert_eq!(
            handled(&report),
            vec!["error ERR_NOTPRES handled in p (t=0.000 s)"]
        );
    }

    #[test]
    fn raise_outside_1_to_90_raises_err_illraise() {
        // RAISE 91, RAISE 0 and RAISE 2.5 are ERR_ILLRAISE; RAISE 1 and 90
        // are the program's own numbers (kernel p. 74).
        let main = with_handler(
            procedure(
                "main",
                vec![
                    raise_code(Some(lit(91.0))),
                    raise_code(Some(lit(0.0))),
                    raise_code(Some(lit(2.5))),
                    raise_code(Some(lit(1.0))),
                    raise_code(Some(lit(90.0))),
                    tpwrite(lit_str("end")),
                ],
            ),
            Vec::new(),
            vec![tpwrite(errno_expr()), trynext()],
        );
        let report = run(&module(Vec::new(), vec![main]));
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec![
                "TPWrite: 1069",
                "TPWrite: 1069",
                "TPWrite: 1069",
                "TPWrite: 1",
                "TPWrite: 90",
                "TPWrite: end",
            ]
        );
        assert_eq!(
            handled(&report)[0],
            "error ERR_ILLRAISE handled in main (t=0.000 s)"
        );
    }

    #[test]
    fn bookerrno_assigns_a_number_and_raise_uses_it() {
        // VAR errnum e1 := -1; VAR errnum e2 := -1; BookErrNo e1;
        // BookErrNo e2; RAISE e2; ERROR (e2) TPWrite ERRNO; TRYNEXT;
        let book = |i: usize| sys_call("BookErrNo", vec![ArgIr::Positional(load(data(i)))]);
        let main = with_handler(
            procedure(
                "main",
                vec![
                    book(0),
                    book(1),
                    tpwrite(load(data(0))),
                    tpwrite(load(data(1))),
                    raise_code(Some(load(data(1)))),
                    tpwrite(lit_str("after")),
                ],
            ),
            vec![load(data(1))],
            vec![tpwrite(errno_expr()), trynext()],
        );
        let vars = || vec![var_num("e1", Some(-1.0)), var_num("e2", Some(-1.0))];
        let report = run(&module(vars(), vec![main]));
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec![
                "TPWrite: 20001",
                "TPWrite: 20002",
                "TPWrite: 20002",
                "TPWrite: after"
            ]
        );
        assert_eq!(
            handled(&report),
            vec!["error 20002 handled in main (t=0.000 s)"]
        );

        // A number nobody booked is out of range.
        let report = run(&module(
            vars(),
            vec![procedure(
                "main",
                vec![book(0), raise_code(Some(lit(20002.0)))],
            )],
        ));
        assert!(
            error_of(&report).starts_with("unhandled error ERR_ILLRAISE (error number in RAISE"),
            "{}",
            error_of(&report)
        );

        // The variable must hold -1 (p. 51).
        let report = run(&module(
            vec![var_num("e1", Some(0.0))],
            vec![procedure("main", vec![book(0)])],
        ));
        assert_eq!(
            error_of(&report),
            "BookErrNo needs an errnum variable that holds -1 (it holds 0); declare it as \
             VAR errnum name := -1"
        );
    }

    #[test]
    fn error_inside_a_handler_reaches_the_system_error_handler() {
        // Kernel p. 98: errors inside an error handler go to the system
        // error handler - both one the handler causes and one a routine it
        // calls passes up.
        let main = with_handler(
            procedure("main", vec![raise_code(Some(lit(5.0)))]),
            Vec::new(),
            vec![divide_into(0, lit(0.0)), tpwrite(lit_str("never"))],
        );
        let report = run(&module(vec![var_num("x", Some(0.0))], vec![main]));
        assert_eq!(
            error_of(&report),
            "error ERR_DIVZERO (division by zero) inside the error handler of main reached \
             the system error handler (an error in an error handler cannot be recovered)"
        );
        assert!(tp_lines(&report).is_empty());

        let failing = procedure("q", vec![divide_into(0, lit(0.0))]);
        let main = with_handler(
            procedure("main", vec![raise_code(Some(lit(5.0)))]),
            Vec::new(),
            vec![call(1), trynext()],
        );
        let report = run(&module(vec![var_num("x", Some(0.0))], vec![main, failing]));
        assert!(
            error_of(&report).starts_with(
                "error ERR_DIVZERO (division by zero) inside the error handler of main"
            ),
            "{}",
            error_of(&report)
        );
    }

    #[test]
    fn coded_raise_inside_a_handler_reaches_the_system_error_handler() {
        // Kernel p. 74: "A raise statement including an error number must
        // not appear in the error handler of a routine."
        let sub = with_handler(
            procedure("sub", vec![raise_code(Some(lit(5.0)))]),
            Vec::new(),
            vec![raise_code(Some(lit(6.0)))],
        );
        // The caller's catch-all handler never sees it.
        let main = with_handler(
            procedure("main", vec![call(1)]),
            Vec::new(),
            vec![tpwrite(lit_str("caller caught")), trynext()],
        );
        let report = run(&module(Vec::new(), vec![main, sub]));
        assert_eq!(
            error_of(&report),
            "RAISE with an error number (6) inside the error handler of sub: such a RAISE \
             must not appear in an error handler; the system error handler stops execution"
        );
        assert!(tp_lines(&report).is_empty());
    }

    #[test]
    fn coded_raise_free_propagation_still_reaches_the_caller() {
        // A RAISE without a number in a handler passes the handled error
        // on to the caller (kernel §7.1), with the same ERRNO.
        let sub = with_handler(
            procedure("sub", vec![raise_code(Some(lit(33.0)))]),
            Vec::new(),
            vec![tpwrite(lit_str("sub")), raise_code(None)],
        );
        let main = with_handler(
            procedure("main", vec![call(1), tpwrite(lit_str("after"))]),
            vec![lit(33.0)],
            vec![tpwrite(errno_expr()), trynext()],
        );
        let report = run(&module(Vec::new(), vec![main, sub]));
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec!["TPWrite: sub", "TPWrite: 33", "TPWrite: after"]
        );
        assert_eq!(
            handled(&report),
            vec![
                "error 33 handled in sub (t=0.000 s)",
                "error 33 handled in main (t=0.000 s)"
            ]
        );
    }

    /// `x := 1 / d` with `d` 0 forever; the handler counts its RETRYs in
    /// `n`. Data: n (0), d (1), x (2).
    fn retry_module(handler: Vec<Instr>) -> ModuleIr {
        let main = with_handler(
            procedure(
                "main",
                vec![divide_into(2, load(data(1))), tpwrite(load(data(0)))],
            ),
            Vec::new(),
            handler,
        );
        module(
            vec![
                var_num("n", Some(0.0)),
                var_num("d", Some(0.0)),
                var_num("x", Some(0.0)),
            ],
            vec![main],
        )
    }

    #[test]
    fn fifth_retry_raises_err_excrtymax_into_the_same_handler() {
        // IF ERRNO = ERR_EXCRTYMAX THEN TPWrite "limit"; TRYNEXT; ENDIF
        // n := n + 1; RETRY;
        let handler = || {
            vec![
                if_not(eq(errno_expr(), predefined("ERR_EXCRTYMAX")), 3),
                tpwrite(lit_str("limit")),
                trynext(),
                plus_one(data(0)),
                retry(),
            ]
        };
        let report = run(&retry_module(handler()));
        assert_clean(&report);
        // The handler reached RETRY five times (n = 5): four ran the
        // division again, the fifth raised ERR_EXCRTYMAX there instead.
        assert_eq!(tp_lines(&report), vec!["TPWrite: limit", "TPWrite: 5"]);
        let lines = handled(&report);
        assert_eq!(lines.len(), 6, "{lines:#?}");
        assert!(
            lines[..5]
                .iter()
                .all(|l| l.starts_with("error ERR_DIVZERO "))
        );
        assert_eq!(lines[5], "error ERR_EXCRTYMAX handled in main (t=0.000 s)");

        // The limit comes from the options (NoOfRetry on a controller).
        let robot = irb4600_40_255();
        let opts = ExecOptions {
            max_retries: 1,
            ..ExecOptions::default()
        };
        let report = execute(&retry_module(handler()), &robot, &opts);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: limit", "TPWrite: 2"]);
        assert_eq!(
            handled(&report).len(),
            3,
            "two ERR_DIVZERO, one ERR_EXCRTYMAX"
        );

        // A RETRY while handling ERR_EXCRTYMAX stops the run.
        let report = run(&retry_module(vec![plus_one(data(0)), retry()]));
        assert_eq!(
            error_of(&report),
            "more than 4 RETRYs (ERR_EXCRTYMAX): the system error handler stops execution"
        );
    }

    #[test]
    fn reset_retry_count_allows_four_more() {
        // n := n + 1; IF n = 4 THEN ResetRetryCount; ENDIF
        // IF n < 8 THEN RETRY; ENDIF TRYNEXT;
        let handler = |reset: bool| {
            let reset_instr = if reset {
                sys_call("ResetRetryCount", Vec::new())
            } else {
                tpwrite(lit_str("no reset"))
            };
            vec![
                if_not(eq(errno_expr(), predefined("ERR_EXCRTYMAX")), 3),
                tpwrite(lit_str("limit")),
                trynext(),
                plus_one(data(0)),
                if_not(eq(load(data(0)), lit(4.0)), 6),
                reset_instr,
                if_not(bin(BinOpIr::Lt, load(data(0)), lit(8.0)), 8),
                retry(),
                trynext(),
            ]
        };
        // With the reset at the fourth RETRY: seven RETRYs, no limit.
        let report = run(&retry_module(handler(true)));
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: 8"]);
        // Without it, the fifth RETRY raises ERR_EXCRTYMAX.
        let report = run(&retry_module(handler(false)));
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec!["TPWrite: no reset", "TPWrite: limit", "TPWrite: 5"]
        );
    }

    #[test]
    fn retry_counter_resets_after_the_retried_instruction_succeeds() {
        // WHILE i < 6: x := 1 / d (fails once per pass, the handler sets
        // d := 1 and RETRYs); d := 0; i := i + 1. Six RETRYs in all, never
        // more than one in a row: no ERR_EXCRTYMAX.
        let main = with_handler(
            procedure(
                "main",
                vec![
                    if_not(bin(BinOpIr::Lt, load(data(1)), lit(6.0)), 5),
                    divide_into(2, load(data(0))),
                    assign(place_of(data(0)), lit(0.0)),
                    plus_one(data(1)),
                    instr(InstrKind::Jump { to: 0 }),
                    tpwrite(load(data(1))),
                ],
            ),
            Vec::new(),
            vec![assign(place_of(data(0)), lit(1.0)), retry()],
        );
        let m = module(
            vec![
                var_num("d", Some(0.0)),
                var_num("i", Some(0.0)),
                var_num("x", Some(0.0)),
            ],
            vec![main],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: 6"]);
        let lines = handled(&report);
        assert_eq!(lines.len(), 6);
        assert!(lines.iter().all(|l| l.starts_with("error ERR_DIVZERO ")));
    }

    #[test]
    fn trynext_after_a_failed_condition_does_not_take_the_branch() {
        // IF 1 / x > 0 THEN TPWrite "then"; ENDIF TPWrite "after";
        // ERROR TRYNEXT; with x = 0: the THEN body must not run.
        let main = with_handler(
            procedure(
                "main",
                vec![
                    if_not(
                        bin(
                            BinOpIr::Gt,
                            bin(BinOpIr::Div, lit(1.0), load(data(0))),
                            lit(0.0),
                        ),
                        2,
                    ),
                    tpwrite(lit_str("then")),
                    tpwrite(lit_str("after")),
                ],
            ),
            Vec::new(),
            vec![trynext()],
        );
        let report = run(&module(vec![var_num("x", Some(0.0))], vec![main]));
        assert_eq!(error_of(&report), rapid_sys::TRYNEXT_IN_CONDITION);
        assert!(tp_lines(&report).is_empty(), "{:?}", tp_lines(&report));
        assert_eq!(
            handled(&report),
            vec!["error ERR_DIVZERO handled in main (t=0.000 s)"]
        );

        // RETRY of the same condition stays legal: the handler mends x.
        let main = with_handler(
            procedure(
                "main",
                vec![
                    if_not(
                        bin(
                            BinOpIr::Gt,
                            bin(BinOpIr::Div, lit(1.0), load(data(0))),
                            lit(0.0),
                        ),
                        2,
                    ),
                    tpwrite(lit_str("then")),
                    tpwrite(lit_str("after")),
                ],
            ),
            Vec::new(),
            vec![assign(place_of(data(0)), lit(1.0)), retry()],
        );
        let report = run(&module(vec![var_num("x", Some(0.0))], vec![main]));
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: then", "TPWrite: after"]);
    }

    #[test]
    fn return_from_a_handler_resets_the_retry_counter() {
        // PROC sub: x := 1 / 0; ERROR k := k + 1; IF k < 4 RETRY; RETURN;
        // main calls it three times (k := 0 before each). Three RETRYs per
        // call: without the reset at RETURN the second call would reach
        // ERR_EXCRTYMAX (A-M4-U4 item 2).
        let sub = with_handler(
            procedure("sub", vec![divide_into(0, lit(0.0))]),
            Vec::new(),
            vec![
                plus_one(data(1)),
                if_not(bin(BinOpIr::Lt, load(data(1)), lit(4.0)), 3),
                retry(),
                instr(InstrKind::Return { value: None }),
            ],
        );
        let reset_k = || assign(place_of(data(1)), lit(0.0));
        let main = procedure(
            "main",
            vec![
                reset_k(),
                call(1),
                reset_k(),
                call(1),
                reset_k(),
                call(1),
                tpwrite(lit_str("end")),
            ],
        );
        let report = run(&module(
            vec![var_num("x", Some(0.0)), var_num("k", Some(0.0))],
            vec![main, sub],
        ));
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: end"]);
        let lines = handled(&report);
        assert_eq!(lines.len(), 12, "{lines:#?}");
        assert!(
            lines
                .iter()
                .all(|l| *l == "error ERR_DIVZERO handled in sub (t=0.000 s)"),
            "{lines:#?}"
        );
    }

    #[test]
    fn assigning_an_absent_optional_parameter_raises_err_notpres() {
        // PROC p(\num opt) opt := 5; TPWrite Present-like probe; called as
        // `p;`: the assignment raises ERR_NOTPRES and does not make the
        // parameter present (the read after TRYNEXT raises again).
        let p = with_handler(
            RoutineIr {
                params: vec![ParamIr {
                    name: nm("opt"),
                    ty: TypeRef::Num,
                    mode: PassMode::ByValue,
                    optionality: Optionality::Optional { group: 0 },
                    dims: None,
                    span: sp(),
                }],
                ..procedure(
                    "p",
                    vec![
                        assign(place_of(SlotRef::Param(0)), lit(5.0)),
                        tpwrite(load(SlotRef::Param(0))),
                        tpwrite(lit_str("after")),
                    ],
                )
            },
            Vec::new(),
            vec![
                tpwrite(eq(errno_expr(), predefined("ERR_NOTPRES"))),
                trynext(),
            ],
        );
        let report = run(&module(
            Vec::new(),
            vec![procedure("main", vec![call(1)]), p],
        ));
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec!["TPWrite: TRUE", "TPWrite: TRUE", "TPWrite: after"]
        );
        assert_eq!(handled(&report).len(), 2);
    }

    #[test]
    fn failed_coded_raise_inside_a_handler_names_its_failure() {
        // ERROR RAISE 91; - the RAISE itself fails (out of range).
        let main = with_handler(
            procedure("main", vec![raise_code(Some(lit(5.0)))]),
            Vec::new(),
            vec![raise_code(Some(lit(91.0)))],
        );
        let report = run(&module(Vec::new(), vec![main]));
        assert!(
            error_of(&report).starts_with(
                "a RAISE with an error number inside the error handler of main failed with \
                 error ERR_ILLRAISE (error number in RAISE is out of range"
            ),
            "{}",
            error_of(&report)
        );
    }

    #[test]
    fn errnum_and_dionum_data_default_to_zero() {
        // VAR errnum e; VAR dionum d; VAR errnum a{3}; read with no value.
        let named = |name: &str, ty: &str| DataIr {
            ty: TypeRef::Named(ty.to_owned()),
            ..var_num(name, None)
        };
        let mut array = named("a", "errnum");
        array.dims = vec![lit(3.0)];
        let at = |i: f64| ExprIr::Load {
            place: Place {
                base: data(2),
                projections: vec![Projection::Index(vec![lit(i)])],
                span: sp(),
            },
        };
        let main = procedure(
            "main",
            vec![
                tpwrite(load(data(0))),
                tpwrite(load(data(1))),
                tpwrite(at(3.0)),
            ],
        );
        let report = run(&module(
            vec![named("e", "errnum"), named("d", "dionum"), array],
            vec![main],
        ));
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec!["TPWrite: 0", "TPWrite: 0", "TPWrite: 0"]
        );
    }

    #[test]
    fn tpwrite_num_has_no_space_and_six_digits() {
        // TPWrite p. 884: `TPWrite "No of produced parts="\Num:=reg1;`
        // prints "No of produced parts=5"; p. 885: 6 significant digits,
        // a decimal part below 0.000005 or above 0.999995 rounds.
        let bool_opt = instr(InstrKind::CallProcedure {
            callee: Callee::External(nm("TPWrite")),
            args: vec![
                ArgIr::Positional(lit_str("ok ")),
                ArgIr::Named {
                    name: nm("Bool"),
                    value: Some(lit_bool(true)),
                    span: sp(),
                },
            ],
        });
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    tpwrite_num("No of produced parts=", lit(5.0)),
                    tpwrite_num("third=", bin(BinOpIr::Div, lit(1.0), lit(3.0))),
                    tpwrite_num("x=", lit(3.000_000_1)),
                    tpwrite_num("y=", lit(1_234.567_89)),
                    bool_opt,
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec![
                "TPWrite: No of produced parts=5",
                "TPWrite: third=0.333333",
                "TPWrite: x=3",
                "TPWrite: y=1234.57",
                "TPWrite: ok TRUE",
            ]
        );
    }

    #[test]
    fn long_jmp_all_err_is_an_honest_not_yet_error() {
        let report = run(&module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![tpwrite(predefined("LONG_JMP_ALL_ERR"))],
            )],
        ));
        assert_eq!(error_of(&report), rapid_sys::LONG_JMP_NOT_YET);
        // In a handler filter it is not a number that silently catches
        // nothing.
        let main = with_handler(
            procedure("main", vec![raise_code(Some(lit(3.0)))]),
            vec![predefined("LONG_JMP_ALL_ERR")],
            vec![trynext()],
        );
        let report = run(&module(Vec::new(), vec![main]));
        assert_eq!(
            error_of(&report),
            "error recovery with long jump (LONG_JMP_ALL_ERR) is not supported yet"
        );
    }

    #[test]
    fn err_names_in_a_handler_filter_select_the_handler() {
        // sub1: ERROR (ERR_DIVZERO) catches its division by zero; sub2:
        // ERROR (ERR_OUTOFBND) lets it pass to main's handler.
        let sub1 = with_handler(
            procedure("sub1", vec![divide_into(0, lit(0.0))]),
            vec![predefined("ERR_DIVZERO")],
            vec![tpwrite(lit_str("sub1 caught")), trynext()],
        );
        let sub2 = with_handler(
            procedure("sub2", vec![divide_into(0, lit(0.0))]),
            vec![predefined("ERR_OUTOFBND")],
            vec![tpwrite(lit_str("sub2 caught")), trynext()],
        );
        let main = with_handler(
            procedure("main", vec![call(1), call(2), tpwrite(lit_str("end"))]),
            Vec::new(),
            vec![
                tpwrite(eq(errno_expr(), predefined("ERR_DIVZERO"))),
                trynext(),
            ],
        );
        let report = run(&module(
            vec![var_num("x", Some(0.0))],
            vec![main, sub1, sub2],
        ));
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec!["TPWrite: sub1 caught", "TPWrite: TRUE", "TPWrite: end"]
        );
        assert_eq!(
            handled(&report),
            vec![
                "error ERR_DIVZERO handled in sub1 (t=0.000 s)",
                "error ERR_DIVZERO handled in main (t=0.000 s)"
            ]
        );
    }

    #[test]
    fn retry_in_the_caller_after_a_propagated_raise_reexecutes_the_call() {
        // Kernel p. 100: routine2 raises 56, its handler passes it on with
        // RAISE; main's ERROR (56) RETRY runs the call again.
        let routine2 = with_handler(
            procedure(
                "routine2",
                vec![
                    plus_one(data(0)),
                    if_not(eq(load(data(0)), lit(1.0)), 3),
                    raise_code(Some(lit(56.0))),
                    tpwrite(lit_str("routine2 done")),
                ],
            ),
            Vec::new(),
            vec![raise_code(None)],
        );
        let main = with_handler(
            procedure("main", vec![call(1), tpwrite(load(data(0)))]),
            vec![lit(56.0)],
            vec![retry()],
        );
        let report = run(&module(vec![var_num("n", Some(0.0))], vec![main, routine2]));
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec!["TPWrite: routine2 done", "TPWrite: 2"]
        );
        assert_eq!(
            handled(&report),
            vec![
                "error 56 handled in routine2 (t=0.000 s)",
                "error 56 handled in main (t=0.000 s)"
            ]
        );
    }

    #[test]
    fn retry_of_a_raise_in_the_same_routine_reaches_the_retry_limit() {
        // A-M4-U16: RETRY after `RAISE 7` in the same routine runs the
        // RAISE again; the fifth RETRY raises ERR_EXCRTYMAX instead, which
        // a handler without a RETRY for it ends with TRYNEXT.
        let main = with_handler(
            procedure(
                "main",
                vec![raise_code(Some(lit(7.0))), tpwrite(lit_str("after"))],
            ),
            Vec::new(),
            vec![
                if_not(eq(errno_expr(), predefined("ERR_EXCRTYMAX")), 2),
                trynext(),
                retry(),
            ],
        );
        let report = run(&module(Vec::new(), vec![main]));
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: after"]);
        let lines = handled(&report);
        assert_eq!(lines.len(), 6, "{lines:#?}");
        assert!(lines[..5].iter().all(|l| l.starts_with("error 7 ")));
        assert_eq!(lines[5], "error ERR_EXCRTYMAX handled in main (t=0.000 s)");
    }

    #[test]
    fn handled_error_lines_carry_the_virtual_time() {
        // WaitTime 1.5; RAISE 3: the handled line has the clock.
        let main = with_handler(
            procedure(
                "main",
                vec![
                    instr(InstrKind::WaitTime {
                        seconds: lit(1.5),
                        extras: Vec::new(),
                    }),
                    raise_code(Some(lit(3.0))),
                ],
            ),
            Vec::new(),
            vec![trynext()],
        );
        let report = run(&module(Vec::new(), vec![main]));
        assert_clean(&report);
        assert_eq!(
            handled(&report),
            vec!["error 3 handled in main (t=1.500 s)"]
        );
    }

    #[test]
    fn optional_parameters_and_present() {
        // PROC greet(\num bonus): Present(bonus) decides the branch.
        let present = ExprIr::CallFunction {
            callee: Callee::External(nm("Present")),
            args: vec![ArgIr::Positional(load(SlotRef::Param(0)))],
            span: sp(),
        };
        let greet = RoutineIr {
            params: vec![ParamIr {
                name: nm("bonus"),
                ty: TypeRef::Num,
                mode: PassMode::ByValue,
                optionality: Optionality::Optional { group: 0 },
                dims: None,
                span: sp(),
            }],
            body: Body {
                instrs: vec![
                    instr(InstrKind::JumpIfNot {
                        cond: present,
                        to: 3,
                    }),
                    tpwrite(lit_str("with bonus")),
                    instr(InstrKind::Jump { to: 4 }),
                    tpwrite(lit_str("no bonus")),
                ],
            },
            ..procedure("greet", Vec::new())
        };
        let main = procedure(
            "main",
            vec![
                instr(InstrKind::CallProcedure {
                    callee: Callee::Routine(1),
                    args: vec![ArgIr::Named {
                        name: nm("bonus"),
                        value: Some(lit(1.0)),
                        span: sp(),
                    }],
                }),
                instr(InstrKind::CallProcedure {
                    callee: Callee::Routine(1),
                    args: Vec::new(),
                }),
            ],
        );
        let m = module(Vec::new(), vec![main, greet]);
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec!["TPWrite: with bonus", "TPWrite: no bonus"]
        );
    }

    #[test]
    fn unknown_names_are_honest_errors() {
        // Unknown function.
        let call = ExprIr::CallFunction {
            callee: Callee::External(nm("CosineOf")),
            args: vec![ArgIr::Positional(lit(1.0))],
            span: sp(),
        };
        let report = run(&module(
            Vec::new(),
            vec![procedure("main", vec![tpwrite(call)])],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("cosineof"), "{}", err.message);
        assert!(err.message.contains("not available"), "{}", err.message);

        // Unknown procedure.
        let report = run(&module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![instr(InstrKind::CallProcedure {
                    callee: Callee::External(nm("MyRoutine")),
                    args: Vec::new(),
                })],
            )],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("myroutine"), "{}", err.message);

        // Unknown data (vmax is deliberately not predefined).
        let report = run(&module(
            Vec::new(),
            vec![procedure("main", vec![tpwrite(load(ext("vmax")))])],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("vmax"), "{}", err.message);
    }

    #[test]
    fn div_and_mod_guard_their_operands() {
        let report = run(&module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![tpwrite(bin(BinOpIr::IntDiv, lit(1.0), lit(0.0)))],
            )],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("division by zero"), "{}", err.message);

        let report = run(&module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![tpwrite(bin(BinOpIr::IntDiv, lit(2.5), lit(1.0)))],
            )],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("integer operands"), "{}", err.message);
    }

    #[test]
    fn offs_displaces_a_robtarget() {
        // Offs([..], 1, 2, 3) moves trans; the rest stays (§2.75).
        let base = robtarget_expr(DVec3::new(100.0, 200.0, 300.0), glam::DQuat::IDENTITY);
        let offs = ExprIr::CallFunction {
            callee: Callee::External(nm("Offs")),
            args: vec![
                ArgIr::Positional(base),
                ArgIr::Positional(lit(1.0)),
                ArgIr::Positional(lit(2.0)),
                ArgIr::Positional(lit(3.0)),
            ],
            span: sp(),
        };
        let trans = ExprIr::Load {
            place: Place {
                base: data(0),
                projections: vec![Projection::Component(nm("trans"))],
                span: sp(),
            },
        };
        let mut rt = var_num("rt", None);
        rt.ty = TypeRef::Named("robtarget".to_owned());
        let m = module(
            vec![rt],
            vec![procedure(
                "main",
                vec![assign(place_of(data(0)), offs), tpwrite(trans)],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_logged(&report, "TPWrite: [101, 202, 303]");
    }

    #[test]
    fn exit_stops_the_program_cleanly() {
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    tpwrite(lit_str("before")),
                    instr(InstrKind::ExitProgram),
                    tpwrite(lit_str("never")),
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: before"]);
        assert_logged(&report, "EXIT");
    }

    // ---- Motion settings and motion arguments ----------------------------

    /// A call of a system procedure, such as `AccSet 50, 100`.
    fn setting(name: &str, args: Vec<ArgIr>) -> Instr {
        instr(InstrKind::CallProcedure {
            callee: Callee::External(nm(name)),
            args,
        })
    }

    fn pos(e: ExprIr) -> ArgIr {
        ArgIr::Positional(e)
    }

    /// `\Name`.
    fn switch(name: &str) -> ArgIr {
        ArgIr::Named {
            name: nm(name),
            value: None,
            span: sp(),
        }
    }

    /// `\Name := value`.
    fn opt(name: &str, value: f64) -> ArgIr {
        ArgIr::Named {
            name: nm(name),
            value: Some(lit(value)),
            span: sp(),
        }
    }

    fn accset(acc: f64, ramp: f64) -> Instr {
        setting("AccSet", vec![pos(lit(acc)), pos(lit(ramp))])
    }

    /// [`motion`] with options in the instruction (`\V:=300`).
    fn motion_with(
        kind: MotionKind,
        target: ExprIr,
        speed: &str,
        zone: &str,
        extras: Vec<ArgIr>,
    ) -> Instr {
        instr(InstrKind::Motion(Box::new(MotionIr {
            kind,
            via: None,
            target,
            speed: load(ext(speed)),
            zone: load(ext(zone)),
            tool: None,
            workobject: None,
            extras,
        })))
    }

    /// Flange Z along world +X, as in the other motion tests.
    fn line_q() -> glam::DQuat {
        glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2)
    }

    const LINE_FROM: DVec3 = DVec3::new(1500.0, -250.0, 1300.0);
    const LINE_TO: DVec3 = DVec3::new(1500.0, 250.0, 1300.0);

    /// `MoveJ` to the start of a 500 mm line along world y (a stop point),
    /// then `before`, then `MoveL pB` to its end, a stop point, with the
    /// given speed data and options.
    fn line_program(before: Vec<Instr>, speed: &str, extras: Vec<ArgIr>) -> ModuleIr {
        let mut body = vec![motion(
            MotionKind::Joint,
            robtarget_expr(LINE_FROM, line_q()),
            "v1000",
            "fine",
        )];
        body.extend(before);
        body.push(motion_with(
            MotionKind::Linear,
            load(data(0)),
            speed,
            "fine",
            extras,
        ));
        module(
            vec![named_target("pB", LINE_TO, line_q())],
            vec![procedure("main", body)],
        )
    }

    /// Run with 4 ms samples (the default 20 ms is too coarse to read an
    /// acceleration from).
    fn run_fine(module: &ModuleIr) -> RunReport {
        let robot = irb4600_40_255();
        let opts = ExecOptions {
            sample_dt: 0.004,
            ..ExecOptions::default()
        };
        execute(module, &robot, &opts)
    }

    /// Start and end time of the last instruction with a duration.
    fn last_move(report: &RunReport) -> (f64, f64) {
        let mark = report.marks.last().expect("a move must have run");
        (mark.t_start, mark.t_end)
    }

    fn last_move_time(report: &RunReport) -> f64 {
        let (start, end) = last_move(report);
        end - start
    }

    /// The acceleration (mm/s²) the TCP leaves a stop with at time
    /// `t_start`, read from the three samples after it: from rest at a
    /// constant acceleration the TCP is `a·t²/2` from the stop.
    fn start_acceleration(report: &RunReport, t_start: f64, dt: f64) -> [f64; 3] {
        let i0 = report
            .tcp_trace
            .iter()
            .rposition(|s| s.t <= t_start + 1e-9)
            .expect("a sample at the stop");
        let p0 = report.tcp_trace[i0].pos;
        let mut out = [0.0; 3];
        for (k, a) in out.iter_mut().enumerate() {
            let s = &report.tcp_trace[i0 + k + 1];
            let t = s.t - t_start;
            #[allow(clippy::cast_precision_loss)]
            let expect_t = (k + 1) as f64 * dt;
            assert!((t - expect_t).abs() < 1e-9, "sample {k} at {t} s");
            *a = 2.0 * (s.pos - p0).length() / (t * t);
        }
        out
    }

    /// Peak TCP speed (mm/s) between two times, from the TCP trace.
    fn peak_tcp_speed(report: &RunReport, from: f64, to: f64) -> f64 {
        let mut peak = 0.0f64;
        for w in report.tcp_trace.windows(2) {
            let dt = w[1].t - w[0].t;
            if dt > 1e-9 && w[0].t >= from - 1e-9 && w[1].t <= to + 1e-9 {
                peak = peak.max((w[1].pos - w[0].pos).length() / dt);
            }
        }
        peak
    }

    fn notes(report: &RunReport, containing: &str) -> usize {
        report
            .log
            .iter()
            .filter(|l| l.starts_with("note: ") && l.contains(containing))
            .count()
    }

    #[track_caller]
    fn error_of(report: &RunReport) -> &str {
        match &report.error {
            Some(e) => &e.message,
            None => panic!("the run must fail; log: {:#?}", report.log),
        }
    }

    /// The motion settings a program leaves behind.
    #[track_caller]
    fn settings_after(module: &ModuleIr) -> MotionSettings {
        let robot = irb4600_40_255();
        let opts = ExecOptions::default();
        let mut engine = Engine::new(module, &robot, &opts);
        assert!(
            matches!(engine.run(), Ok(())),
            "the run failed: {:#?}",
            engine.log
        );
        engine.settings
    }

    /// The ramp time `v / a` of a 1000 mm/s move at the planning
    /// acceleration: a line of 500 mm takes `0.5 s` plus this.
    const RAMP_V1000: f64 = 1000.0 / path::PLANNING_TCP_ACCEL;

    #[test]
    fn accset_halves_acceleration() {
        // A fine MoveL of 500 mm at v1000 takes length/speed plus one
        // ramp time speed/acceleration. AccSet 50 halves the
        // acceleration, so the ramp time doubles; the speed stays.
        let plain = run_fine(&line_program(Vec::new(), "v1000", Vec::new()));
        assert_clean(&plain);
        let half = run_fine(&line_program(
            vec![accset(50.0, 100.0)],
            "v1000",
            Vec::new(),
        ));
        assert_clean(&half);
        let ramp_plain = last_move_time(&plain) - 0.5;
        let ramp_half = last_move_time(&half) - 0.5;
        assert!(
            (ramp_plain / RAMP_V1000 - 1.0).abs() < 0.02,
            "ramp {ramp_plain} s"
        );
        assert!(
            (ramp_half / ramp_plain - 2.0).abs() < 0.02,
            "ramps {ramp_plain} s and {ramp_half} s"
        );
        for report in [&plain, &half] {
            let (from, to) = last_move(report);
            let peak = peak_tcp_speed(report, from, to);
            assert!((peak / 1000.0 - 1.0).abs() < 0.01, "peak {peak} mm/s");
            assert!(notes(report, "AccSet") == 0, "{:#?}", report.log);
        }
        // A joint move follows the setting too: the axes ramp at half
        // their acceleration, so a move that is not held to its speed
        // data by the chord takes longer. (5° on axes 2 and 3 is too
        // short to reach an axis speed; its time is two ramps.)
        let jt = |deg: [f64; 6]| {
            agg(vec![
                agg(deg.iter().map(|d| lit(*d)).collect()),
                agg(vec![lit(9e9); 6]),
            ])
        };
        let joint_program = |before: Vec<Instr>| {
            let mut body = vec![motion(
                MotionKind::JointAbsolute,
                jt([0.0, 20.0, -20.0, 0.0, 30.0, 0.0]),
                "v1000",
                "fine",
            )];
            body.extend(before);
            body.push(motion(
                MotionKind::JointAbsolute,
                jt([0.0, 25.0, -25.0, 0.0, 30.0, 0.0]),
                "v7000",
                "fine",
            ));
            module(Vec::new(), vec![procedure("main", body)])
        };
        let plain = run(&joint_program(Vec::new()));
        assert_clean(&plain);
        let quarter = run(&joint_program(vec![accset(25.0, 100.0)]));
        assert_clean(&quarter);
        // Two ramps of a triangular profile: time goes with 1/sqrt(a).
        let ratio = last_move_time(&quarter) / last_move_time(&plain);
        assert!((ratio - 2.0).abs() < 1e-6, "ratio {ratio}");
    }

    #[test]
    fn accset_is_not_applied_twice() {
        // AccSet 50 on a fine MoveL from rest: the TCP leaves the stop at
        // half the planning acceleration, not a quarter (the factor goes
        // to the planner once, with the move).
        let dt = 0.004;
        let plain = run_fine(&line_program(Vec::new(), "v1000", Vec::new()));
        assert_clean(&plain);
        for a in start_acceleration(&plain, last_move(&plain).0, dt) {
            assert!(
                (a / path::PLANNING_TCP_ACCEL - 1.0).abs() < 0.02,
                "plain: {a} mm/s²"
            );
        }
        let half = run_fine(&line_program(
            vec![accset(50.0, 100.0)],
            "v1000",
            Vec::new(),
        ));
        assert_clean(&half);
        for a in start_acceleration(&half, last_move(&half).0, dt) {
            assert!(
                (a / (0.5 * path::PLANNING_TCP_ACCEL) - 1.0).abs() < 0.02,
                "AccSet 50: {a} mm/s²"
            );
        }
        // Set twice, it is still a half: the setting replaces, it does
        // not multiply.
        let twice = run_fine(&line_program(
            vec![accset(50.0, 100.0), accset(50.0, 100.0)],
            "v1000",
            Vec::new(),
        ));
        assert_clean(&twice);
        assert!((last_move_time(&twice) - last_move_time(&half)).abs() < 1e-12);
        // And back to 100 it is the plain run again.
        let back = run_fine(&line_program(
            vec![accset(50.0, 100.0), accset(100.0, 100.0)],
            "v1000",
            Vec::new(),
        ));
        assert_clean(&back);
        assert!((last_move_time(&back) - last_move_time(&plain)).abs() < 1e-12);
    }

    #[test]
    fn accset_below_20_uses_20() {
        // "Input value < 20% gives 20% of maximum acceleration": the ramp
        // time of the 500 mm line is five times the plain one, for 10 as
        // for 20.
        let plain = run_fine(&line_program(Vec::new(), "v1000", Vec::new()));
        let at_20 = run_fine(&line_program(
            vec![accset(20.0, 100.0)],
            "v1000",
            Vec::new(),
        ));
        let at_10 = run_fine(&line_program(
            vec![accset(10.0, 100.0)],
            "v1000",
            Vec::new(),
        ));
        for report in [&plain, &at_20, &at_10] {
            assert_clean(report);
        }
        let ramp_plain = last_move_time(&plain) - 0.5;
        let ramp_20 = last_move_time(&at_20) - 0.5;
        assert!(
            (ramp_20 / ramp_plain - 5.0).abs() < 0.05,
            "ramps {ramp_plain} s and {ramp_20} s"
        );
        assert!((last_move_time(&at_10) - last_move_time(&at_20)).abs() < 1e-12);
        assert_eq!(notes(&at_10, "an Acc below 20 is used as 20"), 1);
        assert_eq!(notes(&at_20, "below 20"), 0);
        let kept = settings_after(&line_program(vec![accset(10.0, 5.0)], "v1000", Vec::new()));
        assert_eq!((kept.accel_pct, kept.ramp_pct), (20.0, 10.0));
        // Above 100 is used as 100: the plain run, with a note.
        let over = run_fine(&line_program(
            vec![accset(250.0, 100.0)],
            "v1000",
            Vec::new(),
        ));
        assert_clean(&over);
        assert!((last_move_time(&over) - last_move_time(&plain)).abs() < 1e-12);
        assert_eq!(notes(&over, "above 100 is used as 100"), 1);
    }

    #[test]
    fn accset_ramp_is_recorded_with_a_note() {
        // Ramp and \FinePointRamp are kept, and the log says once that
        // they do not change the run; the move takes its plain time.
        let plain = run_fine(&line_program(Vec::new(), "v1000", Vec::new()));
        assert_clean(&plain);
        let note = "AccSet Ramp / FinePointRamp are recorded but not modelled";
        let ramp = line_program(
            vec![accset(100.0, 50.0), accset(100.0, 60.0)],
            "v1000",
            Vec::new(),
        );
        let report = run_fine(&ramp);
        assert_clean(&report);
        assert_eq!(notes(&report, note), 1, "{:#?}", report.log);
        assert!((last_move_time(&report) - last_move_time(&plain)).abs() < 1e-12);
        let kept = settings_after(&ramp);
        assert_eq!(
            (kept.accel_pct, kept.ramp_pct, kept.fine_point_ramp_pct),
            (100.0, 60.0, 100.0)
        );

        let fine_point = line_program(
            vec![setting(
                "AccSet",
                vec![pos(lit(100.0)), pos(lit(100.0)), opt("FinePointRamp", 40.0)],
            )],
            "v1000",
            Vec::new(),
        );
        let report = run_fine(&fine_point);
        assert_clean(&report);
        assert_eq!(notes(&report, note), 1, "{:#?}", report.log);
        assert!((last_move_time(&report) - last_move_time(&plain)).abs() < 1e-12);
        assert_eq!(settings_after(&fine_point).fine_point_ramp_pct, 40.0);
        // AccSet 100, 100 has nothing to say.
        let quiet = run_fine(&line_program(
            vec![accset(100.0, 100.0)],
            "v1000",
            Vec::new(),
        ));
        assert_eq!(notes(&quiet, "AccSet"), 0, "{:#?}", quiet.log);

        // \FinePointRamp outside (0, 100], an argument of the wrong kind,
        // a missing one and an unknown option each end the run with a
        // message that names the argument.
        let failing = |args: Vec<ArgIr>| {
            run(&line_program(
                vec![setting("AccSet", args)],
                "v1000",
                Vec::new(),
            ))
        };
        let report = failing(vec![
            pos(lit(100.0)),
            pos(lit(100.0)),
            opt("FinePointRamp", 0.0),
        ]);
        let err = error_of(&report);
        assert!(
            err.contains("AccSet \\FinePointRamp") && err.contains("got 0"),
            "{err}"
        );
        let report = failing(vec![pos(lit(100.0)), pos(lit_bool(true))]);
        assert_eq!(error_of(&report), "AccSet Ramp: expected a num, got a bool");
        let report = failing(vec![pos(lit(100.0))]);
        assert!(
            error_of(&report).starts_with("AccSet takes two numbers"),
            "{}",
            error_of(&report)
        );
        let report = failing(vec![
            pos(lit(100.0)),
            pos(lit(100.0)),
            switch("FinePointRamp"),
        ]);
        assert!(
            error_of(&report).contains("\\FinePointRamp:=<number>"),
            "{}",
            error_of(&report)
        );
        let report = failing(vec![pos(lit(100.0)), pos(lit(100.0)), opt("Jerk", 3.0)]);
        assert_eq!(
            error_of(&report),
            "AccSet has no argument \\Jerk (it takes only \\FinePointRamp)"
        );
    }

    #[test]
    fn timed_move_takes_at_least_t() {
        // MoveL over 500 mm with \T:=5: the speed is 500 mm / 5 s, and
        // with the two ramps the move takes a little more than 5 s
        // ("the actual movement time will be larger than the programmed
        // time" from or to a stop point).
        let timed = run_fine(&line_program(Vec::new(), "v1000", vec![opt("T", 5.0)]));
        assert_clean(&timed);
        // (The ramps cost 100 mm/s over the planning acceleration, 7 ms,
        // and up to 10 ms more each where the planner's 0.5 mm grid
        // takes a whole step to reach so low a speed.)
        let time = last_move_time(&timed);
        assert!((5.0..5.03).contains(&time), "{time} s");
        let (from, to) = last_move(&timed);
        let peak = peak_tcp_speed(&timed, from, to);
        assert!((peak / 100.0 - 1.0).abs() < 0.01, "peak {peak} mm/s");
        assert_eq!(notes(&timed, "is ignored"), 0, "{:#?}", timed.log);

        // The run's speed override stretches the time like any speed:
        // at 50 % the same move takes 10 s plus its (shorter) ramps.
        let robot = irb4600_40_255();
        let slow = execute(
            &line_program(Vec::new(), "v1000", vec![opt("T", 5.0)]),
            &robot,
            &ExecOptions {
                sample_dt: 0.004,
                speed_override: 0.5,
                ..ExecOptions::default()
            },
        );
        assert_clean(&slow);
        let time = last_move_time(&slow);
        assert!((10.0..10.03).contains(&time), "{time} s");
        let (from, to) = last_move(&slow);
        let peak = peak_tcp_speed(&slow, from, to);
        assert!((peak / 50.0 - 1.0).abs() < 0.01, "peak {peak} mm/s");

        // \T replaces the whole speed data, the reorientation speed too:
        // with speed data of 1°/s a 30° turn would take 30 s; timed, the
        // move takes its 5 s.
        let q_to = line_q() * glam::DQuat::from_rotation_z(30f64.to_radians());
        let slow_turn = |extras: Vec<ArgIr>| {
            let body = vec![
                motion(
                    MotionKind::Joint,
                    robtarget_expr(LINE_FROM, line_q()),
                    "v1000",
                    "fine",
                ),
                instr(InstrKind::Motion(Box::new(MotionIr {
                    kind: MotionKind::Linear,
                    via: None,
                    target: robtarget_expr(LINE_TO, q_to),
                    speed: agg(vec![lit(1000.0), lit(1.0), lit(5000.0), lit(1000.0)]),
                    zone: load(ext("fine")),
                    tool: None,
                    workobject: None,
                    extras,
                }))),
            ];
            run_fine(&module(Vec::new(), vec![procedure("main", body)]))
        };
        let by_speed_data = slow_turn(Vec::new());
        assert_clean(&by_speed_data);
        assert!(last_move_time(&by_speed_data) > 30.0);
        let timed_turn = slow_turn(vec![opt("T", 5.0)]);
        assert_clean(&timed_turn);
        let time = last_move_time(&timed_turn);
        assert!((5.0..5.1).contains(&time), "{time} s");
        let fin = fk::flange_pose(&robot, &timed_turn.final_joints);
        assert!(fin.rotation.angle_between(q_to) < 1e-3);

        // A turn in place (no length to derive a TCP speed from): the
        // angle over the time.
        let turn_in_place = |extras: Vec<ArgIr>| {
            let q1 = line_q() * glam::DQuat::from_rotation_z(0.8);
            let body = vec![
                motion(
                    MotionKind::Joint,
                    robtarget_expr(LINE_FROM, line_q()),
                    "v1000",
                    "fine",
                ),
                motion_with(
                    MotionKind::Linear,
                    robtarget_expr(LINE_FROM, q1),
                    "v1000",
                    "fine",
                    extras,
                ),
            ];
            run_fine(&module(Vec::new(), vec![procedure("main", body)]))
        };
        let untimed = turn_in_place(Vec::new());
        assert_clean(&untimed);
        assert!(last_move_time(&untimed) < 1.0);
        let timed = turn_in_place(vec![opt("T", 4.0)]);
        assert_clean(&timed);
        let time = last_move_time(&timed);
        let expect = 4.0 + (0.8 / 4.0) / path::PLANNING_ORI_ACCEL;
        assert!((time - expect).abs() < 0.005, "{time} s, expected {expect}");

        // A joint move takes the time given when the axes can do it
        // faster, and its own time when they cannot.
        let joint = |extras: Vec<ArgIr>| {
            let body = vec![
                motion(
                    MotionKind::Joint,
                    robtarget_expr(LINE_FROM, line_q()),
                    "v1000",
                    "fine",
                ),
                motion_with(
                    MotionKind::Joint,
                    robtarget_expr(LINE_TO, line_q()),
                    "v1000",
                    "fine",
                    extras,
                ),
            ];
            run(&module(Vec::new(), vec![procedure("main", body)]))
        };
        let by_speed_data = joint(Vec::new());
        assert_clean(&by_speed_data);
        let untimed = last_move_time(&by_speed_data);
        assert!(untimed < 3.0, "{untimed} s");
        let timed = joint(vec![opt("T", 3.0)]);
        assert_clean(&timed);
        assert!((last_move_time(&timed) - 3.0).abs() < 1e-9);
        let rushed = joint(vec![opt("T", 0.01)]);
        assert_clean(&rushed);
        let time = last_move_time(&rushed);
        assert!(time > 0.01 && time <= untimed + 1e-9, "{time} s");

        // A time that is none, and \V together with \T, are refused.
        let report = run(&line_program(Vec::new(), "v1000", vec![opt("T", 0.0)]));
        assert_eq!(error_of(&report), "\\T must be a time above 0 s, got 0");
        let report = run(&line_program(
            Vec::new(),
            "v1000",
            vec![opt("V", 300.0), opt("T", 5.0)],
        ));
        assert!(
            error_of(&report).starts_with("a move takes \\V or \\T, not both"),
            "{}",
            error_of(&report)
        );
        // A time the run's time limit cannot hold is refused before the
        // move is planned (nothing of it is sampled), for a linear move
        // and for a joint move.
        let limit = "virtual time limit exceeded (600 s): this move is timed to take \
                     1000000000 s (\\T)";
        let report = run(&line_program(Vec::new(), "v1000", vec![opt("T", 1e9)]));
        assert_eq!(error_of(&report), limit);
        assert_eq!(report.marks.len(), 1, "only the MoveJ before it ran");
        assert!(report.cycle_time_s < 10.0, "{} s", report.cycle_time_s);
        let report = joint(vec![opt("T", 1e9)]);
        assert_eq!(error_of(&report), limit);
        assert_eq!(report.marks.len(), 1, "only the MoveJ before it ran");
        // Up to the limit a long time is taken as given.
        let report = joint(vec![opt("T", 500.0)]);
        assert_clean(&report);
        assert!((last_move_time(&report) - 500.0).abs() < 1e-9);
    }

    #[test]
    fn v_argument_replaces_tcp_speed() {
        // MoveL pB, v1000 \V:=300: the TCP runs at 300 mm/s.
        let report = run_fine(&line_program(Vec::new(), "v1000", vec![opt("V", 300.0)]));
        assert_clean(&report);
        let (from, to) = last_move(&report);
        let quarter = (to - from) / 4.0;
        let peak = peak_tcp_speed(&report, from + quarter, to - quarter);
        assert!((peak / 300.0 - 1.0).abs() < 0.01, "peak {peak} mm/s");
        let expect = 500.0 / 300.0 + 300.0 / path::PLANNING_TCP_ACCEL;
        assert!(
            (to - from - expect).abs() < 0.005,
            "{} s, expected {expect}",
            to - from
        );
        assert_eq!(notes(&report, "is ignored"), 0, "{:#?}", report.log);
        // It can also be faster than the speed data.
        let report = run_fine(&line_program(Vec::new(), "v100", vec![opt("V", 300.0)]));
        assert_clean(&report);
        let (from, to) = last_move(&report);
        let peak = peak_tcp_speed(&report, from, to);
        assert!((peak / 300.0 - 1.0).abs() < 0.01, "peak {peak} mm/s");
        // A joint move takes \V in place of its speed data too: the
        // straight line between its end points, 500 mm, at 50 mm/s (A20).
        let joint = |extras: Vec<ArgIr>| {
            let body = vec![
                motion(
                    MotionKind::Joint,
                    robtarget_expr(LINE_FROM, line_q()),
                    "v1000",
                    "fine",
                ),
                motion_with(
                    MotionKind::Joint,
                    robtarget_expr(LINE_TO, line_q()),
                    "v1000",
                    "fine",
                    extras,
                ),
            ];
            run(&module(Vec::new(), vec![procedure("main", body)]))
        };
        let by_speed_data = joint(Vec::new());
        assert_clean(&by_speed_data);
        assert!(last_move_time(&by_speed_data) < 3.0);
        let slow = joint(vec![opt("V", 50.0)]);
        assert_clean(&slow);
        assert!(
            (last_move_time(&slow) - 10.0).abs() < 1e-9,
            "{} s",
            last_move_time(&slow)
        );
        // Other options keep their note; \V needs a speed above 0.
        let report = run_fine(&line_program(
            Vec::new(),
            "v1000",
            vec![switch("Conc"), opt("V", 300.0), opt("ID", 11.0)],
        ));
        assert_clean(&report);
        assert_eq!(notes(&report, "motion option \\Conc is ignored"), 1);
        assert_eq!(notes(&report, "motion option \\ID is ignored"), 1);
        assert_eq!(notes(&report, "\\V"), 0, "{:#?}", report.log);
        let report = run(&line_program(Vec::new(), "v1000", vec![opt("V", -5.0)]));
        assert_eq!(
            error_of(&report),
            "\\V must be a TCP speed above 0 mm/s, got -5"
        );
        let report = run(&line_program(Vec::new(), "v1000", vec![switch("V")]));
        assert_eq!(
            error_of(&report),
            "\\V needs a number (write \\V:=<number>)"
        );
    }

    /// `MoveJ a`, `MoveL via` with the given zone and options, `MoveL c`
    /// at a right angle; returns the run and how close the TCP came to
    /// the via point.
    fn corner_run(zone: &str, extras: Vec<ArgIr>, between: Vec<Instr>) -> (RunReport, f64) {
        let q = line_q();
        let a = DVec3::new(1500.0, -250.0, 1300.0);
        let via = DVec3::new(1500.0, 0.0, 1300.0);
        let c = DVec3::new(1500.0, 0.0, 1550.0);
        let mut body = vec![
            motion(MotionKind::Joint, robtarget_expr(a, q), "v1000", "fine"),
            motion_with(MotionKind::Linear, load(data(0)), "v200", zone, extras),
        ];
        body.extend(between);
        body.push(motion(MotionKind::Linear, load(data(1)), "v200", "fine"));
        let m = module(
            vec![named_target("pVia", via, q), named_target("pC", c, q)],
            vec![procedure("main", body)],
        );
        let report = run_fine(&m);
        let closest = report
            .tcp_trace
            .iter()
            .map(|s| (s.pos - via).length())
            .fold(f64::INFINITY, f64::min);
        (report, closest)
    }

    #[test]
    fn z_argument_replaces_the_zone() {
        // z50 \Z:=10 rounds the corner like z10 does, not like z50.
        let (z50, d50) = corner_run("z50", Vec::new(), Vec::new());
        let (z10, d10) = corner_run("z10", Vec::new(), Vec::new());
        let (replaced, d) = corner_run("z50", vec![opt("Z", 10.0)], Vec::new());
        for report in [&z50, &z10, &replaced] {
            assert_clean(report);
            assert_logged_prefix(report, "MoveL pVia:", ", fly-by");
        }
        assert!(d > 0.5 && d < 10.0, "{d} mm");
        assert!((d - d10).abs() < 1e-9, "{d} mm against z10's {d10} mm");
        assert!(d50 > 3.0 * d, "z50 {d50} mm, replaced {d} mm");
        assert!(
            (replaced.cycle_time_s - z10.cycle_time_s).abs() < 1e-9,
            "{} s against {} s",
            replaced.cycle_time_s,
            z10.cycle_time_s
        );
        assert_eq!(notes(&replaced, "is ignored"), 0, "{:#?}", replaced.log);
        // Larger works the same way: z10 \Z:=50 is the z50 corner.
        let (grown, d) = corner_run("z10", vec![opt("Z", 50.0)], Vec::new());
        assert_clean(&grown);
        assert!((d - d50).abs() < 1e-9, "{d} mm against z50's {d50} mm");
        // On a stop point it changes nothing, and the log says so.
        let (stop, d) = corner_run("fine", vec![opt("Z", 10.0)], Vec::new());
        assert_clean(&stop);
        assert!(d < 0.01, "the stop point was missed by {d} mm");
        assert_eq!(notes(&stop, "\\Z on a stop point changes nothing"), 1);
        assert!(
            !stop.log.iter().any(|l| l.contains("fly-by")),
            "{:#?}",
            stop.log
        );
        // \Z:=0 leaves no zone to fly by in: the TCP stops at the point
        // (within what a 4 ms sample can miss a stop by).
        let (zero, d) = corner_run("z50", vec![opt("Z", 0.0)], Vec::new());
        assert_clean(&zero);
        assert!(d < 0.2, "the point was missed by {d} mm");
        assert!(
            !zero.log.iter().any(|l| l.contains("fly-by")),
            "{:#?}",
            zero.log
        );
        // A negative radius is refused.
        let (bad, _) = corner_run("z50", vec![opt("Z", -1.0)], Vec::new());
        assert_eq!(
            error_of(&bad),
            "\\Z must be a zone radius of 0 mm or more, got -1"
        );
    }

    /// The log line that starts with `prefix` must end with `suffix`.
    #[track_caller]
    fn assert_logged_prefix(report: &RunReport, prefix: &str, suffix: &str) {
        let line = report
            .log
            .iter()
            .find(|l| l.starts_with(prefix))
            .unwrap_or_else(|| panic!("no log line {prefix:?}: {:#?}", report.log));
        assert!(line.ends_with(suffix), "{line}");
    }

    #[test]
    fn velset_and_pathacclim_are_recorded_with_a_note() {
        // VelSet 50, 800 and PathAccLim TRUE \AccMax:=3, TRUE \DecelMax:=4
        // before a fine MoveL: no error, one note each however often they
        // run, and the move takes exactly its plain time.
        let plain = run_fine(&line_program(Vec::new(), "v1000", Vec::new()));
        assert_clean(&plain);
        let velset = || setting("VelSet", vec![pos(lit(50.0)), pos(lit(800.0))]);
        let pathacclim = || {
            setting(
                "PathAccLim",
                vec![
                    pos(lit_bool(true)),
                    opt("AccMax", 3.0),
                    pos(lit_bool(true)),
                    opt("DecelMax", 4.0),
                ],
            )
        };
        let program = line_program(
            vec![velset(), pathacclim(), velset(), pathacclim()],
            "v1000",
            Vec::new(),
        );
        let report = run_fine(&program);
        assert_clean(&report);
        assert_logged(
            &report,
            "note: VelSet is recorded but not modelled: speeds run as programmed",
        );
        assert_logged(
            &report,
            "note: PathAccLim is recorded but not modelled: path acceleration runs at the \
             planning value",
        );
        assert_eq!(notes(&report, "VelSet"), 1, "{:#?}", report.log);
        assert_eq!(notes(&report, "PathAccLim"), 1, "{:#?}", report.log);
        assert!((last_move_time(&report) - last_move_time(&plain)).abs() < 1e-12);
        let (from, to) = last_move(&report);
        let peak = peak_tcp_speed(&report, from, to);
        assert!((peak / 1000.0 - 1.0).abs() < 0.01, "peak {peak} mm/s");
        let kept = settings_after(&program).recorded;
        assert_eq!(
            kept.velocity,
            Some(VelocityRecord {
                override_pct: 50.0,
                max_tcp: 800.0,
            })
        );
        assert_eq!(
            kept.path_accel,
            Some(PathAccelRecord {
                limit_accel: true,
                accel_max: Some(3.0),
                limit_decel: true,
                decel_max: Some(4.0),
            })
        );
        // PathAccLim FALSE, FALSE is the default state: recorded, no note.
        let off = line_program(
            vec![setting(
                "PathAccLim",
                vec![pos(lit_bool(false)), pos(lit_bool(false))],
            )],
            "v1000",
            Vec::new(),
        );
        let report = run_fine(&off);
        assert_clean(&report);
        assert_eq!(notes(&report, "PathAccLim"), 0, "{:#?}", report.log);
        assert_eq!(
            settings_after(&off).recorded.path_accel,
            Some(PathAccelRecord {
                limit_accel: false,
                accel_max: None,
                limit_decel: false,
                decel_max: None,
            })
        );
        // An argument of the wrong kind ends the run and is named.
        let failing = |name: &str, args: Vec<ArgIr>| {
            run(&line_program(
                vec![setting(name, args)],
                "v1000",
                Vec::new(),
            ))
        };
        let report = failing("VelSet", vec![pos(lit_bool(true)), pos(lit(800.0))]);
        assert_eq!(
            error_of(&report),
            "VelSet Override: expected a num, got a bool"
        );
        let report = failing("VelSet", vec![pos(lit(50.0))]);
        assert!(
            error_of(&report).starts_with("VelSet takes two numbers"),
            "{}",
            error_of(&report)
        );
        let report = failing("PathAccLim", vec![pos(lit(1.0)), pos(lit_bool(false))]);
        assert_eq!(
            error_of(&report),
            "PathAccLim AccLim: expected a bool, got a num"
        );
        let report = failing(
            "PathAccLim",
            vec![
                pos(lit_bool(true)),
                ArgIr::Named {
                    name: nm("AccMax"),
                    value: Some(lit_str("fast")),
                    span: sp(),
                },
                pos(lit_bool(false)),
            ],
        );
        assert_eq!(
            error_of(&report),
            "PathAccLim \\AccMax: expected a num, got a string"
        );
        // None of these messages says the instruction is unknown.
        assert!(!error_of(&report).contains("not available"));
    }

    #[test]
    fn singarea_and_conf_instructions_no_longer_fail() {
        let plain = run_fine(&line_program(Vec::new(), "v1000", Vec::new()));
        assert_clean(&plain);
        let sing = |arg: Option<&str>| setting("SingArea", arg.map(switch).into_iter().collect());
        let conf =
            |name: &str, arg: Option<&str>| setting(name, arg.map(switch).into_iter().collect());
        // Every form, some of them twice.
        let all = line_program(
            vec![
                sing(Some("Wrist")),
                sing(Some("LockAxis4")),
                sing(Some("Off")),
                sing(None),
                conf("ConfJ", Some("On")),
                conf("ConfJ", Some("Off")),
                conf("ConfJ", None),
                conf("ConfL", Some("Off")),
                conf("ConfL", Some("On")),
                conf("ConfL", None),
                sing(Some("LockAxis4")),
                sing(Some("Wrist")),
            ],
            "v1000",
            Vec::new(),
        );
        let report = run_fine(&all);
        assert_clean(&report);
        assert_logged(
            &report,
            "note: SingArea \\Wrist is recorded; linear and circular moves are interpolated \
             as \\Off (A-M3-7)",
        );
        assert_logged(
            &report,
            "note: SingArea \\LockAxis4 is recorded; linear and circular moves are \
             interpolated as \\Off (A-M3-7)",
        );
        assert_eq!(notes(&report, "SingArea"), 2, "{:#?}", report.log);
        assert_eq!(notes(&report, "Conf"), 0, "{:#?}", report.log);
        // The linear move runs as with \Off: the same samples, to the bit.
        assert!((last_move_time(&report) - last_move_time(&plain)).abs() < 1e-12);
        assert_eq!(report.final_joints, plain.final_joints);
        let kept = settings_after(&all);
        assert_eq!(kept.sing, SingMode::Wrist);
        assert_eq!(kept.sing_interpolation(), SingMode::Off);
        assert!(kept.conf_joint && kept.conf_linear);

        // What each form sets.
        let after =
            |settings: Vec<Instr>| settings_after(&line_program(settings, "v1000", Vec::new()));
        assert_eq!(
            after(vec![sing(Some("LockAxis4"))]).sing,
            SingMode::LockAxis4
        );
        assert_eq!(
            after(vec![sing(Some("Wrist")), sing(Some("Off"))]).sing,
            SingMode::Off
        );
        // "If none of the arguments are specified the system will be set
        // to \Off."
        assert_eq!(
            after(vec![sing(Some("Wrist")), sing(None)]).sing,
            SingMode::Off
        );
        let off = after(vec![conf("ConfJ", Some("Off"))]);
        assert!(!off.conf_joint && off.conf_linear);
        let off = after(vec![conf("ConfL", Some("Off"))]);
        assert!(off.conf_joint && !off.conf_linear);
        let on = after(vec![conf("ConfJ", Some("Off")), conf("ConfJ", None)]);
        assert!(on.conf_joint);
        let on = after(vec![conf("ConfL", Some("Off")), conf("ConfL", None)]);
        assert!(on.conf_linear);
        // Only SingArea \Off and no argument: no note at all.
        let quiet = run_fine(&line_program(
            vec![sing(Some("Off")), sing(None)],
            "v1000",
            Vec::new(),
        ));
        assert_clean(&quiet);
        assert_eq!(notes(&quiet, "SingArea"), 0, "{:#?}", quiet.log);

        // A form the instruction does not have is named in the error.
        let failing = |name: &str, args: Vec<ArgIr>| {
            run(&line_program(
                vec![setting(name, args)],
                "v1000",
                Vec::new(),
            ))
        };
        let report = failing("SingArea", vec![switch("Elbow")]);
        assert_eq!(
            error_of(&report),
            "SingArea has no argument \\Elbow (it takes one of \\Wrist, \\LockAxis4 or \\Off)"
        );
        let report = failing("SingArea", vec![switch("Wrist"), switch("Off")]);
        assert_eq!(
            error_of(&report),
            "SingArea takes one of \\Wrist, \\LockAxis4 or \\Off"
        );
        let report = failing("ConfJ", vec![switch("On"), switch("Off")]);
        assert_eq!(error_of(&report), "ConfJ takes \\On or \\Off");
        let report = failing("ConfL", vec![opt("Off", 1.0)]);
        assert_eq!(error_of(&report), "ConfL \\Off takes no value");
        let report = failing("ConfL", vec![pos(lit(1.0))]);
        assert_eq!(error_of(&report), "ConfL takes \\On or \\Off");
    }

    /// A robtarget literal with its configuration.
    fn robtarget_conf_expr(p: DVec3, q: glam::DQuat, conf: ik::ConfData) -> ExprIr {
        agg(vec![
            agg(vec![lit(p.x), lit(p.y), lit(p.z)]),
            agg(vec![lit(q.w), lit(q.x), lit(q.y), lit(q.z)]),
            agg(vec![
                lit(f64::from(conf.cf1)),
                lit(f64::from(conf.cf4)),
                lit(f64::from(conf.cf6)),
                lit(f64::from(conf.cfx)),
            ]),
            agg(vec![lit(9e9); 6]),
        ])
    }

    #[test]
    fn confj_off_keeps_the_arm_configuration() {
        // A target programmed in another arm configuration than the one
        // the robot stands in. With ConfJ \On (the default) MoveJ goes to
        // the programmed configuration; with ConfJ \Off it stays in the
        // arm configuration it has and takes the nearest wrist.
        const ARM_BITS: i32 = 0b110;
        let robot = irb4600_40_255();
        let start = [0.0, 0.3, -0.2, 0.0, 0.5, 0.0];
        let here = ik::conf_data(&robot, &start).unwrap();
        // The pose of a posture near the start, and a solution of that
        // pose in another arm configuration (elbow or shoulder).
        let near = [0.3, 0.5, -0.4, 0.2, 0.6, 0.1];
        assert_eq!(
            ik::conf_data(&robot, &near).unwrap().cfx & ARM_BITS,
            here.cfx & ARM_BITS
        );
        let goal = fk::flange_pose(&robot, &near);
        let other = ik::solve_flange(&robot, &goal)
            .unwrap()
            .solutions
            .into_iter()
            .find(|s| s.conf.cfx & ARM_BITS != here.cfx & ARM_BITS)
            .expect("the pose must have a solution in another arm configuration");
        let jt = agg(vec![
            agg(start.iter().map(|j| lit(j.to_degrees())).collect()),
            agg(vec![lit(9e9); 6]),
        ]);
        let program = |before: Vec<Instr>| {
            let mut body = vec![motion(
                MotionKind::JointAbsolute,
                jt.clone(),
                "v1000",
                "fine",
            )];
            body.extend(before);
            body.push(motion(
                MotionKind::Joint,
                robtarget_conf_expr(goal.translation, goal.rotation, other.conf),
                "v1000",
                "fine",
            ));
            module(Vec::new(), vec![procedure("main", body)])
        };
        let reaches_goal = |report: &RunReport| {
            let fin = fk::flange_pose(&robot, &report.final_joints);
            assert!((fin.translation - goal.translation).length() < 0.01);
            assert!(fin.rotation.angle_between(goal.rotation) < 1e-6);
        };

        let on = run(&program(Vec::new()));
        assert_clean(&on);
        reaches_goal(&on);
        let conf_on = ik::conf_data(&robot, &on.final_joints).unwrap();
        assert_eq!(conf_on, other.conf, "ConfJ \\On goes where it is told");

        let off = run(&program(vec![setting("ConfJ", vec![switch("Off")])]));
        assert_clean(&off);
        reaches_goal(&off);
        let conf_off = ik::conf_data(&robot, &off.final_joints).unwrap();
        assert_eq!(
            conf_off.cfx & ARM_BITS,
            here.cfx & ARM_BITS,
            "ConfJ \\Off keeps the arm configuration: {conf_off:?} from {here:?}"
        );
        // It is the solution nearest the start: the posture the pose was
        // taken from.
        for (a, b) in off.final_joints.iter().zip(&near) {
            assert!((a - b).abs() < 1e-6, "{:?}", off.final_joints);
        }
        assert_eq!(notes(&off, "ConfJ"), 0, "{:#?}", off.log);

        // Switched back on, the programmed configuration counts again.
        let back = run(&program(vec![
            setting("ConfJ", vec![switch("Off")]),
            setting("ConfJ", vec![switch("On")]),
        ]));
        assert_clean(&back);
        assert_eq!(
            ik::conf_data(&robot, &back.final_joints).unwrap(),
            other.conf
        );
    }

    /// The two arm bits of `cfx` that `ConfJ \Off` keeps (A-M3-9).
    const ARM_BITS: i32 = 0b110;

    /// `ConfJ \Off` when `off`, then `rounds` times: `MoveAbsJ` to `start`
    /// and `MoveJ` to the flange pose `goal` with `conf` written in the
    /// target. Every point is a stop point.
    fn confj_program(
        start: &[f64; 6],
        goal: &Pose,
        conf: ik::ConfData,
        off: bool,
        rounds: usize,
    ) -> ModuleIr {
        let jt = agg(vec![
            agg(start.iter().map(|j| lit(j.to_degrees())).collect()),
            agg(vec![lit(9e9); 6]),
        ]);
        let mut body = Vec::new();
        if off {
            body.push(setting("ConfJ", vec![switch("Off")]));
        }
        for _ in 0..rounds {
            body.push(motion(
                MotionKind::JointAbsolute,
                jt.clone(),
                "v1000",
                "fine",
            ));
            body.push(motion(
                MotionKind::Joint,
                robtarget_conf_expr(goal.translation, goal.rotation, conf),
                "v1000",
                "fine",
            ));
        }
        module(Vec::new(), vec![procedure("main", body)])
    }

    /// Distance between two postures in joint space (rad).
    fn joint_distance(a: &[f64; 6], b: &[f64; 6]) -> f64 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y) * (x - y))
            .sum::<f64>()
            .sqrt()
    }

    #[track_caller]
    fn assert_joints(got: &[f64; 6], want: &[f64; 6]) {
        for (a, b) in got.iter().zip(want) {
            assert!((a - b).abs() < 1e-6, "{got:?}, expected {want:?}");
        }
    }

    #[test]
    fn confj_off_keeps_the_arm_when_another_configuration_is_nearer() {
        // The case A-M3-9 is about: the solution nearest the robot lies in
        // another arm configuration. The arm stands almost stretched with
        // the elbow just in front; the goal is the pose of nearly the same
        // posture with the elbow just behind. In joint space that posture
        // is the nearest solution of all, and ConfJ \Off must not take it.
        let robot = irb4600_40_255();
        let chi = robot
            .offset_wrist_params()
            .expect("an offset-wrist model")
            .chi();
        let behind = [0.2, 0.3, -0.05 - chi, 0.4, 0.6, 0.1];
        let mut start = behind;
        start[2] = 0.002 - chi;
        assert!(robot.within_limits(&behind) && robot.within_limits(&start));
        let here = ik::conf_data(&robot, &start).unwrap();
        let there = ik::conf_data(&robot, &behind).unwrap();
        assert_ne!(here.cfx & ARM_BITS, there.cfx & ARM_BITS);
        let goal = fk::flange_pose(&robot, &behind);

        // The nearest solution of all is the posture the pose was taken
        // from, in the other arm configuration.
        let nearest = ik::nearest_to_seed(&robot, &goal, &start).unwrap().unwrap();
        assert_eq!(nearest.conf.cfx & ARM_BITS, there.cfx & ARM_BITS);
        assert_joints(&nearest.joints, &behind);
        // The nearest solution that keeps the arm is further away.
        let kept = ik::solve_flange(&robot, &goal)
            .unwrap()
            .solutions
            .into_iter()
            .filter(|s| s.conf.cfx & ARM_BITS == here.cfx & ARM_BITS)
            .min_by(|a, b| {
                joint_distance(&a.joints, &start).total_cmp(&joint_distance(&b.joints, &start))
            })
            .expect("the pose must have a solution in the arm configuration of the start");
        let (d_kept, d_nearest) = (
            joint_distance(&kept.joints, &start),
            joint_distance(&nearest.joints, &start),
        );
        assert!(
            d_kept > d_nearest + 0.01,
            "kept {d_kept} rad, nearest {d_nearest} rad"
        );

        let reaches_goal = |report: &RunReport| {
            let fin = fk::flange_pose(&robot, &report.final_joints);
            assert!((fin.translation - goal.translation).length() < 0.01);
            assert!(fin.rotation.angle_between(goal.rotation) < 1e-6);
        };
        let off = run(&confj_program(&start, &goal, there, true, 1));
        assert_clean(&off);
        reaches_goal(&off);
        let conf_off = ik::conf_data(&robot, &off.final_joints).unwrap();
        assert_eq!(
            conf_off.cfx & ARM_BITS,
            here.cfx & ARM_BITS,
            "ConfJ \\Off keeps the arm configuration: {conf_off:?} from {here:?}"
        );
        assert_joints(&off.final_joints, &kept.joints);
        assert_eq!(notes(&off, "ConfJ"), 0, "{:#?}", off.log);

        // With ConfJ \On the same program goes to the configuration in
        // the target, the nearer one.
        let on = run(&confj_program(&start, &goal, there, false, 1));
        assert_clean(&on);
        reaches_goal(&on);
        assert_joints(&on.final_joints, &behind);
    }

    #[test]
    fn confj_off_without_a_solution_in_the_arm_uses_the_nearest_with_a_note() {
        // The robot stands with the elbow behind. The goal is the pose of
        // a posture with axis 3 at +30°: its elbow-behind twin would need
        // axis 3 beyond −180°, so no in-limit solution of the pose has the
        // arm configuration of the start. The run goes on to the nearest
        // solution and says so, once however often it happens.
        let robot = irb4600_40_255();
        let start = [0.0, 0.2, (-100.0f64).to_radians(), 0.0, 0.5, 0.0];
        let posture = [0.3, 0.0, 30.0f64.to_radians(), 0.2, 0.6, 0.1];
        assert!(robot.within_limits(&start) && robot.within_limits(&posture));
        let here = ik::conf_data(&robot, &start).unwrap();
        let goal = fk::flange_pose(&robot, &posture);
        let all = ik::solve_flange(&robot, &goal).unwrap().solutions;
        assert!(!all.is_empty());
        assert!(
            all.iter()
                .all(|s| s.conf.cfx & ARM_BITS != here.cfx & ARM_BITS),
            "a solution keeps the arm of {here:?}: {all:#?}"
        );
        let nearest = ik::nearest_to_seed(&robot, &goal, &start).unwrap().unwrap();

        let off = run(&confj_program(&start, &goal, nearest.conf, true, 2));
        assert_clean(&off);
        assert_joints(&off.final_joints, &nearest.joints);
        let fin = fk::flange_pose(&robot, &off.final_joints);
        assert!((fin.translation - goal.translation).length() < 0.01);
        assert!(fin.rotation.angle_between(goal.rotation) < 1e-6);
        assert_logged(
            &off,
            "note: ConfJ \\Off: no solution of a MoveJ target keeps the arm's current \
             configuration; the nearest one was used",
        );
        assert_eq!(notes(&off, "ConfJ"), 1, "{:#?}", off.log);
        // Both MoveJ ran.
        assert_eq!(
            off.log.iter().filter(|l| l.starts_with("MoveJ ")).count(),
            2,
            "{:#?}",
            off.log
        );

        // With ConfJ \On the note is not written.
        let on = run(&confj_program(&start, &goal, nearest.conf, false, 2));
        assert_clean(&on);
        assert_eq!(notes(&on, "ConfJ"), 0, "{:#?}", on.log);
    }

    #[test]
    fn confj_off_takes_the_near_turn_of_an_axis_that_turns_more_than_once() {
        // A test model, not a catalogue robot: the IRB 4600 with the range
        // of axis 1 widened to ±220°. It stands at axis 1 = 200°; the goal
        // is the pose of a posture at 210°, which the geometry gives as
        // −150°. ConfJ \Off goes the 10° to 210°, not 350° back to −150°:
        // the solver lists a solution in both turns of such an axis and
        // the nearest of them is taken.
        let mut robot = irb4600_40_255();
        robot.limits[0].min = (-220.0f64).to_radians();
        robot.limits[0].max = 220.0f64.to_radians();
        let start = [200.0f64.to_radians(), 0.3, -0.2, 0.0, 0.5, 0.0];
        let posture = [210.0f64.to_radians(), 0.4, -0.3, 0.2, 0.6, 0.1];
        assert!(robot.within_limits(&start) && robot.within_limits(&posture));
        let here = ik::conf_data(&robot, &start).unwrap();
        let conf = ik::conf_data(&robot, &posture).unwrap();
        assert_eq!(conf.cfx & ARM_BITS, here.cfx & ARM_BITS);
        let goal = fk::flange_pose(&robot, &posture);
        // Both turns of axis 1 are solutions of the pose.
        let axis1: Vec<f64> = ik::solve_flange(&robot, &goal)
            .unwrap()
            .solutions
            .iter()
            .filter(|s| s.conf.cfx & ARM_BITS == here.cfx & ARM_BITS)
            .map(|s| s.joints[0].to_degrees())
            .collect();
        assert!(
            axis1.iter().any(|a| (a - 210.0).abs() < 1e-6)
                && axis1.iter().any(|a| (a + 150.0).abs() < 1e-6),
            "{axis1:?}"
        );

        let module = confj_program(&start, &goal, conf, true, 1);
        let off = execute(&module, &robot, &ExecOptions::default());
        assert_clean(&off);
        assert_joints(&off.final_joints, &posture);
        assert_eq!(notes(&off, "ConfJ"), 0, "{:#?}", off.log);
    }

    #[test]
    fn settings_do_not_break_a_blend() {
        // Motion settings between two zoned MoveLs: the corner stays a
        // fly-by point, and the new acceleration applies from the move
        // after the instruction.
        let (plain, d_plain) = corner_run("z50", Vec::new(), Vec::new());
        assert_clean(&plain);
        let settings = vec![
            accset(50.0, 100.0),
            setting("SingArea", vec![switch("Wrist")]),
            setting("VelSet", vec![pos(lit(50.0)), pos(lit(800.0))]),
            setting(
                "PathAccLim",
                vec![
                    pos(lit_bool(true)),
                    opt("AccMax", 3.0),
                    pos(lit_bool(false)),
                ],
            ),
            setting("ConfJ", vec![switch("Off")]),
            setting("ConfL", vec![switch("Off")]),
        ];
        let (between, d_between) = corner_run("z50", Vec::new(), settings);
        assert_clean(&between);
        assert_logged_prefix(&between, "MoveL pVia:", ", fly-by");
        assert!(
            d_between > 2.0,
            "the via point was attained: {d_between} mm"
        );
        assert!(
            (d_between - d_plain).abs() < 0.5,
            "{d_between} against {d_plain}"
        );
        // One path: the two moves' marks meet without a stop between.
        let n = between.marks.len();
        assert!((between.marks[n - 2].t_end - between.marks[n - 1].t_start).abs() < 1e-12);
        // The second move brakes at half the acceleration, so the run is
        // longer than the plain one, and shorter than with AccSet before
        // both moves (then the first one starts at half too).
        let q = line_q();
        let both = {
            let body = vec![
                motion(
                    MotionKind::Joint,
                    robtarget_expr(DVec3::new(1500.0, -250.0, 1300.0), q),
                    "v1000",
                    "fine",
                ),
                accset(50.0, 100.0),
                motion(
                    MotionKind::Linear,
                    robtarget_expr(DVec3::new(1500.0, 0.0, 1300.0), q),
                    "v200",
                    "z50",
                ),
                motion(
                    MotionKind::Linear,
                    robtarget_expr(DVec3::new(1500.0, 0.0, 1550.0), q),
                    "v200",
                    "fine",
                ),
            ];
            run_fine(&module(Vec::new(), vec![procedure("main", body)]))
        };
        assert_clean(&both);
        let linear = |report: &RunReport| {
            let n = report.marks.len();
            report.marks[n - 1].t_end - report.marks[n - 2].t_start
        };
        // One ramp of 200 mm/s: 13.3 ms at the planning acceleration,
        // 26.7 ms at half of it.
        let ramp = 200.0 / path::PLANNING_TCP_ACCEL;
        assert!(
            linear(&between) > linear(&plain) + 0.3 * ramp,
            "{} s against {} s",
            linear(&between),
            linear(&plain)
        );
        assert!(
            linear(&both) > linear(&between) + 0.3 * ramp,
            "{} s against {} s",
            linear(&both),
            linear(&between)
        );
        // An instruction with an effect in the same place does end the
        // blend (the contrast that shows the settings do not).
        let (flushed, d_flushed) = corner_run("z50", Vec::new(), vec![tpwrite(lit_str("x"))]);
        assert_clean(&flushed);
        assert!(d_flushed < 0.01, "{d_flushed} mm");
        assert!(
            !flushed.log.iter().any(|l| l.contains("fly-by")),
            "{:#?}",
            flushed.log
        );
    }

    #[test]
    fn defaults_reset_at_run_start() {
        // Settings left over from before the run (a program that set
        // AccSet 30, SingArea \Wrist, ConfJ \Off and never set them back)
        // are gone when a run starts from the beginning.
        let robot = irb4600_40_255();
        let opts = ExecOptions {
            sample_dt: 0.004,
            ..ExecOptions::default()
        };
        let program = line_program(Vec::new(), "v1000", Vec::new());
        let plain = execute(&program, &robot, &opts);
        assert_clean(&plain);

        let mut engine = Engine::new(&program, &robot, &opts);
        engine
            .settings
            .set_acceleration(30.0, 40.0, Some(50.0))
            .unwrap();
        engine.settings.sing = SingMode::Wrist;
        engine.settings.conf_joint = false;
        engine.settings.conf_linear = false;
        assert!(matches!(engine.run(), Ok(())), "{:#?}", engine.log);
        assert_eq!(engine.settings, MotionSettings::default());
        let mark = engine.marks.last().unwrap();
        assert!(
            (mark.t_end - mark.t_start - last_move_time(&plain)).abs() < 1e-12,
            "the move ran with left-over settings: {} s against {} s",
            mark.t_end - mark.t_start,
            last_move_time(&plain)
        );
        // Within a run a setting stays until it is set again: a program
        // that sets AccSet 30 ends with it.
        let kept = settings_after(&line_program(
            vec![accset(30.0, 100.0)],
            "v1000",
            Vec::new(),
        ));
        assert_eq!(kept.accel_pct, 30.0);
        // And a second run of that program starts from the defaults
        // again: both runs give the same times.
        let setter_last = {
            let mut m = line_program(Vec::new(), "v1000", Vec::new());
            m.routines[0].body.instrs.push(accset(30.0, 100.0));
            m
        };
        let first = execute(&setter_last, &robot, &opts);
        let second = execute(&setter_last, &robot, &opts);
        assert_clean(&first);
        assert_eq!(first.cycle_time_s, second.cycle_time_s);
        assert!((last_move_time(&first) - last_move_time(&plain)).abs() < 1e-12);
    }

    // ---- Fly-by on joint moves -------------------------------------------

    // Four postures. From each to the next the flange travels more than
    // 300 mm and the wrist axes turn far, so at v1000 the axes, not the
    // programmed speed, set the time of those moves; and the flange
    // changes direction at each (axis 1 turns toward the second, axes 2
    // and 3 toward the third, axis 1 back toward the fourth).
    const FLY_1: [f64; 6] = [0.0, 0.3, -0.2, 0.0, 0.5, 0.0];
    const FLY_2: [f64; 6] = [0.3, 0.3, -0.2, 1.4, -0.6, -1.2];
    const FLY_3: [f64; 6] = [0.3, 0.6, -0.5, -0.2, 0.7, 0.9];
    const FLY_4: [f64; 6] = [0.0, 0.6, -0.5, 1.0, 0.6, -0.4];

    /// A module-level robtarget named `name`: the flange pose of
    /// `joints`, with their configuration, so a `MoveJ` to it ends in
    /// exactly these joints.
    fn posture_target(name: &str, robot: &RobotModel, joints: &[f64; 6]) -> DataIr {
        let pose = fk::flange_pose(robot, joints);
        let conf = ik::conf_data(robot, joints).expect("the posture has a configuration");
        let mut data = var_num(name, None);
        data.ty = TypeRef::Named("robtarget".to_owned());
        data.init = Some(robtarget_conf_expr(pose.translation, pose.rotation, conf));
        data
    }

    /// The robtargets `p1` to `p4` at the four postures (module data 0
    /// to 3).
    fn fly_targets(robot: &RobotModel) -> Vec<DataIr> {
        [FLY_1, FLY_2, FLY_3, FLY_4]
            .iter()
            .enumerate()
            .map(|(i, joints)| posture_target(&format!("p{}", i + 1), robot, joints))
            .collect()
    }

    /// `MoveJ p<n>, <speed>, <zone>` for module data `n - 1`.
    fn movej(n: usize, speed: &str, zone: &str) -> Instr {
        motion(MotionKind::Joint, load(data(n - 1)), speed, zone)
    }

    /// The closest the flange comes to `point` in a run (mm).
    fn closest_to(report: &RunReport, robot: &RobotModel, point: DVec3) -> f64 {
        report
            .trajectory
            .iter()
            .map(|s| (fk::flange_pose(robot, &s.joints).translation - point).length())
            .fold(f64::INFINITY, f64::min)
    }

    /// The log line of the move to `target`.
    #[track_caller]
    fn move_line<'a>(report: &'a RunReport, label: &str, target: &str) -> &'a str {
        let prefix = format!("{label} {target}: ");
        report
            .log
            .iter()
            .find(|l| l.starts_with(&prefix))
            .unwrap_or_else(|| panic!("no line {prefix:?} in {:#?}", report.log))
    }

    const MIXED_NOTE: &str = "note: a zone between a joint move and a linear or circular move \
                              runs as a stop point (OpenStation does not blend mixed corners)";

    #[test]
    fn zoned_movej_chain_flies_by() {
        // MoveJ p1, fine; MoveJ p2, z50; MoveJ p3, fine (as in scenario
        // SC-M3-15), against the same program with a stop point at p2.
        let robot = irb4600_40_255();
        let program = |speed: &str, zone: &str| {
            let body = vec![
                movej(1, speed, "fine"),
                movej(2, speed, zone),
                movej(3, speed, "fine"),
            ];
            module(fly_targets(&robot), vec![procedure("main", body)])
        };
        let at = |joints: &[f64; 6]| fk::flange_pose(&robot, joints).translation;
        let p2 = at(&FLY_2);
        assert!((p2 - at(&FLY_1)).length() > 300.0 && (at(&FLY_3) - p2).length() > 300.0);

        let fly = run_fine(&program("v1000", "z50"));
        let stop = run_fine(&program("v1000", "fine"));
        assert_clean(&fly);
        assert_clean(&stop);
        // With the zone the point is never attained: the flange cuts the
        // corner inside the 50 mm zone and stays more than 10 mm off the
        // point. With a stop point it is attained.
        let off = closest_to(&fly, &robot, p2);
        assert!(off > 10.0 && off < 50.0, "closest {off} mm");
        assert!(closest_to(&stop, &robot, p2) < 1e-6);
        // Both runs end at p3, in its joints.
        for report in [&fly, &stop] {
            assert_joints(&report.final_joints, &FLY_3);
        }
        // The log says which it was, and the note of the old stop-point
        // behaviour is gone.
        assert!(move_line(&fly, "MoveJ", "p2").ends_with(", fly-by"));
        assert!(!move_line(&stop, "MoveJ", "p2").contains("fly-by"));
        assert!(!move_line(&fly, "MoveJ", "p3").contains("fly-by"));
        for report in [&fly, &stop] {
            assert_eq!(notes(report, "stop point"), 0, "{:#?}", report.log);
        }
        // Three moves, three marks, one after the other; the mark of the
        // zoned move ends in the middle of its corner, where the robot is
        // inside the zone and moving.
        assert_eq!(fly.marks.len(), 3);
        assert_eq!(fly.marks[1].t_start, fly.marks[0].t_end);
        assert_eq!(fly.marks[2].t_start, fly.marks[1].t_end);
        assert!((fly.marks[2].t_end - fly.cycle_time_s).abs() < 1e-12);
        let i = fly
            .trajectory
            .iter()
            .position(|s| s.t >= fly.marks[1].t_end)
            .expect("a sample after the corner's middle");
        let (before, after) = (&fly.trajectory[i - 1], &fly.trajectory[i]);
        let d = (at(&after.joints) - p2).length();
        assert!(
            d > 10.0 && d < 50.0,
            "{d} mm from p2 at the middle of the corner"
        );
        assert!(
            (at(&after.joints) - at(&before.joints)).length() > 0.1,
            "at rest"
        );
        for w in fly.trajectory.windows(2) {
            assert!(w[1].t > w[0].t, "time stands still at {}", w[0].t);
        }
        // The axes set the time of these moves (between stops each takes
        // longer than its straight line at 1000 mm/s), so not stopping
        // saves time.
        for (n, from, to) in [(2, FLY_1, FLY_2), (3, FLY_2, FLY_3)] {
            let line = (at(&to) - at(&from)).length() / 1000.0;
            let took = stop.marks[n - 1].t_end - stop.marks[n - 1].t_start;
            assert!(
                took > line + 0.01,
                "p{n}: {took} s, the line takes {line} s"
            );
        }
        assert!(
            fly.cycle_time_s < stop.cycle_time_s - 0.005,
            "{} s flying by, {} s stopping",
            fly.cycle_time_s,
            stop.cycle_time_s
        );
        // No singularity report for joint moves, zoned or not.
        assert!(fly.closest.is_empty());

        // At v200 the programmed speed sets the time: each move takes its
        // straight line over the speed (A20), with a stop point and with
        // a zone. The zone rounds the corner; the cycle time stays.
        let fly = run_fine(&program("v200", "z50"));
        let stop = run_fine(&program("v200", "fine"));
        assert_clean(&fly);
        assert_clean(&stop);
        let off = closest_to(&fly, &robot, p2);
        assert!(off > 10.0 && off < 50.0, "closest {off} mm");
        assert!((fly.cycle_time_s - stop.cycle_time_s).abs() < 1e-9);
        let line = (p2 - at(&FLY_1)).length() / 200.0;
        for report in [&fly, &stop] {
            let took = report.marks[1].t_end - report.marks[1].t_start;
            assert!((took - line).abs() < 1e-9, "{took} s of {line} s");
        }
    }

    #[test]
    fn movej_then_movel_corner_is_a_stop_point_with_a_note() {
        let robot = irb4600_40_255();
        let q = line_q();
        let a = DVec3::new(1500.0, -250.0, 1300.0);
        let b = DVec3::new(1500.0, 0.0, 1300.0);
        let c = DVec3::new(1500.0, 0.0, 1550.0);
        let d = DVec3::new(1500.0, 250.0, 1550.0);
        let targets = || {
            vec![
                named_target("pA", a, q),
                named_target("pB", b, q),
                named_target("pC", c, q),
                named_target("pD", d, q),
            ]
        };
        let to = |kind: MotionKind, n: usize, zone: &str| motion(kind, load(data(n)), "v500", zone);
        let run_body =
            |body: Vec<Instr>| run_fine(&module(targets(), vec![procedure("main", body)]));
        let mixed = |report: &RunReport| report.log.iter().filter(|l| *l == MIXED_NOTE).count();

        // MoveJ pB, z50 and then MoveL: the zone at pB is not blended.
        // pB is attained, and the log says why once.
        let report = run_body(vec![
            to(MotionKind::Joint, 0, "fine"),
            to(MotionKind::Joint, 1, "z50"),
            to(MotionKind::Linear, 2, "fine"),
        ]);
        assert_clean(&report);
        assert_eq!(mixed(&report), 1, "{:#?}", report.log);
        assert!(closest_to(&report, &robot, b) < 1e-6);
        assert!(!move_line(&report, "MoveJ", "pB").contains("fly-by"));
        // The robot stands at pB when the MoveJ ends: the sample at the
        // end of its mark is the stop.
        let end = report.marks[1].t_end;
        let at_stop = report
            .trajectory
            .iter()
            .find(|s| s.t == end)
            .expect("a sample at the stop");
        let flange = fk::flange_pose(&robot, &at_stop.joints).translation;
        assert!((flange - b).length() < 1e-6);

        // The other way round: MoveL pB, z50 and then MoveJ.
        let report = run_body(vec![
            to(MotionKind::Joint, 0, "fine"),
            to(MotionKind::Linear, 1, "z50"),
            to(MotionKind::Joint, 2, "fine"),
        ]);
        assert_clean(&report);
        assert_eq!(mixed(&report), 1, "{:#?}", report.log);
        assert!(closest_to(&report, &robot, b) < 0.05);
        assert!(!move_line(&report, "MoveL", "pB").contains("fly-by"));

        // Both kinds of mixed corner in one run: the note comes once.
        let report = run_body(vec![
            to(MotionKind::Joint, 0, "z50"),
            to(MotionKind::Linear, 1, "z50"),
            to(MotionKind::Joint, 2, "z50"),
            to(MotionKind::Linear, 3, "fine"),
        ]);
        assert_clean(&report);
        assert_eq!(mixed(&report), 1, "{:#?}", report.log);
        for point in [a, b, c] {
            assert!(closest_to(&report, &robot, point) < 0.05);
        }

        // No mixed corner, no note: stop points between the kinds, a
        // signal between a zoned MoveJ and a MoveL (the signal makes the
        // point a stop, A28), and zones between moves of one kind.
        let report = run_body(vec![
            to(MotionKind::Joint, 0, "fine"),
            to(MotionKind::Linear, 1, "fine"),
            to(MotionKind::Joint, 2, "z50"),
            instr(InstrKind::SetSignal {
                signal: load(ext("do_cut")),
                value: lit(1.0),
            }),
            to(MotionKind::Linear, 3, "z50"),
            to(MotionKind::Linear, 0, "fine"),
        ]);
        assert_clean(&report);
        assert_eq!(mixed(&report), 0, "{:#?}", report.log);
    }

    #[test]
    fn timed_movej_in_a_chain_keeps_its_time() {
        // MoveJ p1, fine; MoveJ p2, z50; MoveJ p3 \T:=3, z50; MoveJ p4,
        // fine: the timed move lies between two fly-by points and takes
        // its 3 s, from the middle of one corner to the middle of the
        // next.
        let robot = irb4600_40_255();
        let program = |timed: usize, t: Option<f64>| {
            let body: Vec<Instr> = (1..=4)
                .map(|n| {
                    let zone = if n == 1 || n == 4 { "fine" } else { "z50" };
                    let extras = match t {
                        Some(t) if n == timed => vec![opt("T", t)],
                        _ => Vec::new(),
                    };
                    motion_with(MotionKind::Joint, load(data(n - 1)), "v1000", zone, extras)
                })
                .collect();
            module(fly_targets(&robot), vec![procedure("main", body)])
        };
        let took =
            |report: &RunReport, n: usize| report.marks[n - 1].t_end - report.marks[n - 1].t_start;

        let plain = run_fine(&program(3, None));
        assert_clean(&plain);
        assert!(took(&plain, 3) < 1.0, "{} s", took(&plain, 3));
        let timed = run_fine(&program(3, Some(3.0)));
        assert_clean(&timed);
        assert!(
            (took(&timed, 3) - 3.0).abs() < 1e-9,
            "{} s",
            took(&timed, 3)
        );
        // It is still a chain: both corners are fly-by points.
        assert!(move_line(&timed, "MoveJ", "p2").ends_with(", fly-by"));
        assert!(move_line(&timed, "MoveJ", "p3").ends_with(", fly-by"));
        for (n, joints) in [(2, FLY_2), (3, FLY_3)] {
            let point = fk::flange_pose(&robot, &joints).translation;
            let off = closest_to(&timed, &robot, point);
            assert!(off > 5.0 && off < 50.0, "p{n}: closest {off} mm");
        }
        assert_joints(&timed.final_joints, &FLY_4);
        // Its neighbours pass their corners with it at its pace, and
        // take longer for that; the first move, between stops, does not
        // change.
        assert!((took(&timed, 1) - took(&plain, 1)).abs() < 1e-12);
        assert!(took(&timed, 2) > took(&plain, 2));
        assert!(took(&timed, 4) > took(&plain, 4));
        // A timed move at either end of the chain takes its time too,
        // the stop included.
        for n in [2, 4] {
            let report = run_fine(&program(n, Some(2.5)));
            assert_clean(&report);
            assert!(
                (took(&report, n) - 2.5).abs() < 1e-9,
                "p{n}: {} s",
                took(&report, n)
            );
        }
        // A time the axes cannot make changes nothing.
        let rushed = run_fine(&program(3, Some(0.01)));
        assert_clean(&rushed);
        assert_eq!(rushed.cycle_time_s, plain.cycle_time_s);
        // The run's speed override stretches the time, as for a single
        // move: at 50 % the 3 s become 6 s.
        let slow = execute(
            &program(3, Some(3.0)),
            &robot,
            &ExecOptions {
                sample_dt: 0.004,
                speed_override: 0.5,
                ..ExecOptions::default()
            },
        );
        assert_clean(&slow);
        assert!((took(&slow, 3) - 6.0).abs() < 1e-9, "{} s", took(&slow, 3));
        // Queued moves count toward the run's time limit: of three zoned
        // moves timed to 250 s each, the third cannot end inside 600 s.
        // It is refused before anything of the chain is planned.
        let timed_to = |n: usize, zone: &str| {
            motion_with(
                MotionKind::Joint,
                load(data(n - 1)),
                "v1000",
                zone,
                vec![opt("T", 250.0)],
            )
        };
        let body = vec![
            movej(1, "v1000", "fine"),
            timed_to(2, "z50"),
            timed_to(3, "z50"),
            timed_to(4, "fine"),
        ];
        let report = run(&module(fly_targets(&robot), vec![procedure("main", body)]));
        assert_eq!(
            error_of(&report),
            "virtual time limit exceeded (600 s): this move is timed to take 250 s (\\T)"
        );
        assert_eq!(report.marks.len(), 1, "only the first move ran");
        assert_logged(
            &report,
            "note: 2 queued move(s) were not executed because the run ended first",
        );
        assert!(report.cycle_time_s < 10.0, "{} s", report.cycle_time_s);
    }

    #[test]
    fn a_joint_move_between_stops_runs_as_before() {
        // One MoveAbsJ from the start posture to a stop point: the plain
        // synchronized move, stretched so its straight line respects the
        // speed data (A20), sample for sample.
        let robot = irb4600_40_255();
        let deg = [10.0f64, 15.0, -20.0, 0.0, 30.0, 0.0];
        let to = deg.map(f64::to_radians);
        let jt = agg(vec![
            agg(deg.iter().map(|d| lit(*d)).collect()),
            agg(vec![lit(9e9); 6]),
        ]);
        let program = |zone: &str| {
            module(
                Vec::new(),
                vec![procedure(
                    "main",
                    vec![motion(MotionKind::JointAbsolute, jt.clone(), "v100", zone)],
                )],
            )
        };
        let from_pose = fk::flange_pose(&robot, &[0.0; 6]);
        let to_pose = fk::flange_pose(&robot, &to);
        let line = (to_pose.translation - from_pose.translation).length() / 100.0;
        let turn = from_pose.rotation.angle_between(to_pose.rotation) / 500f64.to_radians();
        let mv = kine::motion::JointMove::plan_scaled(&robot, [0.0; 6], to, 1.0, 1.0)
            .unwrap()
            .stretched_to(line.max(turn));
        assert!(
            (mv.duration - line).abs() < 1e-12,
            "the speed data sets the time"
        );
        let dt = ExecOptions::default().sample_dt;
        let mut expect = vec![TrajSample {
            t: 0.0,
            joints: [0.0; 6],
        }];
        let steps = (mv.duration / dt).ceil() as usize;
        for k in 1..=steps {
            let t = (k as f64 * dt).min(mv.duration);
            expect.push(TrajSample {
                t,
                joints: mv.sample(t),
            });
        }
        let report = run(&program("fine"));
        assert_clean(&report);
        assert_eq!(report.trajectory, expect);
        assert_eq!(report.cycle_time_s, mv.duration);
        assert_eq!(report.final_joints, to);
        assert_eq!(report.marks.len(), 1);
        assert_eq!(
            (report.marks[0].t_start, report.marks[0].t_end),
            (0.0, mv.duration)
        );
        assert_logged(
            &report,
            &format!(
                "MoveAbsJ <computed target>: {:.3} s (t={:.3} s)",
                mv.duration, mv.duration
            ),
        );
        assert_eq!(report.tcp_trace.len(), expect.len());
        // With a zone and nothing after it, the program's end plays the
        // queued move: the same run.
        let zoned = run(&program("z50"));
        assert_clean(&zoned);
        assert_eq!(zoned.trajectory, expect);
        assert_eq!(zoned.log, report.log);
    }

    #[test]
    fn logic_keeps_a_joint_corner_and_a_signal_stops_it() {
        let robot = irb4600_40_255();
        let program = |between: Vec<Instr>| {
            let mut body = vec![movej(1, "v1000", "fine"), movej(2, "v1000", "z50")];
            body.extend(between);
            body.push(movej(3, "v1000", "fine"));
            let mut data = fly_targets(&robot);
            data.push(var_num("n", Some(0.0)));
            module(data, vec![procedure("main", body)])
        };
        let p2 = fk::flange_pose(&robot, &FLY_2).translation;
        let plain = run_fine(&program(Vec::new()));
        assert_clean(&plain);

        // An assignment and a motion setting between the two moves do
        // not end the chain (A28, A-M3-5): the corner is still flown.
        let n_plus_1 = assign(
            place_of(data(4)),
            bin(BinOpIr::Add, load(data(4)), lit(1.0)),
        );
        let logic = run_fine(&program(vec![n_plus_1.clone()]));
        assert_clean(&logic);
        assert_eq!(logic.trajectory, plain.trajectory);
        let set = run_fine(&program(vec![n_plus_1, accset(50.0, 100.0)]));
        assert_clean(&set);
        assert!(move_line(&set, "MoveJ", "p2").ends_with(", fly-by"));
        assert!(closest_to(&set, &robot, p2) > 10.0);
        // The setting holds from the move after it: the first two moves
        // run as before up to the corner, the third takes longer.
        assert_eq!(set.marks[0], plain.marks[0]);
        let third = |r: &RunReport| r.marks[2].t_end - r.marks[2].t_start;
        assert!(third(&set) > third(&plain) + 0.05, "{} s", third(&set));

        // A signal has an observable effect: the queued move is played
        // first, so the point is a stop point and the signal changes
        // when the robot is there.
        let signal = instr(InstrKind::SetSignal {
            signal: load(ext("do_grip")),
            value: lit(1.0),
        });
        let stopped = run_fine(&program(vec![signal]));
        assert_clean(&stopped);
        assert!(!move_line(&stopped, "MoveJ", "p2").contains("fly-by"));
        assert!(closest_to(&stopped, &robot, p2) < 1e-6);
        let io = stopped.io_trace.first().expect("the signal");
        assert_eq!(io.t, stopped.marks[1].t_end);
        assert_eq!(notes(&stopped, "mixed corners"), 0);

        // A run that ends before a queued joint move is played says so.
        // (An assignment does not play the queue before it runs; this
        // one fails.)
        let division = assign(place_of(data(4)), bin(BinOpIr::IntDiv, lit(1.0), lit(0.0)));
        let failing = run_fine(&program(vec![division]));
        assert_eq!(
            error_of(&failing),
            "unhandled error ERR_DIVZERO (division by zero)"
        );
        assert_logged(
            &failing,
            "note: 1 queued move(s) were not executed because the run ended first",
        );
        assert_eq!(failing.marks.len(), 1, "only the first move ran");
    }

    #[test]
    fn a_queued_joint_move_is_where_the_next_one_starts() {
        // ConfJ \Off; MoveAbsJ jA, z50; MoveJ pB, fine. With ConfJ \Off
        // a MoveJ takes the solution nearest the axes it starts from.
        // When the MoveJ is executed the robot still stands at the start
        // (the MoveAbsJ waits in the queue), but the move starts from jA,
        // so the solution near jA is the one to take, not the one near
        // the start posture (axes 4 and 6 half a turn away).
        let robot = irb4600_40_255();
        let j_a: [f64; 6] = [0.3, 0.3, -0.2, 2.5, 0.8, -2.0];
        let near_a: [f64; 6] = [0.35, 0.32, -0.22, 2.55, 0.85, -1.95];
        let goal = fk::flange_pose(&robot, &near_a);
        let conf = ik::conf_data(&robot, &near_a).unwrap();
        // The other wrist solution of the pose is nearer to the start
        // posture (all axes at 0).
        let flipped = [
            near_a[0],
            near_a[1],
            near_a[2],
            near_a[3] - std::f64::consts::PI,
            -near_a[4],
            near_a[5] + std::f64::consts::PI,
        ];
        let twin = fk::flange_pose(&robot, &flipped);
        assert!((twin.translation - goal.translation).length() < 1e-6);
        assert!(joint_distance(&flipped, &[0.0; 6]) < joint_distance(&near_a, &[0.0; 6]));
        let jt = agg(vec![
            agg(j_a.iter().map(|j| lit(j.to_degrees())).collect()),
            agg(vec![lit(9e9); 6]),
        ]);
        let body = vec![
            setting("ConfJ", vec![switch("Off")]),
            motion(MotionKind::JointAbsolute, jt, "v1000", "z50"),
            motion(
                MotionKind::Joint,
                robtarget_conf_expr(goal.translation, goal.rotation, conf),
                "v1000",
                "fine",
            ),
        ];
        let report = run_fine(&module(Vec::new(), vec![procedure("main", body)]));
        assert_clean(&report);
        assert_joints(&report.final_joints, &near_a);
        assert!(
            report
                .log
                .iter()
                .any(|l| l.starts_with("MoveAbsJ ") && l.ends_with(", fly-by")),
            "{:#?}",
            report.log
        );
    }

    #[test]
    fn another_tool_ends_a_joint_chain() {
        // A chain of joint moves shares one tool, as a chain of linear
        // moves does: the zone is measured at its TCP.
        let robot = irb4600_40_255();
        let tool = agg(vec![
            lit_bool(true),
            agg(vec![
                agg(vec![lit(0.0), lit(0.0), lit(100.0)]),
                agg(vec![lit(1.0), lit(0.0), lit(0.0), lit(0.0)]),
            ]),
            agg(vec![
                lit(1.0),
                agg(vec![lit(0.0), lit(0.0), lit(1.0)]),
                agg(vec![lit(1.0), lit(0.0), lit(0.0), lit(0.0)]),
                lit(0.0),
                lit(0.0),
                lit(0.0),
            ]),
        ]);
        let with_tool = |n: usize, zone: &str| {
            instr(InstrKind::Motion(Box::new(MotionIr {
                kind: MotionKind::Joint,
                via: None,
                target: load(data(n - 1)),
                speed: load(ext("v1000")),
                zone: load(ext(zone)),
                tool: Some(tool.clone()),
                workobject: None,
                extras: Vec::new(),
            })))
        };
        let run_body = |body: Vec<Instr>| {
            run_fine(&module(fly_targets(&robot), vec![procedure("main", body)]))
        };
        // The same tool on both moves: the corner is flown, more than
        // 10 mm off the point at that tool's TCP.
        let same = run_body(vec![
            movej(1, "v1000", "fine"),
            with_tool(2, "z50"),
            with_tool(3, "fine"),
        ]);
        assert_clean(&same);
        assert!(move_line(&same, "MoveJ", "p2").ends_with(", fly-by"));
        let p2 = fk::flange_pose(&robot, &FLY_2).translation;
        let tcp_off = same
            .tcp_trace
            .iter()
            .map(|s| (s.pos - p2).length())
            .fold(f64::INFINITY, f64::min);
        assert!(tcp_off > 10.0 && tcp_off < 50.0, "closest {tcp_off} mm");
        // tool0 to p2, the other tool from there: the queue is played
        // before the second move, so p2 is a stop point. It is no mixed
        // corner and gets no note.
        let other = run_body(vec![
            movej(1, "v1000", "fine"),
            movej(2, "v1000", "z50"),
            with_tool(3, "fine"),
        ]);
        assert_clean(&other);
        assert!(!move_line(&other, "MoveJ", "p2").contains("fly-by"));
        assert!(closest_to(&other, &robot, p2) < 1e-6);
        assert_eq!(notes(&other, "mixed corners"), 0, "{:#?}", other.log);
    }

    #[test]
    fn a_zone_that_leaves_no_joint_corner_is_logged_as_a_stop() {
        // MoveAbsJ jA, z50; MoveAbsJ jB, fine, where jB only turns axis 6
        // and the TCP (tool0) lies on that axis: the TCP does not move on
        // the second move, so the zone has nothing to round.
        let robot = irb4600_40_255();
        let posture = |joints: [f64; 6]| {
            agg(vec![
                agg(joints.iter().map(|j| lit(j.to_degrees())).collect()),
                agg(vec![lit(9e9); 6]),
            ])
        };
        let j_a = [0.3, 0.3, -0.2, 0.4, 0.8, 0.0];
        let mut j_b = j_a;
        j_b[5] = 1.0;
        let body = vec![
            motion(MotionKind::JointAbsolute, posture(j_a), "v1000", "z50"),
            motion(MotionKind::JointAbsolute, posture(j_b), "v1000", "fine"),
        ];
        let report = run_fine(&module(Vec::new(), vec![procedure("main", body)]));
        assert_clean(&report);
        let first = report
            .log
            .iter()
            .find(|l| l.starts_with("MoveAbsJ "))
            .expect("the first move");
        assert!(first.ends_with(", zone run as a stop point"), "{first}");
        let stop = fk::flange_pose(&robot, &j_a).translation;
        assert!(closest_to(&report, &robot, stop) < 1e-6);
        assert!(
            report
                .trajectory
                .iter()
                .any(|s| s.t == report.marks[0].t_end && joint_distance(&s.joints, &j_a) < 1e-9),
            "no sample at the stop"
        );
    }

    #[test]
    fn a_joint_chain_that_cannot_be_planned_names_the_move_at_fault() {
        // MoveJ p1, v1000, z50; MoveJ p2, <crawl>, fine. The speed data
        // of the second move is valid (above 0) but so low that the time
        // of the move is not a finite number, so the chain of the two
        // cannot be planned. The error names the second move and points
        // at it, not at the first move of the chain.
        let robot = irb4600_40_255();
        let crawl = || agg(vec![lit(1e-310), lit(500.0), lit(5000.0), lit(1000.0)]);
        let crawling = |n: usize, zone: &str| {
            instr(InstrKind::Motion(Box::new(MotionIr {
                kind: MotionKind::Joint,
                via: None,
                target: load(data(n - 1)),
                speed: crawl(),
                zone: load(ext(zone)),
                tool: None,
                workobject: None,
                extras: Vec::new(),
            })))
        };
        let at = |mut instr: Instr, start: usize| {
            instr.span = Span::new(start, start + 5);
            instr
        };
        let run_body = |body: Vec<Instr>| {
            run_fine(&module(fly_targets(&robot), vec![procedure("main", body)]))
        };
        let refused = |target: &str| {
            format!("MoveJ {target}: motion inputs must be finite with positive speeds")
        };

        let second = run_body(vec![
            at(movej(1, "v1000", "z50"), 10),
            at(crawling(2, "fine"), 20),
        ]);
        let error = second.error.as_ref().expect("the chain cannot be planned");
        assert_eq!(error.message, refused("p2"));
        assert_eq!(error.span, Span::new(20, 25));
        assert!(second.marks.is_empty(), "no move of the chain ran");

        // The move in the middle of three.
        let middle = run_body(vec![
            at(movej(1, "v1000", "z50"), 10),
            at(crawling(2, "z50"), 20),
            at(movej(3, "v1000", "fine"), 30),
        ]);
        let error = middle.error.as_ref().expect("the chain cannot be planned");
        assert_eq!(error.message, refused("p2"));
        assert_eq!(error.span, Span::new(20, 25));

        // And the first move, alone.
        let first = run_body(vec![at(crawling(1, "fine"), 10)]);
        let error = first.error.as_ref().expect("the move cannot be planned");
        assert_eq!(error.message, refused("p1"));
        assert_eq!(error.span, Span::new(10, 15));
    }
}
