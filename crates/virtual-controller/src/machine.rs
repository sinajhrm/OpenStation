//! The resumable interpreter: routine activations on an explicit stack,
//! run one instruction at a time, and the observer's clock.
//!
//! [`exec`](crate::exec) knows what one instruction does. This module
//! knows what happens around it: entering and leaving routines, the error
//! handler rules, and how far a run may go for a given time.
//!
//! # Two clocks
//!
//! The interpreter's clock is the time the program is at;
//! [`Machine::clock_s`] is the end of everything planned so far (the moves
//! played, a timed wait that has begun). The observer's clock
//! ([`Machine::now_us`], integer microseconds) is the time a viewer has
//! reached. Time passes for the program only while it waits: a wait
//! (`WaitTime`, a wait on a signal) and the robot finishing a path it was
//! sent on are blocked states of the activation that waits
//! (`WaitKind`), and the time step moves the interpreter's clock from
//! one instant to the next (the next event of the simulated I/O, or the
//! end of the wait, whichever is first), applying the events of each
//! instant (scripted inputs, delayed outputs, pulse ends, automatic
//! answers; [`crate::io`]). It takes an instant only when the observer
//! has got there, so logic waits until the robot has finished the moves
//! planned before it, runs ahead of the robot only where moves wait in the
//! look-ahead queue, and inputs that come while the robot moves are
//! applied at their own times. With no event the clock gets to the very
//! value it had when a played path or a wait moved it at once (the golden
//! files of `tests/golden` pin that). What a run does depends only on what
//! was executed and planned, never on how the observer's time was cut into
//! steps: any sequence of [`Machine::advance_to_us`] calls gives the
//! report of [`Machine::advance_to_end`].
//!
//! An instruction that plays the motion queue before it runs (a signal
//! after a chain of zoned moves) does so as a step of its own: the queue
//! is planned, the activation waits for the robot, and the instruction
//! itself runs when the robot (and the observer) gets there.
//!
//! # The stack
//!
//! A call into the module pushes an activation (one routine invocation:
//! its parameters, its own data and where it is in its body); a return
//! pops it and writes its by-reference parameters back. A trap routine is
//! an activation the system pushes in response to an interrupt, on top of
//! the one it interrupts (an instruction about to run, a wait, or the
//! robot on its path, all left as they are); its return goes back there,
//! and an error never leaves it for the activation below. An error looks
//! for a handler activation by activation, the handler's filter evaluated
//! in that activation's frame. The rules are the kernel's (3HAC050946-001
//! rev L §7.1) as the module comment of `exec` states them.
//!
//! A function called inside an expression is the exception: it runs to
//! its return inside the instruction that holds the expression, on a
//! stack of its own, and nothing can look at the run in between (its waits
//! and paths take their time step by step without an observer, the events
//! on the way applied in order). Each
//! such call nests the interpreter once more on the thread's stack: a
//! function that calls itself down to the call depth limit of 128 needs
//! about 0.9 MiB of stack in an optimized build and about 3.9 MiB in a
//! debug build (measured on Windows x86-64), and more when the call sits
//! inside operators of its own expression. So only the first few levels
//! of such a nest run on the caller's stack; a call deeper than that
//! continues on a thread of its own with room for the whole depth, while
//! the caller waits, and the depth limit ends it with its error on any
//! thread, for recursions with up to about 50 operators around the call
//! in a debug build and 130 in an optimized one (`Engine::call_function`,
//! `NEST_STACK_BYTES`).
//!
//! # The end of a run
//!
//! A program ends when its entry routine returns, when it stops itself or
//! when it fails. The run is over ([`MachineState::Ended`]) when the
//! robot has also finished the moves that were planned before that: until
//! the observer's clock is there, the machine is still running.
//!
//! # Services
//!
//! Somebody can act on a run between two advances: stop it and start it
//! again ([`Machine::stop`], [`Machine::start`]), run it one step at a
//! time ([`StepMode`]), move the program pointer
//! ([`Machine::pp_to_main`], [`Machine::pp_to_routine`],
//! [`Machine::pp_to_cursor`]), change the speed override
//! ([`Machine::set_speed_override`]), and read the program pointer, the
//! motion pointer and the robot's joints at the observer's time, one by
//! one or together ([`Machine::snapshot`]). A program that has ended
//! cleanly is started again from its entry routine ([`Machine::start`]).
//! What a run does is given out as events when the observer has got to
//! its time ([`Machine::take_events`]): signal changes, the lines of the
//! log, and what the machine shows when that has changed.
//!
//! Virtual time passes only while the machine runs: a stopped machine
//! ([`MachineState::Stopped`]) keeps its observer's time, and the robot
//! stands where its planned path has it at that time. Nothing is planned
//! again when it starts, so a stop and a start change nothing in what the
//! run does or logs. What does change a run is written into the log as a
//! `Control` record at the observer's time (integer microseconds): a move
//! of the program pointer and a change of the speed override. A run that
//! is given the same actions at the same microseconds is the same run,
//! however its time is cut into advances.
//!
//! A request is looked at between two steps of the interpreter, never
//! inside an instruction. A function called inside an expression runs to
//! its return inside its instruction, on a thread of its own when the
//! nest is deep, so for a request that instruction has either not begun
//! or is done: the interpreter's clock is then at its end, ahead of the
//! observer, who is still inside the time it takes. A stop there freezes
//! the observer; a step that runs the instruction is done when the
//! observer has got to its end; a move of the program pointer takes back
//! what the function did later than the observer's time (what it logged,
//! planned and did to signals), while the data it wrote keeps its values,
//! as all module data does.
//!
//! A run nobody acts on pays for none of this: one flag is looked at
//! between two steps, and the simulated I/O keeps what it would have to
//! take back only while the interpreter is ahead of an observer.
//!
//! More services for a machine that lives long (a controller): the
//! program's data read as RAPID literals ([`Machine::watch`]); running in
//! cycles, where the end of the entry routine starts it again until a
//! stop at the end of the cycle ([`Machine::set_run_forever`],
//! [`StopMode::Cycle`]; the program passes main: its interrupts stay
//! connected); a signal set by hand ([`Machine::set_signal`]);
//! and a stop at the program's own temporary stop instruction
//! ([`Machine::set_program_stops`]). The limits on instructions and on
//! virtual time hold for each run of the program from its beginning (a
//! start after an end, a cycle, a move of the program pointer), not for
//! the life of the machine.
//!
// ASSUMPTION: S10 (plan brief m4-services) - a function called inside an
// expression runs to completion on a stack of its own, without a point
// where the run can pause: motion inside it advances the interpreter's
// clock and is logged at its virtual time, but the instruction that holds
// the expression is one step. Pausing inside such a function would need
// the expression's partial evaluation as data.

use std::sync::Arc;

use kine::ik;
use kine::model::RobotModel;
use program_ir::ir::{
    ArgIr, Body, InstrKind, ModuleIr, Optionality, Place, RoutineIr, RoutineKindIr, Span,
};

use crate::exec::{
    Engine, ExecMark, ExecOptions, Flow, Frame, IoEvent, RecordAt, RunError, RunReport, STOPPED,
    Step, TcpSample, TrajSample, TrapRun, WriteBack, fatal, flushes_first, fmt_num,
    is_compound_head, joints_at, raise, wait_forever,
};
use crate::execlog::{ExecLog, LogKind, LogRecord, SourceMap};
use crate::faults::Fault;
use crate::io::{IoState, SigId, SignalKind, WaitOpts, signal_names};
use crate::rapid_sys;
use crate::value::Value;
use std::sync::atomic::Ordering;

/// How deep calls may nest before the run stops.
const MAX_CALL_DEPTH: usize = 128;

// Stack per function call nested in an expression, measured on Windows
// x86-64 (2026-12-24) by the address of a local in `call_function` at each
// level: at most about 30.1 KiB in a debug build and 6.8 KiB in an
// optimized one (a returning recursion `Down(k - 1) + 1`; a call in a
// RETURN alone, also inside an error handler, takes about 20.5 KiB and
// 5.8 KiB, measured as 2.6 MiB and 0.74 MiB over the whole depth). The
// whole depth of 128 at the larger figures is about 3.9 MiB and 0.9 MiB.
// A level takes more when the recursive call sits inside operators of its
// own expression (`1 + (1 + Deeper(k + 1))`): about 9 KiB more per
// operator in a debug build and 0.9 KiB in an optimized one (from the
// operator counts at which the whole depth overflowed, see
// `NEST_STACK_BYTES`). A build whose frames grow
// past the sizes below fails `deep_function_recursion_ends_with_an_error`
// or `a_recursion_inside_operators_ends_with_the_depth_error` (a stack
// overflow) (docs/decisions.md, package M4-c7).

/// How many functions called in expressions may run inside one another on
/// the caller's own stack. Deeper, the nest moves to a thread of its own
/// ([`Engine::call_function`]); a nest that stays this shallow never
/// starts one. These levels take about 120 KiB of the caller's stack in a
/// debug build (4 levels of the 30.1 KiB above) and about 110 KiB in an
/// optimized one (16), so a 512 KiB thread has room for them and for the
/// run around them; each operator around the call adds about 4 x 9 KiB
/// or 16 x 0.9 KiB to that.
const NEST_ON_CALLER: usize = if cfg!(debug_assertions) { 4 } else { 16 };

/// The stack of the thread a deep nest moves to: the whole call depth of
/// 128 levels at up to 512 KiB a level in a debug build (64 MiB) and
/// 128 KiB in an optimized one (16 MiB). Measured on Windows x86-64, that
/// holds a recursion with about 50 (debug) and 130 (optimized) operators
/// around the recursive call (52 and 130 ran to the depth error, 56 and
/// 140 overflowed). The space is only reserved: pages are taken as the
/// nest reaches them, so a larger reservation costs nothing until it is
/// used (on Windows x86-64, 50 threads of 64 MiB took 2.7 MB of memory,
/// and a thread of 16 MiB starts as fast as one of 2 MiB). A 32-bit
/// system, with less address space, reserves 8 MiB and 2 MiB.
const NEST_STACK_BYTES: usize = match (cfg!(target_pointer_width = "64"), cfg!(debug_assertions)) {
    (true, true) => 64 << 20,
    (true, false) => 16 << 20,
    (false, true) => 8 << 20,
    (false, false) => 2 << 20,
};

/// What a blocked activation waits for.
#[derive(Clone, Debug)]
pub(crate) enum WaitKind {
    /// The robot finishing the path played for this activation (its
    /// instruction asked for the motion queue to be played, or was a move
    /// to a stop point).
    Motion,
    /// A timed wait of `seconds`.
    Time { seconds: f64 },
    /// A wait until signal `sig` has the value `want`; `name` as the
    /// instruction wrote it; `answer_after`: the time of the automatic
    /// answer, when one was queued for it (A30).
    Signal {
        sig: SigId,
        want: f64,
        name: String,
        answer_after: Option<f64>,
    },
    /// A wait until a condition holds: the condition (re-read from the
    /// instruction the activation waits on) is evaluated again at the
    /// instants `t0 + k * period`, `k` counted from 1, never by adding up
    /// periods; `polls` is how many of those instants have passed.
    Until { t0: f64, period: f64, polls: u64 },
}

impl WaitKind {
    /// The next instant a wait on a condition evaluates it again.
    fn next_poll(&self) -> Option<f64> {
        match self {
            WaitKind::Until { t0, period, polls } => {
                Some(poll_instant(*t0, *period, polls.saturating_add(1)))
            }
            _ => None,
        }
    }
}

/// The `k`-th instant a wait on a condition that began at `t0` evaluates
/// it again: `t0 + k * period`, computed from `k` each time so that the
/// instants do not drift.
fn poll_instant(t0: f64, period: f64, k: u64) -> f64 {
    #[allow(
        clippy::cast_precision_loss,
        reason = "poll counts stay far below 2^53"
    )]
    let k = k as f64;
    t0 + k * period
}

/// An activation that waits. While it does, its program counter stays on
/// the instruction that waits (or, for the robot, on the instruction
/// after the move or the one that asked for the queue to be played), and
/// only the time step (`Engine::take_instant`) moves the clock.
#[derive(Clone, Debug)]
pub(crate) struct Blocked {
    pub(crate) kind: WaitKind,
    /// The clock when the wait began (s).
    pub(crate) since: f64,
    /// When the wait is over at the latest (s); infinite when only an
    /// event can end it.
    pub(crate) deadline: f64,
    /// The instruction that waits.
    pub(crate) span: Span,
    /// The wait is over: the next step of the activation finishes it.
    pub(crate) due: bool,
    /// The options of a wait on a signal or a condition, read when it
    /// began (what running out of time does); empty for the others.
    pub(crate) opts: WaitOpts,
}

/// What a wait that ran out of time does, by its options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimeoutAction {
    /// The error number goes into the program's variable, and the program
    /// goes on.
    Code,
    /// The program's flag becomes TRUE, and the program goes on.
    Flag,
    /// The wait instruction fails with the time-out error, for the error
    /// handler.
    Raise,
}

/// What a stack (or a run that has ended while the robot still moves)
/// needs next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Poll {
    /// A step: an instruction, or the end of a wait that is over.
    Run,
    /// Time: nothing happens before this instant (s), the next event or
    /// the end of a wait.
    Instant(f64),
}

/// One routine invocation on a stack.
pub(crate) struct Activation {
    /// The routine and its storage: parameters and its own data.
    frame: Frame,
    /// Whether the routine's error handler runs (else its own body).
    in_handler: bool,
    /// The next instruction of that body.
    pc: usize,
    /// The instruction of the routine's own body that failed; valid while
    /// the handler runs.
    failed_pc: usize,
    /// The error the handler handles.
    errno: Option<f64>,
    /// The instruction a RETRY runs again: when it completes, the system
    /// retry counter resets.
    // ASSUMPTION: A-M4-U4 - the counter is one per run and resets when
    // execution moves past the failed instruction (it completes after a
    // RETRY, TRYNEXT, a RETURN from the handler) and at ResetRetryCount;
    // the manual's "reset before trying the next instruction" read that
    // way (docs/decisions.md).
    retried_pc: Option<usize>,
    /// An error the instruction at `pc` fails with without being executed
    /// (again): `ERR_EXCRTYMAX` after too many RETRYs, an error that came
    /// up from the routine this instruction called, or a by-reference
    /// parameter that could not be written back.
    carried: Option<Flow>,
    /// The instruction at `pc` has been counted and has played the motion
    /// queue; it runs at the next step.
    flushed: bool,
    /// Call depth: 0 for the program's entry routine.
    depth: usize,
    /// The routine was aborted by a move of the program pointer and its
    /// UNDO handler runs (in the routine's own frame).
    in_undo: bool,
    /// What its return completes.
    on_return: OnReturn,
    /// What the activation waits for, while it waits (boxed: waits are
    /// rare next to instructions, and an activation stays small).
    pub(crate) blocked: Option<Box<Blocked>>,
}

/// What the return of an activation completes.
enum OnReturn {
    /// The first activation of its stack: the program's entry routine, or
    /// a function an expression called. Its value and final parameters go
    /// to whoever steps the stack.
    Entry,
    /// A procedure call instruction of the activation below: the
    /// by-reference parameters are written back into that activation's
    /// frame and the instruction (at `call_span`) is complete.
    Procedure {
        writebacks: Vec<WriteBack>,
        call_span: Span,
    },
    /// A trap routine the system started in response to an interrupt, on
    /// top of the activation it interrupted (which keeps its own program
    /// counter and its wait). Its return goes back to the point of the
    /// interrupt; `run` is its entry in the report's trap list, and
    /// `resume` the routine and source range the execution log gave its
    /// records when the interrupt came (the wait or the move it
    /// interrupted, or the statement that ran last): the records of
    /// events after the return belong there again.
    Trap { run: usize, resume: Resume },
}

/// The place in the execution log of what a trap routine interrupted: a
/// routine (an index into `ModuleIr::routines`) and a source range.
#[derive(Clone, Copy, Debug)]
struct Resume {
    routine: Option<u32>,
    span: Span,
}

/// What one step of a stack did.
pub(crate) enum Progress {
    /// An instruction ran, a routine was entered or left, or an error
    /// moved one activation up.
    Ran,
    /// The motion queue was played for the next instruction, which has
    /// not run yet.
    Flushed,
    /// The stack's first activation returned: its value and its final
    /// parameter values. The stack is empty.
    Finished {
        value: Option<Value>,
        params: Vec<Option<Value>>,
    },
}

/// The body an activation is in: the error handler's while it handles an
/// error, the UNDO handler's while that runs for an aborted routine, the
/// routine's own otherwise.
fn body_of(routine: &RoutineIr, in_handler: bool, in_undo: bool) -> &Body {
    match (&routine.error_handler, in_handler) {
        (Some(handler), true) => &handler.body,
        _ => match (&routine.undo, in_undo) {
            (Some(undo), true) => undo,
            _ => &routine.body,
        },
    }
}

/// Why a routine cannot be where a program starts.
pub(crate) struct NotStartable {
    /// No routine has the name (else: the routine is of the wrong kind).
    pub(crate) unknown: bool,
    pub(crate) message: String,
    pub(crate) span: Span,
}

/// The routine named `name` (without regard to case), when a program can
/// start there: a procedure without required parameters.
pub(crate) fn startable(module: &ModuleIr, name: &str) -> Result<usize, NotStartable> {
    let identity = name.to_lowercase();
    let Some(idx) = module
        .routines
        .iter()
        .position(|r| r.name.identity == identity)
    else {
        return Err(NotStartable {
            unknown: true,
            message: format!("no routine named '{name}' in the module"),
            span: module.span,
        });
    };
    startable_routine(&module.routines[idx]).map(|()| idx)
}

/// Whether a program can start at `routine` ([`startable`]).
fn startable_routine(routine: &RoutineIr) -> Result<(), NotStartable> {
    if !matches!(routine.kind, RoutineKindIr::Procedure) {
        return Err(NotStartable {
            unknown: false,
            message: format!("'{}' is not a procedure", routine.name.display),
            span: routine.span,
        });
    }
    if routine
        .params
        .iter()
        .any(|p| matches!(p.optionality, Optionality::Required))
    {
        return Err(NotStartable {
            unknown: false,
            message: format!(
                "'{}' takes required parameters and cannot be an entry point",
                routine.name.display
            ),
            span: routine.span,
        });
    }
    Ok(())
}

/// Whether the instruction `kind` of `act` returns from a trap routine (a
/// RETURN in its body or its error handler). The moves the trap routine
/// queued are played before it, as a step of the trap routine, like any
/// flushing instruction (A28): the trap routine waits for the robot, and
/// it returns, with its line and its end time, when the robot has finished.
/// Played at the return instead, nothing would wait for them: the
/// interrupted routine waits for the robot only when it was interrupted
/// between two statements, not in a wait, so its next output would come
/// while the robot is still on the trap routine's path.
fn returns_from_trap(act: &Activation, kind: &InstrKind) -> bool {
    matches!(act.on_return, OnReturn::Trap { .. }) && matches!(kind, InstrKind::Return { .. })
}

/// The body `act` is in, in `module`.
fn body_of_activation<'m>(module: &'m ModuleIr, act: &Activation) -> Option<&'m Body> {
    module
        .routines
        .get(act.frame.routine)
        .map(|routine| body_of(routine, act.in_handler, act.in_undo))
}

/// How many poll instants of a wait on a condition (begun at `t0`, every
/// `period`) lie at or before `clock`, and never fewer than `polls`, the
/// count so far: the next look is at the instant after them.
fn polls_passed(t0: f64, period: f64, polls: u64, clock: f64) -> u64 {
    if !(period > 0.0 && period.is_finite() && clock.is_finite() && t0.is_finite()) {
        return polls.saturating_add(1);
    }
    let mut k = polls;
    let estimate = ((clock - t0) / period).floor();
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a count of poll instants; the cast saturates and is corrected below"
    )]
    let estimated = estimate.max(0.0) as u64;
    if estimated > k {
        k = estimated;
        // The division rounds on its own: step back to an instant at or
        // before the clock.
        while k > polls && poll_instant(t0, period, k) > clock {
            k -= 1;
        }
    }
    while poll_instant(t0, period, k.saturating_add(1)) <= clock {
        k += 1;
    }
    k
}

impl Engine {
    /// The top activation of `stack` ends with `flow`: it leaves the stack,
    /// and the instruction that called it fails with `flow`. When it was
    /// the stack's first activation, `flow` goes to whoever steps the
    /// stack. A trap routine passes nothing on: its error reaches the
    /// system error handler (Kernel p. 98), which ends the run.
    fn pass_up(&mut self, stack: &mut Vec<Activation>, flow: Flow) -> Result<Progress, Flow> {
        if let Some(done) = stack.pop()
            && let OnReturn::Trap { run, .. } = done.on_return
        {
            let trap = self.trap_ended(run);
            return Err(match flow {
                Flow::Raised { errno, span } => {
                    fatal(rapid_sys::error_from_trap(errno, &trap), span)
                }
                other => other,
            });
        }
        match stack.last_mut() {
            Some(caller) => {
                caller.carried = Some(flow);
                Ok(Progress::Ran)
            }
            None => Err(flow),
        }
    }

    /// The trap routine of the report's entry `run` is over (it returned,
    /// or its error ends the run): its end time, and interrupts may start
    /// trap routines again. Returns its name.
    fn trap_ended(&mut self, run: usize) -> String {
        self.interrupts.in_trap = self.interrupts.in_trap.saturating_sub(1);
        match self.traps.get_mut(run) {
            Some(entry) => {
                entry.t_end = self.clock;
                entry.trap.clone()
            }
            None => String::new(),
        }
    }

