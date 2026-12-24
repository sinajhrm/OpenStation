//! LLM providers for OpenStation's assistant (M8 stage 2, ADR-013):
//! UI-agnostic.
//!
//! - [`chat`]: a conversation the same for every provider — messages,
//!   tools, streamed events, usage — append-only, with each assistant turn
//!   kept in its provider's own form for exact replay;
//! - [`providers`]: four wire formats (Anthropic Messages, OpenAI
//!   Responses, OpenAI Chat Completions and the servers that speak it,
//!   Google Gemini), sign-in kinds and ready-made providers;
//! - [`client`]: one turn — sign in, send, stream, retry when it helps;
//! - [`http`] / `winhttp` / [`curl`]: HTTPS through the system's own
//!   client: WinHTTP on Windows, the `curl` program on macOS and Linux;
//! - [`sse`]: Server-Sent Events;
//! - [`eventstream`]: AWS binary event streams (Amazon Bedrock's answers);
//! - [`secrets`]: keys in the OS credential store, token commands;
//! - [`auth`]: the sign-in step on the finished request (keys, tokens, AWS
//!   Signature Version 4, the Azure CLI's tokens, Google's Application
//!   Default Credentials) and the environment it reads;
//! - [`oauth`]: signing in with OAuth 2.0 (M8 stage 3) — random bytes from
//!   the system, PKCE, token answers, identity-token claims and the check
//!   of an identity token's RS256 signature, the browser sign-in with a
//!   loopback address, a mock sign-in server for tests;
//! - [`usage`]: prices, the ledger of spending, budgets;
//! - [`context`]: how full the context is, and compaction;
//! - [`timefmt`]: times as text (RFC 3339, the dates of a signed AWS
//!   request).

pub mod auth;
pub mod chat;
pub mod client;
pub mod context;
// Crate-private on purpose (hashes, CRC-32, hex and base64 for the sign-in
// code): see the top of `crypto.rs`.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the callers land with the next sign-in packages (request signing, \
                  event streams, sign-in caches); delete this attribute when the \
                  compiler reports it as unfulfilled"
    )
)]
mod crypto;
pub mod curl;
pub mod eventstream;
pub mod http;
pub mod oauth;
pub mod providers;
pub mod secrets;
pub mod sse;
pub mod timefmt;
pub mod usage;
#[cfg(windows)]
pub mod winhttp;

pub use chat::{
    Attempt, AttemptOutcome, ChatRequest, Effort, Event, Limit, Message, Part, RateLimits, Role,
    Served, Stop, ToolSpec, Turn, Usage,
};
pub use client::{Client, TurnError};
pub use providers::{Auth, AwsSource, KeyPlace, Kind, Preset, Provider};

/// For the tests of this crate that reach a site the network guard checks
/// (a listener on this computer, a credential command, the mock sign-in
/// server): "Use the assistant" on for the rest of the test process. The
/// refusals are tested in `tests/net_denied.rs`, a process of its own.
#[cfg(test)]
pub(crate) fn assistant_on() {
    netguard::allow(|p| p.assistant = true);
}
