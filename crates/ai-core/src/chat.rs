//! A conversation, the same for every provider.
//!
//! The history is **append-only** (Anthropic's preserved-thinking check and
//! every provider's prompt cache depend on an unchanged prefix): the system
//! prompt and tools are fixed for a chat, and context changes arrive as new
//! messages. An assistant turn keeps the provider's own form of it
//! ([`Native`]: thinking blocks with signatures, reasoning items, thought
//! signatures) and is replayed in that form to the same provider and model;
//! to another one only its neutral parts go.

use serde_json::{Value, json};

/// Who speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The user (and tool results).
    User,
    /// The model.
    Assistant,
}

/// A part of a message.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// Text.
    Text(String),
    /// A picture (base64).
    Image {
        /// `image/png` …
        media_type: String,
        /// Base64 bytes.
        data: String,
    },
    /// The model calls a tool.
    ToolCall {
        /// The call's id (answered by a [`Part::ToolResult`] with it).
        id: String,
        /// The tool.
        name: String,
        /// Its arguments.
        input: Value,
    },
    /// A tool's answer.
    ToolResult {
        /// The call answered.
        id: String,
        /// The tool (some providers need it).
        name: String,
        /// Text and pictures.
        parts: Vec<Part>,
        /// The tool failed.
        is_error: bool,
    },
    /// What the model said of its thinking (shown, never sent back as text).
    Thinking(String),
}

/// The provider's own form of an assistant turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Native {
    /// Which wire format.
    pub kind: crate::providers::Kind,
    /// Which model wrote it.
    pub model: String,
    /// The turn as that provider sent it.
    pub value: Value,
}

/// One message.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Who.
    pub role: Role,
    /// What.
    pub parts: Vec<Part>,
    /// For an assistant turn: the provider's own form, to replay exactly.
    pub native: Option<Native>,
}

impl Message {
    /// A user message of text.
    #[must_use]
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            parts: vec![Part::Text(text.into())],
            native: None,
        }
    }

    /// An assistant message of text.
    #[must_use]
    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            parts: vec![Part::Text(text.into())],
            native: None,
        }
    }

    /// The text parts, joined.
    #[must_use]
    pub fn text(&self) -> String {
        self.parts
            .iter()
            .filter_map(|p| match p {
                Part::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("")
    }

    /// The tool calls it makes.
    pub fn tool_calls(&self) -> impl Iterator<Item = (&str, &str, &Value)> {
        self.parts.iter().filter_map(|p| match p {
            Part::ToolCall { id, name, input } => Some((id.as_str(), name.as_str(), input)),
            _ => None,
        })
    }

    /// The message as JSON (chats are saved so).
    #[must_use]
    pub fn to_json(&self) -> Value {
        let parts: Vec<Value> = self.parts.iter().map(part_json).collect();
        let mut m = json!({
            "role": match self.role { Role::User => "user", Role::Assistant => "assistant" },
            "parts": parts,
        });
        if let Some(n) = &self.native {
            m["native"] = json!({"kind": n.kind.id(), "model": n.model, "value": n.value});
        }
        m
    }

    /// A message saved with [`Message::to_json`].
    #[must_use]
    pub fn from_json(v: &Value) -> Option<Self> {
        let role = match v.get("role")?.as_str()? {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            _ => return None,
        };
        let parts = v
            .get("parts")?
            .as_array()?
            .iter()
            .filter_map(part_from_json)
            .collect();
        let native = v.get("native").and_then(|n| {
            Some(Native {
                kind: crate::providers::Kind::from_id(n.get("kind")?.as_str()?)?,
                model: n.get("model")?.as_str()?.to_owned(),
                value: n.get("value")?.clone(),
            })
        });
        Some(Self {
            role,
            parts,
            native,
        })
    }
}

fn part_json(p: &Part) -> Value {
    match p {
        Part::Text(t) => json!({"type": "text", "text": t}),
        Part::Image { media_type, data } => {
            json!({"type": "image", "media_type": media_type, "data": data})
        }
        Part::ToolCall { id, name, input } => {
            json!({"type": "tool_call", "id": id, "name": name, "input": input})
        }
        Part::ToolResult {
            id,
            name,
            parts,
            is_error,
        } => json!({
            "type": "tool_result", "id": id, "name": name, "is_error": is_error,
            "parts": parts.iter().map(part_json).collect::<Vec<_>>(),
        }),
        Part::Thinking(t) => json!({"type": "thinking", "text": t}),
    }
}

fn part_from_json(v: &Value) -> Option<Part> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    Some(match v.get("type")?.as_str()? {
        "text" => Part::Text(s("text")?),
        "image" => Part::Image {
            media_type: s("media_type")?,
            data: s("data")?,
        },
        "tool_call" => Part::ToolCall {
            id: s("id")?,
            name: s("name")?,
            input: v.get("input").cloned().unwrap_or(Value::Null),
        },
        "tool_result" => Part::ToolResult {
            id: s("id")?,
            name: s("name").unwrap_or_default(),
            parts: v
                .get("parts")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(part_from_json).collect())
                .unwrap_or_default(),
            is_error: v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        },
        "thinking" => Part::Thinking(s("text")?),
        _ => return None,
    })
}

