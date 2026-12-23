//! The stdio transport: one JSON-RPC message per line (UTF-8, no newline
//! inside a message), over any byte stream — the standard input and
//! output of a server the client started, or a local socket a bridge
//! forwards them to. Nothing but MCP messages is written to the output.
//!
//! For a 2025 client, a question for the user is an `elicitation/create`
//! request written here; its answer is read back before the tool call is
//! answered (other requests arriving meanwhile wait their turn; a ping is
//! answered at once). 2026-07-28 requests never cause a request from this
//! side (that spec forbids it on stdio: questions go back as
//! `input_required`).

use crate::rpc::{self, Incoming};
use crate::session::{Handler, Peer, Session};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, Read, Write};

/// Longest message read (bytes).
const MAX_MESSAGE: u64 = 32 * 1024 * 1024;

/// Serve one client until its input ends.
///
/// # Errors
/// Reading or writing failed.
pub fn serve<R: BufRead, W: Write>(
    reader: R,
    writer: W,
    handler: &mut dyn Handler,
) -> std::io::Result<()> {
    let mut io = LineIo {
        reader,
        writer,
        next_id: 1,
        waiting: VecDeque::new(),
    };
    let mut session = Session::new();
    loop {
        let msg = match io.waiting.pop_front() {
            Some(m) => m,
            None => match io.read_message()? {
                Some(m) => m,
                None => return Ok(()),
            },
        };
        let reply = match msg {
            Ok(incoming) => session.handle(incoming, handler, &mut io),
            Err(error_response) => Some(error_response),
        };
        if let Some(r) = reply {
            io.write(&r)?;
        }
    }
}

struct LineIo<R, W> {
    reader: R,
    writer: W,
    next_id: u64,
    /// Messages that came while waiting for an answer.
    waiting: VecDeque<Result<Incoming, Value>>,
}

impl<R: BufRead, W: Write> LineIo<R, W> {
    /// The next message; `None` at the end of the input.
    fn read_message(&mut self) -> std::io::Result<Option<Result<Incoming, Value>>> {
        loop {
            let mut buf = Vec::new();
            let n = self
                .reader
                .by_ref()
                .take(MAX_MESSAGE)
                .read_until(b'\n', &mut buf)?;
            if n == 0 {
                return Ok(None);
            }
            if n as u64 == MAX_MESSAGE && !buf.ends_with(b"\n") {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "a message longer than 32 MB",
                ));
            }
            let text = String::from_utf8_lossy(&buf);
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            return Ok(Some(rpc::parse(text)));
        }
    }

    fn write(&mut self, v: &Value) -> std::io::Result<()> {
        serde_json::to_writer(&mut self.writer, v)?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()
    }
}

impl<R: BufRead, W: Write> Peer for LineIo<R, W> {
    fn can_request(&self) -> bool {
        true
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = json!(format!("openstation-{}", self.next_id));
        self.next_id += 1;
        self.write(&rpc::request(&id, method, params))
            .map_err(|e| e.to_string())?;
        loop {
            match self.read_message() {
                Ok(Some(Ok(Incoming::Response { id: rid, outcome }))) if rid == id => {
                    return outcome.map_err(|e| {
                        e.get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("the client answered with an error")
                            .to_owned()
                    });
                }
                Ok(Some(Ok(Incoming::Request {
                    id: rid, method, ..
                }))) if method == "ping" => {
                    self.write(&rpc::result(&rid, json!({})))
                        .map_err(|e| e.to_string())?;
                }
                Ok(Some(Ok(Incoming::Notification { method, .. })))
                    if method == "notifications/cancelled" =>
                {
                    return Err("the client cancelled the call".to_owned());
                }
                Ok(Some(other)) => self.waiting.push_back(other),
                Ok(None) => return Err("the client closed the connection".to_owned()),
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::session::{Question, ServerInfo, ToolCall, ToolReply, ToolResult};

    struct Asker;

    impl Handler for Asker {
        fn info(&self) -> ServerInfo {
            ServerInfo {
                name: "t".into(),
                title: "T".into(),
                version: "1".into(),
                description: String::new(),
                instructions: String::new(),
            }
        }
        fn tools(&mut self) -> Vec<Value> {
            Vec::new()
        }
        fn call_tool(&mut self, call: &ToolCall) -> ToolReply {
            match call.accepted("n") {
                Some(c) => ToolReply::Done(ToolResult::text(format!("n={}", c["n"]))),
                None => ToolReply::Ask(vec![Question {
                    key: "n".into(),
                    message: "How many?".into(),
                    schema: json!({"type": "object", "properties": {"n": {"type": "integer"}}}),
                }]),
            }
        }
    }

    #[test]
    fn lines_in_lines_out_with_a_question_answered_in_between() {
        // The client's side, written ahead: initialize, initialized, the
        // call, a ping while the question is open, then the answer.
        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{"elicitation":{"form":{}}},"clientInfo":{"name":"c"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"x"}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":"openstation-1","result":{"action":"accept","content":{"n":7}}}"#,
            "not json",
        ]
        .join("\n");
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, &mut Asker).unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(lines[1]["method"], "elicitation/create");
        assert_eq!(lines[1]["params"]["mode"], "form");
        assert_eq!(lines[2]["id"], 3, "the ping is answered while waiting");
        assert_eq!(lines[3]["id"], 2);
        assert_eq!(lines[3]["result"]["content"][0]["text"], "n=7");
        assert_eq!(lines[4]["error"]["code"], crate::code::PARSE);
        assert_eq!(lines.len(), 5);
    }
}
