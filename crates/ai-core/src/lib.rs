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
//! - [`http`] / `winhttp`: HTTPS through Windows' own WinHTTP;
//! - [`sse`]: Server-Sent Events;
//! - [`secrets`]: keys in the OS credential store, token commands;
//! - [`usage`]: prices, the ledger of spending, budgets;
//! - [`context`]: how full the context is, and compaction.

pub mod chat;
pub mod client;
pub mod context;
pub mod http;
pub mod providers;
pub mod secrets;
pub mod sse;
pub mod usage;
#[cfg(windows)]
pub mod winhttp;

pub use chat::{ChatRequest, Effort, Event, Message, Part, Role, Stop, ToolSpec, Turn, Usage};
pub use client::{Client, TurnError};
pub use providers::{Auth, KeyPlace, Kind, Preset, Provider};
