//! Real-controller communication: ABB Robot Web Services (RWS) client.
//!
//! # Contract
//!
//! One of the crates in the workspace that use the network: this one to
//! reach a controller, `ai-core` to reach the assistant's providers, and
//! `openstation-app`, which listens on the loopback address for the local
//! API and the MCP server; see `docs/architecture.md`, "Offline-first". It
//! implements an RWS client for program transfer, execution control, and
//! controller state queries against real or RobotWare-virtual ABB
//! controllers.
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
//! No third-party dependency either: the protocol pieces are small and are
//! written here.
//!
//! # Status
//!
//! The client is being built in steps (`docs/milestones/m6-controller-comms.md`).
//! What exists so far opens no connection:
//!
//! - [`error`]: [`RwsError`], whose `Display` is the message for the user,
//!   and the controller's return codes with their names;
//! - [`xhtml`]: the reader for RWS answers and events;
//! - [`form`]: form bodies and URL paths spelled as the RWS manual's
//!   samples spell them;
//! - hashes and base64 for sign-in and the WebSocket handshake (private).

pub mod error;
pub mod form;
mod hash;
pub mod xhtml;

pub use error::{CtrlState, Doing, NotAllowed, OpMode, RwsError};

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