    /// Whether the trap routine of a waiting interrupt may start now on
    /// `stack` (or a full queue must end the run): something runs there,
    /// no trap routine runs ("Interrupts are always disabled during the
    /// evaluation of a trap routine", Kernel p. 116), and no move waits in
    /// the look-ahead queue (the moves the routine has queued are played
    /// first; the trap routine then starts at the same clock).
    fn can_deliver(&self, stack: &[Activation]) -> bool {
        self.interrupts.deliverable()
            && !stack.is_empty()
            && self.queued_moves() == 0
            // ASSUMPTION: S12 addition (package M4-c4) - no trap routine
            // starts while UNDO handlers run: the program they belong to
            // is being abandoned, and its interrupts are deleted right
            // after (S16). Not stated in the manuals read
            // (docs/decisions.md, package M4-c4).
            && !self.undoing
    }

    /// Start the trap routine of the next interrupt in the queue, when one
    /// may start ([`can_deliver`](Self::can_deliver)): its activation is
    /// pushed on top of the one it interrupts, which keeps its program
    /// counter and its wait (a timed wait, a wait on a signal, the robot
    /// on its path) as they are. The trap routine's statements then run
    /// one step at a time at the clock, the time of the interrupt (Kernel
    /// p. 115: the response takes place "at the entry of next ...
    /// statement", "after the last statement of a statement list" and "any
    /// time during the execution of a waiting routine"). Returns whether
    /// one started.
    fn deliver(&mut self, module: &ModuleIr, stack: &mut Vec<Activation>) -> Result<bool, Flow> {
        if !self.can_deliver(stack) {
            return Ok(false);
        }
        let Some((intno, trap)) = self.interrupts.next_deliverable() else {
            return Ok(false);
        };
        let Some(routine) = module.routines.get(trap) else {
            return Err(fatal(
                "internal: an interrupt is connected to a routine that does not exist",
                module.span,
            ));
        };
        // ASSUMPTION: A-M4-U2 - the trap routine starts at the very time
        // the interrupt is generated; the kernel's "delay of 2-30 ms
        // between interrupt recognition and response" (Kernel p. 115) is
        // not modelled (docs/decisions.md, package M4-b1a).
        self.interrupts.intno = Some(intno);
        self.interrupts.in_trap += 1;
        self.interrupts.motion_at_trap = self.motion_until;
        // Where the log's records are now: they go back there when the
        // trap routine returns.
        let resume = Resume {
            routine: self.at.routine,
            span: self.at.span,
        };
        let run = self.traps.len();
        self.traps.push(TrapRun {
            intno,
            trap: routine.name.display.clone(),
            t_start: self.clock,
            t_end: f64::NAN,
        });
        self.at = RecordAt {
            routine: u32::try_from(trap).ok(),
            span: routine.span,
            t: Some(self.clock),
        };
        self.record(
            LogKind::Interrupt,
            rapid_sys::trap_started_line(&routine.name.display, intno, self.clock),
        );
        // The depth limit counts a trap routine like a call.
        let depth = stack.last().map_or(0, |a| a.depth + 1);
        match self.enter_routine(
            module,
            trap,
            Vec::new(),
            depth,
            OnReturn::Trap { run, resume },
        ) {
            Ok(act) => {
                stack.push(act);
                Ok(true)
            }
            // Its own data could not be given its values: an error of the
            // trap routine.
            Err(flow) => {
                let name = self.trap_ended(run);
                Err(match flow {
                    Flow::Raised { errno, span } => {
                        fatal(rapid_sys::error_from_trap(errno, &name), span)
                    }
                    other => other,
                })
            }
        }
    }

    /// Start the program: give the module's data its start values (a
    /// fresh load every run), find the entry routine and put its
    /// activation on `stack`. `module` is the engine's program. These are
    /// the steps of `Machine::begin` in one, for the tests that drive a
    /// bare engine.
    #[cfg(test)]
    pub(crate) fn begin(
        &mut self,
        module: &ModuleIr,
        stack: &mut Vec<Activation>,
    ) -> Result<(), Flow> {
        self.load(module)?;
        let entry = startable(module, &self.opts.entry)
            .map_err(|refusal| fatal(refusal.message, refusal.span))?;
        self.record_start(module, entry);
        self.enter_first(module, entry, stack)
    }

    /// A loaded program starts at routine `entry`, from its beginning:
    /// the motion settings are at their defaults and the routine's
    /// activation goes on `stack`.
    pub(crate) fn enter_first(
        &mut self,
        module: &ModuleIr,
        entry: usize,
        stack: &mut Vec<Activation>,
    ) -> Result<(), Flow> {
        // The motion settings are at their defaults when "starting program
        // execution from the beginning" (3HAC050917-001 rev AC, AccSet
        // p. 28; the same list for SingArea, p. 734).
        self.settings.reset();
        let params = vec![None; module.routines.get(entry).map_or(0, |r| r.params.len())];
        let first = self.enter_routine(module, entry, params, 0, OnReturn::Entry)?;
        stack.push(first);
        Ok(())
    }

    /// The first line of the log: the program starts at routine `entry`.
    fn record_start(&mut self, module: &ModuleIr, entry: usize) {
        let Some(routine) = module.routines.get(entry) else {
            return;
        };
        self.at = RecordAt {
            routine: u32::try_from(entry).ok(),
            span: routine.span,
            t: None,
        };
        self.record(
            LogKind::Start,
            format!("program started: {}", routine.name.display),
        );
        self.note_signal_names();
    }

    /// Load the program: the simulated I/O gets its start values and the
    /// module's data theirs. Nothing runs. A load that fails leaves both
    /// half done: the program is not loaded, and nothing may run on it.
    pub(crate) fn load(&mut self, module: &ModuleIr) -> Result<(), Flow> {
        // The simulated I/O: the setup is checked, and every name the
        // program uses as a signal is known before the first instruction
        // (a signal may be read before anything writes it).
        // ASSUMPTION: A-M4-U13 - every run starts from the start values of
        // the setup; a controller keeps outputs from one cycle to the next
        // (docs/decisions.md, package M4-a2a).
        if let Err(why) = self.opts.io.validate() {
            return Err(fatal(
                format!("the I/O setup cannot be used: {why}"),
                module.span,
            ));
        }
        self.io = IoState::new(
            &self.opts.io,
            &signal_names(module, rapid_sys::is_signal_arg),
        );
        // Initialize module data in declaration order.
        self.module_data = vec![None; module.data.len()];
        for i in 0..module.data.len() {
            let data = &module.data[i];
            let v = match &data.init {
                Some(expr) => Some(self.eval_outside_routine(expr)?),
                None => self.default_for_data(data),
            };
            self.module_data[i] = v;
        }
        Ok(())
    }

    /// A new activation of routine `idx` with its parameters bound. The
    /// routine's own data gets its values here, in declaration order.
    fn enter_routine(
        &mut self,
        module: &ModuleIr,
        idx: usize,
        params: Vec<Option<Value>>,
        depth: usize,
        on_return: OnReturn,
    ) -> Result<Activation, Flow> {
        let Some(routine) = module.routines.get(idx) else {
            return Err(fatal("call to a routine that does not exist", module.span));
        };
        if depth > MAX_CALL_DEPTH {
            return Err(fatal(
                "call depth exceeded 128 — unbounded recursion?",
                routine.span,
            ));
        }
        let mut frame = Frame {
            routine: idx,
            params,
            slots: vec![None; routine.slots.len()],
        };
        // Slot initializers run at routine entry, in declaration order;
        // slots without one get their type default (compiler temps stay
        // empty until the lowered code writes them).
        for i in 0..routine.slots.len() {
            let slot = &routine.slots[i];
            let v = match &slot.init {
                Some(expr) => Some(self.eval(expr, &mut frame, depth)?),
                None => {
                    let mut sizes = Vec::new();
                    let mut sized = true;
                    for dim in &slot.dims {
                        match self.dim_size(dim, &mut frame, depth) {
                            Some(n) => sizes.push(n),
                            None => {
                                sized = false;
                                break;
                            }
                        }
                    }
                    if sized {
                        self.default_for_ty(&slot.ty, &sizes)
                    } else {
                        None
                    }
                }
            };
            frame.slots[i] = v;
        }
        Ok(Activation {
            frame,
            in_handler: false,
            pc: 0,
            failed_pc: 0,
            errno: None,
            retried_pc: None,
            carried: None,
            flushed: false,
            depth,
            in_undo: false,
            on_return,
            blocked: None,
        })
    }

