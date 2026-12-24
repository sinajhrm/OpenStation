//! The sent-data log (M8-2a7): one JSON line for each request the
//! assistant sends to a provider, so the user can see what left the
//! computer and where it went. Kept beside the chat as
//! `ai-chats/<chat id>.sent.jsonl` (in memory when chats are not kept),
//! at most [`MAX_BYTES`] a chat, the oldest lines dropped first.
//!
//! A line holds when, the chat, the provider (its id, wire format, host,
//! whether it is on this computer), the model, the request's size in bytes,
//! how many messages it carries, what it adds after the model's last answer
//! (each message's role, its text cut at [`TEXT_CHARS`] characters, the
//! byte sizes of its pictures, never the pictures) and how many tools it
//! declares. Never a header, never the address's path or query (the host is
//! read from [`ai_core::http::HttpRequest::redacted`]), and every text goes
//! through [`ai_core::secrets::Redactor::scrub_json`] in [`append`], the one
//! writer. Rules and sources: docs/decisions.md, package M8-2a7.
//!
//! The line is written by [`Logged`], a transport around the session's own:
//! in the request's worker, immediately before each provider request goes
//! to the transport (a retry or a fallback model's attempt is a request of
//! its own and has its line). Sign-in requests are not provider requests
//! and have none.

use ai_core::chat::{Message, Part, Role};
use ai_core::http::{HttpError, HttpHead, HttpRequest, Transport};
use ai_core::providers::Provider;
use mcp::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

/// Most bytes of a chat's log; past it the oldest lines are dropped.
// ASSUMPTION: an OpenStation choice (brief m8-s2, its risks: "cap per chat at
// 5 MB (oldest lines dropped)"), "MB" read as 1 000 000 bytes as the other
// limits of the assistant read it.
pub const MAX_BYTES: usize = 5_000_000;

/// Most characters of a message's text a line keeps (brief m8-s2: "text
/// (first 2 000 chars)").
pub const TEXT_CHARS: usize = 2_000;

/// Where a chat's log is kept in the chats' folder.
#[must_use]
pub fn path(dir: &Path, chat: &str) -> PathBuf {
    dir.join(format!("{chat}.sent.jsonl"))
}

