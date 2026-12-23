//! The protocol: what a request asks and what is answered, for both spec
//! generations.
//!
//! - A request whose `_meta` carries
//!   `io.modelcontextprotocol/protocolVersion` is a **2026-07-28**
//!   request: stateless, validated on its own, answered with a
//!   `resultType`; a tool that needs the user's input answers
//!   `input_required`, and the client calls again with `inputResponses`.
//! - Otherwise it belongs to the **2025** handshake: `initialize` agrees a
//!   version (the client's when it is one of [`crate::LEGACY`], else the
//!   newest of them, as the 2025 specs say) and keeps the client's
//!   capabilities; a tool that needs input is asked through
//!   `elicitation/create` requests to the client, when the transport can
//!   carry them ([`Peer`]).

use crate::rpc::{self, Incoming};
use crate::{LEGACY, MODERN, code, meta};
use serde_json::{Map, Value, json};

/// Who the server is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    /// A machine name (`openstation`).
    pub name: String,
    /// A display name.
    pub title: String,
    /// The program's version.
    pub version: String,
    /// One sentence.
    pub description: String,
    /// How to use it, for the client's model (its system prompt).
    pub instructions: String,
}

impl ServerInfo {
    fn implementation(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "version": self.version,
            "description": self.description,
        })
    }
}

/// A tool call, as the handler sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// The tool's name.
    pub name: String,
    /// Its arguments.
    pub arguments: Map<String, Value>,
    /// The user's answers to questions asked for this call, by question
    /// key: each an elicitation result (`{"action":"accept","content":{…}}`,
    /// `decline`, `cancel`).
    pub answers: Map<String, Value>,
    /// The client can put questions to the user (it declared elicitation
    /// and the transport carries it): [`ToolReply::Ask`] is delivered.
    pub can_ask: bool,
    /// The client's name, as it gave it.
    pub client: String,
}

impl ToolCall {
    /// The answer to the question `key`, when the user accepted it: its
    /// content.
    #[must_use]
    pub fn accepted(&self, key: &str) -> Option<&Map<String, Value>> {
        let a = self.answers.get(key)?;
        (a.get("action").and_then(Value::as_str) == Some("accept"))
            .then(|| a.get("content").and_then(Value::as_object))
            .flatten()
    }

    /// The user turned the question `key` down (declined or cancelled).
    #[must_use]
    pub fn refused(&self, key: &str) -> bool {
        self.answers
            .get(key)
            .and_then(|a| a.get("action"))
            .and_then(Value::as_str)
            .is_some_and(|a| a != "accept")
    }
}

/// A question for the user, as a form (an elicitation `requestedSchema`:
/// a flat object of strings, numbers, booleans and choices).
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// Its key: the answer comes back under it.
    pub key: String,
    /// What is asked.
    pub message: String,
    /// The form.
    pub schema: Value,
}

/// What a tool returns.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    /// Content blocks (`text`, `image`).
    pub content: Vec<Value>,
    /// The same as structured data, when the tool has an output schema.
    pub structured: Option<Value>,
    /// The tool failed (a tool error, not a protocol error).
    pub is_error: bool,
}

impl ToolResult {
    /// A text result.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": text.into()})],
            structured: None,
            is_error: false,
        }
    }

    /// A failed call, saying why.
    #[must_use]
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::text(text)
        }
    }

    /// With structured content.
    #[must_use]
    pub fn with_structured(mut self, v: Value) -> Self {
        self.structured = Some(v);
        self
    }

    /// With a PNG picture after the text.
    #[must_use]
    pub fn with_png(mut self, png: &[u8]) -> Self {
        self.content.push(json!({
            "type": "image",
            "data": crate::b64::encode(png),
            "mimeType": "image/png",
        }));
        self
    }

    /// The `CallToolResult` object.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("content".to_owned(), Value::Array(self.content.clone()));
        if let Some(s) = &self.structured {
            m.insert("structuredContent".to_owned(), s.clone());
        }
        m.insert("isError".to_owned(), json!(self.is_error));
        Value::Object(m)
    }
}