    /// Call routine `idx` from an expression: bind the arguments, run the
    /// routine to its return on a stack of its own (S10: nothing can pause
    /// in there), write the by-reference parameters back. Returns the
    /// function's value (`None` when it ended without one).
    ///
    /// Each such call inside another nests the interpreter once more on
    /// the thread's stack. The first [`NEST_ON_CALLER`] levels stay there;
    /// a call deeper than that moves to a thread of its own
    /// ([`call_function_on_nest_stack`](Self::call_function_on_nest_stack))
    /// and the caller waits for it, so the depth limit ends a deep
    /// recursion with its error on any thread, in every build.
    ///
    /// A move costs a thread start, and a function that runs at the last
    /// level on the caller's stack starts one for each call it makes past
    /// it. So once a function's call has moved, its later calls in the same
    /// outermost evaluation move at once from any level below the first
    /// ([`Engine::nest_moved`]): a recursion that branches (`F(k - 1) +
    /// F(k - 2)`) then starts about one thread per level of the caller's
    /// share instead of one per call past it. A nest that never gets past
    /// the caller's share starts no thread.
    pub(crate) fn call_function(
        &mut self,
        idx: usize,
        args: &[ArgIr],
        caller: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<Option<Value>, Flow> {
        if !self.on_nest_stack
            && (self.fn_nest >= NEST_ON_CALLER
                || (self.fn_nest > 0
                    && !self.nest_moved.is_empty()
                    && self.nest_moved.contains(&idx)))
        {
            return self.call_function_on_nest_stack(idx, args, caller, depth, span);
        }
        self.fn_nest += 1;
        let result = self.call_function_here(idx, args, caller, depth, span);
        self.fn_nest -= 1;
        if self.fn_nest == 0 && !self.nest_moved.is_empty() {
            // The outermost evaluation is over: the next one starts on the
            // caller's stack again.
            self.nest_moved.clear();
        }
        result
    }

    /// [`call_function`](Self::call_function) on a thread of its own whose
    /// stack holds the whole call depth ([`NEST_STACK_BYTES`]): the rest of
    /// the nest runs there while this thread waits, and its value or error
    /// comes back here. The engine and the caller's frame are lent to that
    /// thread for the call, so everything the nest does happens to the run
    /// as it would here, in the same order.
    ///
    /// A thread that cannot be started ends the run with an error that
    /// says so (the run cannot go deeper without risking the process).
    fn call_function_on_nest_stack(
        &mut self,
        idx: usize,
        args: &[ArgIr],
        caller: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<Option<Value>, Flow> {
        let nest = self.fn_nest;
        if !self.nest_moved.contains(&idx) {
            self.nest_moved.push(idx);
        }
        self.on_nest_stack = true;
        #[cfg(test)]
        {
            self.nest_threads += 1;
        }
        let ran = std::thread::scope(|scope| {
            let engine = &mut *self;
            let caller = &mut *caller;
            let spawned = std::thread::Builder::new()
                .name("vc-function-nest".to_owned())
                .stack_size(NEST_STACK_BYTES)
                .spawn_scoped(scope, move || {
                    engine.fn_nest += 1;
                    let result = engine.call_function_here(idx, args, caller, depth, span);
                    engine.fn_nest -= 1;
                    result
                });
            match spawned {
                Ok(handle) => handle.join().unwrap_or_else(|_| {
                    Err(fatal(
                        "internal: the evaluation of function calls nested this deep \
                         stopped unexpectedly",
                        span,
                    ))
                }),
                Err(why) => Err(fatal(
                    format!(
                        "function calls nest {nest} deep here and the computer could \
                         not start a thread to go deeper ({why}); the run stops"
                    ),
                    span,
                )),
            }
        });
        self.on_nest_stack = false;
        // Also after a panic on that thread, which left its own count up.
        self.fn_nest = nest;
        ran
    }

    /// [`call_function`](Self::call_function) on the current thread.
    fn call_function_here(
        &mut self,
        idx: usize,
        args: &[ArgIr],
        caller: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<Option<Value>, Flow> {
        // The routine's instructions are read while the engine runs them,
        // so the program is held on its own here.
        let module = Arc::clone(&self.module);
        let (params, writebacks) = self.bind_call(&module, idx, args, caller, depth, span)?;
        let first = self.enter_routine(&module, idx, params, depth + 1, OnReturn::Entry)?;
        // The stack comes from the engine's spares and goes back there,
        // so a function call does not allocate one each time.
        let mut stack = self.spare_stacks.pop().unwrap_or_default();
        stack.push(first);
        // The function's instructions name themselves in the log; what
        // the calling instruction writes after it returns is its own.
        let context = self.at;
        let ran = loop {
            match self.step_once(&module, &mut stack) {
                Ok(Progress::Finished { value, params }) => break Ok((value, params)),
                Ok(Progress::Ran | Progress::Flushed) => {}
                Err(flow) => break Err(flow),
            }
        };
        self.at = context;
        stack.clear();
        self.spare_stacks.push(stack);
        let (value, final_params) = ran?;
        // Nothing can pause inside the function (S10): a path it played
        // last is finished before its value is used.
        self.settle_motion()?;
        self.write_back(&writebacks, &final_params, caller, span)?;
        Ok(value)
    }

    /// Apply every queued event that is due at the clock, in order of time
    /// and then of scheduling. An event can queue more at the same instant
    /// (a scripted input that answers a change without delay); they are
    /// applied too.
    ///
    /// No event past the run's time limit is applied: once a wait or a
    /// move has taken the clock past the limit, the run ends at the next
    /// instruction (as it did before events existed), and scripted inputs
    /// that keep answering each other cannot fill the trace on the way.
    pub(crate) fn pump(&mut self) -> Result<(), Flow> {
        while let Some(event) = self.io.pop_due(self.event_horizon()) {
            self.apply_event(event)?;
        }
        // An interrupt the full queue had no room for ends the run (it is
        // found here, at the next event or step, whatever generated it;
        // reported once).
        if let Some((intno, t)) = self.interrupts.overflow.take() {
            return Err(fatal(
                rapid_sys::interrupt_queue_full(intno, t),
                self.at.span,
            ));
        }
        Ok(())
    }

    /// The latest time at which a queued event can happen now: the clock,
    /// but never past the run's time limit.
    fn event_horizon(&self) -> f64 {
        let limit = self.virtual_limit();
        if self.clock > limit {
            limit
        } else {
            self.clock
        }
    }

    /// Whether an event is due now (see [`pump`](Self::pump)).
    pub(crate) fn event_due(&self) -> bool {
        self.io.has_due(self.event_horizon())
    }

    /// The time of the next queued event the run can still take (none
    /// past the time limit).
    fn next_event(&self) -> Option<f64> {
        let limit = self.virtual_limit();
        self.io
            .next_time()
            .filter(|t| limit.is_nan() || *t <= limit)
    }

    /// Whether the wait `b` is over at the clock (with the signal values
    /// now): a time that has come (a clock that is not a number ends
    /// every wait, so it cannot hold a run), or the awaited value.
    fn wait_over(&self, b: &Blocked) -> bool {
        let time_up = self.clock >= b.deadline || self.clock.is_nan() || b.deadline.is_nan();
        match &b.kind {
            WaitKind::Motion | WaitKind::Time { .. } => time_up,
            // ASSUMPTION: A-M4-U2 - a wait on a signal ends at the very
            // instant of the change it waits for: the manual's "fast
            // response (not polled)" (3HAC050917-001 rev AC p. 1036) is
            // taken as no delay at all (docs/decisions.md, package M4-a2a).
            WaitKind::Signal { sig, want, .. } => {
                time_up || (self.io.value(*sig) - want).abs() < 1e-9
            }
            // A wait on a condition looks again at its next poll instant
            // (and once more at its deadline): the condition is evaluated
            // where the activation's data is, in its next step.
            WaitKind::Until { .. } => {
                time_up || b.kind.next_poll().is_some_and(|t| self.clock >= t)
            }
        }
    }

    /// The events due now are applied; then what `stack` needs next: a
    /// step (an instruction, the end of a wait that is over, or the start
    /// of a trap routine), or time up to the next instant of its top
    /// activation's wait (the next event, or the end of the wait,
    /// whichever is first).
    ///
    /// A wait on a signal that no event can end is the honest "would wait
    /// forever" error; one whose next event lies past the run's time limit
    /// ends there.
    pub(crate) fn poll(&mut self, stack: &mut [Activation]) -> Result<Poll, Flow> {
        self.pump()?;
        // A trap routine that may start starts now, whatever the top
        // activation waits for (Kernel p. 115: "any time during the
        // execution of a waiting routine").
        if self.can_deliver(stack) {
            return Ok(Poll::Run);
        }
        let Some(b) = stack.last_mut().and_then(|a| a.blocked.as_mut()) else {
            return Ok(Poll::Run);
        };
        if b.due {
            return Ok(Poll::Run);
        }
        if self.wait_over(b) {
            b.due = true;
            return Ok(Poll::Run);
        }
        // A timed wait or a move with an end of its own ends there; the
        // events past the time limit are not taken on the way (see pump).
        let next = match self.next_event() {
            Some(t) => t.min(b.deadline),
            None => b.deadline,
        };
        if let Some(poll) = b.kind.next_poll() {
            // A wait on a condition looks again at every poll instant, for
            // as long as it lasts: one whose next look lies past the run's
            // time limit ends there (it has no end of its own otherwise).
            let next = next.min(poll);
            if next > self.virtual_limit() {
                return Err(fatal(
                    format!(
                        "virtual time limit exceeded ({} s)",
                        self.opts.max_virtual_s
                    ),
                    b.span,
                ));
            }
            return Ok(Poll::Instant(next));
        }
        if let WaitKind::Signal {
            sig, want, name, ..
        } = &b.kind
        {
            // A wait on a signal has no end of its own: every queued event
            // counts, also one past the limit (that is the limit's error).
            let next = self
                .io
                .next_time()
                .map_or(b.deadline, |t| t.min(b.deadline));
            if !next.is_finite() {
                return Err(fatal(
                    wait_forever(name, self.io.value(*sig), *want),
                    b.span,
                ));
            }
            // A wait only an event can end, and the next one is past the
            // time limit (the limit stops a run the instructions would
            // not; waits with an end of their own reach it at the next
            // instruction, as before).
            if next > self.virtual_limit() {
                return Err(fatal(
                    format!(
                        "virtual time limit exceeded ({} s)",
                        self.opts.max_virtual_s
                    ),
                    b.span,
                ));
            }
        }
        Ok(Poll::Instant(next))
    }

    /// [`poll`](Self::poll) for a run whose program has ended: the robot
    /// finishes the path planned before the end, and the events on the
    /// way still happen.
    pub(crate) fn poll_robot(&mut self) -> Result<Poll, Flow> {
        self.pump()?;
        if self.clock < self.motion_until {
            let next = self
                .next_event()
                .map_or(self.motion_until, |t| t.min(self.motion_until));
            Ok(Poll::Instant(next))
        } else {
            Ok(Poll::Run)
        }
    }

    /// The time step: the clock moves to `instant` (never back), and the
    /// events due then are applied. At an instant inside a wait that is
    /// not over yet the stop flag is looked at and the progress written,
    /// so a long wait woken by many events stays stoppable. (At the end of
    /// a wait the next instruction does that, as it did before.)
    pub(crate) fn take_instant(
        &mut self,
        instant: f64,
        stack: &mut [Activation],
    ) -> Result<(), Flow> {
        if instant > self.clock {
            self.clock = instant;
            // The simulated I/O keeps the time of its changes.
            self.io.now = instant;
        }
        self.pump()?;
        if let Some(b) = stack.last().and_then(|a| a.blocked.as_ref())
            && !self.wait_over(b)
        {
            self.observe_wait(b.span)?;
        }
        Ok(())
    }

    /// Inside a wait that goes on: the stop flag is looked at and the
    /// progress written, so a long wait stays stoppable.
    fn observe_wait(&self, span: Span) -> Result<(), Flow> {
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
        Ok(())
    }

    /// The robot finishes the path planned so far, with the events on the
    /// way, before anything else happens (no observer waits for it).
    fn settle_motion(&mut self) -> Result<(), Flow> {
        while self.clock < self.motion_until {
            if let Poll::Instant(t) = self.poll_robot()? {
                self.take_instant(t, &mut [])?;
            }
        }
        self.pump()
    }

    /// The top activation of `stack` returns `value`.
    fn return_from(
        &mut self,
        stack: &mut Vec<Activation>,
        value: Option<Value>,
    ) -> Result<Progress, Flow> {
        let Some(done) = stack.pop() else {
            return Ok(Progress::Finished {
                value,
                params: Vec::new(),
            });
        };
        match done.on_return {
            OnReturn::Entry => Ok(Progress::Finished {
                value,
                params: done.frame.params,
            }),
            OnReturn::Procedure {
                writebacks,
                call_span,
            } => {
                let Some(caller) = stack.last_mut() else {
                    return Err(fatal(
                        "internal: a procedure returned and no routine had called it",
                        call_span,
                    ));
                };
                match self.write_back(
                    &writebacks,
                    &done.frame.params,
                    &mut caller.frame,
                    call_span,
                ) {
                    Ok(()) => {
                        // The call instruction is complete. When it is the
                        // instruction a RETRY ran again, execution moves
                        // past it and the retry counter starts again
                        // (3HAC050917-001 rev AC p. 620: reset "before
                        // trying the next instruction").
                        if !caller.in_handler && caller.retried_pc == Some(caller.pc) {
                            self.retries = 0;
                            caller.retried_pc = None;
                        }
                        caller.pc += 1;
                    }
                    // The call fails in the caller, after the routine ran.
                    Err(flow) => caller.carried = Some(flow),
                }
                Ok(Progress::Ran)
            }
            // Kernel p. 117: "The execution continues at the point of the
            // interrupt." The interrupted activation is on top again, as
            // it was: an instruction about to run, or a wait, which the
            // next step looks at again (a wait on a signal ends at once
            // when the signal now has the value; a timed wait and the
            // robot's path keep their end; a wait on a condition looks at
            // its next poll instant). The moves the trap routine queued
            // were played, and the robot has finished them, before its
            // return (`returns_from_trap`): the return is at the clock.
            OnReturn::Trap { run, resume } => {
                let trap = self.trap_ended(run);
                self.at.t = Some(self.clock);
                self.record(
                    LogKind::Interrupt,
                    rapid_sys::trap_returned_line(&trap, self.clock),
                );
                // What happens from now on until the interrupted routine
                // moves on (the input of a scripted rule, the end of a
                // pulse, while it still waits or the robot still moves)
                // belongs to the place the trap routine interrupted, not
                // to the trap routine. Only the place: the time the
                // context holds stays as it was (docs/decisions.md,
                // package M4-c8).
                self.at.routine = resume.routine;
                self.at.span = resume.span;
                Ok(Progress::Ran)
            }
        }
    }

    /// Run at most one instruction of the top activation of `stack`.
    /// `module` is the engine's program (the caller holds it apart from
    /// the engine, so its instructions can be read while the engine
    /// changes).
    ///
    /// The events due at the clock are applied first. When the top
    /// activation waits, the step finishes a wait that is over; for one
    /// that is not over it moves the clock to the wait's next instant
    /// itself, as nobody observes this stack (a function called in an
    /// expression; a [`Machine`] takes those instants itself, as far as
    /// its observer allows). When the step leaves the robot on a path, the
    /// top activation waits for the robot ([`WaitKind::Motion`]).
    ///
    /// An error comes back as `Err` when no activation of this stack
    /// handles it: a failure that ends the run, a program stop, or an
    /// error that passed the stack's first activation.
    pub(crate) fn step_once(
        &mut self,
        module: &ModuleIr,
        stack: &mut Vec<Activation>,
    ) -> Result<Progress, Flow> {
        // The common case first: no event due, no interrupt waiting and no
        // wait. Three compares, so that an instruction of pure logic costs
        // what it did before waits were states and interrupts existed.
        if self.event_due()
            || self.interrupts.waiting()
            || stack.last().is_some_and(|a| a.blocked.is_some())
        {
            if let Poll::Instant(t) = self.poll(stack)? {
                self.take_instant(t, stack)?;
                return Ok(Progress::Ran);
            }
            if self.deliver(module, stack)? {
                return Ok(Progress::Ran);
            }
            if stack.last().is_some_and(|a| a.blocked.is_some()) {
                return self.finish_wait(module, stack);
            }
        }
        self.step_ready(module, stack)
    }

    /// [`step_once`](Self::step_once) when no event is due and the top
    /// activation does not wait: one instruction, and the wait for the
    /// robot when it leaves the robot on a path.
    #[inline]
    pub(crate) fn step_ready(
        &mut self,
        module: &ModuleIr,
        stack: &mut Vec<Activation>,
    ) -> Result<Progress, Flow> {
        let planned = self.motion_until;
        let result = self.step_instruction(module, stack);
        // The step played a path: the activation waits for the robot. (A
        // trap routine that runs while the robot is still on the path it
        // interrupted has played none, and goes on at the clock.)
        if self.motion_until > self.clock
            && self.motion_until > planned
            && result.is_ok()
            && let Some(top) = stack.last_mut()
            && top.blocked.is_none()
        {
            top.blocked = Some(Box::new(Blocked {
                kind: WaitKind::Motion,
                since: self.clock,
                deadline: self.motion_until,
                span: self.at.span,
                due: false,
                opts: WaitOpts::default(),
            }));
        }
        result
    }

    /// The top activation's wait is over: finish it. A wait for the robot
    /// leaves nothing to do (its moves were logged when they were
    /// planned); a timed wait or a wait on a signal writes its line, and
    /// the program goes on after the instruction. A wait on a condition
    /// evaluates it (at a poll instant or at its deadline) and goes on
    /// waiting while it is false and time is left. A wait that ran out of
    /// time does what its options say ([`TimeoutAction`]).
    ///
    /// Anything that fails here (the condition, writing an option's
    /// variable, the time-out error itself) is the error of the wait
    /// instruction: it is carried to the activation's next step, which
    /// looks for the error handler with the program counter on the wait
    /// (a RETRY then begins the wait again).
    fn finish_wait(
        &mut self,
        module: &ModuleIr,
        stack: &mut [Activation],
    ) -> Result<Progress, Flow> {
        let Some(act) = stack.last_mut() else {
            return Ok(Progress::Ran);
        };
        let Some(blocked) = act.blocked.take() else {
            return Ok(Progress::Ran);
        };
        let mut blocked = *blocked;
        // The wait's records belong to the instruction that waits.
        self.at = RecordAt {
            routine: u32::try_from(act.frame.routine).ok(),
            span: blocked.span,
            t: None,
        };
        // As in `wait_over`: a clock or deadline that is not a number ends
        // the wait, so a wait looked at again cannot hold the run.
        let time_up =
            self.clock >= blocked.deadline || self.clock.is_nan() || blocked.deadline.is_nan();
        let complete = match &blocked.kind {
            WaitKind::Motion => return Ok(Progress::Ran),
            WaitKind::Time { seconds } => {
                self.end_wait_time(*seconds);
                true
            }
            WaitKind::Signal {
                sig,
                want,
                name,
                answer_after,
            } => {
                // The value first: a change at the very deadline is in
                // time. A wait looked at before its deadline with the
                // value still wrong (a TRAP that returned into it: the
                // condition first, then the deadline, A-M4-U3) goes on
                // waiting.
                if (self.io.value(*sig) - want).abs() < 1e-9 {
                    self.end_wait_signal(
                        *sig,
                        *want,
                        name,
                        *answer_after,
                        blocked.since,
                        blocked.span,
                    );
                    self.wait_met(act, &blocked.opts)
                } else if time_up {
                    let what = rapid_sys::wait_signal_label(name, *want);
                    self.wait_timed_out(act, &blocked, &what)
                } else {
                    blocked.due = false;
                    let span = blocked.span;
                    act.blocked = Some(Box::new(blocked));
                    self.observe_wait(span)?;
                    return Ok(Progress::Ran);
                }
            }
            WaitKind::Until { .. } => {
                let Some(cond) = body_of_activation(module, act)
                    .and_then(|body| body.instrs.get(act.pc))
                    .and_then(rapid_sys::waituntil_condition)
                else {
                    return Err(fatal(
                        "internal: the wait on a condition lost its instruction",
                        blocked.span,
                    ));
                };
                match self.wait_condition(cond, &mut act.frame, act.depth) {
                    // Instr p. 1085: errors in the condition "must be
                    // handled in an error handler. It can not be handled
                    // with use of the ErrorNumber optional argument."
                    Err(flow) => {
                        act.carried = Some(flow);
                        false
                    }
                    Ok(true) => {
                        self.end_wait_until(blocked.since, blocked.span);
                        self.wait_met(act, &blocked.opts)
                    }
                    Ok(false) if time_up => {
                        self.wait_timed_out(act, &blocked, rapid_sys::WAIT_UNTIL)
                    }
                    Ok(false) => {
                        // Not yet: wait for the next poll instant.
                        if let WaitKind::Until { t0, period, polls } = &mut blocked.kind {
                            *polls = polls_passed(*t0, *period, *polls, self.clock);
                        }
                        blocked.due = false;
                        let span = blocked.span;
                        act.blocked = Some(Box::new(blocked));
                        self.observe_wait(span)?;
                        return Ok(Progress::Ran);
                    }
                }
            }
        };
        if complete {
            // The wait instruction is complete: when it is the instruction
            // a RETRY ran again, the retry counter starts again (p. 620).
            if !act.in_handler && act.retried_pc == Some(act.pc) {
                self.retries = 0;
                act.retried_pc = None;
            }
            act.pc += 1;
        }
        Ok(Progress::Ran)
    }

    /// A wait on a signal or a condition ended with its condition met: its
    /// flag, if it has one, becomes FALSE. Returns whether the instruction
    /// is complete (writing the flag can fail).
    fn wait_met(&mut self, act: &mut Activation, opts: &WaitOpts) -> bool {
        match &opts.time_flag {
            // ASSUMPTION: A-M4-U9 - the flag is set FALSE when the
            // condition is met in time (the manual states only TRUE on a
            // time-out, Instr p. 1037); it is not written when an error
            // number variable is given, which `wait_options` drops it for
            // (docs/decisions.md, package M4-a2b).
            Some(flag) => self.write_wait_result(act, flag, Value::Bool(false)),
            None => true,
        }
    }

    /// A wait on a signal or a condition ran out of time (Instr pp. 1036-
    /// 1047 for WaitDI / WaitDO, pp. 1082-1089 for WaitUntil): the hold
    /// sample and the mark, its time-out signal set to 1 (a group to its
    /// value), then the error number into the program's variable, or its
    /// flag TRUE, or the time-out error for the error handler. `what`
    /// names the wait in the log. Returns whether the instruction is
    /// complete (the program goes on after it).
    fn wait_timed_out(&mut self, act: &mut Activation, blocked: &Blocked, what: &str) -> bool {
        self.hold_sample();
        self.marks.push(ExecMark {
            t_start: blocked.since,
            t_end: self.clock,
            span: blocked.span,
            speed_override: None,
        });
        // The automatic answer of a wait that ended never comes.
        if let WaitKind::Signal { sig, .. } = &blocked.kind
            && let Some(s) = self.io.sig_mut(*sig)
        {
            s.pending_answer = 0;
        }
        let opts = &blocked.opts;
        let action = if opts.error_number.is_some() {
            TimeoutAction::Code
        } else if opts.time_flag.is_some() {
            TimeoutAction::Flag
        } else {
            TimeoutAction::Raise
        };
        let waited = opts.max_time.unwrap_or(self.clock - blocked.since);
        self.record(
            LogKind::Wait,
            rapid_sys::wait_timeout_line(what, waited, self.clock, action),
        );
        if let Some((id, name)) = &opts.timeout_signal {
            self.program_write(*id, name, 1.0);
        }
        if let Some((id, name, value)) = &opts.timeout_group {
            self.program_write(*id, name, *value);
        }
        let Some(errno) = rapid_sys::fault_errno(Fault::WaitTimeout) else {
            act.carried = Some(fatal(
                "internal: the time-out error has no number",
                blocked.span,
            ));
            return false;
        };
        match (action, &opts.error_number, &opts.time_flag) {
            (TimeoutAction::Code, Some(place), _) => {
                self.write_wait_result(act, place, Value::Num(errno))
            }
            (TimeoutAction::Flag, _, Some(flag)) => {
                self.write_wait_result(act, flag, Value::Bool(true))
            }
            _ => {
                act.carried = Some(raise(Fault::WaitTimeout, blocked.span));
                false
            }
        }
    }

    /// Write an option's variable of a wait in the activation's frame. A
    /// failure is the error of the wait instruction. Returns whether the
    /// write succeeded.
    fn write_wait_result(&mut self, act: &mut Activation, place: &Place, value: Value) -> bool {
        match self.write_place(place, &mut act.frame, value, act.depth) {
            Ok(()) => true,
            Err(flow) => {
                act.carried = Some(flow);
                false
            }
        }
    }

    /// Run at most one instruction of the top activation (none waits).
    #[allow(clippy::too_many_lines)]
    #[inline]
    fn step_instruction(
        &mut self,
        module: &ModuleIr,
        stack: &mut Vec<Activation>,
    ) -> Result<Progress, Flow> {
        let Some(act) = stack.last_mut() else {
            return Ok(Progress::Finished {
                value: None,
                params: Vec::new(),
            });
        };
        let Some(routine) = module.routines.get(act.frame.routine) else {
            return Err(fatal("call to a routine that does not exist", module.span));
        };
        let body = body_of(routine, act.in_handler, act.in_undo);
        // What this step writes into the log belongs to this instruction
        // (to the routine, past the end of its body).
        self.at = RecordAt {
            routine: u32::try_from(act.frame.routine).ok(),
            span: body.instrs.get(act.pc).map_or(routine.span, |i| i.span),
            t: None,
        };

        let result: Result<Step, Flow> = 'run: {
            if let Some(flow) = act.carried.take() {
                break 'run Err(flow);
            }
            let Some(instr) = body.instrs.get(act.pc) else {
                if act.in_handler {
                    // Kernel §7.1 (3HAC050946-001 rev L p. 98): reaching
                    // the end of an error handler calls the system error
                    // handler, which "just reports the error and stops
                    // the execution".
                    return Err(fatal(
                        rapid_sys::handler_reached_its_end(act.errno),
                        routine.span,
                    ));
                }
                // The end of a trap routine with moves still queued plays
                // them first, as a step of the trap routine (see
                // `returns_from_trap`); the routine returns when the robot
                // has finished them.
                if matches!(act.on_return, OnReturn::Trap { .. }) && self.queued_moves() > 0 {
                    if let Err(flow) = self.flush_motion() {
                        break 'run Err(flow);
                    }
                    return Ok(Progress::Flushed);
                }
                // End of the routine's own body: a procedure returns.
                return self.return_from(stack, None);
            };
            if act.flushed {
                act.flushed = false;
            } else {
                self.budget(instr.span)?;
                // Flush before effect, as a step of its own: the queued
                // moves are planned and the clock moves to their end; the
                // instruction itself runs at the next step, which the
                // observer allows when the robot has arrived. A RETURN
                // that ends a trap routine flushes too: the moves are the
                // trap routine's, and nothing below it may wait for them.
                if self.queued_moves() > 0
                    && (flushes_first(&instr.kind) || returns_from_trap(act, &instr.kind))
                {
                    if let Err(flow) = self.flush_motion() {
                        break 'run Err(flow);
                    }
                    act.flushed = true;
                    return Ok(Progress::Flushed);
                }
            }
            // Every instruction that runs is a statement of the execution
            // log, at the clock it starts at, except the jumps the
            // compiler made of the control statements.
            if !matches!(instr.kind, InstrKind::Jump { .. }) {
                self.record_exec();
            }
            // A trap routine that interrupted the robot on its path may not
            // move it: the path would have to be stored and restored. An
            // UNDO handler may not move it either: the program pointer is
            // being moved, and the robot stands.
            if matches!(instr.kind, InstrKind::Motion(_))
                && (self.undoing || (self.interrupts.in_trap > 0 && self.clock < self.motion_until))
            {
                let why = if self.undoing {
                    rapid_sys::MOVE_IN_UNDO
                } else {
                    rapid_sys::MOVE_IN_TRAP_WHILE_MOVING
                };
                break 'run Err(fatal(why, instr.span));
            }
            let result = self.exec_instr(module, instr, &mut act.frame, act.depth);
            // The retried instruction completed: execution moves past
            // it, and the counter starts again (3HAC050917-001 rev AC
            // p. 620: reset "before trying the next instruction"). A call
            // into the module completes when the routine returns
            // (`return_from`), a wait when it is over (`finish_wait`).
            if act.retried_pc == Some(act.pc)
                && !act.in_handler
                && matches!(&result, Ok(step) if !matches!(step, Step::Call { .. } | Step::Block(_)))
            {
                self.retries = 0;
                act.retried_pc = None;
            }
            result
        };

        // The span of the instruction at `pc` of the body the activation
        // is in (the routine's, past the body's end).
        let span_at = |pc: usize| body.instrs.get(pc).map_or(routine.span, |i| i.span);
        match result {
            Ok(Step::Next) => {
                act.pc += 1;
                Ok(Progress::Ran)
            }
            Ok(Step::Jump(to)) => {
                act.pc = to;
                Ok(Progress::Ran)
            }
            Ok(Step::Block(blocked)) => {
                // The program counter stays on the wait.
                act.blocked = Some(blocked);
                Ok(Progress::Ran)
            }
            Ok(Step::Call {
                routine: callee,
                params,
                writebacks,
            }) => {
                let on_return = OnReturn::Procedure {
                    writebacks,
                    call_span: span_at(act.pc),
                };
                match self.enter_routine(module, callee, params, act.depth + 1, on_return) {
                    Ok(entered) => stack.push(entered),
                    // The call fails before the routine ran (its own data
                    // could not be given its values, or the calls nest too
                    // deep).
                    Err(flow) => act.carried = Some(flow),
                }
                Ok(Progress::Ran)
            }
            Ok(Step::Return(value)) => {
                if act.in_handler {
                    // Leaving the handler for the caller: the caller's
                    // next instruction is tried, so the counter resets.
                    self.retries = 0;
                }
                self.return_from(stack, value)
            }
            Ok(Step::Retry) => {
                let here = span_at(act.pc);
                if !act.in_handler {
                    return Err(fatal(rapid_sys::RETRY_OUTSIDE_HANDLER, here));
                }
                // ASSUMPTION: A-M4-U16 - a RETRY after a RAISE in this
                // routine runs the RAISE again (the manual says only that
                // it "cannot" restart it), so it ends at the retry limit
                // (docs/decisions.md).
                let failed_span = routine
                    .body
                    .instrs
                    .get(act.failed_pc)
                    .map_or(here, |i| i.span);
                if self.retries >= self.opts.max_retries {
                    // RETRY p. 624: "If the maximum number of retries
                    // (4 retries) is exceeded then the program execution
                    // stops with an error message"; the errnum table
                    // (p. 1667): ERR_EXCRTYMAX "RAISE or TRYNEXT can be
                    // used to handle this error". The failed instruction
                    // raises ERR_EXCRTYMAX once; a RETRY while handling
                    // it stops the run (A-M4-U4).
                    if act.errno.is_some() && act.errno == rapid_sys::fault_errno(Fault::RetryLimit)
                    {
                        return Err(fatal(
                            rapid_sys::retry_limit_exceeded(self.opts.max_retries),
                            here,
                        ));
                    }
                    act.carried = Some(raise(Fault::RetryLimit, failed_span));
                } else {
                    self.retries += 1;
                    act.retried_pc = Some(act.failed_pc);
                }
                act.in_handler = false;
                act.pc = act.failed_pc;
                Ok(Progress::Ran)
            }
            Ok(Step::TryNext) => {
                let here = span_at(act.pc);
                if !act.in_handler {
                    return Err(fatal(rapid_sys::TRYNEXT_OUTSIDE_HANDLER, here));
                }
                // Lowering turns IF, ELSEIF, WHILE, FOR and TEST into a
                // conditional jump followed by the body (and FOR/TEST into
                // compiler slots set up first), so the instruction after a
                // failed condition is the first of a branch whose
                // condition was never true. Where a controller goes then
                // is not modelled: the run stops honestly instead of
                // taking that branch.
                if is_compound_head(&routine.body.instrs, act.failed_pc, &routine.slots) {
                    let failed_span = routine
                        .body
                        .instrs
                        .get(act.failed_pc)
                        .map_or(here, |i| i.span);
                    return Err(fatal(rapid_sys::TRYNEXT_IN_CONDITION, failed_span));
                }
                // "The internal system retry counter is reset before
                // trying the next instruction (even if this is done by
                // the system at TRYNEXT)" (p. 620).
                self.retries = 0;
                act.retried_pc = None;
                act.in_handler = false;
                act.pc = act.failed_pc + 1;
                Ok(Progress::Ran)
            }
            Err(Flow::Raised {
                errno: raised,
                span,
            }) => {
                // Instr p. 581: "If the RAISE instruction is present in a
                // trap routine, the error is dealt with by the system's
                // error handler" (its own error handler is not asked).
                if let OnReturn::Trap { run, .. } = act.on_return
                    && !act.in_handler
                    && matches!(
                        body.instrs.get(act.pc).map(|i| &i.kind),
                        Some(InstrKind::RaiseError { .. })
                    )
                {
                    let trap = self.trap_ended(run);
                    return Err(fatal(rapid_sys::raise_in_trap(raised, &trap), span));
                }
                if act.in_handler {
                    let Some(n) = raised else {
                        // A raise without a number passes the handled
                        // error on to the caller (kernel §7.1).
                        let handled = act.errno;
                        return self.pass_up(
                            stack,
                            Flow::Raised {
                                errno: handled,
                                span,
                            },
                        );
                    };
                    // Kernel p. 98: "It is not possible to recover from
                    // or respond to errors that occur within an error
                    // handler ... Such errors are always propagated to
                    // the system error handler." Kernel p. 74: "A raise
                    // statement including an error number must not
                    // appear in the error handler of a routine."
                    let coded_raise = matches!(
                        body.instrs.get(act.pc).map(|i| &i.kind),
                        Some(InstrKind::RaiseError { code: Some(_) })
                    );
                    let message = if coded_raise && self.raisable(n) {
                        rapid_sys::coded_raise_in_handler(n, &routine.name.display)
                    } else if coded_raise {
                        // The raise itself failed (its number is out of
                        // range, or computing it faulted): `n` is that
                        // error, not the number the program wrote.
                        rapid_sys::failed_coded_raise_in_handler(n, &routine.name.display)
                    } else {
                        format!(
                            "error {} inside the error handler of {} reached the system \
                             error handler (an error in an error handler cannot be \
                             recovered)",
                            rapid_sys::error_label_long(n),
                            routine.name.display
                        )
                    };
                    return Err(fatal(message, span));
                }
                // ASSUMPTION: S12 (plan brief m4-services) - an error in an
                // UNDO handler is not offered to the error handler of its
                // routine (that routine has been aborted): it ends the
                // UNDO handler. The manual does not say
                // (docs/decisions.md, package M4-c4).
                let Some(handler) = routine.error_handler.as_ref().filter(|_| !act.in_undo) else {
                    return self.pass_up(
                        stack,
                        Flow::Raised {
                            errno: raised,
                            span,
                        },
                    );
                };
                let mut matches = handler.filter.is_empty();
                for f in &handler.filter {
                    // An error in a filter expression leaves the routine
                    // like an error without a handler here does.
                    let fv = match self.eval(f, &mut act.frame, act.depth) {
                        Ok(v) => v.as_num().map_err(|e| fatal(e, f.span()))?,
                        Err(flow) => return self.pass_up(stack, flow),
                    };
                    if raised == Some(fv) {
                        matches = true;
                    }
                }
                if !matches {
                    return self.pass_up(
                        stack,
                        Flow::Raised {
                            errno: raised,
                            span,
                        },
                    );
                }
                act.errno = raised;
                // ERRNO holds the most recent error number (kernel §7.1).
                self.errno = raised;
                self.record(
                    LogKind::Error,
                    format!(
                        "error {} handled in {} (t={:.3} s)",
                        raised.map_or_else(|| "(no number)".to_owned(), rapid_sys::error_label),
                        routine.name.display,
                        // An instruction that played a path before it
                        // failed is done at the path's end.
                        self.instruction_time()
                    ),
                );
                act.failed_pc = act.pc;
                act.in_handler = true;
                act.pc = 0;
                Ok(Progress::Ran)
            }
            Err(other) => Err(other),
        }
    }
}

/// Where a [`Machine`] is in its run.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MachineState {
    /// Nothing has run yet. The first advance starts the program at its
    /// entry routine with freshly loaded module data.
    Ready,
    /// The program runs, or it has ended and the robot still finishes the
    /// moves planned for it.
    Running,
    /// The run is stopped and can go on: virtual time stands still, the
    /// robot stands where it was, and [`Machine::start`] continues from
    /// the very same state.
    Stopped(StopReason),
    /// The run is over and the robot stands still. `error` is the failure
    /// that ended it, `None` after a clean end.
    Ended {
        /// The failure that ended the run, if any.
        error: Option<RunError>,
    },
}

/// Why a stopped machine stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StopReason {
    /// A stop was asked for ([`Machine::stop`]).
    User,
    /// The step that was asked for is done.
    StepDone,
    /// A stop after the current instruction was asked for
    /// ([`StopMode::Instruction`]), and the instruction is done.
    Instruction,
    /// The program pointer was moved, and nothing has run since.
    PpMoved,
    /// An instruction of the program asked for a temporary stop
    /// ([`Machine::set_program_stops`]); the program pointer is on the
    /// statement after it.
    Program,
    /// A stop at the end of the cycle was asked for
    /// ([`StopMode::Cycle`]), and the entry routine has ended; the program
    /// pointer is on its first statement and a start runs it again.
    Cycle,
}

