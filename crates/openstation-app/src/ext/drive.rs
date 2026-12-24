//! One run of an extension: OpenStation sends a request (a command, a panel
//! button, an event, a test) and serves what the extension asks while it
//! works, until its answer comes, the user cancels, or its process ends.
//!
//! The protocol is OpenStation's own; only the JSON-RPC 2.0 envelope is
//! shared with MCP. Every call from the extension names the run it serves
//! (`run`); one for another run is refused (`unknown-run`). What the
//! extension may run on the station follows the command's kind
//! ([`allow`]): reading always, editing only with `access = "edit"`, a file
//! command only after the user's yes in the window, never a setting or a
//! controller, and never the commands that would raise its rights or walk
//! the user's history.
//!
//! Cancel: `$/cancel` once, then [`CANCEL_GRACE`] for the extension to stop
//! by itself, then its process tree is ended. A process that ends during a
//! run is a crash: the end of its error stream (the traceback) is the
//! error. The full story: docs/decisions.md, package M8-4a2-1.

use super::ExtError;
use super::conn::{Peer, Recv};
use super::registry::DynSpec;
use super::source::Access;
use crate::api::{self, ApiError, Call, CmdKind, Ctx, Outcome};
use crate::hook::AppAutomation;
use crate::jobs::Progress;
use mcp::rpc::{self, Incoming};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// How long a cancelled extension has to stop by itself before its process
/// tree is ended.
// ASSUMPTION: an OpenStation choice (the brief: "wait 3 s"), so that Cancel
// ends a hang within 4 s.
pub const CANCEL_GRACE: Duration = Duration::from_secs(3);

/// How often the run looks at its messages and at Cancel.
const TICK: Duration = Duration::from_millis(50);

/// The most lines of the error stream an error quotes.
pub const TRACEBACK_LINES: usize = 80;

/// The protocol's version OpenStation speaks.
pub const PROTOCOL: u64 = 1;

/// What a run asks of the extension.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// Run one of its commands with typed arguments.
    Command {
        /// The command's name inside the extension (`make-grid`).
        command: String,
        /// Its arguments, typed.
        args: Value,
    },
    /// A panel's button was pressed.
    Panel {
        /// The panel.
        panel: String,
        /// The button.
        button: String,
        /// The panel's values.
        values: Value,
    },
    /// An event it follows.
    Event {
        /// The SDK's name of the event.
        event: String,
        /// What it carries.
        data: Value,
    },
    /// One of its tests.
    Test {
        /// The test.
        test: String,
    },
}

impl Request {
    /// The protocol's method.
    #[must_use]
    pub fn method(&self) -> &'static str {
        match self {
            Self::Command { .. } => "command.run",
            Self::Panel { .. } => "panel.button",
            Self::Event { .. } => "event",
            Self::Test { .. } => "test.run",
        }
    }

    /// The parameters, for run `run`.
    #[must_use]
    pub fn params(&self, run: &str) -> Value {
        match self {
            Self::Command { command, args } => {
                json!({"run": run, "command": command, "args": args})
            }
            Self::Panel {
                panel,
                button,
                values,
            } => json!({"run": run, "panel": panel, "button": button, "values": values}),
            Self::Event { event, data } => json!({"run": run, "event": event, "data": data}),
            Self::Test { test } => json!({"run": run, "test": test}),
        }
    }

    /// What it is, in a few words (`make-grid`, `panel pattern make`).
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Command { command, .. } => command.clone(),
            Self::Panel { panel, button, .. } => format!("panel {panel} {button}"),
            Self::Event { event, .. } => format!("event {event}"),
            Self::Test { test } => format!("test {test}"),
        }
    }
}

/// What the extension answered.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunReply {
    /// Its sentence.
    pub message: String,
    /// Its rows.
    pub rows: Vec<String>,
    /// The whole answer.
    pub result: Value,
}

/// What the extension may ask the person in front of the window.
pub trait ExtUi {
    /// There is a window to ask in.
    fn has_window(&self) -> bool;