/// What the handler answers a tool call.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolReply {
    /// Done (or failed as a tool).
    Done(ToolResult),
    /// The user must answer these first (only when
    /// [`ToolCall::can_ask`]); the call comes again with the answers.
    Ask(Vec<Question>),
    /// There is no tool of that name.
    Unknown,
}

/// The application: its tools, resources and prompts.
pub trait Handler {
    /// Who the server is.
    fn info(&self) -> ServerInfo;
    /// Every tool (`Tool` objects), in a fixed order.
    fn tools(&mut self) -> Vec<Value>;
    /// Run a tool.
    fn call_tool(&mut self, call: &ToolCall) -> ToolReply;
    /// Every resource (`Resource` objects).
    fn resources(&mut self) -> Vec<Value> {
        Vec::new()
    }
    /// Every resource template.
    fn resource_templates(&mut self) -> Vec<Value> {
        Vec::new()
    }
    /// A resource's contents; `None` when there is no such resource.
    fn read_resource(&mut self, uri: &str) -> Option<Vec<Value>> {
        let _ = uri;
        None
    }
    /// Every prompt.
    fn prompts(&mut self) -> Vec<Value> {
        Vec::new()
    }
    /// A prompt's messages (`GetPromptResult`).
    ///
    /// # Errors
    /// Why not: no such prompt, or a required argument missing.
    fn get_prompt(&mut self, name: &str, args: &Map<String, Value>) -> Result<Value, String> {
        let _ = args;
        Err(format!("there is no prompt {name}"))
    }
}

/// The other side, for requests this side sends (2025 elicitation).
pub trait Peer {
    /// This transport can carry a request to the client and its answer.
    fn can_request(&self) -> bool;
    /// Send a request and wait for its answer.
    ///
    /// # Errors
    /// The transport cannot, the client answered with an error, or the
    /// connection ended.
    fn request(&mut self, method: &str, params: Value) -> Result<Value, String>;
}

/// A transport that carries no requests to the client (HTTP without a
/// stream).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPeer;

impl Peer for NoPeer {
    fn can_request(&self) -> bool {
        false
    }

    fn request(&mut self, _: &str, _: Value) -> Result<Value, String> {
        Err("this connection cannot carry questions to the client".to_owned())
    }
}

/// A protocol error.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    /// Its code ([`crate::code`]).
    pub code: i64,
    /// One sentence.
    pub message: String,
    /// More, when there is.
    pub data: Option<Value>,
}

impl RpcError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: code::INVALID_PARAMS,
            message: message.into(),
            data: None,
        }
    }

    fn unsupported(requested: &str) -> Self {
        Self {
            code: code::UNSUPPORTED_VERSION,
            message: "Unsupported protocol version".to_owned(),
            data: Some(json!({
                "supported": crate::supported_versions(),
                "requested": requested,
            })),
        }
    }

    fn no_method(method: &str) -> Self {
        Self {
            code: code::METHOD_NOT_FOUND,
            message: format!("Method not found: {method}"),
            data: None,
        }
    }
}

/// How a request is to be answered.
#[derive(Debug, Clone, PartialEq)]
enum Era {
    /// 2026-07-28, with the client's capabilities and name from `_meta`.
    Modern { caps: Value, client: String },
    /// The 2025 handshake.
    Legacy,
}

/// How long a list stays valid in a client's cache (2026-07-28
/// `ttlMs`): the tools change only when extensions do.
const LIST_TTL_MS: u64 = 30_000;

/// Most question rounds for one tool call.
const MAX_ROUNDS: usize = 6;

/// One client's conversation with the server: for 2025 clients, what
/// `initialize` agreed; 2026-07-28 requests need nothing kept.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    legacy: Option<String>,
    caps: Value,
    client: String,
}