/// How far one step goes ([`Machine::start`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StepMode {
    /// To the next statement, also inside a routine the statement calls.
    Into,
    /// To the next statement of this routine: a called routine runs as
    /// part of the step.
    Over,
    /// To the statement after the call of this routine.
    Out,
    /// To the next move instruction: the run stops before it, and, when
    /// the program pointer is on one, after the robot has made that move.
    Motion,
}

/// How a run is stopped ([`Machine::stop`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StopMode {
    /// At once.
    Stop,
    /// At once too: a controller's quick stop. The virtual robot stands at
    /// once either way, so the two do the same here.
    Quick,
    /// When the instruction that runs now is done: the robot finishes the
    /// path it is on, a wait ends.
    Instruction,
    /// When the entry routine has ended: a program that runs in cycles
    /// ([`Machine::set_run_forever`]) does not start its next one and
    /// stops there ([`StopReason::Cycle`]). A program that runs once ends
    /// as it would have.
    Cycle,
}

/// What kind of refusal a [`ServiceError`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ServiceErrorKind {
    /// The machine is not in a state for the service (start while it
    /// runs, a program pointer move while it runs).
    InvalidState,
    /// No such routine or statement.
    NotFound,
    /// The request cannot be met (a speed override of 0 %, a step out of
    /// the main routine, a program pointer in a function).
    Refused,
    /// The program failed while the service was carried out; the run has
    /// ended with this error.
    Program,
}

/// A service of the [`Machine`] that was not carried out, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceError {
    /// What kind of refusal.
    pub kind: ServiceErrorKind,
    /// What is wrong and what to do, as a sentence.
    pub message: String,
}

impl ServiceError {
    fn new(kind: ServiceErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ServiceError {}

/// Where a pointer stands in the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerAt {
    /// The routine, as an index into [`ModuleIr::routines`].
    pub routine: usize,
    /// The source range of the instruction; of the whole routine when
    /// `at_end`.
    pub span: Span,
    /// The routine has run its last instruction and returns when the
    /// robot has finished: the pointer is on the routine's last line.
    pub at_end: bool,
}

/// What a machine shows at the observer's time ([`Machine::snapshot`]).
#[derive(Clone, Debug, PartialEq)]
pub struct MachineSnapshot {
    /// Where the run is.
    pub state: MachineState,
    /// The observer's time (µs).
    pub now_us: u64,
    /// The program pointer ([`Machine::program_pointer`]).
    pub program_pointer: Option<PointerAt>,
    /// The motion pointer ([`Machine::motion_pointer`]).
    pub motion_pointer: Option<ExecMark>,
    /// The robot's joints (rad).
    pub joints: [f64; 6],
    /// The speed override in force (percent).
    pub speed_override_pct: u8,
    /// How many routine activations are on the stack.
    pub call_depth: usize,
}

/// Something a run did or that happened to it, given out when the
/// observer has got to its time ([`Machine::take_events`]).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MachineEvent {
    /// A signal changed: an entry of the I/O trace.
    Signal(IoEvent),
    /// A record of the execution log that is not an executed statement:
    /// a line of the report log, with its kind, time and place (the
    /// program's start and end, a move, a wait, `TPWrite`, a note, an
    /// error, a user's action).
    Record(LogRecord),
    /// The state, a pointer or the speed override is not what the last
    /// such event said: what the machine shows now.
    State(MachineSnapshot),
}

/// Which entries of a list that grows have been given out as events. The
/// list is not in the order of its times (something is written ahead of
/// the observer, something else at an earlier time after it), and a move
/// of the program pointer takes entries out of its middle.
#[derive(Debug, Default)]
struct Given {
    /// How many entries from the front have been looked at.
    seen: usize,
    /// The entries among them that were later than the observer's time
    /// when they were looked at, by index, ascending.
    held: Vec<usize>,
}

impl Given {
    /// The indices of the entries of a list of `len` that are due now and
    /// were not given out before, in the order of the list. `due` says of
    /// an entry whether it is at or before the observer's time; `None`
    /// for an entry that is never given out.
    fn take(&mut self, len: usize, due: impl Fn(usize) -> Option<bool>) -> Vec<usize> {
        let held = std::mem::take(&mut self.held);
        let mut out = Vec::new();
        for i in held.into_iter().chain(self.seen..len) {
            match due(i) {
                Some(true) => out.push(i),
                Some(false) => self.held.push(i),
                None => {}
            }
        }
        self.seen = self.seen.max(len);
        out
    }

    /// The list is about to lose every entry `stays` is false for: the
    /// indices kept here follow the entries that stay. (An entry that
    /// goes was later than the observer's time and so never given out.)
    fn filter(&mut self, stays: impl Fn(usize) -> bool) {
        let mut held = self.held.iter().copied().peekable();
        let mut kept = Vec::new();
        let mut at = 0;
        for i in 0..self.seen {
            let stays = stays(i);
            if held.next_if_eq(&i).is_some() && stays {
                kept.push(at);
            }
            if stays {
                at += 1;
            }
        }
        self.seen = at;
        self.held = kept;
    }
}

/// A step in progress: where it began, and so where it ends.
#[derive(Clone, Copy, Debug)]
struct StepGoal {
    mode: StepMode,
    /// How many activations were on the stack (1 also when nothing had
    /// started: the entry routine comes first).
    depth: usize,
    /// The line and the program counter of the statement the program
    /// pointer was on; `None` when it was on none (nothing had started,
    /// or the routine was past its last statement).
    from: Option<((usize, u64), usize)>,
    /// How many instructions had been executed.
    executed: u64,
    /// The program pointer was on a move instruction: a step to the next
    /// move ends when the robot has made this one.
    after_move: bool,
}

/// A program being run: the resumable form of [`exec::execute`].
///
/// The machine owns what it runs (it shares the program and the robot
/// model), so it is `Send + 'static` and can live on a thread of its own.
/// It never reads a wall clock: time passes only through
/// [`advance_to_us`](Self::advance_to_us), and the results do not depend
/// on how the time is cut into steps.
///
/// [`exec::execute`]: crate::exec::execute
pub struct Machine {
    /// The program, held apart from the engine's own handle so that its
    /// instructions can be read while the engine changes.
    module: Arc<ModuleIr>,
    core: Engine,
    /// The routine activations, the running one last.
    stack: Vec<Activation>,
    state: MachineState,
    /// How the program ended, while the robot still finishes the moves
    /// planned before the end: `Some(None)` after a clean end, the failure
    /// otherwise. `None` while the program runs.
    ending: Option<Option<RunError>>,
    /// The observer's time (µs).
    now_us: u64,
    /// The program is loaded: the simulated I/O and the module's data have
    /// their start values. Not set by a load that failed.
    loaded: bool,
    /// The first line of the log of the run in progress (the program's
    /// start) is written.
    started: bool,
    /// How many instructions had been executed when the stack was set up
    /// (at the start, by a move of the program pointer). While the count
    /// is the same, the routine on the stack has not run a statement.
    fresh_at: u64,
    /// The interpreter's clock (s) when the run in progress began: 0 for
    /// the first, the time of the start after a clean end or of the move
    /// of the program pointer for a later one. The last line of the log
    /// gives the run's own time.
    run_t0: f64,
    /// The step in progress.
    goal: Option<StepGoal>,
    /// A stop was asked for when the instruction that runs is done.
    stop_at_instruction: bool,
    /// A step is in progress or a stop is waiting for its instruction to
    /// be done: looked at before every step. A run nobody acts on never
    /// sets it.
    watching: bool,
    /// Every change of the speed override: the observer's time (µs) and
    /// the new value in percent.
    overrides: Vec<(u64, u8)>,
    /// Turns source ranges into lines, for steps and the cursor.
    map: Option<SourceMap>,
    /// Which entries of the I/O trace [`take_events`](Self::take_events)
    /// has given out. Nothing is kept for a machine whose events nobody
    /// takes.
    given_io: Given,
    /// The same for the records of the execution log.
    given_log: Given,
    /// What the last [`MachineEvent::State`] said of the state, the two
    /// pointers and the speed override.
    shown: Option<Shown>,
    /// The program runs in cycles: when its entry routine ends cleanly it
    /// starts again ([`Machine::set_run_forever`]).
    forever: bool,
    /// A stop at the end of the cycle was asked for ([`StopMode::Cycle`]).
    stop_at_cycle_end: bool,
    /// The number of the cycle in progress, from 1.
    cycle: u32,
    /// The program ended through its own end instruction (not by reaching
    /// the end of its entry routine): it does not start another cycle.
    ended_itself: bool,
}

/// What [`Machine::watch`] read: one data object of the program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watched {
    /// The declared type as the program's language writes it; empty when
    /// the object has no named type.
    pub type_name: String,
    /// The value as a literal of the program's language; `None` for an
    /// object that has no value (yet).
    pub value: Option<String>,
    /// The routine whose data it is (an index into
    /// [`ModuleIr::routines`]); `None` for module data.
    pub routine: Option<usize>,
    /// Where it is declared.
    pub declared: Span,
}

/// One signal as a machine has it now ([`Machine::signals`]).
#[derive(Clone, Debug, PartialEq)]
pub struct SignalNow {
    /// The name as the signal list (or the program) writes it.
    pub name: String,
    /// Its kind; `None` for a name outside the signal list.
    pub kind: Option<SignalKind>,
    /// Its value.
    pub value: f64,
}

/// What a [`MachineEvent::State`] is compared by.
type Shown = (MachineState, Option<PointerAt>, Option<ExecMark>, u8);

impl Machine {
    /// A machine for `module` on `robot`, ready to start at the entry
    /// routine `opts` names. Nothing runs before the first advance.
    #[must_use]
    pub fn new(module: Arc<ModuleIr>, robot: Arc<RobotModel>, opts: ExecOptions) -> Self {
        Self {
            core: Engine::shared(Arc::clone(&module), robot, opts),
            module,
            stack: Vec::new(),
            state: MachineState::Ready,
            ending: None,
            now_us: 0,
            loaded: false,
            started: false,
            fresh_at: 0,
            run_t0: 0.0,
            goal: None,
            stop_at_instruction: false,
            watching: false,
            overrides: Vec::new(),
            map: None,
            given_io: Given::default(),
            given_log: Given::default(),
            shown: None,
            forever: false,
            stop_at_cycle_end: false,
            cycle: 1,
            ended_itself: false,
        }
    }

    /// Give the machine the lines of the program's text. A step then goes
    /// from one source line to the next, and the cursor of
    /// [`pp_to_cursor`](Self::pp_to_cursor) names a line. Without it every
    /// instruction counts as a line of its own.
    pub fn set_source_map(&mut self, map: SourceMap) {
        self.map = Some(map);
    }

    /// Where the run is.
    #[must_use]
    pub fn state(&self) -> &MachineState {
        &self.state
    }

    /// The observer's time in microseconds: how far
    /// [`advance_to_us`](Self::advance_to_us) has brought the run. After
    /// the run has ended it stays at the end: the first whole microsecond
    /// at or after the run's last instant, so that everything the run did
    /// lies at or before it. A run that ends later than this clock can
    /// count (`u64::MAX` microseconds, about 584 000 years) ends at
    /// `u64::MAX`.
    #[must_use]
    pub fn now_us(&self) -> u64 {
        self.now_us
    }

    /// The interpreter's time in seconds: the end of everything planned
    /// so far (the moves planned, and a timed wait that has begun). It is
    /// ahead of the observer's time while the robot is still on moves that
    /// are already planned.
    #[must_use]
    pub fn clock_s(&self) -> f64 {
        if matches!(self.state, MachineState::Ended { .. }) {
            return self.core.clock;
        }
        let mut end = self.core.planned_end();
        if let Some(b) = self.stack.last().and_then(|a| a.blocked.as_ref())
            && matches!(b.kind, WaitKind::Time { .. } | WaitKind::Motion)
        {
            end = end.max(b.deadline);
        }
        end
    }

    /// How many routine activations are on the stack (the entry routine
    /// is the first). A function called inside an expression never shows
    /// here: it has returned before its instruction's step ends.
    #[must_use]
    pub fn call_depth(&self) -> usize {
        self.stack.len()
    }

    /// How many instructions have been executed so far
    /// ([`RunReport::instructions`]).
    #[must_use]
    pub fn instructions(&self) -> u64 {
        self.core.instructions
    }

    /// Let the run go on until the observer's time is `t_us` microseconds:
    /// every instruction runs whose turn comes at or before that time.
    /// Time never goes back: a `t_us` before [`now_us`](Self::now_us)
    /// counts as now.
    ///
    /// The interpreter stops ahead of an instruction that has to wait for
    /// the robot (the interpreter's clock is past `t_us`), and the run
    /// ends only when the robot has finished its last planned move.
    ///
    /// `u64::MAX` is no time to wait for: it stands for "to the end"
    /// ([`advance_to_end`](Self::advance_to_end)), also of a run whose
    /// virtual time is past what this clock can count.
    ///
    /// A stopped machine ([`MachineState::Stopped`]) does not advance:
    /// virtual time stands still until [`start`](Self::start). A step or
    /// a stop after the current instruction ends the advance where it
    /// stops the run, and the observer's time is then the time of that
    /// stop, not `t_us`.
    pub fn advance_to_us(&mut self, t_us: u64) {
        if matches!(self.state, MachineState::Stopped(_)) {
            return;
        }
        let t_us = t_us.max(self.now_us);
        let t = horizon_s(t_us);
        if matches!(self.state, MachineState::Ready) {
            self.state = MachineState::Running;
        }
        if matches!(self.state, MachineState::Running)
            && !self.started
            && self.stack.is_empty()
            && self.ending.is_none()
        {
            self.begin();
        }
        // What the run does later than this is kept, so that a move of the
        // program pointer can take it back.
        self.core.io.observed_to = Some(t);
        while matches!(self.state, MachineState::Running) && may_run(self.core.clock, t) {
            // A step that is done, or a stop that waited for its
            // instruction, ends the advance between two steps.
            if self.watching && self.service_stop() {
                break;
            }
            // Time moves only here: to the next instant of a wait (or of
            // the robot finishing after the program's end), when the
            // observer has got there. The instant never depends on `t`,
            // so every cut of the time gives the same run.
            if self.ending.is_none()
                && !self.core.event_due()
                && !self.core.interrupts.waiting()
                && !self.stack.last().is_some_and(|a| a.blocked.is_some())
            {
                // Nothing due, no interrupt waiting and nothing waits: the
                // next instruction.
                match self.core.step_ready(&self.module, &mut self.stack) {
                    Ok(Progress::Finished { .. }) => self.program_ended(None),
                    Ok(Progress::Ran | Progress::Flushed) => {}
                    Err(flow) => self.end_with(flow),
                }
                continue;
            }
            let next = if self.ending.is_some() {
                self.core.poll_robot()
            } else {
                self.core.poll(&mut self.stack)
            };
            match next {
                Ok(Poll::Run) => self.step(),
                Ok(Poll::Instant(instant)) => {
                    if instant > t {
                        break;
                    }
                    let stack: &mut [Activation] = if self.ending.is_none() {
                        &mut self.stack
                    } else {
                        &mut []
                    };
                    if let Err(flow) = self.core.take_instant(instant, stack) {
                        self.end_with(flow);
                    }
                }
                Err(flow) => self.end_with(flow),
            }
        }
        self.now_us = match self.state {
            // The end of the run (or the stop of a step), as the first
            // microsecond at which all of it has happened: never past
            // where the observer was sent, and never before where it was.
            MachineState::Ended { .. } | MachineState::Stopped(_) => {
                first_micro_at_or_after(self.core.clock).clamp(self.now_us, t_us)
            }
            _ => t_us,
        };
        // The observer is here now: nothing at or before this time can be
        // taken back any more.
        let seen = seconds_at(self.now_us);
        self.core.io.observed_to = Some(seen);
        self.core.io.forget_up_to(seen);
    }

    /// The first advance of a machine that has not run: load the program
    /// and start it at its entry routine. A failure ends the run; the
    /// program counts as loaded only when the load went through, so that
    /// nothing can run later on a load that failed.
    fn begin(&mut self) {
        // (A signal set by hand before the first start has loaded the
        // program already.)
        if !self.loaded {
            if let Err(flow) = self.core.load(&self.module) {
                self.end_with(flow);
                return;
            }
            self.loaded = true;
        }
        let entry = match startable(&self.module, &self.core.opts.entry) {
            Ok(entry) => entry,
            Err(refusal) => {
                self.end_with(fatal(refusal.message, refusal.span));
                return;
            }
        };
        self.started = true;
        self.core.record_start(&self.module, entry);
        if let Err(flow) = self.core.enter_first(&self.module, entry, &mut self.stack) {
            self.end_with(flow);
        }
        self.fresh_at = self.core.instructions;
    }

    /// Run to the end, however long the program takes in virtual time:
    /// what a headless run does. The run is over afterwards
    /// ([`MachineState::Ended`]): the limits on instructions and on
    /// virtual time end a program that does not end itself. (A machine
    /// that is being stepped, or that was asked to stop after its
    /// instruction, stops there instead: [`MachineState::Stopped`].)
    pub fn advance_to_end(&mut self) {
        self.advance_to_us(u64::MAX);
    }

    // ---- Services: start, stop and steps -----------------------------------