    /// Ask with a form (`ui.ask`); `cancel` stops waiting.
    ///
    /// # Errors
    /// No window, or the person cancelled.
    fn ask(&self, title: &str, fields: &[Value], cancel: &Progress) -> Result<Value, ExtError>;

    /// Show a short message (`ui.notify`).
    fn notify(&self, text: &str);

    /// Ask whether extension `ext` may run a file command (`call`).
    ///
    /// # Errors
    /// Not allowed (why, a sentence).
    fn allow_file(&self, ext: &str, call: &Call) -> Result<(), String>;
}

/// No window: nobody to ask (`--exec`, `--script`, headless MCP, tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoWindow;

impl ExtUi for NoWindow {
    fn has_window(&self) -> bool {
        false
    }

    fn ask(&self, title: &str, _: &[Value], _: &Progress) -> Result<Value, ExtError> {
        Err(ExtError::Unsupported(format!(
            "the extension asks \"{title}\", and there is no window to ask in"
        )))
    }

    fn notify(&self, _: &str) {}

    fn allow_file(&self, ext: &str, call: &Call) -> Result<(), String> {
        Err(format!(
            "{ext} wants to run {}, a command that reads or writes files: only the window can \
             ask you, so it was refused",
            call.name
        ))
    }
}

/// The station a run works on: what the extension's calls reach.
pub trait Station {
    /// Run an engine command.
    ///
    /// # Errors
    /// The engine's refusal.
    fn call(&mut self, call: &Call) -> Result<Outcome, ApiError>;

    /// Read something of the station ([`super::reads`]).
    ///
    /// # Errors
    /// A sentence.
    fn read(&mut self, what: &str, params: &Value) -> Result<Value, String>;

    /// The typed arguments of a call of an extension's command, names
    /// resolved now (`@sel` is the selection at the time of the call).
    ///
    /// # Errors
    /// A value that is not of its argument's kind.
    fn prepare(&mut self, spec: &DynSpec, call: &Call) -> Result<Value, ApiError>;
}

impl Station for AppAutomation {
    fn call(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        let mut ctx = Ctx {
            app: self,
            settings: None,
        };
        api::run(&mut ctx, call)
    }

    fn read(&mut self, what: &str, params: &Value) -> Result<Value, String> {
        super::reads::read(self, what, params)
    }

    fn prepare(&mut self, spec: &DynSpec, call: &Call) -> Result<Value, ApiError> {
        api::ext_args(&self.state, spec, call)
    }
}

/// Whether an extension may run an engine command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Allow {
    /// Yes.
    Yes,
    /// Only after the user's yes in the window (a file command).
    Ask,
    /// No (why, a sentence).
    No(String),
}

/// The commands an extension never runs, whatever their kind: they would
/// let it raise its rights (`ai.*`, `mcp.*`, `api.*`, `ext.*`, `dev.*`,
/// `hook.*`), start another extension (`x.*`), or walk the user's history
/// (a run is one step of it).
fn never(name: &str) -> bool {
    ["ai.", "mcp.", "api.", "ext.", "dev.", "hook.", "x."]
        .iter()
        .any(|p| name.starts_with(p))
        || matches!(name, "undo" | "redo" | "apply" | "preview")
}

/// Whether extension `ext`, declared with `access`, may run `call`, by the
/// command's kind (decision D15): Read always; Edit with edit access; File
/// (and a call that names a file in an argument that takes one) asks in
/// the window; Setting and Controller never.
#[must_use]
pub fn allow(ext: &str, access: Access, call: &Call) -> Allow {
    allow_for(ext, access, api::find(&call.name), call)
}