/// The lines of a kept chat's log (none when it has none).
#[must_use]
pub fn read(dir: &Path, chat: &str) -> Vec<String> {
    std::fs::read_to_string(path(dir, chat))
        .map(|t| {
            t.lines()
                .filter(|l| !l.trim().is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Default)]
struct Sink {
    /// The file (none: in memory).
    file: Option<PathBuf>,
    /// The lines, when kept in memory.
    memory: Vec<String>,
}

/// One chat's log: its file, or its lines in memory. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct SentLog(Arc<Mutex<Sink>>);

impl SentLog {
    /// The log of `chat`, in `dir` (the chats' folder; none: in memory).
    #[must_use]
    pub fn for_chat(dir: Option<&Path>, chat: &str) -> Self {
        Self(Arc::new(Mutex::new(Sink {
            file: dir.map(|d| path(d, chat)),
            memory: Vec::new(),
        })))
    }

    fn sink(&self) -> std::sync::MutexGuard<'_, Sink> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Its lines, the oldest first.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let sink = self.sink();
        match &sink.file {
            Some(f) => std::fs::read_to_string(f)
                .map(|t| {
                    t.lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            None => sink.memory.clone(),
        }
    }
}

/// Write one line: `entry` scrubbed of every secret registered in this run,
/// then kept (the file's oldest lines dropped past [`MAX_BYTES`]). A file
/// that cannot be written loses the line, never the request (said in the
/// run's log, without the path).
pub fn append(log: &SentLog, mut entry: Value) {
    ai_core::secrets::Redactor::scrub_json(&mut entry);
    let line = entry.to_string();
    let mut sink = log.sink();
    match sink.file.clone() {
        None => {
            sink.memory.push(line);
            trim(&mut sink.memory);
        }
        Some(f) => {
            if let Err(e) = append_to_file(&f, &line) {
                log::warn!(target: "ai", "a line of the sent-data log was not written ({})", e.kind());
            }
        }
    }
}

/// Drop the oldest lines until the rest are at most [`MAX_BYTES`] (each
/// with its line end).
fn trim(lines: &mut Vec<String>) {
    let mut total: usize = lines.iter().map(|l| l.len() + 1).sum();
    let mut drop = 0;
    while total > MAX_BYTES && drop < lines.len() {
        total -= lines[drop].len() + 1;
        drop += 1;
    }
    lines.drain(..drop);
}

fn append_to_file(f: &Path, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(f)?;
    writeln!(file, "{line}")?;
    drop(file);
    if std::fs::metadata(f).map(|m| m.len()).unwrap_or(0) > MAX_BYTES as u64 {
        let mut lines: Vec<String> = std::fs::read_to_string(f)?
            .lines()
            .map(str::to_owned)
            .collect();
        trim(&mut lines);
        let mut text = lines.join("\n");
        text.push('\n');
        std::fs::write(f, text)?;
    }
    Ok(())
}

/// A provider of the request's chain, as its lines name it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    id: String,
    kind: String,
    host: String,
    local: bool,
    model: String,
}

/// What one request of a chat carries, made before its worker starts: the
/// part of every line that does not depend on which provider of the chain
/// is asked.
#[derive(Debug, Clone)]
pub struct Request {
    chat: String,
    job: &'static str,
    chain: Vec<Entry>,
    messages: usize,
    new: Vec<Value>,
    tools: usize,
}

impl Request {
    /// A request of `chat` (`job`: `turn` or `summary`) over `chain`, with
    /// `history` and `tools` as sent.
    #[must_use]
    pub fn new(
        chat: &str,
        job: &'static str,
        chain: &[Provider],
        history: &[Message],
        tools: usize,
    ) -> Self {
        Self {
            chat: chat.to_owned(),
            job,
            chain: chain
                .iter()
                .map(|p| Entry {
                    id: p.id.clone(),
                    kind: p.kind.id().to_owned(),
                    host: ai_core::http::error_host(&p.base_url),
                    local: p.is_local(),
                    model: p.model.clone(),
                })
                .collect(),
            messages: history.len(),
            new: added(history),
            tools,
        }
    }

    /// The line of `req`, one of this request's provider requests.
    #[must_use]
    pub fn line(&self, req: &HttpRequest) -> Value {
        // The host from the address with its secrets hidden: never a path
        // or a query.
        let host = ai_core::http::error_host(&req.redacted().url);
        let body = std::str::from_utf8(&req.body).unwrap_or_default();
        let same_host: Vec<&Entry> = self.chain.iter().filter(|e| e.host == host).collect();
        // The chain's provider on that host whose model the request names
        // (in its body or its address), else the first on that host.
        let named = |e: &&Entry| {
            !e.model.is_empty()
                && (req.url.contains(&e.model) || body.contains(&format!("\"{}\"", e.model)))
        };
        let entry = same_host
            .iter()
            .find(|e| named(e))
            .or_else(|| same_host.first())
            .copied();
        json!({
            "at": ai_core::usage::now(),
            "chat": self.chat,
            "job": self.job,
            "provider": entry.map_or("", |e| e.id.as_str()),
            "kind": entry.map_or("", |e| e.kind.as_str()),
            "host": host,
            "local": entry.is_some_and(|e| e.local),
            "model": entry.map_or("", |e| e.model.as_str()),
            "bytes": req.body.len(),
            "messages": self.messages,
            "new": self.new,
            "tools": self.tools,
        })
    }
}

/// What a request adds after the model's last answer: the messages at the
/// end of the history that are not the model's (the user's words, the
/// results of the last round, a summary's request), each with its role,
/// its text cut at [`TEXT_CHARS`] characters and its pictures' sizes.
fn added(history: &[Message]) -> Vec<Value> {
    let from = history
        .iter()
        .rposition(|m| m.role == Role::Assistant)
        .map_or(0, |i| i + 1);
    history[from..].iter().map(message_line).collect()
}

fn message_line(m: &Message) -> Value {
    let mut text = String::new();
    let mut images = Vec::new();
    let mut put = |t: &str| {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(t);
    };
    for p in &m.parts {
        match p {
            Part::Text(t) => put(t),
            Part::Image { data, .. } => images.push(image_bytes(data)),
            Part::ToolCall { name, input, .. } => put(&format!("[call {name} {input}]")),
            Part::ToolResult { name, parts, .. } => {
                put(&format!("[result of {name}]"));
                for q in parts {
                    match q {
                        Part::Image { data, .. } => images.push(image_bytes(data)),
                        other => {
                            if let Some(t) = other.neutral_text() {
                                put(&t);
                            }
                        }
                    }
                }
            }
            Part::ToolRefs(names) => put(&ai_core::chat::tool_refs_text(names)),
            Part::Thinking(_) => {}
        }
    }
    let shown: String = text.chars().take(TEXT_CHARS).collect();
    json!({
        "role": match m.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        },
        "text": shown,
        "images": images,
    })
}

/// The bytes of a picture sent as base64 text.
fn image_bytes(b64: &str) -> usize {
    let s = b64.trim_end_matches('=').len();
    s * 3 / 4
}

/// The session's transport, writing a line of the log before each provider
/// request of one request goes on.
pub struct Logged {
    /// The transport the request goes through.
    pub inner: Arc<dyn Transport>,
    /// The chat's log.
    pub log: SentLog,
    /// What the request carries.
    pub request: Request,
}

impl Transport for Logged {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        if req.purpose == netguard::Purpose::AiProvider {
            append(&self.log, self.request.line(req));
        }
        self.inner.send(req, sink, cancel)
    }
}