    /// Let the program run from where it is: from the start for a machine
    /// that has not run yet, from the very same state after a stop
    /// (nothing is planned again, so a stop and a start between them
    /// change nothing in what the run does or logs). With `step`, the run
    /// stops again when that step is done ([`StopReason::StepDone`]).
    /// Time passes only through [`advance_to_us`](Self::advance_to_us).
    ///
    /// After a clean end the program runs again from the first statement
    /// of its entry routine, where the program pointer stands then: the
    /// log goes on with a new "program started" line, at the time the run
    /// before ended (virtual time stood still in between). Module data
    /// and signals keep their values, and what the ended run had ordered
    /// for later (a delayed output, the end of a pulse) still comes at its
    /// time; interrupts and the motion settings start anew. Nothing is
    /// aborted, so no UNDO handler runs. After a stop at the end of a
    /// cycle ([`StopReason::Cycle`]) the start is the program's next
    /// cycle: its interrupts stay connected and are permitted again; the
    /// motion settings start anew as at every cycle.
    ///
    /// # Steps
    ///
    /// A step ends between two statements, when the robot has finished
    /// what the statements of the step sent it on. The first step of a
    /// machine that has not run yet starts the program and stops before
    /// its first statement. Statements on one line are one step; the
    /// statement a step began at counts as reached when a loop comes back
    /// to it. A step from the middle of a move lets the robot finish that
    /// move first. A function called inside an expression, and a trap
    /// routine that starts during the step, run as part of it. While the
    /// run is stepped every move is a stop point.
    ///
    /// # Errors
    /// [`ServiceErrorKind::InvalidState`] when the program runs already or
    /// has ended with an error (the program pointer must be moved first);
    /// [`ServiceErrorKind::Refused`] for a step out of the entry routine;
    /// [`ServiceErrorKind::Program`] when the entry routine's own data
    /// cannot be given its values at a start after a clean end (the run
    /// has then ended with that error).
    // ASSUMPTION: S4 (plan brief m4-services) - a step goes to the next
    // executed instruction on another source line (or in another routine
    // activation); the pendant steps instruction by instruction
    // (3HAC050941-001 rev G p. 86), and the IR has no statement boundary
    // finer than its lines. S17 - a step never stops inside a trap
    // routine. S6 - after a clean end the program pointer is on the first
    // statement of the entry routine and a start runs the program again;
    // after an error the program pointer stays on the failing instruction
    // and a start is refused until it is moved. None of the three is
    // stated in the manuals read (docs/decisions.md, package M4-c4).
    pub fn start(&mut self, step: Option<StepMode>) -> Result<(), ServiceError> {
        // Whether the program begins again at its entry routine, and how:
        // as its next cycle (`Some(true)`) or from the beginning.
        let again = match &self.state {
            // A cycle stop left the program past main: its next cycle.
            MachineState::Stopped(StopReason::Cycle) => Some(true),
            MachineState::Ready | MachineState::Stopped(_) => None,
            MachineState::Running => {
                return Err(ServiceError::new(
                    ServiceErrorKind::InvalidState,
                    "the program is running already",
                ));
            }
            MachineState::Ended { error: Some(e) } => {
                return Err(ServiceError::new(
                    ServiceErrorKind::InvalidState,
                    format!(
                        "the program stopped with an error ({}); move the program pointer (to \
                         main, to a routine or to the cursor) before starting again",
                        e.message
                    ),
                ));
            }
            // After a clean end the program pointer is on the entry
            // routine's first statement (S6): the program runs again.
            MachineState::Ended { error: None } => Some(false),
        };
        if let Some(next_cycle) = again {
            // A step that cannot be taken is refused before anything
            // changes (a step out: the entry routine has no caller).
            if let Some(mode) = step {
                self.step_goal(mode)?;
            }
            self.begin_again(next_cycle)?;
        }
        let goal = match step {
            Some(mode) => Some(self.step_goal(mode)?),
            None => None,
        };
        self.goal = goal;
        // A start forgets a stop that was still waited for.
        self.stop_at_instruction = false;
        self.stop_at_cycle_end = false;
        self.core.stop_requested = false;
        self.watching = goal.is_some() || self.core.program_stops;
        self.core.stop_points = goal.is_some();
        if self.loaded && !self.started && !self.stack.is_empty() {
            // The program pointer was moved before the program ever ran:
            // the program starts where it stands.
            self.started = true;
            if let Some(first) = self.stack.first() {
                self.core.record_start(&self.module, first.frame.routine);
            }
        }
        self.state = MachineState::Running;
        Ok(())
    }

    /// A start after a clean end: the program begins again at its entry
    /// routine, on the data and the signals as they are. The stack is one
    /// new activation of the routine, the retry counter, the interrupts
    /// and the motion settings are those of a start from the beginning,
    /// and the log goes on with the new run's first line. With
    /// `next_cycle` (after a stop at the end of a cycle) the interrupts
    /// stay as the cycle left them ([`Self::run_again`]).
    // ASSUMPTION: S6 (plan brief m4-services) - a start after a clean end
    // runs the program again from the entry routine. Added here: nothing
    // was aborted, so nothing is taken back and no UNDO handler runs;
    // output changes the ended run ordered for later stay ordered (virtual
    // time stood still since the end) and module data keeps its values
    // (S3). Interrupts are erased and permitted, and the motion settings
    // are at their defaults, as the manual says of a start "from the
    // beginning" (3HAC050917-001 rev AC, IDelete p. 255, IDisable p. 256,
    // AccSet p. 28). The rest is not stated in the manuals read
    // (docs/decisions.md, package M4-c4).
    //
    // With `next_cycle` (a start after a stop at the end of a cycle) the
    // program has passed main and goes on with its next cycle: see
    // `run_again`.
    fn begin_again(&mut self, next_cycle: bool) -> Result<(), ServiceError> {
        let module = Arc::clone(&self.module);
        let entry = startable(&module, &self.core.opts.entry).map_err(not_startable)?;
        self.end_services();
        // The start is at the observer's time, the first whole microsecond
        // at or after the end of the run before: what the new run writes
        // is not stamped before a user's action recorded since that end.
        let now = seconds_at(self.now_us);
        if self.core.clock < now {
            self.core.clock = now;
            self.core.io.now = now;
        }
        if let Err(flow) = self.run_again(&module, entry, next_cycle) {
            return Err(self.fail(flow));
        }
        Ok(())
    }

    /// The program begins again at routine `entry`, at the interpreter's
    /// clock, on the data and the signals as they are: what a start after
    /// a clean end and the next cycle of a program that runs in cycles
    /// have in common. The limits on instructions and virtual time count
    /// from here.
    ///
    /// A start after a clean end is a start from the beginning: interrupts
    /// are erased and permitted. With `next_cycle` the program has passed
    /// main instead: its interrupts stay connected and ordered, those that
    /// wait keep waiting, and interrupts are permitted again. The motion
    /// settings are at their defaults either way.
    // "IEnable is automatically set ... when starting program execution
    // from the beginning ... after executing one cycle (passing main)"
    // (3HAC050917-001 rev AC, IEnable p. 256): interrupts are permitted at
    // a cycle as at a start from the beginning.
    //
    // ASSUMPTION: A-M4-c5-4 - the next cycle keeps the interrupts. The
    // manual erases them when "the program is restarted from the
    // beginning" (IDelete p. 255), and the IEnable list names passing main
    // apart from a start from the beginning, so a cycle is read not to be
    // one: a connection made once (a guarded initialization) serves every
    // cycle, a program that connects the same interrupt variable again in
    // its next cycle without IDelete fails there (still connected), and
    // an interrupt that waits at the end of a cycle runs its trap routine
    // where the next cycle begins. Read from these lists, not stated
    // outright, and not checked on a controller (docs/decisions.md,
    // package M4-c5).
    //
    // ASSUMPTION: A-M4-c5-5 - the motion settings (AccSet and the others
    // of `MotionSettings`) are at their defaults at every cycle, as at a
    // start from the beginning. AccSet's list of when its defaults are set
    // (p. 28) names ResetRAPID, a load, a start from the beginning and
    // moves of the program pointer, not passing main; what a cycle does to
    // the settings is not stated in the manuals read, and the package's
    // first behaviour is kept (docs/decisions.md, package M4-c5).
    fn run_again(
        &mut self,
        module: &Arc<ModuleIr>,
        entry: usize,
        next_cycle: bool,
    ) -> Result<(), Flow> {
        self.ending = None;
        self.ended_itself = false;
        self.stack.clear();
        self.core.retries = 0;
        if next_cycle {
            self.core.interrupts.enabled = true;
        } else {
            self.core.interrupts.reset();
        }
        self.started = true;
        self.run_t0 = self.core.clock;
        self.new_run_limits();
        self.core.record_start(module, entry);
        self.core.enter_first(module, entry, &mut self.stack)?;
        self.fresh_at = self.core.instructions;
        Ok(())
    }

    /// A run of the program begins here (a start after an end, a cycle, a
    /// move of the program pointer): the limits on instructions and on
    /// virtual time count from now.
    // The limits guard one run of a program against never ending. A
    // machine that lives long (a controller that runs its program again
    // and again, or in cycles) would otherwise end a sound program when
    // its runs add up to the limit (docs/decisions.md, package M4-c5).
    fn new_run_limits(&mut self) {
        self.core.budget_from = self.core.instructions;
        self.core.time_from = self.core.clock;
    }

    /// Whether the program runs in cycles.
    #[must_use]
    pub fn run_forever(&self) -> bool {
        self.forever
    }

    /// Run the program in cycles (`true`) or once: in cycles, the clean
    /// end of the entry routine starts it again at the same virtual time,
    /// on the data and signals as they are, until a stop at the end of the
    /// cycle ([`StopMode::Cycle`]) or any other stop. The program passes
    /// main, it is not started from the beginning: its interrupts stay
    /// connected (and are permitted again; A-M4-c5-4); the motion settings
    /// are at their defaults (A-M4-c5-5). Each cycle writes
    /// its "program ended" line (with the cycle's own time), a `Control`
    /// record `cycle <n> started` and the "program started" line of the
    /// next. A program that ends itself (its own end instruction), or
    /// with an error, does not start another cycle; neither does one whose
    /// cycle took no virtual time, which ends with an error (it would
    /// start again for ever at one instant).
    pub fn set_run_forever(&mut self, on: bool) {
        self.forever = on;
    }

    /// The number of the cycle in progress, from 1 (it stays 1 for a
    /// program that runs once).
    #[must_use]
    pub fn cycle(&self) -> u32 {
        self.cycle
    }

    /// Whether a stop at the end of the cycle in progress was asked for
    /// ([`StopMode::Cycle`]) and has not taken effect yet.
    #[must_use]
    pub fn stops_at_cycle_end(&self) -> bool {
        self.stop_at_cycle_end
    }

    /// Whether the program's own temporary stop instruction stops the
    /// run.
    #[must_use]
    pub fn program_stops(&self) -> bool {
        self.core.program_stops
    }

    /// Let the program's own temporary stop instruction stop the run
    /// ([`StopReason::Program`]): for a machine somebody is there to start
    /// again. Without it (the default) the instruction only writes its
    /// note and the run goes on, so that a run nobody acts on ends.
    pub fn set_program_stops(&mut self, on: bool) {
        self.core.program_stops = on;
        self.watching = self.goal.is_some() || self.stop_at_instruction || on;
    }

    /// Stop the run so that it can go on later ([`start`](Self::start)).
    /// [`StopMode::Stop`] and [`StopMode::Quick`] stop it where it is now,
    /// also in the middle of a move or a wait: virtual time stands still,
    /// and the robot stands where its path has it at this time.
    /// [`StopMode::Instruction`] lets the instruction that runs finish
    /// first (the robot its path, a wait its time) and stops before the
    /// next one ([`StopReason::Instruction`]). A stop is not written into
    /// the log: it changes nothing in what the run does.
    ///
    /// A stop always falls between two steps of the interpreter: an
    /// instruction is never left half run. An instruction whose expression
    /// calls a function has run to the function's return by then, whatever
    /// the function waits for or moves (the observer's time is then still
    /// inside that instruction's time).
    ///
    /// # Errors
    /// [`ServiceErrorKind::InvalidState`] when the program is not running.
    // ASSUMPTION: S11 (plan brief m4-services) - a stop freezes the virtual
    // robot at once; a real controller brakes over some time and distance
    // (docs/decisions.md, package M4-c4).
    pub fn stop(&mut self, mode: StopMode) -> Result<(), ServiceError> {
        if !matches!(self.state, MachineState::Running) {
            return Err(ServiceError::new(
                ServiceErrorKind::InvalidState,
                "the program is not running",
            ));
        }
        match mode {
            StopMode::Stop | StopMode::Quick => {
                self.end_services();
                self.state = MachineState::Stopped(StopReason::User);
            }
            StopMode::Instruction => {
                self.stop_at_instruction = true;
                self.watching = true;
            }
            // Looked at where the entry routine ends, nowhere else.
            StopMode::Cycle => self.stop_at_cycle_end = true,
        }
        Ok(())
    }

    /// No step is in progress and no stop is waited for any more (a stop
    /// at the end of the cycle stays asked for: it is looked at only where
    /// the entry routine ends).
    fn end_services(&mut self) {
        self.goal = None;
        self.stop_at_instruction = false;
        self.core.stop_requested = false;
        self.watching = self.core.program_stops;
    }

    /// The goal of a step of `mode` from where the program pointer is.
    fn step_goal(&self, mode: StepMode) -> Result<StepGoal, ServiceError> {
        let depth = self.stack.len();
        // "Not possible to use in the Main routine" (3HAC050941-001 rev G
        // p. 86, Step Out).
        if mode == StepMode::Out && depth <= 1 {
            return Err(ServiceError::new(
                ServiceErrorKind::Refused,
                "a step out is not possible in the main routine: no routine called it",
            ));
        }
        let next = self.stack.last().and_then(|top| {
            let body = body_of_activation(&self.module, top)?;
            Some((body.instrs.get(top.pc)?, top.pc))
        });
        // The robot is still on a path: the move it is making ends first,
        // and a step to the next move stops before the one that follows.
        let on_a_path = self.stack.last().is_some_and(|top| {
            top.blocked
                .as_ref()
                .is_some_and(|b| matches!(b.kind, WaitKind::Motion))
        });
        Ok(StepGoal {
            mode,
            // Before anything has started, the step begins where the entry
            // routine will be: its first statement ends it.
            depth: depth.max(1),
            from: next.map(|(instr, pc)| (self.line_of(instr.span.start), pc)),
            executed: self.core.instructions,
            after_move: !on_a_path
                && next.is_some_and(|(instr, _)| matches!(instr.kind, InstrKind::Motion(_))),
        })
    }

    /// The line byte `offset` of the program's text is on: its module and
    /// line through the source map, or, without one, the offset itself
    /// (every instruction then counts as a line of its own).
    fn line_of(&self, offset: usize) -> (usize, u64) {
        match self.map.as_ref().and_then(|map| map.locate(offset)) {
            Some((module, line, _)) => (module, u64::from(line)),
            None => (usize::MAX, offset as u64),
        }
    }

    /// Between two steps of a run somebody acts on: stop it when the step
    /// that was asked for is done, or the instruction a stop waited for.
    /// Returns whether the run stopped.
    fn service_stop(&mut self) -> bool {
        let Some(reason) = self.due_stop() else {
            return false;
        };
        self.end_services();
        self.state = MachineState::Stopped(reason);
        true
    }

    /// Why the run stops now, if it does: only between two statements of
    /// the program, when nothing else comes first.
    fn due_stop(&self) -> Option<StopReason> {
        if self.ending.is_some() {
            return None;
        }
        let top = self.stack.last()?;
        // A wait that goes on, an instruction that has played the motion
        // queue and still has to run, an error on its way to a handler:
        // the statement is not done.
        if top.blocked.is_some() || top.flushed || top.carried.is_some() {
            return None;
        }
        // An event due at this instant and a trap routine about to start
        // come before the next statement, as part of what runs now.
        if self.core.event_due() || self.core.interrupts.waiting() {
            return None;
        }
        if self.stop_at_instruction && self.core.clock >= self.core.motion_until {
            return Some(StopReason::Instruction);
        }
        // The program's own temporary stop instruction ran: the run stops
        // before the statement after it (the instruction plays the queued
        // moves first, so the robot stands).
        if self.core.stop_requested && self.core.clock >= self.core.motion_until {
            return Some(StopReason::Program);
        }
        let goal = self.goal.as_ref()?;
        if self.core.interrupts.in_trap > 0 {
            return None;
        }
        let instr = body_of_activation(&self.module, top)?.instrs.get(top.pc)?;
        // The jumps the compiler made of the control statements are no
        // statements of the program.
        if matches!(instr.kind, InstrKind::Jump { .. }) {
            return None;
        }
        let depth = self.stack.len();
        let ran = self.core.instructions > goal.executed;
        // On another line, or on the very statement the step began at,
        // which a loop has come back to.
        let moved_on = || match goal.from {
            None => true,
            Some((line, pc)) => self.line_of(instr.span.start) != line || (ran && top.pc == pc),
        };
        let done = match goal.mode {
            StepMode::Into => depth != goal.depth || moved_on(),
            StepMode::Over => depth < goal.depth || (depth == goal.depth && moved_on()),
            StepMode::Out => depth < goal.depth,
            // "Stops before and after movement instructions"
            // (3HAC050941-001 rev G p. 86, Next Move).
            StepMode::Motion => {
                if goal.after_move {
                    ran
                } else {
                    matches!(instr.kind, InstrKind::Motion(_))
                }
            }
        };
        done.then_some(StopReason::StepDone)
    }

    // ---- Services: the program pointer -------------------------------------

    /// Move the program pointer to the first statement of the entry
    /// routine ([`ExecOptions::entry`]); see
    /// [`pp_to_routine`](Self::pp_to_routine).
    ///
    /// # Errors
    /// As [`pp_to_routine`](Self::pp_to_routine).
    pub fn pp_to_main(&mut self) -> Result<(), ServiceError> {
        let entry = self.core.opts.entry.clone();
        self.pp_to_routine(&entry)
    }

    /// Move the program pointer to the first statement of the procedure
    /// `name` (matched without regard to case), which must take no
    /// required parameters. The program then starts there
    /// ([`StopReason::PpMoved`]).
    ///
    /// What a move of the program pointer does, in this order: (1) what
    /// was planned or done later than the observer's time is taken back:
    /// queued moves, the rest of the path the robot is on (the robot
    /// stands where it is now), marks, the I/O trace and signal values,
    /// trap routine runs, and every record of the logs later than now,
    /// wherever it stands; output changes the program had delayed are
    /// dropped and a pulse that is running ends; (2) the interpreter's
    /// clock is the observer's time; (3) the UNDO handler of every routine
    /// that is aborted runs, the innermost first; (4) interrupts are
    /// disconnected; (5) the stack is one new activation of the routine;
    /// the retry counter and the motion settings start again; (6) module
    /// data and signals keep their values, and the speed override stays;
    /// (7) one `Control` record says where the pointer went.
    ///
    /// # Errors
    /// [`ServiceErrorKind::InvalidState`] while the program runs,
    /// [`ServiceErrorKind::NotFound`] for an unknown name,
    /// [`ServiceErrorKind::Refused`] for a function, a trap routine or a
    /// routine with required parameters, and
    /// [`ServiceErrorKind::Program`] when the program's data cannot be
    /// given its values (the run has then ended with that error).
    pub fn pp_to_routine(&mut self, name: &str) -> Result<(), ServiceError> {
        self.may_move_pp()?;
        let routine = startable(&self.module, name).map_err(not_startable)?;
        self.move_pp(routine, 0)
    }

    /// Move the program pointer to the statement at byte `offset` of the
    /// program's text: the first instruction of a routine's own body that
    /// starts at or after `offset` on the same line (without a source map:
    /// the first that starts at or after it). The routine must be a
    /// procedure without required parameters; its own data gets its start
    /// values. Otherwise as [`pp_to_routine`](Self::pp_to_routine).
    ///
    /// # Errors
    /// As [`pp_to_routine`](Self::pp_to_routine);
    /// [`ServiceErrorKind::NotFound`] when the position is in no routine
    /// or no statement starts there, [`ServiceErrorKind::Refused`] when it
    /// is in an error, UNDO or BACKWARD handler.
    pub fn pp_to_cursor(&mut self, offset: usize) -> Result<(), ServiceError> {
        self.may_move_pp()?;
        let (routine, pc) = self.statement_at(offset)?;
        self.move_pp(routine, pc)
    }

    /// The program pointer moves only while the program does not run.
    fn may_move_pp(&self) -> Result<(), ServiceError> {
        if matches!(self.state, MachineState::Running) {
            return Err(ServiceError::new(
                ServiceErrorKind::InvalidState,
                "the program is running; stop it before moving the program pointer",
            ));
        }
        Ok(())
    }

    /// The routine and the program counter of the statement at `offset`
    /// ([`pp_to_cursor`](Self::pp_to_cursor)).
    fn statement_at(&self, offset: usize) -> Result<(usize, usize), ServiceError> {
        let Some(idx) = self
            .module
            .routines
            .iter()
            .position(|r| r.span.start <= offset && offset < r.span.end)
        else {
            return Err(ServiceError::new(
                ServiceErrorKind::NotFound,
                "that position is in no routine: the program pointer goes to a statement of a \
                 procedure",
            ));
        };
        let routine = &self.module.routines[idx];
        startable_routine(routine).map_err(not_startable)?;
        let line = self.line_of(offset);
        let here = |instr: &program_ir::ir::Instr| {
            instr.span.start >= offset
                && (self.map.is_none() || self.line_of(instr.span.start) == line)
        };
        if let Some(pc) = routine.body.instrs.iter().position(here) {
            return Ok((idx, pc));
        }
        let in_handler = routine
            .error_handler
            .iter()
            .map(|h| &h.body)
            .chain(&routine.undo)
            .chain(&routine.backward)
            .any(|body| body.instrs.iter().any(here));
        Err(if in_handler {
            ServiceError::new(
                ServiceErrorKind::Refused,
                format!(
                    "that position is in a handler of {} (error, UNDO or BACKWARD): the program \
                     pointer goes to a statement of the routine's own body",
                    routine.name.display
                ),
            )
        } else {
            ServiceError::new(
                ServiceErrorKind::NotFound,
                format!(
                    "no statement of {} starts at or after that position on its line",
                    routine.name.display
                ),
            )
        })
    }

