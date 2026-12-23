//! Language-neutral program representation (IR).
//!
//! # Contract
//!
//! This crate defines the program representation that every other part of the
//! system consumes: the virtual controller interprets IR, the 3D path
//! visualization reads IR, and every analysis or transformation tool operates
//! on IR. Language frontends (RAPID first, in `rapid-core`) compile *into*
//! this representation.
//!
//! Where a brand-neutral concept exists (motion instruction, target, tool
//! frame, signal wait, routine call), the IR expresses the neutral concept and
//! must not leak RAPID-specific ones. RAPID is the first frontend, not the
//! center of the design: KUKA KRL / FANUC TP / URScript frontends must be
//! addable later without touching IR consumers (see `docs/architecture.md`,
//! "Language abstraction", and ADR-006 in `docs/decisions.md`).
//!
//! UI-agnostic: no rendering or windowing dependency may ever appear here.
//!
//! # M1 status
//!
//! The v1 node set is in [`ir`]: flat per-routine instruction arrays
//! (pc-indexed, `Jump`/`JumpIfNot` + fallthrough) with neutral first-class
//! motion, signal-I/O and wait instructions, and a symbolic `External` escape
//! for everything resolved at link time (M4). [`validate`] checks structural
//! soundness (indices and jump targets in range); [`text`] renders a
//! deterministic dump for golden tests and debugging.

pub mod ir;
pub mod text;
pub mod validate;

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