impl Session {
    /// A conversation not started yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The 2025 version `initialize` agreed, if it was called.
    #[must_use]
    pub fn legacy_version(&self) -> Option<&str> {
        self.legacy.as_deref()
    }

    /// The client's name, as it gave it in `initialize`.
    #[must_use]
    pub fn client_name(&self) -> &str {
        &self.client
    }

    /// Handle one message: the response to send, if it needs one.
    pub fn handle(
        &mut self,
        msg: Incoming,
        handler: &mut dyn Handler,
        peer: &mut dyn Peer,
    ) -> Option<Value> {
        match msg {
            Incoming::Request { id, method, params } => {
                Some(match self.request(&method, &params, handler, peer) {
                    Ok(r) => rpc::result(&id, r),
                    Err(e) => rpc::error(&id, e.code, &e.message, e.data),
                })
            }
            // `initialized`, `cancelled` (the call it names has already
            // been answered: one at a time), progress: nothing to answer.
            // A response: a late answer to a question given up on.
            Incoming::Notification { .. } | Incoming::Response { .. } => None,
        }
    }

    /// Answer one request.
    ///
    /// # Errors
    /// The protocol error to send.
    pub fn request(
        &mut self,
        method: &str,
        params: &Value,
        handler: &mut dyn Handler,
        peer: &mut dyn Peer,
    ) -> Result<Value, RpcError> {
        if method == "initialize" {
            return Ok(self.initialize(params, handler));
        }
        if method == "ping" {
            return Ok(json!({}));
        }
        let era = era_of(params, method)?;
        let modern = matches!(era, Era::Modern { .. });
        let info = handler.info();
        let (out, ttl) = match method {
            "server/discover" if modern => (
                json!({
                    "supportedVersions": [MODERN],
                    "capabilities": capabilities(),
                    "instructions": info.instructions,
                }),
                Some(LIST_TTL_MS),
            ),
            "tools/list" => (json!({"tools": handler.tools()}), Some(LIST_TTL_MS)),
            "tools/call" => (self.call_tool(params, &era, handler, peer)?, None),
            "resources/list" => (json!({"resources": handler.resources()}), Some(LIST_TTL_MS)),
            "resources/templates/list" => (
                json!({"resourceTemplates": handler.resource_templates()}),
                Some(LIST_TTL_MS),
            ),
            "resources/read" => {
                let uri = params
                    .get("uri")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid("resources/read needs uri"))?;
                match handler.read_resource(uri) {
                    Some(contents) => (json!({"contents": contents}), Some(0)),
                    None => {
                        return Err(RpcError {
                            code: if modern {
                                code::INVALID_PARAMS
                            } else {
                                code::RESOURCE_NOT_FOUND_2025
                            },
                            message: "Resource not found".to_owned(),
                            data: Some(json!({"uri": uri})),
                        });
                    }
                }
            }
            "prompts/list" => (json!({"prompts": handler.prompts()}), Some(LIST_TTL_MS)),
            "prompts/get" => {
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid("prompts/get needs name"))?;
                let args = params
                    .get("arguments")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                (
                    handler.get_prompt(name, &args).map_err(RpcError::invalid)?,
                    None,
                )
            }
            // 2025: the client may set a log level; nothing is logged to
            // it, so there is nothing to change.
            "logging/setLevel" if !modern => (json!({}), None),
            _ => return Err(RpcError::no_method(method)),
        };
        Ok(if modern {
            finish_modern(out, ttl, &info)
        } else {
            out
        })
    }

    fn initialize(&mut self, params: &Value, handler: &mut dyn Handler) -> Value {
        let asked = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("");
        // The 2025 specs: answer the client's version when it is spoken
        // here, otherwise another one (the newest), not an error.
        let version = LEGACY
            .iter()
            .find(|v| **v == asked)
            .copied()
            .unwrap_or(LEGACY[0]);
        self.legacy = Some(version.to_owned());
        self.caps = params
            .get("capabilities")
            .cloned()
            .unwrap_or_else(|| json!({}));
        self.client = params
            .get("clientInfo")
            .and_then(|c| c.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let info = handler.info();
        json!({
            "protocolVersion": version,
            "capabilities": capabilities(),
            "serverInfo": info.implementation(),
            "instructions": info.instructions,
        })
    }

    fn call_tool(
        &mut self,
        params: &Value,
        era: &Era,
        handler: &mut dyn Handler,
        peer: &mut dyn Peer,
    ) -> Result<Value, RpcError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid("tools/call needs name"))?
            .to_owned();
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Err(RpcError::invalid("arguments must be an object")),
        };
        let mut call = match era {
            Era::Modern { caps, client } => {
                // Answers of earlier rounds (signed), then this round's.
                let mut answers = match params.get("requestState").and_then(Value::as_str) {
                    Some(s) => crate::sign::open(s).ok_or_else(|| {
                        RpcError::invalid("requestState was not made by this server (ask again)")
                    })?,
                    None => Map::new(),
                };
                if let Some(r) = params.get("inputResponses").and_then(Value::as_object) {
                    answers.extend(r.clone());
                }
                ToolCall {
                    name: name.clone(),
                    arguments,
                    answers,
                    can_ask: caps.get("elicitation").is_some(),
                    client: client.clone(),
                }
            }
            Era::Legacy => ToolCall {
                name: name.clone(),
                arguments,
                answers: Map::new(),
                can_ask: self.caps.get("elicitation").is_some() && peer.can_request(),
                client: self.client.clone(),
            },
        };
        let modern = matches!(era, Era::Modern { .. });
        // 2025-11-25 names the form mode; older clients know no modes.
        let with_mode = modern || self.legacy.as_deref().is_some_and(|v| v >= "2025-11-25");
        for _ in 0..MAX_ROUNDS {
            match handler.call_tool(&call) {
                ToolReply::Unknown => {
                    return Err(RpcError::invalid(format!("Unknown tool: {name}")));
                }
                ToolReply::Done(r) => return Ok(r.to_json()),
                ToolReply::Ask(questions) => {
                    if modern && call.can_ask {
                        let mut requests = Map::new();
                        for q in &questions {
                            requests.insert(
                                q.key.clone(),
                                json!({
                                    "method": "elicitation/create",
                                    "params": elicit_params(q, true),
                                }),
                            );
                        }
                        let mut out = json!({
                            "resultType": "input_required",
                            "inputRequests": requests,
                        });
                        if !call.answers.is_empty() {
                            out["requestState"] = json!(crate::sign::seal(&call.answers));
                        }
                        return Ok(out);
                    }
                    if !call.can_ask {
                        return Ok(ToolResult::error(asked_as_text(&questions)).to_json());
                    }
                    for q in questions {
                        match peer.request("elicitation/create", elicit_params(&q, with_mode)) {
                            Ok(answer) => {
                                call.answers.insert(q.key, answer);
                            }
                            Err(e) => {
                                return Ok(ToolResult::error(format!(
                                    "Could not ask the user ({e}). {}",
                                    asked_as_text(std::slice::from_ref(&q))
                                ))
                                .to_json());
                            }
                        }
                    }
                }
            }
        }
        Ok(ToolResult::error("The question was asked too many times; nothing was done.").to_json())
    }
}