    /// The service ends the run with the program's failure `flow`.
    fn fail(&mut self, flow: Flow) -> ServiceError {
        self.end_services();
        self.end_with(flow);
        let error = self.ending.take().flatten();
        let message = error
            .as_ref()
            .map_or_else(|| "the program stopped".to_owned(), |e| e.message.clone());
        self.finish(error);
        ServiceError::new(ServiceErrorKind::Program, message)
    }

    /// The load a move of the program pointer needed failed with `flow`:
    /// the run ends with that error and nothing runs on the half-loaded
    /// program. A load that failed before fails the same way again (the
    /// program and its I/O setup do not change): the run that ended with
    /// the error stays as it is, and the error is not written twice.
    fn load_failed(&mut self, flow: Flow) -> ServiceError {
        if let MachineState::Ended { error: Some(e) } = &self.state {
            return ServiceError::new(ServiceErrorKind::Program, e.message.clone());
        }
        self.fail(flow)
    }

    /// Move the program pointer to instruction `pc` of routine `routine`
    /// (see [`pp_to_routine`](Self::pp_to_routine) for the steps).
    fn move_pp(&mut self, routine: usize, pc: usize) -> Result<(), ServiceError> {
        let module = Arc::clone(&self.module);
        if !self.loaded {
            // Also after a load that failed: the program is loaded again,
            // and nothing runs on it unless the load goes through.
            if let Err(flow) = self.core.load(&module) {
                return Err(self.load_failed(flow));
            }
            self.loaded = true;
        }
        // Whether a statement ran since the stack was set up (at the
        // start, or by the last move of the pointer): a routine that never
        // ran a statement is not aborted, whatever was started, stopped or
        // stepped in between.
        let ran = self.core.instructions != self.fresh_at;
        self.end_services();
        self.core.stop_points = false;
        let now = seconds_at(self.now_us);
        self.core.at = RecordAt {
            routine: None,
            span: module.span,
            t: Some(now),
        };
        // A program that failed and was stopped before the robot had
        // finished has not written its error yet: it does now.
        if let Some(Some(e)) = self.ending.take() {
            self.core
                .record_at_span(LogKind::Error, e.span, format!("error: {}", e.message));
        }
        // (1), (2)
        let abandoned = self.roll_back();
        // (3)
        let undone = if ran {
            self.run_undo_handlers(&module)
        } else {
            self.stack.clear();
            Vec::new()
        };
        // (4)
        let dropped = self.core.interrupts.reset();
        // (5)
        self.ending = None;
        self.core.retries = 0;
        // ASSUMPTION: A-M4-c4-1 - every move of the program pointer puts
        // the motion settings (AccSet, ConfJ, SingArea and the recorded
        // ones) back to their defaults, as a start from the beginning does
        // (3HAC050917-001 rev AC, AccSet p. 28); the manual says so of
        // VelSet for a move to main, to a routine and any move that loses
        // the execution order (pp. 1022-1023), which is taken to hold for
        // the others (docs/decisions.md, package M4-c4).
        self.core.settings.reset();
        let params = vec![None; module.routines.get(routine).map_or(0, |r| r.params.len())];
        match self
            .core
            .enter_routine(&module, routine, params, 0, OnReturn::Entry)
        {
            Ok(mut first) => {
                first.pc = pc;
                self.stack.push(first);
            }
            Err(flow) => return Err(self.fail(flow)),
        }
        self.fresh_at = self.core.instructions;
        // The run that starts here counts its time, and its limits, from
        // now; a stop at the end of the cycle that was asked for is
        // forgotten with the program that was abandoned.
        self.run_t0 = now;
        self.new_run_limits();
        self.ended_itself = false;
        self.stop_at_cycle_end = false;
        // (7)
        let name = module
            .routines
            .get(routine)
            .map_or("", |r| r.name.display.as_str());
        let mut text =
            format!("pp moved to {name} (t={now:.3} s, {abandoned} record(s) after it abandoned");
        if !undone.is_empty() {
            text.push_str(", UNDO handlers run: ");
            text.push_str(&undone.join(", "));
        }
        if dropped > 0 {
            text.push_str(&format!(", {dropped} waiting interrupt(s) dropped"));
        }
        text.push(')');
        self.control(text);
        // What is written next carries its own time again.
        self.core.at.t = None;
        self.state = MachineState::Stopped(StopReason::PpMoved);
        Ok(())
    }

    /// Steps (1) and (2) of a move of the program pointer: everything
    /// planned or done later than the observer's time is taken back, and
    /// the interpreter's clock is the observer's time. Returns how many
    /// records of the execution log were removed.
    // ASSUMPTION: S13 (plan brief m4-services) - signals keep their values
    // as of the move (they are the cell's state, not the program's data);
    // S3 - module data keeps its values, only a load gives it its start
    // values again (kernel 3HAC050946-001 rev L p. 40 names the load as
    // the point of re-initialization). Neither is stated for a move of the
    // program pointer in the manuals read (docs/decisions.md, package
    // M4-c4).
    fn roll_back(&mut self) -> usize {
        let t_us = self.now_us;
        let t = seconds_at(t_us);
        let core = &mut self.core;
        core.drop_queued_moves();
        // The robot stands where its path has it now.
        let joints = joints_at(&core.trajectory, t).unwrap_or(core.joints);
        let tcp = tcp_at(&core.tcp_trace, t);
        core.trajectory.retain(|s| s.t <= t);
        if core.trajectory.last().is_none_or(|s| s.t < t) {
            core.trajectory.push(TrajSample { t, joints });
        }
        core.tcp_trace.retain(|s| s.t <= t);
        if let Some(pos) = tcp
            && core.tcp_trace.last().is_none_or(|s| s.t < t)
        {
            core.tcp_trace.push(TcpSample { t, pos });
        }
        // An instruction that was cut short ends now.
        for marks in [&mut core.marks, &mut core.motion_marks] {
            marks.retain(|m| m.t_start <= t);
            for mark in marks.iter_mut() {
                if mark.t_end > t {
                    mark.t_end = t;
                }
            }
        }
        // A move the robot never began has no closest approach. One that
        // was cut short keeps what it came to on the part of its path the
        // robot made: a minimum planned for later than now is read again
        // from the joints up to now (the trajectory ends at now already).
        let mut begun = core.closest_from.iter().map(|&from| from <= t);
        core.closest.retain(|_| begun.next().unwrap_or(false));
        core.closest_from.retain(|&from| from <= t);
        for (entry, &from) in core.closest.iter_mut().zip(&core.closest_from) {
            for kind in ik::SingularityKind::ALL {
                let slot = match kind {
                    ik::SingularityKind::Wrist => &mut entry.wrist,
                    ik::SingularityKind::Shoulder => &mut entry.shoulder,
                    ik::SingularityKind::Elbow => &mut entry.elbow,
                };
                if slot.1 > t
                    && let Some(made) = closest_made(&core.robot, &core.trajectory, kind, from)
                {
                    *slot = made;
                }
            }
        }
        // The events not given out yet follow the entries that stay.
        self.given_io
            .filter(|i| core.io_trace.get(i).is_some_and(|e| e.t <= t));
        self.given_log.filter(|i| {
            let records = core.exec_log.records();
            records.get(i).is_some_and(|r| r.t_us <= t_us)
        });
        core.io_trace.retain(|e| e.t <= t);
        // A trap routine that was running (or, inside a function called
        // in an expression, ran later than now) is abandoned: its entry
        // stays and ends now. One that began later than now never ran.
        core.traps.retain(|run| run.t_start <= t);
        for run in &mut core.traps {
            if run.t_end.is_nan() || run.t_end > t {
                run.t_end = t;
            }
        }
        let removed = core.exec_log.remove_after(t_us, &mut core.log);
        let io = core.io.rollback_to(t);
        core.joints = joints;
        core.clock = t;
        core.io.now = t;
        core.motion_until = t;
        core.interrupts.motion_at_trap = t;
        for (sig, value, name) in io.pulses {
            core.end_pulse_now(sig, value, &name);
        }
        removed
    }

    /// Step (3) of a move of the program pointer: the routines on the
    /// stack are aborted, the innermost first. Each one's UNDO handler,
    /// when it has one, runs in the routine's own frame, to its end
    /// without a point to stop at (a wait in it takes its time); then the
    /// routine's by-reference parameters are written back, so that data
    /// it changed through them keeps the change. Returns the names of the
    /// routines whose UNDO handler ran.
    ///
    /// "A routine can be aborted at any point by moving the program
    /// pointer out of the routine. ... The UNDO handler is executed
    /// automatically if the routine is aborted" (kernel 3HAC050946-001
    /// rev L p. 14).
    // ASSUMPTION: S12 (plan brief m4-services) - the handlers run the
    // innermost first, at the time of the move, and may not move the
    // robot; an error in one ends that handler with a line in the log and
    // the others still run. The kernel states that the handler runs, not
    // the order or these rules (docs/decisions.md, package M4-c4).
    fn run_undo_handlers(&mut self, module: &Arc<ModuleIr>) -> Vec<String> {
        let mut ran = Vec::new();
        self.core.undoing = true;
        while let Some(mut act) = self.stack.pop() {
            let on_return = std::mem::replace(&mut act.on_return, OnReturn::Entry);
            let routine = module
                .routines
                .get(act.frame.routine)
                .filter(|r| r.undo.is_some());
            // The routine's parameters when it is gone.
            let params = if let Some(routine) = routine {
                ran.push(routine.name.display.clone());
                act.in_undo = true;
                act.in_handler = false;
                act.pc = 0;
                act.blocked = None;
                act.carried = None;
                act.flushed = false;
                act.retried_pc = None;
                let mut stack = vec![act];
                let outcome = loop {
                    match self.core.step_once(module, &mut stack) {
                        Ok(Progress::Finished { params, .. }) => break Ok(params),
                        Ok(Progress::Ran | Progress::Flushed) => {}
                        Err(flow) => break Err(flow),
                    }
                };
                // What the handler queued is not the new program's.
                self.core.drop_queued_moves();
                match outcome {
                    Ok(params) => Some(params),
                    Err(flow) => {
                        let problem = match flow {
                            Flow::Fatal(e) => Some((e.message, e.span)),
                            Flow::Raised { errno, span } => Some((
                                match errno {
                                    Some(n) => {
                                        format!(
                                            "unhandled error {}",
                                            rapid_sys::error_label_long(n)
                                        )
                                    }
                                    None => "unhandled error".to_owned(),
                                },
                                span,
                            )),
                            // The handler stopped the program itself: the
                            // program pointer is being moved anyway.
                            Flow::Stop => None,
                        };
                        if let Some((message, span)) = problem {
                            self.core.record_at_span(
                                LogKind::Error,
                                span,
                                rapid_sys::undo_handler_failed(&routine.name.display, &message),
                            );
                        }
                        stack.into_iter().next().map(|a| a.frame.params)
                    }
                }
            } else {
                Some(act.frame.params)
            };
            // ASSUMPTION: A22 consequence (package M4-c4) - by-reference
            // parameters are copies written back at the return (A22); a
            // routine that a move of the program pointer aborts gives them
            // back too, after its UNDO handler, so that data it changed
            // through them keeps the change as it would through a real
            // reference. OpenStation's choice, not stated in the manuals
            // read (docs/decisions.md, package M4-c4).
            if let OnReturn::Procedure {
                writebacks,
                call_span,
            } = on_return
                && let Some(params) = params
                && let Some(caller) = self.stack.last_mut()
            {
                // A value that cannot be written back is lost with the
                // routine.
                let _ = self
                    .core
                    .write_back(&writebacks, &params, &mut caller.frame, call_span);
            }
        }
        self.core.undoing = false;
        ran
    }

    /// Write a record of a user's action, at the observer's time.
    fn control(&mut self, text: String) {
        self.core.exec_log.push(LogRecord {
            t_us: self.now_us,
            kind: LogKind::Control,
            routine: None,
            span: self.module.span,
            text: text.as_str().into(),
        });
        self.core.log.push(text);
    }

    /// Write a record of something its owner did to the run that the
    /// machine has no service of its own for (a controller's motors going
    /// off): a `Control` record of `what`, followed by the observer's time
    /// as every such record has it (`... (t=1.250 s)`).
    pub fn note_action(&mut self, what: &str) {
        let now = seconds_at(self.now_us);
        self.control(format!("{what} (t={now:.3} s)"));
    }

    // ---- Services: speed override, pointers ---------------------------------

    /// Set the speed override to `pct` percent of the programmed speeds
    /// (1 to 100). It holds for every move instruction executed from now
    /// on; a move that is planned already, or that waits in the look-ahead
    /// queue, keeps the override it was executed with. Speeds are scaled
    /// (TCP, reorientation and joint speeds, and a move's `\T` time),
    /// accelerations and waits are not. A change is written into the log
    /// as a `Control` record and kept in [`overrides`](Self::overrides).
    ///
    /// Before the program has started for the first time the value is the
    /// override the run starts with, as [`ExecOptions::speed_override`]
    /// is: it is stored, and neither written into the log nor listed (the
    /// run is then the run of a machine made with that option, line for
    /// line). After a run has ended
    /// the change is written and listed like any other, at the time of
    /// that end: the log goes on when the program is started again, and
    /// the moves of that run are slower or faster because of it.
    ///
    /// # Errors
    /// [`ServiceErrorKind::Refused`] for 0 (virtual time would never get
    /// past a move) and for more than 100.
    // ASSUMPTION: S1 (plan brief m4-services) - a change applies to the
    // moves executed after it; what a controller does to the move it is
    // on is not stated for the pendant's override (SpeedRefresh's own
    // value lags 0.3 - 0.5 s, 3HAC050917-001 rev AC p. 785). S2 - only
    // speeds are scaled: the pendant's value multiplies "the programmed
    // speed" (pp. 785, 1239); accelerations and waits are not mentioned
    // (docs/decisions.md, package M4-c4).
    pub fn set_speed_override(&mut self, pct: u8) -> Result<(), ServiceError> {
        if pct == 0 || pct > 100 {
            return Err(ServiceError::new(
                ServiceErrorKind::Refused,
                format!(
                    "a speed override of {pct} % cannot be used: give 1 to 100 (at 0 % the \
                     robot would never finish a move, and virtual time would stand still)"
                ),
            ));
        }
        if self.speed_override_pct() == pct {
            return Ok(());
        }
        if !self.started {
            // Nothing has run and nothing is logged yet: the override the
            // run starts with.
            self.core.opts.speed_override = f64::from(pct) / 100.0;
            return Ok(());
        }
        // The action is at the observer's time. A program about to run
        // its next statement goes on from there (the observer's time is
        // the first whole microsecond at or after the interpreter's clock,
        // so this moves the clock by less than one).
        let now = seconds_at(self.now_us);
        if self.core.clock < now
            && self.ending.is_none()
            && self.stack.last().is_some_and(|top| top.blocked.is_none())
        {
            self.core.clock = now;
            self.core.io.now = now;
        }
        self.core.opts.speed_override = f64::from(pct) / 100.0;
        self.overrides.push((self.now_us, pct));
        self.control(format!("speed override {pct} % (t={now:.3} s)"));
        Ok(())
    }