/// The readable rows of a log's lines (`ai.sent`), the oldest first:
/// `2026-12-24T10:00:00Z anthropic (claude-opus-5-5) at api.anthropic.com:
/// 18 344 bytes, 3 messages, 1 new, 74 tools`.
#[must_use]
pub fn rows(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| {
            let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
            let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
            let new = v.get("new").and_then(Value::as_array).map_or(0, Vec::len);
            let local = v.get("local").and_then(Value::as_bool) == Some(true);
            format!(
                "{} {} ({}) at {}{}: {} bytes, {} messages, {} new, {} tools{}",
                ai_core::timefmt::format_rfc3339(n("at")),
                s("provider"),
                s("model"),
                s("host"),
                if local { " (this computer)" } else { "" },
                n("bytes"),
                n("messages"),
                new,
                n("tools"),
                if s("job") == "summary" {
                    ", a summary of the chat"
                } else {
                    ""
                }
            )
        })
        .collect()
}

/// A log's lines as CSV: one row per request, the new messages' count in
/// place of their texts (the JSON lines keep those).
#[must_use]
pub fn csv(lines: &[String]) -> String {
    let mut out =
        String::from("at,chat,job,provider,kind,host,local,model,bytes,messages,new,tools\n");
    let field = |t: &str| {
        if t.contains([',', '"', '\n']) {
            format!("\"{}\"", t.replace('"', "\"\""))
        } else {
            t.to_owned()
        }
    };
    for v in lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let s = |k: &str| field(v.get(k).and_then(Value::as_str).unwrap_or(""));
        let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{},{}\n",
            ai_core::timefmt::format_rfc3339(n("at")),
            s("chat"),
            s("job"),
            s("provider"),
            s("kind"),
            s("host"),
            v.get("local").and_then(Value::as_bool) == Some(true),
            s("model"),
            n("bytes"),
            n("messages"),
            v.get("new").and_then(Value::as_array).map_or(0, Vec::len),
            n("tools"),
        ));
    }
    out
}

/// Write a log's lines to `path`: CSV for a `.csv` file, else the JSON lines
/// as kept. The sentence `ai.sent` answers.
///
/// # Errors
/// The file cannot be written.
pub fn write(lines: &[String], path: &str) -> Result<String, String> {
    let text = if path.to_ascii_lowercase().ends_with(".csv") {
        csv(lines)
    } else {
        let mut t = lines.join("\n");
        if !t.is_empty() {
            t.push('\n');
        }
        t
    };
    std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
    Ok(format!("{} request(s) written to {path}", lines.len()))
}