/// The era of a request: 2026-07-28 when its `_meta` names a version.
fn era_of(params: &Value, method: &str) -> Result<Era, RpcError> {
    let meta_obj = params.get("_meta");
    let Some(version) = meta_obj
        .and_then(|m| m.get(meta::VERSION))
        .and_then(Value::as_str)
    else {
        if method == "server/discover" {
            return Err(RpcError::invalid(format!(
                "server/discover needs _meta with {} and {}",
                meta::VERSION,
                meta::CAPABILITIES
            )));
        }
        return Ok(Era::Legacy);
    };
    if version != MODERN {
        return Err(RpcError::unsupported(version));
    }
    let caps = meta_obj
        .and_then(|m| m.get(meta::CAPABILITIES))
        .cloned()
        .ok_or_else(|| RpcError::invalid(format!("_meta needs {}", meta::CAPABILITIES)))?;
    let client = meta_obj
        .and_then(|m| m.get(meta::CLIENT_INFO))
        .and_then(|c| c.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Ok(Era::Modern { caps, client })
}

/// What the server offers.
fn capabilities() -> Value {
    json!({
        "tools": {"listChanged": false},
        "resources": {},
        "prompts": {},
    })
}

/// A 2026-07-28 result: its `resultType`, how long a list may be cached
/// (`ttlMs`, private to this client), and who answered.
fn finish_modern(mut out: Value, ttl: Option<u64>, info: &ServerInfo) -> Value {
    if let Value::Object(m) = &mut out {
        m.entry("resultType".to_owned())
            .or_insert_with(|| json!("complete"));
        if let Some(t) = ttl {
            m.insert("ttlMs".to_owned(), json!(t));
            m.insert("cacheScope".to_owned(), json!("private"));
        }
        m.insert(
            "_meta".to_owned(),
            json!({ meta::SERVER_INFO: {"name": info.name, "version": info.version} }),
        );
    }
    out
}

/// The `elicitation/create` parameters of a question.
fn elicit_params(q: &Question, with_mode: bool) -> Value {
    let mut p = Map::new();
    if with_mode {
        p.insert("mode".to_owned(), json!("form"));
    }
    p.insert("message".to_owned(), json!(q.message));
    p.insert("requestedSchema".to_owned(), q.schema.clone());
    Value::Object(p)
}

/// Questions a client cannot put to the user, as text for its model.
fn asked_as_text(questions: &[Question]) -> String {
    let mut s = String::from(
        "The user's input is needed first. Ask the user, then call again with the answer as an argument:",
    );
    for q in questions {
        s.push_str("\n- ");
        s.push_str(&q.message);
        if let Some(props) = q.schema.get("properties").and_then(Value::as_object) {
            for (k, v) in props {
                s.push_str(&format!("\n  {k}"));
                if let Some(e) = v.get("enum").and_then(Value::as_array) {
                    let words: Vec<String> = e
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                    s.push_str(&format!(": one of {}", words.join(", ")));
                }
            }
        }
    }
    s
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// One plain tool and one that asks which colour.
    struct Toy;

    impl Handler for Toy {
        fn info(&self) -> ServerInfo {
            ServerInfo {
                name: "toy".into(),
                title: "Toy".into(),
                version: "1".into(),
                description: "a test".into(),
                instructions: "use it".into(),
            }
        }
        fn tools(&mut self) -> Vec<Value> {
            vec![json!({"name": "echo", "inputSchema": {"type": "object"}})]
        }
        fn call_tool(&mut self, call: &ToolCall) -> ToolReply {
            match call.name.as_str() {
                "echo" => ToolReply::Done(ToolResult::text("echo")),
                // Two questions, one after the other.
                "two" => match (call.accepted("a"), call.accepted("b")) {
                    (Some(a), Some(b)) => ToolReply::Done(ToolResult::text(format!(
                        "{}{}",
                        a["v"].as_str().unwrap_or("?"),
                        b["v"].as_str().unwrap_or("?")
                    ))),
                    (None, _) => ToolReply::Ask(vec![Question {
                        key: "a".into(),
                        message: "A?".into(),
                        schema: json!({"type": "object"}),
                    }]),
                    (Some(_), None) => ToolReply::Ask(vec![Question {
                        key: "b".into(),
                        message: "B?".into(),
                        schema: json!({"type": "object"}),
                    }]),
                },
                "paint" => {
                    if call.refused("colour") {
                        return ToolReply::Done(ToolResult::error("declined"));
                    }
                    match call.accepted("colour") {
                        Some(c) => ToolReply::Done(ToolResult::text(format!(
                            "painted {}",
                            c["colour"].as_str().unwrap_or("?")
                        ))),
                        None if call.can_ask => ToolReply::Ask(vec![Question {
                            key: "colour".into(),
                            message: "Which colour?".into(),
                            schema: json!({"type": "object", "properties": {"colour": {"type": "string", "enum": ["red", "blue"]}}, "required": ["colour"]}),
                        }]),
                        None => ToolReply::Done(ToolResult::error("say which colour")),
                    }
                }
                _ => ToolReply::Unknown,
            }
        }
        fn read_resource(&mut self, uri: &str) -> Option<Vec<Value>> {
            (uri == "toy://a").then(|| vec![json!({"uri": uri, "text": "a"})])
        }
    }

    /// A client that answers every question with "blue".
    struct Blue(usize);

    impl Peer for Blue {
        fn can_request(&self) -> bool {
            true
        }
        fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
            assert_eq!(method, "elicitation/create");
            assert!(params["requestedSchema"].is_object());
            self.0 += 1;
            Ok(json!({"action": "accept", "content": {"colour": "blue"}}))
        }
    }

    fn modern(extra: Value) -> Value {
        let mut p = json!({"_meta": {
            meta::VERSION: MODERN,
            meta::CAPABILITIES: {"elicitation": {"form": {}}},
            meta::CLIENT_INFO: {"name": "t", "version": "1"},
        }});
        if let (Value::Object(m), Value::Object(e)) = (&mut p, extra) {
            m.extend(e);
        }
        p
    }

    #[test]
    fn the_2025_handshake_agrees_a_version_and_asks_through_the_client() {
        let mut s = Session::new();
        let r = s
            .request(
                "initialize",
                &json!({"protocolVersion": "2025-06-18", "capabilities": {"elicitation": {}}, "clientInfo": {"name": "Old"}}),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap();
        assert_eq!(r["protocolVersion"], "2025-06-18");
        assert_eq!(r["serverInfo"]["name"], "toy");
        assert_eq!(s.client_name(), "Old");
        // An unknown version gets the newest spoken, not an error.
        let r = Session::new()
            .request(
                "initialize",
                &json!({"protocolVersion": "2024-11-05"}),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap();
        assert_eq!(r["protocolVersion"], LEGACY[0]);
        // Lists have no resultType in 2025.
        let l = s
            .request("tools/list", &json!({}), &mut Toy, &mut NoPeer)
            .unwrap();
        assert_eq!(l["tools"][0]["name"], "echo");
        assert!(l.get("resultType").is_none());
        // A question goes to the client and the call completes.
        let mut blue = Blue(0);
        let r = s
            .request("tools/call", &json!({"name": "paint"}), &mut Toy, &mut blue)
            .unwrap();
        assert_eq!(blue.0, 1);
        assert_eq!(r["content"][0]["text"], "painted blue");
        // Without a transport for questions, the tool says what it needs.
        let r = s
            .request(
                "tools/call",
                &json!({"name": "paint"}),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap();
        assert_eq!(r["isError"], true);
        // Unknown tools are protocol errors; a missing resource is -32002.
        let e = s
            .request(
                "tools/call",
                &json!({"name": "nope"}),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap_err();
        assert_eq!(e.code, code::INVALID_PARAMS);
        let e = s
            .request(
                "resources/read",
                &json!({"uri": "toy://b"}),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap_err();
        assert_eq!(e.code, code::RESOURCE_NOT_FOUND_2025);
    }

    #[test]
    fn answers_of_earlier_rounds_come_back_signed() {
        let mut s = Session::new();
        let r1 = s
            .request(
                "tools/call",
                &modern(json!({"name": "two"})),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap();
        assert!(r1.get("requestState").is_none(), "nothing answered yet");
        let r2 = s
            .request(
                "tools/call",
                &modern(json!({"name": "two", "inputResponses": {"a": {"action": "accept", "content": {"v": "x"}}}})),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap();
        assert_eq!(r2["resultType"], "input_required");
        assert!(r2["inputRequests"].get("b").is_some());
        let state = r2["requestState"].as_str().unwrap().to_owned();
        // The client sends only this round's answer, with the state.
        let r3 = s
            .request(
                "tools/call",
                &modern(json!({"name": "two", "requestState": state, "inputResponses": {"b": {"action": "accept", "content": {"v": "y"}}}})),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap();
        assert_eq!(r3["content"][0]["text"], "xy");
        // A state this server did not sign is refused.
        let e = s
            .request(
                "tools/call",
                &modern(json!({"name": "two", "requestState": "e30.AAAA"})),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap_err();
        assert_eq!(e.code, code::INVALID_PARAMS);
    }

    #[test]
    fn a_2026_request_stands_alone_and_asks_by_input_required() {
        let mut s = Session::new();
        let d = s
            .request("server/discover", &modern(json!({})), &mut Toy, &mut NoPeer)
            .unwrap();
        assert_eq!(d["resultType"], "complete");
        assert_eq!(d["supportedVersions"][0], MODERN);
        assert_eq!(d["instructions"], "use it");
        assert_eq!(d["_meta"][meta::SERVER_INFO]["name"], "toy");
        let l = s
            .request("tools/list", &modern(json!({})), &mut Toy, &mut NoPeer)
            .unwrap();
        assert_eq!(l["ttlMs"], LIST_TTL_MS);
        assert_eq!(l["cacheScope"], "private");
        // Input required, then the retry with the answer.
        let r = s
            .request(
                "tools/call",
                &modern(json!({"name": "paint"})),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap();
        assert_eq!(r["resultType"], "input_required");
        let req = &r["inputRequests"]["colour"];
        assert_eq!(req["method"], "elicitation/create");
        assert_eq!(req["params"]["mode"], "form");
        let r = s
            .request(
                "tools/call",
                &modern(json!({"name": "paint", "inputResponses": {"colour": {"action": "accept", "content": {"colour": "red"}}}})),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap();
        assert_eq!(r["resultType"], "complete");
        assert_eq!(r["content"][0]["text"], "painted red");
        let r = s
            .request(
                "tools/call",
                &modern(
                    json!({"name": "paint", "inputResponses": {"colour": {"action": "decline"}}}),
                ),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap();
        assert_eq!(r["isError"], true);
        // Wrong version, missing capabilities, missing resource, no method.
        let e = s
            .request(
                "tools/list",
                &json!({"_meta": {meta::VERSION: "1900-01-01", meta::CAPABILITIES: {}}}),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap_err();
        assert_eq!(e.code, code::UNSUPPORTED_VERSION);
        assert_eq!(e.data.unwrap()["requested"], "1900-01-01");
        let e = s
            .request(
                "tools/list",
                &json!({"_meta": {meta::VERSION: MODERN}}),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap_err();
        assert_eq!(e.code, code::INVALID_PARAMS);
        let e = s
            .request(
                "resources/read",
                &modern(json!({"uri": "toy://b"})),
                &mut Toy,
                &mut NoPeer,
            )
            .unwrap_err();
        assert_eq!(e.code, code::INVALID_PARAMS);
        let e = s
            .request("nope/nope", &modern(json!({})), &mut Toy, &mut NoPeer)
            .unwrap_err();
        assert_eq!(e.code, code::METHOD_NOT_FOUND);
        let e = s
            .request("server/discover", &json!({}), &mut Toy, &mut NoPeer)
            .unwrap_err();
        assert_eq!(e.code, code::INVALID_PARAMS);
    }
}