/// A tool the model may call.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    /// Its name.
    pub name: String,
    /// What it does.
    pub description: String,
    /// Its arguments (JSON Schema, an object).
    pub schema: Value,
}

/// How hard the model thinks (providers that take it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Effort {
    /// Least.
    Low,
    /// The usual.
    #[default]
    Medium,
    /// More.
    High,
    /// More still (Anthropic `xhigh`).
    XHigh,
    /// Most.
    Max,
}

impl Effort {
    /// Every level, least first.
    pub const ALL: [Self; 5] = [Self::Low, Self::Medium, Self::High, Self::XHigh, Self::Max];

    /// The word in requests and settings.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// The level a word names.
    #[must_use]
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|e| e.id().eq_ignore_ascii_case(s.trim()))
    }
}

/// What a provider is asked.
#[derive(Debug, Clone, Copy)]
pub struct ChatRequest<'a> {
    /// The model.
    pub model: &'a str,
    /// The system prompt (fixed for the chat).
    pub system: &'a str,
    /// The conversation so far.
    pub messages: &'a [Message],
    /// The tools (fixed for the chat).
    pub tools: &'a [ToolSpec],
    /// Most tokens to write.
    pub max_output: u32,
    /// How hard to think, where the model takes it.
    pub effort: Option<Effort>,
}

/// Tokens a turn used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    /// Input tokens (not counting cache reads and writes).
    pub input: u64,
    /// Input tokens read from the provider's cache.
    pub cache_read: u64,
    /// Input tokens written to the cache.
    pub cache_write: u64,
    /// Output tokens (thinking included).
    pub output: u64,
}

impl Usage {
    /// Every input token of the request. The counts come from a provider's
    /// answer or a saved file, so the sums stop at `u64::MAX` instead of
    /// overflowing (the malformed-input harness found a panic here;
    /// docs/decisions.md, package REL-a3b).
    #[must_use]
    pub fn total_input(&self) -> u64 {
        self.input
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    /// Every token.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.total_input().saturating_add(self.output)
    }

    /// The sum of two (each count stops at `u64::MAX`).
    #[must_use]
    pub fn plus(self, o: Self) -> Self {
        Self {
            input: self.input.saturating_add(o.input),
            cache_read: self.cache_read.saturating_add(o.cache_read),
            cache_write: self.cache_write.saturating_add(o.cache_write),
            output: self.output.saturating_add(o.output),
        }
    }
}

/// Why the model stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// It finished.
    EndTurn,
    /// It wants tool results.
    ToolUse,
    /// It hit the output limit.
    MaxTokens,
    /// It declined. The turn is not an answer: nothing in it is run or
    /// kept in the conversation.
    Refusal {
        /// The provider's category, when it names one (`None` is a final
        /// value, not "not known yet").
        category: Option<String>,
        /// A model the provider recommends trying instead (Anthropic,
        /// when its own fallback model could not run).
        recommended: Option<String>,
    },
    /// Something else (the provider's word).
    Other(String),
}

/// What arrives while a turn streams.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// More text.
    Text(String),
    /// More of the thinking summary.
    Thinking(String),
    /// A tool call began.
    ToolCall {
        /// Its id.
        id: String,
        /// The tool.
        name: String,
    },
    /// A notice (retrying, falling back).
    Notice(String),
    /// The turn moves on to the next model of the fallback chain (a
    /// [`Event::Notice`] with the words follows).
    Fallback {
        /// The provider's id and the model that could not answer.
        from: (String, String),
        /// The provider's id and the model asked next.
        to: (String, String),
        /// Why, in words ("was overloaded (HTTP 529)").
        reason: String,
    },
}

/// Who answered a turn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Served {
    /// The provider's id (set by [`crate::Client::turn`]).
    pub provider: String,
    /// The model that wrote the answer.
    pub model: String,
}

/// How one attempt of a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptOutcome {
    /// It wrote the answer.
    Answered,
    /// It declined (a server-side fallback model took over, or the turn
    /// ended declined).
    Refused,
    /// It failed.
    Failed,
}

impl AttemptOutcome {
    /// The word in saved chats.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::Refused => "refused",
            Self::Failed => "failed",
        }
    }

    /// The outcome a word names.
    #[must_use]
    pub fn from_id(s: &str) -> Option<Self> {
        [Self::Answered, Self::Refused, Self::Failed]
            .into_iter()
            .find(|o| o.id() == s)
    }
}

/// One model's attempt at a turn, billed at that model's prices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// The provider's id.
    pub provider: String,
    /// The model.
    pub model: String,
    /// Its tokens.
    pub usage: Usage,
    /// How it ended.
    pub outcome: AttemptOutcome,
}

/// One rate limit as the provider reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limit {
    /// The limit.
    pub limit: u64,
    /// What is left of it.
    pub remaining: u64,
    /// When it fills again, as sent (RFC 3339 from Anthropic, `6m0s` from
    /// OpenAI; empty when not sent). Shown only: never used to schedule a
    /// retry.
    pub reset: String,
}

