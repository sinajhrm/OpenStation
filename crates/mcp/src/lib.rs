//! The Model Context Protocol for OpenStation (M8, ADR-013), both ways:
//!
//! - the **server** other AI applications (Claude Desktop, Claude Code,
//!   Cursor, VS Code, Codex …) connect to, so they can work in a station;
//! - the **client** ([`client`]) with which OpenStation's own assistant
//!   uses the tools of other MCP servers: it finds out which spec
//!   generation a server speaks, lists and calls its tools, passes the
//!   server's questions to the user, and gives a call up when it takes
//!   too long or the user stops it. It talks over a connection the
//!   application hands it (a server process's pipes, or an HTTP sender
//!   for Streamable HTTP); it never starts a program or opens a network
//!   connection itself.
//!
//! UI-agnostic. It holds:
//!
//! - JSON-RPC 2.0 messages ([`rpc`]);
//! - the protocol itself, for both spec generations ([`session`]):
//!   - **2026-07-28**, stateless: the protocol version and client
//!     capabilities travel in each request's `_meta`, `server/discover`
//!     describes the server, and a tool that needs the user's input
//!     answers `input_required`;
//!   - **2025-11-25 / 2025-06-18 / 2025-03-26**: the `initialize`
//!     handshake, and `elicitation/create` requests to the client;
//! - two transports: newline-delimited JSON over a byte stream ([`stdio`])
//!   and Streamable HTTP on the loopback address ([`http`]);
//! - base64 for images and encoded header values ([`b64`]).
//!
//! What the server's tools, resources and prompts are is the
//! application's business: it implements [`Handler`]. Who answers another
//! server's questions is too: it implements [`AskUser`].

pub mod b64;
pub mod client;
pub mod http;
pub mod rpc;
pub mod session;
pub mod sign;
pub mod stdio;

pub use client::{
    AskUser, Client, ClientError, ClientInfo, Conn, Era, HttpConn, Poster, ServerAsk, ServerTool,
    StdioConn,
};
pub use serde_json::{Map, Value, json};
pub use session::{
    Handler, NoPeer, Peer, Question, RpcError, ServerInfo, Session, ToolCall, ToolReply, ToolResult,
};

/// The current specification (stateless).
pub const MODERN: &str = "2026-07-28";

/// Older specifications, still answered through `initialize`, newest
/// first.
pub const LEGACY: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

/// Every version the server and the client speak, newest first.
#[must_use]
pub fn supported_versions() -> Vec<&'static str> {
    let mut v = vec![MODERN];
    v.extend(LEGACY);
    v
}

/// JSON-RPC 2.0 and MCP error codes.
pub mod code {
    /// The text is not JSON.
    pub const PARSE: i64 = -32700;
    /// Not a valid JSON-RPC message.
    pub const INVALID_REQUEST: i64 = -32600;
    /// No such method.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Bad parameters (2026-07-28: also a resource that does not exist).
    pub const INVALID_PARAMS: i64 = -32602;
    /// The server failed.
    pub const INTERNAL: i64 = -32603;
    /// 2025 specs: a resource that does not exist.
    pub const RESOURCE_NOT_FOUND_2025: i64 = -32002;
    /// 2026-07-28: an HTTP header disagrees with the body.
    pub const HEADER_MISMATCH: i64 = -32020;
    /// 2026-07-28: the client lacks a capability the request needs.
    pub const MISSING_CAPABILITY: i64 = -32021;
    /// 2026-07-28: the request's protocol version is not spoken here.
    pub const UNSUPPORTED_VERSION: i64 = -32022;
}

/// `_meta` keys of the 2026-07-28 specification.
pub mod meta {
    /// The request's protocol version.
    pub const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
    /// The client's capabilities.
    pub const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
    /// The client's name and version.
    pub const CLIENT_INFO: &str = "io.modelcontextprotocol/clientInfo";
    /// The server's name and version, in results.
    pub const SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";
}

/// A key nobody can guess: 128 bits as 32 hex digits, from the standard
/// library's randomly keyed hasher (seeded by the operating system), the
/// time and the process.
#[must_use]
pub fn random_hex() -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut out = String::with_capacity(32);
    for k in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(k);
        h.write_u128(nanos);
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_and_keys() {
        assert_eq!(super::supported_versions()[0], super::MODERN);
        assert_eq!(super::supported_versions().len(), 4);
        let (a, b) = (super::random_hex(), super::random_hex());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }
}