/// [`allow`] for the command `spec` (`None`: not an engine command).
fn allow_for(ext: &str, access: Access, spec: Option<&api::Spec>, call: &Call) -> Allow {
    let name = call.name.to_ascii_lowercase();
    if never(&name) {
        return Allow::No(format!("extensions cannot run {name}"));
    }
    // An unknown command is the engine's to refuse ("there is no command").
    let Some(spec) = spec else {
        return Allow::Yes;
    };
    match spec.kind {
        CmdKind::Setting => Allow::No(format!(
            "extensions cannot change settings ({name} is a setting)"
        )),
        CmdKind::Controller => Allow::No(format!("extensions cannot drive a controller ({name})")),
        CmdKind::Edit if access == Access::Read => Allow::No(format!(
            "{ext} declared read access: it cannot run {name}, which edits (access = \"edit\" in \
             its [tool.openstation] table allows it)"
        )),
        CmdKind::File => Allow::Ask,
        _ if crate::agent::names_files(spec, call) => Allow::Ask,
        CmdKind::Read | CmdKind::Edit => Allow::Yes,
    }
}

/// What a run needs besides the connection and the station.
pub struct Run<'a> {
    /// The extension's name.
    pub ext: &'a str,
    /// The run's id (every call of the extension names it).
    pub id: String,
    /// Its declared access.
    pub access: Access,
    /// Progress shown, and Cancel.
    pub progress: &'a Progress,
    /// The window, or nobody.
    pub ui: &'a dyn ExtUi,
    /// Its `log` lines.
    pub log: &'a dyn Fn(&str),
    /// The end of its error stream since the run started.
    pub stderr: &'a dyn Fn() -> String,
    /// End its process tree.
    pub kill: &'a dyn Fn(),
}

/// An error answer with the protocol's `data.kind`.
fn refuse(id: &Value, code: i64, kind: &str, message: &str) -> Value {
    rpc::error(id, code, message, Some(json!({"kind": kind})))
}

/// The error an extension's error answer stands for.
fn answer_error(ext: &str, e: &Value) -> ExtError {
    if e.pointer("/data/kind").and_then(Value::as_str) == Some("cancelled") {
        return ExtError::Cancelled;
    }
    let message = e.get("message").and_then(Value::as_str).unwrap_or("failed");
    let mut text = format!("{ext}: {message}");
    if let Some(tb) = e
        .pointer("/data/traceback")
        .and_then(Value::as_str)
        .map(str::trim_end)
        .filter(|t| !t.is_empty())
    {
        text.push('\n');
        text.push_str(&ai_core::secrets::Redactor::scrub(tb));
    }
    ExtError::Failed(text)
}

/// A crash: the process ended; its last lines say why.
fn crashed(ext: &str, stderr: &str) -> ExtError {
    let tail = stderr.trim_end();
    ExtError::Crashed(if tail.is_empty() {
        format!("{ext} stopped unexpectedly (its process ended; nothing was written to its log)")
    } else {
        format!("{ext} stopped unexpectedly (its process ended):\n{tail}")
    })
}

/// A call of the engine from the extension's `station.call` parameters:
/// `command` and `args` (values as the tool layer writes them: lists joined
/// with commas), or a whole `line`.
fn call_of(params: &Value) -> Result<Call, String> {
    if let Some(line) = params.get("line").and_then(Value::as_str) {
        return Call::parse(line).map_err(|e| e.message);
    }
    let name = params
        .get("command")
        .and_then(Value::as_str)
        .ok_or("station.call needs a command (or a line)")?;
    let mut call = Call::new(name.trim());
    if let Some(args) = params.get("args").and_then(Value::as_object) {
        for (k, v) in args {
            let text = crate::agent::value_text(v)
                .ok_or_else(|| format!("{k}: an object is no argument value"))?;
            call = call.with(k, text);
        }
    }
    Ok(call)
}

