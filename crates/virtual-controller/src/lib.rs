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
//! left of A18), and stationary tools, scripted inputs and interrupts are
//! "not yet" errors.

pub mod exec;
pub mod inspect;
pub mod motion_settings;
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