    /// The speed override in force, in percent (rounded; at least 1).
    #[must_use]
    pub fn speed_override_pct(&self) -> u8 {
        let pct = (self.core.opts.speed_override.clamp(1e-3, 1.0) * 100.0).round();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "between 0.1 and 100"
        )]
        let pct = pct as u8;
        pct.max(1)
    }

    /// Every change of the speed override so far: the observer's time of
    /// the change (µs) and the new value in percent
    /// ([`RunReport::overrides`]).
    #[must_use]
    pub fn overrides(&self) -> &[(u64, u8)] {
        &self.overrides
    }

    /// The program pointer: the instruction the program runs next. While
    /// a wait goes on it is on the wait; while the robot is on a path it
    /// is on the instruction after the moves of that path (the interpreter
    /// is ahead of the robot); past a routine's last instruction it is at
    /// the routine's end. Before the program has run and after a clean end
    /// it is on the first instruction of the entry routine; after an error
    /// it stays on the failing instruction.
    #[must_use]
    pub fn program_pointer(&self) -> Option<PointerAt> {
        let at = |routine: usize, pc: usize, in_handler: bool, in_undo: bool| {
            let r = self.module.routines.get(routine)?;
            Some(match body_of(r, in_handler, in_undo).instrs.get(pc) {
                Some(instr) => PointerAt {
                    routine,
                    span: instr.span,
                    at_end: false,
                },
                None => PointerAt {
                    routine,
                    span: r.span,
                    at_end: true,
                },
            })
        };
        if let Some(top) = self.stack.last() {
            return at(top.frame.routine, top.pc, top.in_handler, top.in_undo);
        }
        if let MachineState::Ended { error: Some(e) } = &self.state {
            let routine = self
                .module
                .routines
                .iter()
                .position(|r| r.span.start <= e.span.start && e.span.end <= r.span.end)?;
            return Some(PointerAt {
                routine,
                span: e.span,
                at_end: false,
            });
        }
        let entry = startable(&self.module, &self.core.opts.entry).ok()?;
        at(entry, 0, false, false)
    }

    /// The motion pointer: the move instruction the robot is executing,
    /// with its start and end times. It is the last move that started at
    /// or before the observer's time, and stays on it while the robot
    /// stands (during a wait that follows); `None` before the first move.
    // ASSUMPTION: S14 (plan brief m4-services) - between two moves the
    // motion pointer stays on the last one; the operating manual defines
    // it only while the robot executes an instruction (3HAC050941-001
    // rev G p. 167) (docs/decisions.md, package M4-c4).
    #[must_use]
    pub fn motion_pointer(&self) -> Option<ExecMark> {
        let now = seconds_at(self.now_us);
        let started = self.core.motion_marks.partition_point(|m| m.t_start <= now);
        self.core.motion_marks.get(started.checked_sub(1)?).copied()
    }

    /// The robot's joints at the observer's time (rad): on its planned
    /// path while it moves, where it stands otherwise.
    #[must_use]
    pub fn joints_now(&self) -> [f64; 6] {
        joints_at(&self.core.trajectory, seconds_at(self.now_us)).unwrap_or(self.core.joints)
    }

    /// The value of signal `name` (matched without regard to case) as the
    /// interpreter has it; `None` for a name the run does not know, and
    /// before the program is loaded.
    #[must_use]
    pub fn signal(&self, name: &str) -> Option<f64> {
        let id = self.core.io.lookup(&name.to_lowercase())?;
        Some(self.core.io.value(id))
    }

    /// Every signal with its value now, sorted by name (without regard to
    /// case). Before the program is loaded: the signals of the run's
    /// signal list with their start values (the names only the program
    /// uses are known once it is loaded).
    #[must_use]
    pub fn signals(&self) -> Vec<SignalNow> {
        let mut out: Vec<SignalNow> = if self.loaded {
            self.core
                .io
                .sigs
                .iter()
                .map(|s| SignalNow {
                    name: s.name.clone(),
                    kind: s.kind,
                    value: s.value,
                })
                .collect()
        } else {
            self.core
                .opts
                .io
                .signals
                .iter()
                .map(|d| SignalNow {
                    name: d.name.clone(),
                    kind: Some(d.kind),
                    value: d.initial,
                })
                .collect()
        };
        out.sort_by_cached_key(|s| s.name.to_lowercase());
        out
    }

    /// Set signal `name` (matched without regard to case) to `value` by
    /// hand, at the observer's time: an input as the cell would set it, or
    /// an output over the program's head. The change is in the I/O trace
    /// ([`crate::io::IoSource::Forced`]) and the log (a `Control` record),
    /// and the scripted inputs that watch the signal answer it. While the
    /// program runs, the interrupts ordered on the signal are generated
    /// too. Returns whether the value changed: setting the value the
    /// signal has does nothing and writes nothing.
    ///
    /// A wait on the signal reads it when the run goes on: a stopped
    /// program whose wait finds the awaited value at the start ends the
    /// wait there, and a change made and taken back while the program was
    /// stopped is not seen ("If program execution is stopped, and later
    /// restarted, the instruction evaluates the current value of the
    /// signal. Any change during program stop is rejected",
    /// 3HAC050917-001 rev AC pp. 1027, 1033).
    ///
    /// A machine that has not run yet loads its program first (its signals
    /// and data get their start values), as a move of the program pointer
    /// does.
    ///
    /// # Errors
    /// [`ServiceErrorKind::NotFound`] for a name the run does not know;
    /// [`ServiceErrorKind::Refused`] for a value the signal cannot hold;
    /// [`ServiceErrorKind::Program`] when the program cannot be loaded
    /// (the run has then ended with that error).
    // ASSUMPTION: A-M4-c5-1 - while the program is stopped, a signal set by
    // hand generates no interrupt: "Interrupts that come or have not been
    // handled when program execution is stopped will be neglected"
    // (3HAC050917-001 rev AC pp. 163-164) is read as covering a stop that
    // can go on, not only the program's end. The cell's own reactions
    // (scripted inputs) answer the change in every state: they are not the
    // program's (docs/decisions.md, package M4-c5).
    pub fn set_signal(&mut self, name: &str, value: f64) -> Result<bool, ServiceError> {
        if !self.loaded {
            let module = Arc::clone(&self.module);
            if let Err(flow) = self.core.load(&module) {
                return Err(self.load_failed(flow));
            }
            self.loaded = true;
        }
        let Some(id) = self.core.io.lookup(&name.to_lowercase()) else {
            return Err(ServiceError::new(
                ServiceErrorKind::NotFound,
                format!(
                    "there is no signal named '{name}' (the signals are those of the signal list \
                     and the names the program uses)"
                ),
            ));
        };
        let shown = self
            .core
            .io
            .sig(id)
            .map_or_else(|| name.to_owned(), |s| s.name.clone());
        if let Err(why) = self.core.io.can_hold(id, value) {
            return Err(ServiceError::new(
                ServiceErrorKind::Refused,
                format!("signal {shown} cannot be set to {value}: {why}"),
            ));
        }
        // The action is at the observer's time (as a change of the speed
        // override is): an interpreter that is behind it, in a wait or
        // before its next statement, is brought up to it. After the end of
        // a run the clock stays where the run ended.
        let now = seconds_at(self.now_us);
        if self.core.clock < now && !matches!(self.state, MachineState::Ended { .. }) {
            self.core.clock = now;
            self.core.io.now = now;
        }
        let running = matches!(self.state, MachineState::Running);
        let context = self.core.at;
        self.core.at = RecordAt {
            routine: None,
            span: self.module.span,
            t: Some(self.core.clock),
        };
        let changed = self.core.hand_write(id, &shown, value, running);
        self.core.at = context;
        if changed {
            self.control(format!(
                "signal {shown} set to {} by hand (t={now:.3} s)",
                fmt_num(value)
            ));
        }
        Ok(changed)
    }

    /// Read the data object `name` (matched without regard to case) as a
    /// literal of the program's language: module data at any time, and,
    /// while the program does not run, the parameters and the data of the
    /// routine the program pointer is in (a trap routine's when one is on
    /// top), which come before module data of the same name. With
    /// `routine`, only that routine's own data is looked at.
    ///
    /// # Errors
    /// [`ServiceErrorKind::NotFound`] when nothing of the program has the
    /// name; [`ServiceErrorKind::InvalidState`] when it is a routine's
    /// data and the program runs, or is stopped in another routine: such
    /// data exists only while its routine runs.
    pub fn watch(&self, name: &str, routine: Option<&str>) -> Result<Watched, ServiceError> {
        let identity = name.to_lowercase();
        let wanted = routine.map(str::to_lowercase);
        let stopped = !matches!(self.state, MachineState::Running);
        // The routine the program pointer is in, when its data can be read.
        if stopped
            && let Some(top) = self.stack.last()
            && let Some(r) = self.module.routines.get(top.frame.routine)
            && wanted.as_ref().is_none_or(|w| *w == r.name.identity)
        {
            let local = |ty, value: Option<&Option<Value>>, declared| Watched {
                type_name: rapid_sys::type_name(ty),
                value: value.and_then(|v| v.as_ref()).map(rapid_sys::literal),
                routine: Some(top.frame.routine),
                declared,
            };
            if let Some(i) = r.params.iter().position(|p| p.name.identity == identity) {
                let p = &r.params[i];
                return Ok(local(&p.ty, top.frame.params.get(i), p.span));
            }
            let declared = r.slots.iter().position(|s| {
                s.name.identity == identity && !matches!(s.origin, program_ir::ir::SlotOrigin::Temp)
            });
            if let Some(i) = declared {
                let s = &r.slots[i];
                return Ok(local(&s.ty, top.frame.slots.get(i), s.span));
            }
        }
        if wanted.is_none()
            && let Some(i) = self
                .module
                .data
                .iter()
                .position(|d| d.name.identity == identity)
        {
            let d = &self.module.data[i];
            return Ok(Watched {
                type_name: rapid_sys::type_name(&d.ty),
                value: self
                    .core
                    .module_data
                    .get(i)
                    .and_then(|v| v.as_ref())
                    .map(rapid_sys::literal),
                routine: None,
                declared: d.span,
            });
        }
        // Not readable now, or not there at all: a routine that declares
        // the name says which.
        let owner = self.module.routines.iter().find(|r| {
            wanted.as_ref().is_none_or(|w| *w == r.name.identity)
                && (r.params.iter().any(|p| p.name.identity == identity)
                    || r.slots.iter().any(|s| {
                        s.name.identity == identity
                            && !matches!(s.origin, program_ir::ir::SlotOrigin::Temp)
                    }))
        });
        Err(match owner {
            Some(r) if !stopped => ServiceError::new(
                ServiceErrorKind::InvalidState,
                format!(
                    "{name} is data of the routine {}: it can be read while the program is \
                     stopped in that routine, not while it runs",
                    r.name.display
                ),
            ),
            Some(r) => ServiceError::new(
                ServiceErrorKind::InvalidState,
                format!(
                    "{name} is data of the routine {}, and the program pointer is not in it: \
                     such data exists only while its routine runs",
                    r.name.display
                ),
            ),
            None => ServiceError::new(
                ServiceErrorKind::NotFound,
                match routine {
                    Some(r) => format!("the routine {r} has no data named '{name}'"),
                    None => format!("the program has no data named '{name}'"),
                },
            ),
        })
    }

    /// What the machine shows now: its state, the observer's time, the
    /// two pointers, the robot's joints, the speed override and the depth
    /// of the call stack, read together.
    #[must_use]
    pub fn snapshot(&self) -> MachineSnapshot {
        MachineSnapshot {
            state: self.state.clone(),
            now_us: self.now_us,
            program_pointer: self.program_pointer(),
            motion_pointer: self.motion_pointer(),
            joints: self.joints_now(),
            speed_override_pct: self.speed_override_pct(),
            call_depth: self.stack.len(),
        }
    }

    /// What happened up to the observer's time and was not given out
    /// before: the signal changes ([`MachineEvent::Signal`], in the order
    /// of the I/O trace), then the records of the execution log that are
    /// not executed statements ([`MachineEvent::Record`], in the order of
    /// the log), then one [`MachineEvent::State`] when the state, a
    /// pointer or the speed override changed since the last one (the
    /// first call always gives one).
    ///
    /// An event is given out once, when the observer has got to its time:
    /// the line of a move when the robot has made the move, not when the
    /// path was planned. What a move of the program pointer takes back was
    /// later than the observer's time and so was never given out; nothing
    /// given out is ever taken back. Events are counted from the first
    /// call: a machine whose events nobody takes keeps nothing for them.
    pub fn take_events(&mut self) -> Vec<MachineEvent> {
        let now = seconds_at(self.now_us);
        let now_us = self.now_us;
        let trace = &self.core.io_trace;
        let records = self.core.exec_log.records();
        let signals = self
            .given_io
            .take(trace.len(), |i| trace.get(i).map(|e| e.t <= now));
        let lines = self.given_log.take(records.len(), |i| {
            let record = records.get(i)?;
            (record.kind != LogKind::Exec).then_some(record.t_us <= now_us)
        });
        let mut events: Vec<MachineEvent> = signals
            .into_iter()
            .filter_map(|i| trace.get(i).cloned().map(MachineEvent::Signal))
            .chain(
                lines
                    .into_iter()
                    .filter_map(|i| records.get(i).cloned().map(MachineEvent::Record)),
            )
            .collect();
        let snapshot = self.snapshot();
        let shown: Shown = (
            snapshot.state.clone(),
            snapshot.program_pointer,
            snapshot.motion_pointer,
            snapshot.speed_override_pct,
        );
        if self.shown.as_ref() != Some(&shown) {
            self.shown = Some(shown);
            events.push(MachineEvent::State(snapshot));
        }
        events
    }

    /// One step of the run. The caller has checked that the interpreter's
    /// clock is not ahead of the observer.
    fn step(&mut self) {
        if self.ending.is_none() {
            match self.core.step_once(&self.module, &mut self.stack) {
                Ok(Progress::Finished { .. }) => self.program_ended(None),
                Ok(Progress::Ran | Progress::Flushed) => {}
                Err(flow) => self.end_with(flow),
            }
        } else if matches!(self.ending, Some(None)) && self.core.queued_moves() > 0 {
            // The program ended: the robot finishes any queued path.
            if let Err(flow) = self.core.flush_motion() {
                self.end_with(flow);
            }
        } else if let Some(error) = self.ending.take() {
            // The robot has finished: the run is over.
            self.finish(error);
        }
    }

    /// The program ends with `flow`. The run is over when the robot has
    /// finished what was planned (the next steps see to that).
    fn end_with(&mut self, flow: Flow) {
        let error = match flow {
            Flow::Stop => {
                self.stack.clear();
                self.ended_itself = true;
                None
            }
            Flow::Fatal(e) => Some(e),
            Flow::Raised { errno, span } => Some(RunError {
                message: match errno {
                    Some(n) => format!("unhandled error {}", rapid_sys::error_label_long(n)),
                    None => "unhandled error".to_owned(),
                },
                span,
            }),
        };
        self.program_ended(error);
    }

    /// The program has ended (cleanly with `None`): the robot still
    /// finishes its planned moves, and nothing responds to interrupts any
    /// more. "Interrupts that come or have not been handled when program
    /// execution is stopped will be neglected" (Instr pp. 163-164): the
    /// connections and the queue are dropped, and a note says how many
    /// interrupts were still waiting for their trap routine (interrupts
    /// disabled with IDisable, or queued behind a trap routine the end
    /// interrupted).
    ///
    /// A program that runs in cycles and has reached the end of its entry
    /// routine has not ended: it passes main, and its interrupts stay as
    /// they are for the next cycle (A-M4-c5-4, [`Self::run_again`]).
    fn program_ended(&mut self, error: Option<RunError>) {
        let passes_main = self.forever && error.is_none() && !self.ended_itself;
        if !passes_main {
            self.drop_interrupts();
        }
        // A trap routine the end interrupted ends with it.
        for run in &mut self.core.traps {
            if run.t_end.is_nan() {
                run.t_end = self.core.clock;
            }
        }
        self.ending = Some(error);
    }

    /// Nothing responds to interrupts any more: the connections and the
    /// queue are dropped, with a note when interrupts were still waiting.
    fn drop_interrupts(&mut self) {
        let dropped = self.core.interrupts.drop_all();
        if dropped > 0 {
            let note = rapid_sys::interrupts_dropped_note(dropped, self.core.clock);
            self.core.record(LogKind::Note, note);
        }
    }

    /// The run is over: the last lines of the log.
    fn finish(&mut self, error: Option<RunError>) {
        // These records belong to the instruction that ran last (where the
        // program ended), the error's to where it points.
        let queued = self.core.queued_moves();
        if queued > 0 {
            self.core.record(
                LogKind::Note,
                format!(
                    "note: {queued} queued move(s) were not executed because the run ended first"
                ),
            );
        }
        let outputs = self.core.io.pending_outputs();
        if outputs > 0 {
            self.core.record(
                LogKind::Note,
                format!(
                    "note: {outputs} output change(s) the program ordered for later (a delay or \
                     the end of a pulse) come after the end of the run and are not in the trace"
                ),
            );
        }
        if let Some(e) = &error {
            self.core
                .record_at_span(LogKind::Error, e.span, format!("error: {}", e.message));
        } else {
            // The run's own time: for the first run of a machine (and for
            // every run nobody acts on) the clock itself, to the last bit.
            let text = format!(
                "program ended: cycle time {:.3} s",
                self.core.clock - self.run_t0
            );
            self.core.record(LogKind::End, text);
            if self.forever && !self.ended_itself {
                self.next_cycle();
                return;
            }
        }
        // (Interrupts kept for a next cycle that does not come - the
        // program was set to run once while the robot finished - go now.)
        self.drop_interrupts();
        self.stop_at_cycle_end = false;
        self.end_services();
        self.state = MachineState::Ended { error };
    }

    /// The entry routine of a program that runs in cycles has ended
    /// cleanly, and the robot has finished: a stop at the end of the cycle
    /// that was asked for takes effect; otherwise the next cycle starts
    /// here, at the interpreter's clock. Either way the program has
    /// passed main: its interrupts stay connected (A-M4-c5-4).
    fn next_cycle(&mut self) {
        if self.stop_at_cycle_end {
            self.stop_at_cycle_end = false;
            self.end_services();
            self.state = MachineState::Stopped(StopReason::Cycle);
            return;
        }
        let module = Arc::clone(&self.module);
        let at_module = RecordAt {
            routine: None,
            span: module.span,
            t: Some(self.core.clock),
        };
        // A cycle that took no virtual time would start again for ever at
        // this one instant: nothing outside the program could ever happen.
        if self.core.clock <= self.run_t0 {
            let error = RunError {
                message: format!(
                    "the program ended at the time it began (t={:.3} s): run in cycles it would \
                     start again for ever without time passing; give it a wait or a move, or \
                     run it once",
                    self.core.clock
                ),
                span: module.span,
            };
            self.core.at = at_module;
            // The program is over: nothing responds to interrupts.
            self.drop_interrupts();
            self.core
                .record(LogKind::Error, format!("error: {}", error.message));
            self.end_services();
            self.state = MachineState::Ended { error: Some(error) };
            return;
        }
        let entry = match startable(&module, &self.core.opts.entry) {
            Ok(entry) => entry,
            Err(refusal) => {
                self.end_with(fatal(refusal.message, refusal.span));
                return;
            }
        };
        self.cycle = self.cycle.saturating_add(1);
        // The record of the restart is the program's own, at the clock:
        // nobody acted, so it does not depend on where an observer is.
        self.core.at = at_module;
        self.core.record(
            LogKind::Control,
            format!("cycle {} started (t={:.3} s)", self.cycle, self.core.clock),
        );
        if let Err(flow) = self.run_again(&module, entry, true) {
            // The entry routine's own data could not be given its values:
            // the run ends with that error when the next step sees it.
            self.end_with(flow);
        }
    }

    /// What ran so far, as a report. Before the run has ended, the report
    /// holds everything planned up to now (its cycle time and final
    /// joints are those of the last planned move) and no error.
    ///
    /// The marks are in the order of their start times and the I/O trace
    /// in the order of its times (each is built in that order already
    /// unless something happens while the robot moves; then the sort puts
    /// it in place, keeping the order of equal times).
    #[must_use]
    pub fn report(&self) -> RunReport {
        let mut marks = self.core.marks.clone();
        let mut io_trace = self.core.io_trace.clone();
        sort_by_time(&mut marks, &mut io_trace);
        RunReport {
            log: self.core.log.clone(),
            exec_log: self.core.exec_log.clone(),
            io_trace,
            cycle_time_s: self.clock_s(),
            final_joints: self.core.joints,
            trajectory: self.core.trajectory.clone(),
            tcp_trace: self.core.tcp_trace.clone(),
            instructions: self.core.instructions,
            marks,
            closest: self.core.closest.clone(),
            traps: self.core.traps.clone(),
            overrides: self.overrides.clone(),
            error: self.error().cloned(),
        }
    }

    /// [`report`](Self::report) without copying, for a machine that is no
    /// longer needed.
    #[must_use]
    pub fn into_report(self) -> RunReport {
        let error = self.error().cloned();
        let cycle_time_s = self.clock_s();
        let mut marks = self.core.marks;
        let mut io_trace = self.core.io_trace;
        sort_by_time(&mut marks, &mut io_trace);
        RunReport {
            log: self.core.log,
            exec_log: self.core.exec_log,
            io_trace,
            cycle_time_s,
            final_joints: self.core.joints,
            trajectory: self.core.trajectory,
            tcp_trace: self.core.tcp_trace,
            instructions: self.core.instructions,
            marks,
            closest: self.core.closest,
            traps: self.core.traps,
            overrides: self.overrides,
            error,
        }
    }

    /// The failure that ended the run, once it has ended with one.
    fn error(&self) -> Option<&RunError> {
        match &self.state {
            MachineState::Ended { error } => error.as_ref(),
            _ => None,
        }
    }

    /// The log so far, one entry per line.
    #[must_use]
    pub fn log(&self) -> &[String] {
        &self.core.log
    }

    /// The execution log so far: every executed statement and every event
    /// with its virtual time ([`crate::execlog`]).
    #[must_use]
    pub fn exec_log(&self) -> &ExecLog {
        &self.core.exec_log
    }

    /// The I/O events so far, in order.
    #[must_use]
    pub fn io_trace(&self) -> &[IoEvent] {
        &self.core.io_trace
    }

    /// The joint trajectory planned so far (it reaches up to
    /// [`clock_s`](Self::clock_s)).
    #[must_use]
    pub fn trajectory(&self) -> &[TrajSample] {
        &self.core.trajectory
    }

    /// Start and end times of the motions, waits and signal changes so
    /// far, in order ([`RunReport::marks`]).
    #[must_use]
    pub fn marks(&self) -> &[ExecMark] {
        &self.core.marks
    }

    /// Start and end times of the motion instructions alone, in the order
    /// the moves start: the list a motion pointer reads. The instruction
    /// the robot is executing at a time `t` is the last one that started
    /// at or before `t`; the program's instruction pointer is usually
    /// ahead of it.
    #[must_use]
    pub fn motion_marks(&self) -> &[ExecMark] {
        &self.core.motion_marks
    }
}

/// The refusal of a service for a routine a program cannot start at.
fn not_startable(refusal: NotStartable) -> ServiceError {
    let kind = if refusal.unknown {
        ServiceErrorKind::NotFound
    } else {
        ServiceErrorKind::Refused
    };
    ServiceError::new(kind, refusal.message)
}

/// The TCP position at virtual time `t` (s) of a sampled TCP trace:
/// between two samples in proportion, at or outside its ends the first or
/// the last sample. `None` for an empty trace.
fn tcp_at(trace: &[TcpSample], t: f64) -> Option<glam::DVec3> {
    let first = trace.first()?;
    let last = trace.last()?;
    if t <= first.t {
        return Some(first.pos);
    }
    if t >= last.t {
        return Some(last.pos);
    }
    let idx = trace.partition_point(|s| s.t <= t);
    let b = trace.get(idx)?;
    let a = trace.get(idx.checked_sub(1)?)?;
    let span = b.t - a.t;
    if span <= f64::EPSILON {
        return Some(b.pos);
    }
    Some(a.pos + (b.pos - a.pos) * ((t - a.t) / span))
}

/// How close the robot came to the singularity `kind` from the time
/// `from` (s) to the end of `trajectory`, read from the trajectory's
/// samples (and the joints at `from`): the smallest distance and the time
/// of its first sample. `None` for a robot the distances are not defined
/// for, and for an empty trajectory.
fn closest_made(
    robot: &RobotModel,
    trajectory: &[TrajSample],
    kind: ik::SingularityKind,
    from: f64,
) -> Option<(f64, f64)> {
    let first = TrajSample {
        t: from,
        joints: joints_at(trajectory, from)?,
    };
    let later = trajectory.iter().filter(|s| s.t > from).copied();
    let mut best: Option<(f64, f64)> = None;
    for sample in std::iter::once(first).chain(later) {
        let distance = ik::singularity_distance(robot, &sample.joints)?.of(kind);
        if best.is_none_or(|(low, _)| distance < low) {
            best = Some((distance, sample.t));
        }
    }
    best
}

/// Put the marks in the order of their start times and the I/O trace in
/// the order of its times, keeping the order of equal times. A list that
/// is already in order (with `<=`, so 0.0 and -0.0 count as equal) is not
/// touched.
fn sort_by_time(marks: &mut [ExecMark], io_trace: &mut [IoEvent]) {
    if !marks.is_sorted_by(|a, b| a.t_start <= b.t_start) {
        marks.sort_by(|a, b| a.t_start.total_cmp(&b.t_start));
    }
    if !io_trace.is_sorted_by(|a, b| a.t <= b.t) {
        io_trace.sort_by(|a, b| a.t.total_cmp(&b.t));
    }
}

/// The instant an observer time of `us` microseconds stands for, in
/// seconds. Every comparison between the two clocks goes through this
/// one product, so a given `us` always means the same instant.
fn seconds_at(us: u64) -> f64 {
    #[allow(
        clippy::cast_precision_loss,
        reason = "microsecond counts below 2^53 (285 years) are exact"
    )]
    let seconds = us as f64 * 1e-6;
    seconds
}

/// How far the interpreter's clock may be for an instruction to run when
/// the observer is sent to `us` microseconds, in seconds. The last time
/// the observer's clock has, `u64::MAX`, is "to the end": no clock is
/// ahead of it. (As an instant it would be about 1.8e13 s, and a wait
/// longer than that would hold a run that was sent to its end for good.)
fn horizon_s(us: u64) -> f64 {
    if us == u64::MAX {
        f64::INFINITY
    } else {
        seconds_at(us)
    }
}

/// Whether an instruction may run with the interpreter's clock at `clock`
/// and the observer sent as far as `horizon` (both in seconds): the clock
/// is not ahead. A clock that is not a number is ahead of nothing: it
/// cannot hold a run back, and the run goes on to its end as it did
/// before the interpreter waited for an observer.
fn may_run(clock: f64, horizon: f64) -> bool {
    clock <= horizon || clock.is_nan()
}