/// Serve one request of the extension during a run.
fn serve(
    run: &Run<'_>,
    station: &mut dyn Station,
    id: &Value,
    method: &str,
    params: &Value,
) -> Value {
    if params.get("run").and_then(Value::as_str) != Some(run.id.as_str()) {
        return refuse(
            id,
            mcp::code::INVALID_PARAMS,
            "unknown-run",
            "this call names no run that is going on",
        );
    }
    match method {
        "station.call" => {
            let call = match call_of(params) {
                Ok(c) => c,
                Err(e) => return refuse(id, mcp::code::INVALID_PARAMS, "failed", &e),
            };
            match allow(run.ext, run.access, &call) {
                Allow::No(why) => return refuse(id, mcp::code::INVALID_REQUEST, "access", &why),
                Allow::Ask => {
                    if let Err(why) = run.ui.allow_file(run.ext, &call) {
                        let kind = if run.ui.has_window() {
                            "access"
                        } else {
                            "no-window"
                        };
                        return refuse(id, mcp::code::INVALID_REQUEST, kind, &why);
                    }
                }
                Allow::Yes => {}
            }
            match station.call(&call) {
                Ok(o) => rpc::result(
                    id,
                    json!({"ok": true, "message": o.message, "rows": o.rows, "changes": []}),
                ),
                Err(e) => rpc::result(
                    id,
                    json!({"ok": false, "message": e.message, "rows": [], "changes": []}),
                ),
            }
        }
        "station.read" => {
            let what = params.get("what").and_then(Value::as_str).unwrap_or("");
            match station.read(what, params) {
                Ok(v) => rpc::result(id, v),
                Err(e) => refuse(id, mcp::code::INVALID_PARAMS, "failed", &e),
            }
        }
        "ui.ask" => {
            let title = params.get("title").and_then(Value::as_str).unwrap_or("");
            let fields = params
                .get("fields")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            match run.ui.ask(title, &fields, run.progress) {
                Ok(values) => rpc::result(id, json!({"values": values})),
                Err(ExtError::Cancelled) => {
                    refuse(id, mcp::code::INVALID_REQUEST, "cancelled", "cancelled")
                }
                Err(e) => {
                    let kind = if run.ui.has_window() {
                        "failed"
                    } else {
                        "no-window"
                    };
                    refuse(id, mcp::code::INVALID_REQUEST, kind, &e.to_string())
                }
            }
        }
        other => rpc::error(
            id,
            mcp::code::METHOD_NOT_FOUND,
            &format!("OpenStation has no method {other}"),
            None,
        ),
    }
}

/// Take a notification of the extension during a run.
fn notified(run: &Run<'_>, method: &str, params: &Value) {
    let s = |k: &str| params.get(k).and_then(Value::as_str).unwrap_or("");
    let n = |k: &str| {
        params
            .get(k)
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
    };
    match method {
        "progress" if params.get("run").and_then(Value::as_str) == Some(run.id.as_str()) => {
            if let Some(t) = n("total") {
                run.progress.set_total(t);
            }
            if let Some(d) = n("done") {
                run.progress.set_done(d);
            }
            if !s("phase").is_empty() {
                run.progress.set_phase(s("phase"));
            }
        }
        "log" => (run.log)(&format!("{}: {}", s("level"), s("message"))),
        "ui.notify" => run.ui.notify(s("message")),
        _ => {}
    }
}

