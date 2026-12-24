//! Virtual controller (OpenVC): program execution engine, simulated I/O,
//! execution services.
//!
//! # Contract
//!
//! A real execution engine, not an animation: it interprets programs in their
//! `program-ir` form (never RAPID syntax directly), owns simulated I/O
//! (digital/analog signals, cross-connections), and exposes execution
//! services: start/stop/step, program pointer, variable inspection, execution
//! log, and deterministic virtual time.
//!
//! Headless-capable is a hard requirement: everything here runs without a UI
//! at 1 kHz or better (`docs/quality.md`), and results must be identical
//! headless and via UI (`docs/north-star.md`). Determinism: same program +
//! same station + same seed → same trace, every run.
//!
//! UI-agnostic: no rendering or windowing dependency may ever appear here.
//!
//! # M4 status
//!
//! First working slice: [`exec::execute`] interprets a `program-ir` module —
//! expressions per the ADR-008 contract and the kernel §3.12 operator table,
//! assignment/control flow/procedure and function calls (by-ref as
//! copy-in/copy-out, A22), error handlers with RETRY/TRYNEXT, simulated
//! digital I/O with an ordered trace, WaitTime, and motion (MoveAbsJ, MoveJ,
//! MoveL via `kine`) sampled into a joint trajectory on a deterministic
//! virtual clock. Predefined system data (vN/zN/fine/tool0/wobj0) comes from
//! [`sysdata`]. Honest v1 boundaries (logged or hard errors, never silent)
//! are listed in the module comment of [`exec`]: among them, a zone between
//! a joint move and a linear or circular move runs as a stop point (what is
//! left of A18), and stationary tools are "not yet" errors.
//!
//! Resumable machine (M4-c2): a run is a [`machine::Machine`], which keeps
//! the routine activations on an explicit stack and runs one instruction
//! at a time, as far as an observer's clock allows
//! ([`machine::Machine::advance_to_us`], integer microseconds). Logic
//! waits until the robot has finished the moves planned before it; what
//! a run does never depends on how the observer's time is cut into
//! steps. [`exec::execute`] runs a machine to the end, with the reports
//! it gave before (golden files in `tests/golden` pin them).
//!
//! Machine services (M4-c4): a run can be stopped and started again
//! (at once, or when its instruction is done), run step by step (into,
//! over, out, to the next move), and its program pointer moved to main, to
//! a routine or to a cursor position, which takes back everything planned
//! or done later than the observer's time, runs the UNDO handlers of the
//! aborted routines and disconnects the interrupts; the speed override can
//! be changed while it runs; the program pointer, the motion pointer and
//! the robot's joints can be read at the observer's time
//! ([`machine::Machine::start`] and its neighbours). A program that has
//! ended cleanly is started again from its entry routine, on the data as
//! it is. What the machine shows is read in one piece
//! ([`machine::Machine::snapshot`]), and what happens is given out as
//! events when the observer has got to it
//! ([`machine::Machine::take_events`]). What changes a run is a `Control`
//! record of the execution log; a stop is not.
//!
//! The controller (M4-c5): [`controller::VirtualController`] implements
//! the controller services trait of `controller-api`
//! (`RobotController`) over a machine: load, program pointer, start, stop
//! and steps, speed override, motors and operating mode, signals read and
//! set by hand, the variable watch with RAPID literals, state and events.
//! With it the machine gained what a controller that lives long needs:
//! [`machine::Machine::watch`], running in cycles
//! ([`machine::Machine::set_run_forever`]), a signal set by hand
//! ([`machine::Machine::set_signal`]), a stop at `Break`
//! ([`machine::Machine::set_program_stops`]), and limits that count for
//! each run of the program, not for the life of the machine.
//!
//! Execution log (M4-c3): every run also writes an [`execlog::ExecLog`]
//! ([`exec::RunReport::exec_log`]): one record per executed statement and
//! one per event of the report log, each with its virtual time in integer
//! microseconds, its routine and its source range. Its canonical text
//! (`Module:line:col` through an [`execlog::SourceMap`]) is the same bytes
//! for the same program and options, however the run's time was cut. The
//! report log ([`exec::RunReport::log`]) is unchanged.
//!
//! Error model (M4-a1): runtime faults the RAPID errnum table names raise
//! their `ERR_*` error for the error handlers ([`faults::Fault`] is the
//! neutral list); the `ERR_*` constants with OpenStation's own numbers
//! (A-M4-U1), `high`/`low`/`edge`, `ResetRetryCount`, `BookErrNo`,
//! `TPWrite` and `Stop` are spelled in one file, `rapid_sys.rs` (decision
//! of record D3). The run allows [`exec::ExecOptions::max_retries`] RETRYs
//! (4 by default) before `ERR_EXCRTYMAX`.
//!
//! Simulated I/O (M4-a2a): [`exec::ExecOptions::io`] is the cell around
//! the robot, an [`io::IoSetup`]: a typed signal list (digital, analog and
//! group inputs and outputs with start values, analog limits and group
//! widths), scripted inputs (at a time, or a delay after a signal changes,
//! with an occurrence filter), what a name outside the list means, and the
//! automatic answer to waits (A30). Programs read signals in expressions
//! and through `DInput` / `DOutput` / `AInput` / `AOutput` / `GInput` /
//! `GOutput`, and write outputs with `Set`, `Reset`, `InvertDO`, `SetDO`,
//! `PulseDO`, `SetAO` and `SetGO`; `ErrWrite` and `Break` are logged. A
//! wait and the robot finishing a path are blocked states of the routine
//! activation, and the clock moves from one event to the next
//! ([`machine`]), so inputs, delayed outputs and pulse ends happen at
//! their own times, also while the robot moves. Every change is in the
//! I/O trace with its source ([`io::IoSource`]).
//!
//! Wait options and `WaitUntil` (M4-a2b): `WaitDI`, `WaitDO` and
//! `WaitUntil` take `\MaxTime` (a time-out raises `ERR_WAIT_MAXTIME` for
//! the error handler), `\TimeFlag`, `\ErrorNumber`, `\TimeOutSignal` and
//! `\TimeOutGOSignal` / `\TimeOutGOValue`; `WaitUntil` also `\PollRate`
//! and `\InPos`, and evaluates its condition at poll instants.
//!
//! Interrupts (M4-b1a): `CONNECT`, `ISignalDI`, `ISignalDO`, `ITimer`,
//! `IDelete` and `INTNO`. A trap routine runs at the time of its interrupt,
//! also during a wait or while the robot moves, as an activation pushed on
//! top of the one it interrupts; every trap routine that ran is in
//! [`exec::RunReport::traps`].
//!
//! Interrupt control (M4-b1b): `ISleep` and `IWatch` put one interrupt to
//! sleep and wake it, `IDisable` and `IEnable` hold all of them in the
//! queue (30 at the most) and let them run, first in first out; what is
//! still queued when the program ends is dropped with a note. `ISignalAI`,
//! `ISignalAO`, `ISignalGI`, `ISignalGO`, `IError`, `IPers` and
//! `IVarValue` are honest "not supported yet" errors.

pub mod controller;
pub mod exec;
pub mod execlog;
pub mod faults;
pub mod inspect;
mod interrupts;
pub mod io;
pub mod machine;
pub mod motion_settings;
mod rapid_sys;
pub mod sysdata;
pub mod value;

/// This crate's version as compiled into the binary.
#[must_use]
pub fn crate_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_nonempty() {
        assert!(!super::crate_version().is_empty());
    }
}