/// What `ai.sent` answers for the chat `id` and its log `lines`: its
/// sentence and one row per request, with a last row saying where they
/// went when written to `path`.
///
/// # Errors
/// The file cannot be written.
pub fn answer(
    id: &str,
    lines: &[String],
    path: Option<&str>,
) -> Result<(String, Vec<String>), String> {
    let mut rows = rows(lines);
    if let Some(p) = path {
        rows.push(write(lines, p)?);
    }
    Ok((
        format!(
            "{} request(s) sent in chat {id} (never a key or a header; each message's text cut at {TEXT_CHARS} characters)",
            lines.len()
        ),
        rows,
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(test: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openstation-sent-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn provider(id: &str, url: &str, model: &str) -> Provider {
        let mut p = ai_core::providers::presets().remove(0).provider;
        p.id = id.to_owned();
        p.base_url = url.to_owned();
        p.model = model.to_owned();
        p
    }

    #[test]
    fn a_line_never_holds_a_header_a_query_or_a_picture() {
        let key = "sk-test-PLANTED-in-a-header";
        let chain = [provider(
            "gem",
            "https://generativelanguage.example.com/v1beta",
            "gem-model",
        )];
        let mut first = Message::user("<station>\nTable\n</station>\n\nWhere is the table?");
        first.parts.push(Part::Image {
            media_type: "image/png".into(),
            data: "QUJDREVGR0g=".into(),
        });
        let r = Request::new("chat-1", "turn", &chain, &[first], 12);
        let req = HttpRequest {
            method: "POST".into(),
            url: format!(
                "https://generativelanguage.example.com/v1beta/models/gem-model:streamGenerateContent?alt=sse&key={key}"
            ),
            headers: vec![
                ("Authorization".into(), format!("Bearer {key}")),
                ("x-goog-api-key".into(), key.into()),
            ],
            body: br#"{"contents":[]}"#.to_vec(),
            ..HttpRequest::default()
        };
        let line = r.line(&req).to_string();
        for never in [
            key,
            "Authorization",
            "authorization",
            "x-goog-api-key",
            "streamGenerateContent",
            "alt=sse",
            "QUJDREVGR0g",
        ] {
            assert!(!line.contains(never), "{never} in {line}");
        }
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["host"], "generativelanguage.example.com");
        assert_eq!(v["provider"], "gem");
        assert_eq!(v["model"], "gem-model");
        assert_eq!(v["bytes"], 15);
        assert_eq!(v["messages"], 1);
        assert_eq!(v["tools"], 12);
        assert_eq!(v["new"][0]["role"], "user");
        assert_eq!(v["new"][0]["images"], json!([8]), "the picture's size only");
        assert!(
            v["new"][0]["text"]
                .as_str()
                .unwrap()
                .ends_with("Where is the table?")
        );
    }

    #[test]
    fn a_line_names_the_provider_asked_and_cuts_long_text() {
        let chain = [
            provider("anthropic", "https://api.anthropic.com", "claude-a"),
            provider("anthropic", "https://api.anthropic.com", "claude-b"),
            provider("ollama", "http://127.0.0.1:11434/v1", "qwen"),
        ];
        let long = "x".repeat(TEXT_CHARS + 500);
        let history = [
            Message::user("first"),
            Message {
                role: Role::Assistant,
                parts: vec![Part::Text("ok".into())],
                native: None,
            },
            Message::user(long),
        ];
        let r = Request::new("c", "turn", &chain, &history, 3);
        let ask = |url: &str, body: &str| HttpRequest {
            url: url.into(),
            body: body.as_bytes().to_vec(),
            ..HttpRequest::default()
        };
        let v = r.line(&ask(
            "https://api.anthropic.com/v1/messages",
            r#"{"model":"claude-b"}"#,
        ));
        assert_eq!(
            (v["provider"].as_str(), v["model"].as_str()),
            (Some("anthropic"), Some("claude-b"))
        );
        assert_eq!(v["local"], false);
        let v = r.line(&ask("http://127.0.0.1:11434/v1/chat/completions", "{}"));
        assert_eq!(v["provider"], "ollama");
        assert_eq!(v["local"], true);
        // Only what the request adds after the model's last answer, cut.
        let new = v["new"].as_array().unwrap();
        assert_eq!(new.len(), 1);
        assert_eq!(new[0]["text"].as_str().unwrap().chars().count(), TEXT_CHARS);
        assert_eq!(v["messages"], 3);
    }

    #[test]
    fn the_log_is_kept_beside_the_chat_and_capped() {
        let dir = scratch("kept");
        let log = SentLog::for_chat(Some(&dir), "chat-9");
        append(
            &log,
            json!({"at": 0, "provider": "a", "bytes": 10, "new": []}),
        );
        append(
            &log,
            json!({"at": 60, "provider": "b", "bytes": 20, "new": [{}]}),
        );
        assert_eq!(read(&dir, "chat-9").len(), 2);
        assert_eq!(log.lines(), read(&dir, "chat-9"));
        let rows = rows(&log.lines());
        assert_eq!(rows.len(), 2);
        assert!(
            rows[1].contains("b () at : 20 bytes, 0 messages, 1 new"),
            "{}",
            rows[1]
        );
        let csv_path = dir.join("sent.csv");
        let said = write(&log.lines(), &csv_path.to_string_lossy()).unwrap();
        assert!(said.starts_with("2 request(s) written to"));
        let csv = std::fs::read_to_string(&csv_path).unwrap();
        assert_eq!(csv.lines().count(), 3, "{csv}");
        // In memory, past the cap: the oldest lines go first.
        let memory = SentLog::default();
        let big = "y".repeat(MAX_BYTES / 3);
        for i in 0..4 {
            append(&memory, json!({"at": i, "pad": big}));
        }
        let kept = memory.lines();
        assert!(kept.len() < 4 && !kept.is_empty(), "{}", kept.len());
        assert!(kept.iter().map(|l| l.len() + 1).sum::<usize>() <= MAX_BYTES);
        assert!(kept.last().unwrap().contains("\"at\":3"));
        // The same for the file.
        for i in 0..4 {
            append(&log, json!({"at": i, "pad": big}));
        }
        let size = std::fs::metadata(path(&dir, "chat-9")).unwrap().len();
        assert!(size <= MAX_BYTES as u64, "{size}");
        assert!(log.lines().last().unwrap().contains("\"at\":3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_registered_secret_never_reaches_a_line() {
        let key = "sk-test-registered-for-the-log";
        ai_core::secrets::Redactor::register(key);
        let log = SentLog::default();
        append(&log, json!({"new": [{"text": format!("my key is {key}")}]}));
        let line = log.lines().join("\n");
        assert!(!line.contains(key), "{line}");
        assert!(line.contains(ai_core::secrets::Redactor::MASK));
    }
}