/// Drive one run over `peer`: send the request, serve the extension's calls
/// on `station`, until its answer, Cancel, or the end of its process.
///
/// # Errors
/// Cancelled; the extension's error (with its traceback); a crash (the end
/// of its error stream); the connection lost.
pub fn drive(
    peer: &dyn Peer,
    run: &Run<'_>,
    request: &Request,
    station: &mut dyn Station,
) -> Result<RunReply, ExtError> {
    let id = json!(run.id);
    peer.send(&rpc::request(
        &id,
        request.method(),
        request.params(&run.id),
    ))
    .map_err(|e| crashed(run.ext, &format!("{e}\n{}", (run.stderr)())))?;
    let mut cancelled_at: Option<Instant> = None;
    loop {
        if run.progress.cancelled() {
            match cancelled_at {
                None => {
                    cancelled_at = Some(Instant::now());
                    let _ = peer.send(&rpc::notification("$/cancel", json!({"run": run.id})));
                }
                Some(t) if t.elapsed() >= CANCEL_GRACE => {
                    (run.kill)();
                    return Err(ExtError::Cancelled);
                }
                Some(_) => {}
            }
        }
        match peer.recv(TICK) {
            Recv::Timeout => {}
            Recv::Closed => {
                if cancelled_at.is_some() {
                    return Err(ExtError::Cancelled);
                }
                return Err(crashed(run.ext, &(run.stderr)()));
            }
            Recv::Bad(why) => (run.log)(&format!("OpenStation: {why}")),
            Recv::Message(Incoming::Response { id: rid, outcome }) => {
                if rid != id {
                    // An answer to an earlier, abandoned request.
                    continue;
                }
                return match outcome {
                    Ok(result) => Ok(RunReply {
                        message: result
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        rows: result
                            .get("rows")
                            .and_then(Value::as_array)
                            .map(|r| {
                                r.iter()
                                    .map(|x| {
                                        x.as_str().map_or_else(|| x.to_string(), str::to_owned)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                        result,
                    }),
                    Err(e) => Err(answer_error(run.ext, &e)),
                };
            }
            Recv::Message(Incoming::Request {
                id: rid,
                method,
                params,
            }) => {
                let answer = serve(run, station, &rid, &method, &params);
                peer.send(&answer)
                    .map_err(|e| crashed(run.ext, &format!("{e}\n{}", (run.stderr)())))?;
            }
            Recv::Message(Incoming::Notification { method, params }) => {
                notified(run, &method, &params);
            }
        }
    }
}

/// Ask the extension one plain request outside a run (`initialize`,
/// `shutdown`), waiting at most `wait`; calls it makes meanwhile are refused.
///
/// # Errors
/// No answer in time (`ExtError::Protocol`), Cancel, its error answer, the
/// end of its process (the end of its error stream in the error).
pub fn ask_plain(
    peer: &dyn Peer,
    ext: &str,
    method: &str,
    params: Value,
    wait: Duration,
    progress: &Progress,
    stderr: &dyn Fn() -> String,
) -> Result<Value, ExtError> {
    let rid = json!(format!("{ext}-{method}"));
    peer.send(&rpc::request(&rid, method, params))
        .map_err(|e| crashed(ext, &format!("{e}\n{}", stderr())))?;
    let deadline = Instant::now() + wait;
    loop {
        if progress.cancelled() {
            return Err(ExtError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(ExtError::Protocol(format!(
                "{ext} did not answer {method} within {} s",
                wait.as_secs()
            )));
        }
        match peer.recv(TICK) {
            Recv::Timeout | Recv::Message(Incoming::Notification { .. }) => {}
            Recv::Bad(_) => {}
            Recv::Closed => return Err(crashed(ext, &stderr())),
            Recv::Message(Incoming::Response { id, outcome }) if id == rid => {
                return outcome.map_err(|e| answer_error(ext, &e));
            }
            Recv::Message(Incoming::Response { .. }) => {}
            Recv::Message(Incoming::Request { id, .. }) => {
                let _ = peer.send(&refuse(
                    &id,
                    mcp::code::INVALID_PARAMS,
                    "unknown-run",
                    "no run is going on",
                ));
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::conn::{Pipes, tests::pipe};
    use super::*;
    use crate::state::AppState;
    use std::io::{BufRead, BufReader, Write};

    /// A fake extension on a thread: it reads OpenStation's lines and
    /// answers each with what `script` returns (lines to write).
    fn fake_peer(
        script: impl Fn(&Value) -> Vec<Value> + Send + 'static,
    ) -> (Pipes, std::thread::JoinHandle<Vec<Value>>) {
        let (to_os, from_ext) = pipe();
        let (to_ext, from_os) = pipe();
        let peer = Pipes::new(from_ext, to_ext);
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            let mut w = to_os;
            for line in BufReader::new(from_os).lines() {
                let Ok(line) = line else { break };
                let v: Value = serde_json::from_str(&line).unwrap();
                for out in script(&v) {
                    let mut text = out.to_string();
                    text.push('\n');
                    if w.write_all(text.as_bytes()).is_err() {
                        return seen;
                    }
                }
                // It keeps reading until OpenStation closes its input (a
                // hang ignores `$/cancel`).
                seen.push(v);
            }
            seen
        });
        (peer, handle)
    }

    fn run_with<'a>(id: &str, access: Access, progress: &'a Progress) -> Run<'a> {
        Run {
            ext: "demo",
            id: id.to_owned(),
            access,
            progress,
            ui: &NoWindow,
            log: &|_| {},
            stderr: &String::new,
            kill: &|| {},
        }
    }

    #[test]
    fn responses_route_by_id_with_callbacks_between() {
        // The extension asks two things of the station, sends a progress
        // note and an answer to a request that is not ours, then answers.
        let (peer, ext) = fake_peer(|v| {
            let run = v["params"]["run"].clone();
            match v.get("method").and_then(Value::as_str) {
                Some("command.run") => vec![
                    json!({"jsonrpc": "2.0", "method": "progress",
                           "params": {"run": run, "done": 1, "total": 3, "phase": "targets"}}),
                    json!({"jsonrpc": "2.0", "id": 7, "method": "station.read",
                           "params": {"run": run, "what": "parts"}}),
                ],
                _ if v["id"] == 7 => {
                    vec![json!({"jsonrpc": "2.0", "id": 8, "method": "station.call",
                           "params": {"run": "demo-1", "command": "overview", "args": {}}})]
                }
                _ if v["id"] == 8 => {
                    vec![json!({"jsonrpc": "2.0", "id": 9, "method": "station.call",
                           "params": {"run": "other-run", "command": "overview"}})]
                }
                _ if v["id"] == 9 => vec![
                    json!({"jsonrpc": "2.0", "id": "stale", "result": {"message": "old"}}),
                    json!({"jsonrpc": "2.0", "id": "demo-1",
                           "result": {"message": "3 targets", "rows": ["a", "b"]}}),
                ],
                _ => vec![],
            }
        });
        let mut app = AppAutomation::new(AppState::demo());
        let p = Progress::new();
        let run = run_with("demo-1", Access::Read, &p);
        let req = Request::Command {
            command: "hello".to_owned(),
            args: json!({}),
        };
        let reply = drive(&peer, &run, &req, &mut app).unwrap();
        assert_eq!(reply.message, "3 targets");
        assert_eq!(reply.rows, ["a", "b"]);
        assert_eq!(p.phase(), "targets");
        drop(peer);
        let seen = ext.join().unwrap();
        // What OpenStation sent: the request, then an answer to each call.
        assert_eq!(seen[0]["method"], "command.run");
        assert_eq!(seen[0]["params"]["command"], "hello");
        assert!(seen[1]["result"].as_array().is_some(), "{}", seen[1]);
        assert_eq!(seen[2]["id"], 8);
        assert_eq!(seen[2]["result"]["ok"], true, "{}", seen[2]);
        // `overview` ran on the station: its rows came back.
        assert!(
            seen[2]["result"]["rows"]
                .as_array()
                .is_some_and(|r| !r.is_empty()),
            "{}",
            seen[2]
        );
        assert_eq!(seen[3]["id"], 9);
        assert_eq!(seen[3]["error"]["data"]["kind"], "unknown-run");
    }

    #[test]
    fn an_error_answer_carries_its_traceback_and_cancel_ends_a_hang() {
        let (peer, _ext) = fake_peer(|v| {
            if v["method"] == "command.run" {
                vec![
                    json!({"jsonrpc": "2.0", "id": v["id"], "error": {"code": -32603,
                    "message": "ZeroDivisionError: division by zero",
                    "data": {"kind": "failed", "traceback": "Traceback (most recent call last):\n  line 3"}}}),
                ]
            } else {
                vec![]
            }
        });
        let mut app = AppAutomation::new(AppState::demo());
        let p = Progress::new();
        let req = Request::Command {
            command: "boom".to_owned(),
            args: json!({}),
        };
        let e = drive(&peer, &run_with("demo-2", Access::Read, &p), &req, &mut app).unwrap_err();
        let text = e.to_string();
        assert!(text.starts_with("demo: ZeroDivisionError"), "{text}");
        assert!(text.contains("Traceback (most recent call last)"), "{text}");

        // A hang: nothing answers; Cancel sends $/cancel, then after the
        // grace time the tree is ended.
        let (peer, ext) = fake_peer(|_| vec![]);
        let p = Progress::new();
        let killed = std::sync::atomic::AtomicBool::new(false);
        let kill = || killed.store(true, std::sync::atomic::Ordering::SeqCst);
        let run = Run {
            kill: &kill,
            ..run_with("demo-3", Access::Read, &p)
        };
        p.cancel();
        let started = Instant::now();
        let e = drive(&peer, &run, &req, &mut app).unwrap_err();
        assert_eq!(e, ExtError::Cancelled);
        assert!(killed.load(std::sync::atomic::Ordering::SeqCst));
        let took = started.elapsed();
        assert!(
            took >= CANCEL_GRACE && took < Duration::from_secs(4),
            "{took:?}"
        );
        drop(peer);
        let seen = ext.join().unwrap();
        assert_eq!(seen.last().unwrap()["method"], "$/cancel");
        assert_eq!(seen.last().unwrap()["params"]["run"], "demo-3");
    }

    #[test]
    fn read_access_refuses_edits() {
        let (peer, ext) = fake_peer(|v| match v.get("method").and_then(Value::as_str) {
            Some("command.run") => {
                vec![json!({"jsonrpc": "2.0", "id": 1, "method": "station.call",
                "params": {"run": "demo-4", "line": "target.flip targets=@all"}})]
            }
            _ if v["id"] == 1 => {
                vec![json!({"jsonrpc": "2.0", "id": "demo-4", "result": {"message": "tried"}})]
            }
            _ => vec![],
        });
        let mut app = AppAutomation::new(AppState::demo());
        let before = app.state.journal.undo_len();
        let p = Progress::new();
        let req = Request::Command {
            command: "flip".to_owned(),
            args: json!({}),
        };
        drive(&peer, &run_with("demo-4", Access::Read, &p), &req, &mut app).unwrap();
        drop(peer);
        let seen = ext.join().unwrap();
        let answer = &seen[1];
        assert_eq!(answer["error"]["data"]["kind"], "access", "{answer}");
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap()
                .contains("demo declared read access: it cannot run target.flip"),
            "{answer}"
        );
        assert_eq!(app.state.journal.undo_len(), before, "nothing changed");
    }

    #[test]
    fn extensions_cannot_call_hidden_or_recurse() {
        for line in [
            "ai.enable on=true",
            "mcp.serve on=true",
            "api.serve on=true",
            "ext.run line=x.demo.hello",
            "ext.python action=install yes=true",
            "dev.enable on=false",
            "hook.add event=station.saved run=overview",
            "x.demo.hello",
            "X.Other.Thing",
            "undo",
            "redo",
            "apply id=1",
            "preview line=undo",
        ] {
            let call = Call::parse(line).unwrap();
            for access in [Access::Read, Access::Edit] {
                assert!(
                    matches!(allow("demo", access, &call), Allow::No(ref w) if w.starts_with("extensions cannot run")),
                    "{line}"
                );
            }
        }
    }

    #[test]
    fn extension_access_follows_the_command_kind() {
        let kind_of = |name: &str| api::find(name).unwrap().kind;
        let call = |l: &str| Call::parse(l).unwrap();
        // Read: always.
        assert_eq!(kind_of("overview"), CmdKind::Read);
        assert_eq!(allow("demo", Access::Read, &call("overview")), Allow::Yes);
        // Edit: only with edit access.
        assert_eq!(kind_of("target.flip"), CmdKind::Edit);
        assert!(matches!(
            allow("demo", Access::Read, &call("target.flip targets=@all")),
            Allow::No(_)
        ));
        assert_eq!(
            allow("demo", Access::Edit, &call("target.flip targets=@all")),
            Allow::Yes
        );
        // File: asks (refused without a window by the run).
        assert_eq!(kind_of("save"), CmdKind::File);
        assert_eq!(
            allow("demo", Access::Edit, &call("save path=x.ostation")),
            Allow::Ask
        );
        // A file named in an argument that takes one asks too (a command of
        // its own here: no Read or Edit command of the engine takes a file
        // today).
        fn nothing(_: &mut Ctx<'_>, _: &api::Args<'_>) -> Result<Outcome, ApiError> {
            Ok(Outcome::default())
        }
        let spec = api::Spec {
            name: "report.write",
            summary: "",
            params: &[api::Param {
                key: "path",
                kind: api::Kind::File,
                required: false,
                help: "",
            }],
            edits: false,
            kind: CmdKind::Read,
            run: nothing,
        };
        let without = Call::new("report.write");
        let with = Call::new("report.write").with("path", "out.txt");
        assert_eq!(
            allow_for("demo", Access::Read, Some(&spec), &without),
            Allow::Yes
        );
        assert_eq!(
            allow_for("demo", Access::Read, Some(&spec), &with),
            Allow::Ask
        );
        // An unknown command is the engine's to refuse.
        assert_eq!(
            allow("demo", Access::Read, &call("no.such.command")),
            Allow::Yes
        );
        // Setting and Controller: never.
        for (name, word) in [("select", "settings"), ("simulate", "controller")] {
            let k = kind_of(name);
            assert!(
                matches!(k, CmdKind::Setting | CmdKind::Controller),
                "{name}"
            );
            for access in [Access::Read, Access::Edit] {
                assert!(
                    matches!(allow("demo", access, &call(name)), Allow::No(ref w) if w.contains(word)),
                    "{name}"
                );
            }
        }
        // Every command of the engine gets an answer by its kind.
        for s in api::specs() {
            let a = allow("demo", Access::Edit, &Call::new(s.name));
            let want = if never(s.name) {
                matches!(a, Allow::No(_))
            } else {
                match s.kind {
                    CmdKind::Read | CmdKind::Edit => a == Allow::Yes,
                    CmdKind::File => a == Allow::Ask,
                    CmdKind::Setting | CmdKind::Controller => matches!(a, Allow::No(_)),
                }
            };
            assert!(want, "{}: {a:?}", s.name);
        }
    }

    #[test]
    fn without_a_window_a_file_command_and_a_question_are_refused() {
        let (peer, ext) = fake_peer(|v| match v.get("method").and_then(Value::as_str) {
            Some("command.run") => {
                vec![json!({"jsonrpc": "2.0", "id": 1, "method": "station.call",
                       "params": {"run": "demo-5", "command": "save", "args": {"path": "x.ostation"}}})]
            }
            _ if v["id"] == 1 => vec![json!({"jsonrpc": "2.0", "id": 2, "method": "ui.ask",
                "params": {"run": "demo-5", "title": "Count?", "fields": []}})],
            _ if v["id"] == 2 => {
                vec![json!({"jsonrpc": "2.0", "id": "demo-5", "result": {"message": "ok"}})]
            }
            _ => vec![],
        });
        let mut app = AppAutomation::new(AppState::demo());
        let p = Progress::new();
        let req = Request::Command {
            command: "x".to_owned(),
            args: json!({}),
        };
        drive(&peer, &run_with("demo-5", Access::Edit, &p), &req, &mut app).unwrap();
        drop(peer);
        let seen = ext.join().unwrap();
        assert_eq!(seen[1]["error"]["data"]["kind"], "no-window", "{}", seen[1]);
        assert_eq!(seen[2]["error"]["data"]["kind"], "no-window", "{}", seen[2]);
    }
}
