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
//! What exists so far signs in to a RobotWare 6 controller, asks it for
//! each thing OpenStation needs, follows its state, and stands behind the
//! controller services trait of `controller-api`. RobotWare 7 is not
//! written yet, the application does not use any of it yet, and nothing has
//! been run against a real controller:
//!
//! - [`controller`]: [`RwsController`], a real controller as a
//!   `controller_api::RobotController`, with what a real controller does
//!   not offer switched off in its capabilities;
//! - [`link`]: [`Link`], one connection kept by a worker thread, so that no
//!   caller waits on the network for longer than it says; a stop
//!   ([`Link::stop_now`]) goes out at once on a connection of its own;
//! - [`watch`]: the event stream ([`Event`]): a subscription's WebSocket,
//!   or asking twice a second when there is none;
//! - [`client`]: [`Rws`], the typed client: identity and version, the
//!   panel, tasks, modules and pointers, file upload and module load under
//!   mastership (with remote access in manual mode), program pointer,
//!   start and stop, speed and motors, signals, the event log, the robot's
//!   axes and base frame, subscriptions, logout;
//! - [`dialect`]: a controller's [`Address`], and the paths and headers of
//!   RobotWare 6 ([`Dialect`]);
//! - [`error`]: [`RwsError`], whose `Display` is the message for the user,
//!   and the controller's return codes with their names;
//! - [`xhtml`]: the reader for RWS answers and events;
//! - [`form`]: form bodies and URL paths spelled as the RWS manual's
//!   samples spell them;
//! - [`http`]: requests and answers, the [`Transport`] trait, and
//!   [`TcpTransport`], plain HTTP/1.1 over a kept connection;
//! - [`digest`]: HTTP digest and Basic sign-in, and [`Session`], which
//!   answers a controller's 401 and keeps its cookies;
//! - [`cookies`]: the session cookies;
//! - [`mock`]: [`MockController`], a Robot Web Services server on this
//!   computer that stands in for a controller in tests, demos and dry
//!   runs, and fails on purpose when told to ([`Fault`]). It does not run
//!   RAPID, and it proves nothing about a real controller. Any
//!   `controller_api::RobotController` can stand behind it
//!   ([`MockBackend::Controller`]), so that the client carries that
//!   controller's run over the wire;
//! - the one place that opens a socket, behind the network guard
//!   (`netguard`, purpose Controller: only while a Controller permit is
//!   held) and an optional [`Gate`] (private);
//! - the WebSocket client of RFC 6455 (private);
//! - hashes and base64 for sign-in and the WebSocket handshake (private).

pub mod client;
pub mod controller;
pub mod cookies;
pub mod dialect;
pub mod digest;
pub mod error;
pub mod form;
mod hash;
pub mod http;
pub mod link;
pub mod mock;
mod net;
pub mod watch;
mod ws;
pub mod xhtml;

pub use client::{
    BaseFrame, Clock, Config, Cycle, ElogKind, ElogMessage, EventKind, ExecState, Execution, Hello,
    Identity, LoadOutcome, MastershipGuard, ModuleInfo, ModuleKind, ModuleLoad, PageRef, Panel,
    Pointer, Pointers, Position, Priority, Privilege, RemoteAccess, RemotePath, ReportedCycle,
    RmmpPoll, Rws, Signal, SignalKind, SignalPage, SignalPath, StopMode, Subscription, SystemClock,
    SystemInfo, TaskExecState, TaskInfo, TaskState, decode_events, events_of,
};
pub use controller::{RwsController, encode_latin1};
pub use cookies::CookieJar;
pub use dialect::{Address, Dialect, Domain, Scheme};
pub use digest::{Auth, Secret, Session};
pub use error::{CtrlState, Doing, NotAllowed, OpMode, RwsError};
pub use http::{Limits, Phase, Request, Response, TcpTransport, Transport, TransportError};
pub use link::{Answer, Ask, Link, LinkOptions, Snapshot, Stopper, TransportFactory};
pub use mock::{
    ElogRow, Exchange, Fault, MockBackend, MockController, MockOptions, RmmpScript, RmmpState,
};
pub use net::Gate;
pub use watch::{Event, Stream};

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