/// The first whole microsecond at or after `seconds`: the earliest
/// observer time at which everything up to `seconds` has happened. A time
/// past the last microsecond there is gives that last one, `u64::MAX`.
fn first_micro_at_or_after(seconds: f64) -> u64 {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the clock is finite and not negative; the cast saturates"
    )]
    let us = (seconds.max(0.0) * 1e6).ceil() as u64;
    // This product and the one of `seconds_at` round on their own, so
    // the result can be one microsecond off either way.
    if seconds_at(us) < seconds {
        us.saturating_add(1)
    } else if us > 0 && seconds_at(us - 1) >= seconds {
        us - 1
    } else {
        us
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::{
        Machine, MachineState, NEST_ON_CALLER, StepMode, StopMode, StopReason, WaitKind,
        first_micro_at_or_after, horizon_s, may_run, poll_instant, polls_passed, seconds_at,
    };
    use crate::exec::ExecOptions;
    use crate::io::{IoRule, IoSetup, Trigger};
    use crate::value::Value;
    use kine::model::RobotModel;
    use program_ir::ir::{
        ArgIr, BinOpIr, Body, Callee, DataIr, ExprIr, Instr, InstrKind, LitIr, ModuleIr, Name,
        Optionality, ParamIr, PassMode, Place, RoutineIr, RoutineKindIr, SlotRef, Span, Storage,
        TypeRef,
    };
    use std::sync::Arc;

    fn lit(v: f64) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Num(v),
            span: Span::default(),
        }
    }

    #[test]
    fn blocked_wait_keeps_the_pc_on_the_wait_instruction() {
        // main: WaitTime 1 (at 10..20); WaitDI diReady, 1 (at 30..40). An
        // input sets diReady at 2.5 s.
        let wait_time = Instr {
            kind: InstrKind::WaitTime {
                seconds: lit(1.0),
                extras: Vec::new(),
            },
            span: Span::new(10, 20),
        };
        let wait_di = Instr {
            kind: InstrKind::WaitSignal {
                signal: ExprIr::Load {
                    place: Place {
                        base: SlotRef::External(Name::new("diready", "diReady")),
                        projections: Vec::new(),
                        span: Span::new(37, 44),
                    },
                },
                expected: lit(1.0),
                extras: Vec::new(),
            },
            span: Span::new(30, 40),
        };
        let module = ModuleIr {
            name: Name::new("m", "M"),
            attributes: Vec::new(),
            aliases: Vec::new(),
            records: Vec::new(),
            data: Vec::new(),
            routines: vec![RoutineIr {
                name: Name::new("main", "main"),
                local: false,
                kind: RoutineKindIr::Procedure,
                params: Vec::new(),
                slots: Vec::new(),
                body: Body {
                    instrs: vec![wait_time, wait_di],
                },
                backward: None,
                error_handler: None,
                undo: None,
                span: Span::new(0, 50),
            }],
            span: Span::new(0, 50),
        };
        let opts = ExecOptions {
            io: IoSetup {
                rules: vec![IoRule {
                    id: 1,
                    trigger: Trigger::At { t: 2.5 },
                    signal: "diReady".to_owned(),
                    value: 1.0,
                }],
                ..IoSetup::default()
            },
            ..ExecOptions::default()
        };
        let mut machine = Machine::new(
            Arc::new(module),
            Arc::new(RobotModel::irb4600_40_255()),
            opts,
        );
        let top = |m: &Machine| {
            let act = m.stack.last().expect("main is running");
            let blocked = act.blocked.as_ref().expect("main waits");
            (act.pc, blocked.span, blocked.kind.clone(), blocked.deadline)
        };
        // Inside the timed wait: on the first instruction, until 1 s.
        machine.advance_to_us(500_000);
        let (pc, span, kind, deadline) = top(&machine);
        assert_eq!((pc, span, deadline), (0, Span::new(10, 20), 1.0));
        assert!(matches!(kind, WaitKind::Time { seconds } if seconds == 1.0));
        assert_eq!(machine.instructions(), 1);
        assert_eq!(machine.call_depth(), 1);
        // The planned end of a timed wait is known; the clock is still at
        // its start.
        assert_eq!(machine.clock_s(), 1.0);
        assert_eq!(machine.core.clock, 0.0);
        // Inside the wait on the input: on the second instruction, with no
        // end of its own.
        machine.advance_to_us(2_000_000);
        let (pc, span, kind, deadline) = top(&machine);
        assert_eq!((pc, span), (1, Span::new(30, 40)));
        assert!(deadline.is_infinite());
        assert!(matches!(kind, WaitKind::Signal { want, .. } if want == 1.0));
        assert_eq!(machine.instructions(), 2);
        assert_eq!(machine.clock_s(), 1.0);
        // Looked at again before the input (as when a TRAP returns into
        // the wait, A-M4-U3): the value is still wrong and no deadline has
        // passed, so it goes on waiting on the same instruction.
        machine
            .stack
            .last_mut()
            .and_then(|a| a.blocked.as_mut())
            .expect("main waits")
            .due = true;
        let module = Arc::clone(&machine.module);
        assert!(
            machine.core.step_once(&module, &mut machine.stack).is_ok(),
            "the wait goes on"
        );
        let (pc, span, kind, _) = top(&machine);
        assert_eq!((pc, span), (1, Span::new(30, 40)));
        assert!(matches!(kind, WaitKind::Signal { want, .. } if want == 1.0));
        assert!(!machine.stack.last().unwrap().blocked.as_ref().unwrap().due);
        assert_eq!(machine.instructions(), 2);
        // The input ends it at its own time.
        machine.advance_to_end();
        assert_eq!(*machine.state(), MachineState::Ended { error: None });
        let report = machine.into_report();
        assert_eq!(report.cycle_time_s, 2.5);
        assert_eq!(
            report.log.last().map(String::as_str),
            Some("program ended: cycle time 2.500 s")
        );
    }

    /// `main`: `x := Down(n)` for each `n` of `ns` in turn; `Down(k)` is
    /// `Down(k - 1) + 1` above zero and `0` at zero, so each assignment
    /// runs `n + 1` functions inside one another. With `branches` 2,
    /// `Down(k)` is `Down(k - 1) + Down(k - 1) + 1` (`x` ends at
    /// `2^n - 1`, after `2^(n + 1) - 1` calls). With `wait`, `Down(0)`
    /// waits that many seconds before it returns, so the assignment takes
    /// virtual time.
    fn returning_recursion(ns: &[f64], branches: usize, wait: Option<f64>) -> ModuleIr {
        let span = Span::default();
        let k = || ExprIr::Load {
            place: Place {
                base: SlotRef::Param(0),
                projections: Vec::new(),
                span,
            },
        };
        let bin = |op, lhs, rhs| ExprIr::Binary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            span,
        };
        let down = |arg| ExprIr::CallFunction {
            callee: Callee::Routine(1),
            args: vec![ArgIr::Positional(arg)],
            span,
        };
        let instr = |kind| Instr { kind, span };
        let assign = |n| {
            instr(InstrKind::Assign {
                place: Place {
                    base: SlotRef::ModuleData(0),
                    projections: Vec::new(),
                    span,
                },
                value: down(lit(n)),
            })
        };
        let mut value = down(bin(BinOpIr::Sub, k(), lit(1.0)));
        for _ in 1..branches {
            value = bin(BinOpIr::Add, value, down(bin(BinOpIr::Sub, k(), lit(1.0))));
        }
        let routine = |name: &str, kind, params, instrs| RoutineIr {
            name: Name::new(name.to_lowercase(), name),
            local: false,
            kind,
            params,
            slots: Vec::new(),
            body: Body { instrs },
            backward: None,
            error_handler: None,
            undo: None,
            span,
        };
        // Each statement of main has a place of its own in the text (a
        // step goes from one to the next).
        let main = routine(
            "main",
            RoutineKindIr::Procedure,
            Vec::new(),
            ns.iter()
                .enumerate()
                .map(|(i, &n)| Instr {
                    span: Span::new(10 + 10 * i, 15 + 10 * i),
                    ..assign(n)
                })
                .collect(),
        );
        let mut down_body = vec![
            instr(InstrKind::JumpIfNot {
                cond: bin(BinOpIr::Gt, k(), lit(0.0)),
                to: 2,
            }),
            instr(InstrKind::Return {
                value: Some(bin(BinOpIr::Add, value, lit(1.0))),
            }),
        ];
        if let Some(seconds) = wait {
            down_body.push(instr(InstrKind::WaitTime {
                seconds: lit(seconds),
                extras: Vec::new(),
            }));
        }
        down_body.push(instr(InstrKind::Return {
            value: Some(lit(0.0)),
        }));
        let down_fn = routine(
            "Down",
            RoutineKindIr::Function(TypeRef::Num),
            vec![ParamIr {
                name: Name::new("k", "k"),
                ty: TypeRef::Num,
                mode: PassMode::ByValue,
                optionality: Optionality::Required,
                dims: None,
                span,
            }],
            down_body,
        );
        ModuleIr {
            name: Name::new("m", "M"),
            attributes: Vec::new(),
            aliases: Vec::new(),
            records: Vec::new(),
            data: vec![DataIr {
                name: Name::new("x", "x"),
                local: false,
                task: false,
                storage: Storage::Variable,
                ty: TypeRef::Num,
                dims: Vec::new(),
                init: Some(lit(-1.0)),
                span,
            }],
            routines: vec![main, down_fn],
            span,
        }
    }

    #[test]
    fn only_a_nest_deeper_than_the_callers_share_moves_to_a_thread() {
        // (threads the run started, nest count and flag after the run, x,
        // the run's error), for `x := Down(n)` once per `n` of `ns`
        let run_with = |ns: &[usize], branches: usize| {
            #[allow(clippy::cast_precision_loss)]
            let ns: Vec<f64> = ns.iter().map(|&n| n as f64).collect();
            let module = returning_recursion(&ns, branches, None);
            let mut machine = Machine::new(
                Arc::new(module),
                Arc::new(RobotModel::irb4600_40_255()),
                ExecOptions::default(),
            );
            machine.advance_to_end();
            let x = match machine.core.module_data.first() {
                Some(Some(Value::Num(x))) => *x,
                other => panic!("x is not a number: {other:?}"),
            };
            let error = match machine.state() {
                MachineState::Ended { error } => error.as_ref().map(|e| e.message.clone()),
                other => panic!("the run has not ended: {other:?}"),
            };
            assert!(machine.core.nest_moved.is_empty());
            (
                machine.core.nest_threads,
                machine.core.fn_nest,
                machine.core.on_nest_stack,
                x,
                error,
            )
        };
        let run = |n: usize, times: usize| run_with(vec![n; times].as_slice(), 1);
        // Exactly as many functions inside one another as stay on the
        // caller's stack: no thread.
        let shallow = NEST_ON_CALLER - 1;
        #[allow(clippy::cast_precision_loss)]
        let want = shallow as f64;
        assert_eq!(run(shallow, 1), (0, 0, false, want, None));
        assert_eq!(run(shallow, 3), (0, 0, false, want, None));
        // One more: the deepest call moves to a thread, once per nest.
        #[allow(clippy::cast_precision_loss)]
        let want = NEST_ON_CALLER as f64;
        assert_eq!(run(NEST_ON_CALLER, 1), (1, 0, false, want, None));
        assert_eq!(run(NEST_ON_CALLER, 2), (2, 0, false, want, None));
        // A shallow nest after a deep one, in the next evaluation, stays
        // on the caller's stack again.
        #[allow(clippy::cast_precision_loss)]
        let want = shallow as f64;
        assert_eq!(
            run_with(&[NEST_ON_CALLER, shallow], 1),
            (1, 0, false, want, None)
        );
        // The thread holds the whole depth: no second move however deep.
        assert_eq!(run(127, 1), (1, 0, false, 127.0, None));
        // A recursion that branches one level past the caller's share:
        // 2^NEST_ON_CALLER calls are made from the last level that stays
        // on the caller's stack. The first of them moves; after it, every
        // later call of Down moves at once, also from the levels above, so
        // the run starts one thread for each level of the caller's share
        // and one more (instead of one per call: 16 in a debug build,
        // 65 536 in an optimized one).
        let n = NEST_ON_CALLER + 1;
        #[allow(clippy::cast_precision_loss)]
        let want = ((1_u64 << n) - 1) as f64;
        #[allow(clippy::cast_possible_truncation)]
        let threads = (NEST_ON_CALLER + 1) as u32;
        assert_eq!(run_with(&[n], 2), (threads, 0, false, want, None));
        // Twice in a row: the second evaluation starts on the caller's
        // stack again and moves the same way.
        assert_eq!(run_with(&[n, n], 2), (2 * threads, 0, false, want, None));
        // The limit's error comes back from the thread, and the count and
        // the flag are back where they were.
        let depth = Some("call depth exceeded 128 — unbounded recursion?".to_owned());
        assert_eq!(run(128, 1), (1, 0, false, -1.0, depth));
    }

    #[test]
    fn a_stop_during_a_deep_function_nest_finds_the_instruction_done_and_no_thread() {
        // main: x := Down(deep); x := Down(3). Down(0) waits a second, so
        // each assignment takes one second of virtual time inside a nest
        // of functions; the first nest is deep enough to move to a thread
        // of its own in every build.
        let deep = NEST_ON_CALLER + 30;
        #[allow(clippy::cast_precision_loss)]
        let deep_value = deep as f64;
        let module = Arc::new(returning_recursion(&[deep_value, 3.0], 1, Some(1.0)));
        let robot = Arc::new(RobotModel::irb4600_40_255());
        let new = || {
            Machine::new(
                Arc::clone(&module),
                Arc::clone(&robot),
                ExecOptions::default(),
            )
        };
        let x = |m: &Machine| m.core.module_data.first().cloned().flatten();
        let mut plain = new();
        plain.advance_to_end();
        assert_eq!(*plain.state(), MachineState::Ended { error: None });
        assert_eq!(plain.clock_s(), 2.0);
        let plain_text = plain.exec_log().canonical_text(&module, None);

        // A stop while the observer is inside the first assignment's
        // second. A request is only ever looked at between two advances,
        // and an advance returns between two steps: the instruction has
        // run whole (the function has returned and its value is assigned),
        // the interpreter stands at the instruction's end, and the thread
        // the nest moved to is over.
        let mut machine = new();
        machine.advance_to_us(300_000);
        machine
            .stop(StopMode::Stop)
            .expect("a running program stops");
        assert_eq!(*machine.state(), MachineState::Stopped(StopReason::User));
        assert_eq!(x(&machine), Some(Value::Num(deep_value)));
        assert_eq!(machine.core.clock, 1.0);
        assert_eq!(machine.now_us(), 300_000);
        assert_eq!(machine.stack.len(), 1, "only main is on the stack");
        assert_eq!(machine.stack[0].pc, 1, "main is at its second statement");
        assert_eq!(
            (
                machine.core.nest_threads,
                machine.core.fn_nest,
                machine.core.on_nest_stack,
                machine.core.nest_moved.len()
            ),
            (1, 0, false, 0)
        );
        // Stopped, nothing runs; started again, the run is the same run.
        let instructions = machine.instructions();
        machine.advance_to_end();
        assert_eq!(machine.instructions(), instructions);
        assert_eq!(machine.now_us(), 300_000);
        machine.start(None).expect("it goes on");
        machine.advance_to_end();
        assert_eq!(*machine.state(), MachineState::Ended { error: None });
        assert_eq!(machine.exec_log().canonical_text(&module, None), plain_text);
        assert_eq!(machine.core.nest_threads, 1, "the shallow nest starts none");

        // A step over the instruction is done when the observer has got
        // to the instruction's end.
        let mut stepped = new();
        stepped.start(Some(StepMode::Into)).expect("a step");
        stepped.advance_to_end();
        assert_eq!(stepped.instructions(), 0, "before the first statement");
        stepped.start(Some(StepMode::Into)).expect("a step");
        stepped.advance_to_us(300_000);
        assert_eq!(*stepped.state(), MachineState::Running);
        assert_eq!(x(&stepped), Some(Value::Num(deep_value)));
        stepped.advance_to_end();
        assert_eq!(
            *stepped.state(),
            MachineState::Stopped(StopReason::StepDone)
        );
        assert_eq!(stepped.now_us(), 1_000_000);
        assert_eq!(stepped.stack[0].pc, 1);

        // A move of the program pointer inside the instruction's second:
        // what the function did later than now leaves the log (its wait
        // ended at 1 s), the clock is the observer's time, and the value
        // the instruction assigned stays (module data is kept).
        let mut moved = new();
        moved.advance_to_us(300_000);
        moved.stop(StopMode::Stop).expect("a running program stops");
        let records = moved.exec_log().len();
        moved.pp_to_main().expect("the pointer moves");
        assert!(moved.exec_log().records().iter().all(|r| r.t_us <= 300_000));
        assert!(moved.exec_log().len() < records);
        assert_eq!(moved.core.clock, seconds_at(300_000));
        assert_eq!(x(&moved), Some(Value::Num(deep_value)));
        assert_eq!(
            moved.log().last().map(String::as_str),
            Some("pp moved to main (t=0.300 s, 2 record(s) after it abandoned)")
        );
    }

    #[test]
    fn poll_instants_are_counted_and_never_skipped_back() {
        // Instants are t0 + k * period, from k.
        assert_eq!(poll_instant(0.0, 0.1, 3), 3.0 * 0.1);
        assert_eq!(poll_instant(0.3, 0.1, 2), 0.3 + 2.0 * 0.1);
        // After the look at an instant, the count covers it.
        assert_eq!(polls_passed(0.0, 0.1, 0, poll_instant(0.0, 0.1, 1)), 1);
        assert_eq!(polls_passed(0.0, 0.1, 0, 0.35), 3);
        // Never fewer than counted so far (a look before the next instant).
        assert_eq!(polls_passed(0.0, 0.1, 5, 0.2), 5);
        // A clock far ahead: every instant at or before it is counted, and
        // the next one lies after it.
        for (t0, period, clock) in [(0.0, 0.004, 1000.0), (0.28, 0.04, 77.7), (1.0, 0.1, 1.0)] {
            let k = polls_passed(t0, period, 0, clock);
            assert!(
                poll_instant(t0, period, k + 1) > clock,
                "{t0} {period} {clock}"
            );
            assert!(k == 0 || poll_instant(t0, period, k) <= clock);
        }
        // A period that is not a number cannot hold the count still.
        assert_eq!(polls_passed(0.0, f64::NAN, 4, 1.0), 5);
    }

    #[test]
    fn no_clock_is_ahead_of_an_advance_to_the_end() {
        // An observer time is an instant; the last one there is stands
        // for "to the end".
        assert_eq!(horizon_s(0), 0.0);
        assert_eq!(horizon_s(1_500_000), 1.5);
        assert!(horizon_s(u64::MAX - 1).is_finite());
        assert_eq!(horizon_s(u64::MAX), f64::INFINITY);

        // The interpreter runs when its clock is not ahead.
        assert!(may_run(0.5, 0.5));
        assert!(may_run(0.25, 0.5));
        assert!(!may_run(0.75, 0.5));
        // A clock past the last instant the observer can count (a wait of
        // 1e14 s) waits for every such instant and runs to the end.
        let past_counting = 1e14;
        assert!(past_counting > seconds_at(u64::MAX));
        assert!(!may_run(past_counting, horizon_s(u64::MAX - 1)));
        assert!(may_run(past_counting, horizon_s(u64::MAX)));
        assert!(may_run(f64::INFINITY, horizon_s(u64::MAX)));
        assert!(!may_run(f64::INFINITY, horizon_s(u64::MAX - 1)));
        // A clock that is not a number holds nothing back.
        assert!(may_run(f64::NAN, 0.0));
        assert!(may_run(f64::NAN, horizon_s(u64::MAX)));

        // Where such runs end on the observer's clock.
        assert_eq!(first_micro_at_or_after(past_counting), u64::MAX);
        assert_eq!(first_micro_at_or_after(f64::INFINITY), u64::MAX);
        assert_eq!(first_micro_at_or_after(f64::NAN), 0);
    }

    #[test]
    fn the_end_of_a_run_is_the_first_microsecond_at_or_after_it() {
        let check = |seconds: f64| {
            let us = first_micro_at_or_after(seconds);
            assert!(seconds_at(us) >= seconds, "{us} µs is before {seconds:?} s");
            assert!(
                us == 0 || seconds_at(us - 1) < seconds,
                "{} µs is not before {seconds:?} s",
                us - 1
            );
        };
        // Whole microseconds, where the two products can disagree by a
        // last bit, and the numbers just below and above them.
        for us in (0..2_000_000_u64).step_by(7).chain([
            5_895_365,
            600_000_000,
            86_400_000_000,
            (1 << 53) - 1,
        ]) {
            let exact = seconds_at(us);
            check(exact);
            check(f64::from_bits(exact.to_bits() + 1));
            if exact > 0.0 {
                check(f64::from_bits(exact.to_bits() - 1));
            }
            #[allow(clippy::cast_precision_loss)]
            check(us as f64 / 1e6);
        }
        // Clocks as a run makes them: sums of durations.
        let mut clock = 0.0_f64;
        for k in 0..20_000 {
            clock += 0.001 + f64::from(k % 17) * 0.000_123_4;
            check(clock);
        }
        assert_eq!(first_micro_at_or_after(0.0), 0);
        assert_eq!(first_micro_at_or_after(0.5), 500_000);
        assert_eq!(first_micro_at_or_after(0.500_000_1), 500_001);
        assert_eq!(first_micro_at_or_after(5.895_365_375_403_06), 5_895_366);
        // A clock is never negative; one that were counts as zero.
        assert_eq!(first_micro_at_or_after(-1.0), 0);
    }
}
