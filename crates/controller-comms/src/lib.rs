//! Real-controller communication: ABB Robot Web Services (RWS) client.
//!
//! # Contract
//!
//! The only crate in the workspace that talks to a network (see
//! `docs/architecture.md`, "Offline-first"). It implements an RWS client for
//! program transfer, execution control, and controller state queries against
//! real or RobotWare-virtual ABB controllers.
//!
//! Hard rules:
//!
//! - RWS endpoints and payloads are verified per `docs/references.md` —
//!   never invented. Unverifiable details are `// ASSUMPTION:`-marked and
//!   logged in `docs/decisions.md`.
//! - Credentials live in the OS keyring, are never persisted in plaintext,
//!   and never appear in logs (`docs/quality.md`).
//! - All network input is validated before use.
//! - Testable against a mock RWS server; integration tests must not require
//!   real hardware (`docs/testing.md`).
//!
//! UI-agnostic: no rendering or windowing dependency may ever appear here.
//!
//! # M0 status
//!
//! Compiling skeleton only. The RWS client lands with M6
//! (`docs/milestones/m6-controller-comms.md`).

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