/// The rate limits a provider's answer reported.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RateLimits {
    /// Requests.
    pub requests: Option<Limit>,
    /// Tokens (input and output together).
    pub tokens: Option<Limit>,
    /// Input tokens.
    pub input: Option<Limit>,
    /// Output tokens.
    pub output: Option<Limit>,
}

impl RateLimits {
    /// Each limit reported, with its name.
    #[must_use]
    pub fn named(&self) -> Vec<(&'static str, &Limit)> {
        [
            ("requests", &self.requests),
            ("tokens", &self.tokens),
            ("input tokens", &self.input),
            ("output tokens", &self.output),
        ]
        .into_iter()
        .filter_map(|(n, l)| l.as_ref().map(|l| (n, l)))
        .collect()
    }

    /// The limits as one line: `requests 3990 of 4000, input tokens
    /// 1990000 of 2000000, resets 2026-12-23T10:03:10Z` (the first reset
    /// sent).
    #[must_use]
    pub fn describe(&self) -> String {
        let named = self.named();
        let mut s = named
            .iter()
            .map(|(n, l)| format!("{n} {} of {}", l.remaining, l.limit))
            .collect::<Vec<_>>()
            .join(", ");
        if let Some((_, l)) = named.iter().find(|(_, l)| !l.reset.is_empty()) {
            s.push_str(&format!(", resets {}", l.reset));
        }
        s
    }

    /// The limits that ran out (nothing left), with when they fill again:
    /// `input tokens (resets 2026-12-23T10:03:10Z)`.
    #[must_use]
    pub fn ran_out(&self) -> Vec<String> {
        self.named()
            .into_iter()
            .filter(|(_, l)| l.remaining == 0)
            .map(|(n, l)| {
                if l.reset.is_empty() {
                    n.to_owned()
                } else {
                    format!("{n} (resets {})", l.reset)
                }
            })
            .collect()
    }
}

/// A finished turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// The assistant's message.
    pub message: Message,
    /// The tokens of the attempt that wrote the message.
    pub usage: Usage,
    /// Why it stopped.
    pub stop: Stop,
    /// Who answered.
    pub served: Served,
    /// Every model's attempt, each billed at its own prices (one, unless a
    /// server-side fallback model took over).
    pub attempts: Vec<Attempt>,
    /// The rate limits the answer reported.
    pub limits: Option<RateLimits>,
}

impl Turn {
    /// A turn of `message`: the served model is the one its native form
    /// names; the provider, the attempts and the limits come later
    /// ([`Turn::settle`]).
    #[must_use]
    pub fn new(message: Message, usage: Usage, stop: Stop) -> Self {
        let model = message
            .native
            .as_ref()
            .map(|n| n.model.clone())
            .unwrap_or_default();
        Self {
            message,
            usage,
            stop,
            served: Served {
                provider: String::new(),
                model,
            },
            attempts: Vec::new(),
            limits: None,
        }
    }

    /// Name the provider that answered (and the model asked for, when the
    /// answer named none); a turn without attempts gets one: the answering
    /// attempt with the turn's own tokens.
    pub fn settle(&mut self, provider: &str, asked_model: &str) {
        self.served.provider = provider.to_owned();
        if self.served.model.is_empty() {
            self.served.model = asked_model.to_owned();
        }
        if self.attempts.is_empty() {
            self.attempts.push(Attempt {
                provider: provider.to_owned(),
                model: self.served.model.clone(),
                usage: self.usage,
                outcome: if matches!(self.stop, Stop::Refusal { .. }) {
                    AttemptOutcome::Refused
                } else {
                    AttemptOutcome::Answered
                },
            });
        }
        for a in &mut self.attempts {
            if a.provider.is_empty() {
                a.provider = provider.to_owned();
            }
        }
    }

    /// Every token billed: the attempts together (the turn's own tokens
    /// when it has none).
    #[must_use]
    pub fn billed(&self) -> Usage {
        if self.attempts.is_empty() {
            self.usage
        } else {
            self.attempts
                .iter()
                .fold(Usage::default(), |s, a| s.plus(a.usage))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_as_json() {
        let m = Message {
            role: Role::Assistant,
            parts: vec![
                Part::Thinking("why".into()),
                Part::Text("ok".into()),
                Part::ToolCall {
                    id: "t1".into(),
                    name: "find".into(),
                    input: json!({"text": "table"}),
                },
            ],
            native: Some(Native {
                kind: crate::providers::Kind::Anthropic,
                model: "m".into(),
                value: json!([{"type": "text", "text": "ok"}]),
            }),
        };
        assert_eq!(Message::from_json(&m.to_json()).unwrap(), m);
        let r = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "t1".into(),
                name: "find".into(),
                parts: vec![
                    Part::Text("Table".into()),
                    Part::Image {
                        media_type: "image/png".into(),
                        data: "AAAA".into(),
                    },
                ],
                is_error: false,
            }],
            native: None,
        };
        assert_eq!(Message::from_json(&r.to_json()).unwrap(), r);
        assert_eq!(m.tool_calls().count(), 1);
        assert_eq!(Effort::from_id("XHigh"), Some(Effort::XHigh));
    }
}
