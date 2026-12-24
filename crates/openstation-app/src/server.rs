//! The OpenStation API for other programs on this computer (Edit ▸
//! Preferences ▸ Automation, or `openstation-app --serve` without a
//! window): a TCP server on the loopback address only, off unless switched
//! on.
//!
//! A client connects to `127.0.0.1:<port>`, sends `token <key>` as its
//! first line, then one command per line in the API's text form (`list
//! what=paths`, `target.spin targets=@sel deg=90`; several separated by
//! `;`). Each line gets one line back, JSON:
//! `{"ok":true,"message":"…","rows":["…"]}` or
//! `{"ok":false,"message":"…"}`. The commands run on the window's thread
//! (or the headless loop), one at a time, exactly as typed in the Command
//! line — one undo step each.
//!
//! The port and key are written to `api.txt` beside the settings file
//! (`port = …`, `token = …`) while the server runs, so a client on this
//! computer finds them (`scripts/openstation_client.py`). The key keeps
//! out what cannot read that file — another user, a web page in a browser
//! (which can reach localhost but cannot know the key). Connections from
//! anywhere but the loopback address are closed at once.
//!
//! **MCP** (M8, ADR-013) shares the port and the key, when switched on
//! ([`Server::set_mcp`]): a connection that sends `mcp` after the key
//! speaks MCP over lines from then on (what `openstation-app --mcp`
//! forwards to), and `POST /mcp` with `Authorization: Bearer <key>` is
//! MCP's Streamable HTTP. Tool calls reach the window as
//! [`crate::mcpserve::Job`]s ([`Server::try_next_job`]).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::jsonio::{self, Json};
use crate::mcpserve::{Clients, Job, WindowProxy};

/// The port offered first.
pub const DEFAULT_PORT: u16 = 47815;

/// Longest command line read (bytes): a longer one closes the connection.
const MAX_LINE: u64 = 4 * 1024 * 1024;

/// One command line from a client, waiting for its answer.
#[derive(Debug)]
pub struct Request {
    /// What the client sent (one or more commands, `;` between them).
    pub text: String,
    reply: Sender<String>,
}

impl Request {
    /// Send the answer (a JSON line; see [`reply_json`]).
    pub fn answer(self, json: String) {
        let _ = self.reply.send(json);
    }
}

/// A Python example (standard library only) for the Preferences button
/// and the user guide; `scripts/openstation_client.py` is the full client.
pub const PYTHON_EXAMPLE: &str = r#"import json, os, socket, sys
from pathlib import Path

def api_file():
    if sys.platform == "win32":
        return Path(os.environ["APPDATA"]) / "OpenStation" / "api.txt"
    if sys.platform == "darwin":
        return Path.home() / "Library/Application Support/OpenStation/api.txt"
    base = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    return Path(base) / "openstation" / "api.txt"

info = dict(l.split(" = ", 1) for l in api_file().read_text().splitlines() if " = " in l)
sock = socket.create_connection(("127.0.0.1", int(info["port"])))
io = sock.makefile("rw", encoding="utf-8", newline="\n")

def run(command):
    io.write(command + "\n"); io.flush()
    return json.loads(io.readline())

run("token " + info["token"])
print(run("list what=paths"))
print(run("target.create name=pPy at=1500,0,800"))
"#;

/// A JSON answer line.
#[must_use]
pub fn reply_json(ok: bool, message: &str, rows: &[String]) -> String {
    let mut members = vec![
        ("ok".to_owned(), Json::Bool(ok)),
        ("message".to_owned(), Json::Str(message.to_owned())),
    ];
    if !rows.is_empty() {
        members.push((
            "rows".to_owned(),
            Json::Arr(rows.iter().map(|r| Json::Str(r.clone())).collect()),
        ));
    }
    jsonio::write(&Json::Obj(members))
        .unwrap_or_else(|_| "{\"ok\":false,\"message\":\"no answer\"}".to_owned())
}

/// The connection file: `api.txt` beside the settings file.
#[must_use]
pub fn default_file() -> Option<PathBuf> {
    crate::settings::default_store().map(|p| p.with_file_name("api.txt"))
}

/// A key nobody can guess: 128 bits from the standard library's randomly
/// keyed hasher (seeded by the operating system), the time and the process.
#[must_use]
pub fn new_token() -> String {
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

/// What the connections share for MCP.
struct McpShared {
    on: AtomicBool,
    jobs: Mutex<Sender<Job>>,
    endpoint: mcp::http::Endpoint,
    clients: Arc<Clients>,
}

/// The server, running while this lives.
pub struct Server {
    port: u16,
    token: String,
    requests: Receiver<Request>,
    jobs: Receiver<Job>,
    mcp: Arc<McpShared>,
    stop: Arc<AtomicBool>,
    file: Option<PathBuf>,
    /// The thread that owns the listener: joined when the server is
    /// dropped, so the port is free again before `drop` returns.
    accept: Option<std::thread::JoinHandle<()>>,
}

/// Whether the window's running server must start again for the port the
/// preferences now name: when none runs, or it listens on another port
/// (`want` 0 means any free port, so a running one serves).
#[must_use]
pub fn needs_restart(running: Option<u16>, want: u16) -> bool {
    match running {
        None => true,
        Some(port) => want != 0 && port != want,
    }
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("port", &self.port)
            .field("file", &self.file)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Listen on `127.0.0.1:port` (0: any free port), writing the port and
    /// a new key to `file` when given. `wake` is called when a command
    /// arrives (the window asks for a frame). `why` is what the network
    /// guard is asked about: [`netguard::Purpose::LocalApi`], or
    /// [`netguard::Purpose::McpHttp`] when it runs for MCP alone.
    ///
    /// # Errors
    /// The network guard refuses (kind `PermissionDenied`, its sentence),
    /// the port is taken, or the connection file cannot be written.
    pub fn start(
        port: u16,
        file: Option<PathBuf>,
        wake: Arc<dyn Fn() + Send + Sync>,
        why: netguard::Purpose,
    ) -> std::io::Result<Self> {
        netguard::check(why, netguard::Reach::Listen { port })
            .map_err(|d| std::io::Error::new(std::io::ErrorKind::PermissionDenied, d.why))?;
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let token = new_token();
        // The key is written to the connection file by design, and to no
        // other file, log or answer: scrubbed from every text from now on.
        ai_core::secrets::Redactor::register(&token);
        if let Some(f) = &file {
            if let Some(dir) = f.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(
                f,
                format!(
                    "# The OpenStation API of the window running now (removed when it stops).\n\
                     port = {port}\ntoken = {token}\npid = {}\n",
                    std::process::id()
                ),
            )?;
        }
        let (tx, rx) = mpsc::channel::<Request>();
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let mcp = Arc::new(McpShared {
            on: AtomicBool::new(false),
            jobs: Mutex::new(jobs_tx),
            endpoint: mcp::http::Endpoint::new(token.clone()),
            clients: Arc::new(Clients::default()),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let accept = {
            let stop = Arc::clone(&stop);
            let token = token.clone();
            let tx = Mutex::new(tx);
            let mcp = Arc::clone(&mcp);
            std::thread::Builder::new()
                .name("openstation-api".to_owned())
                .spawn(move || accept_loop(&listener, &stop, &token, &tx, &wake, &mcp))?
        };
        Ok(Self {
            port,
            token,
            requests: rx,
            jobs: jobs_rx,
            mcp,
            stop,
            file,
            accept: Some(accept),
        })
    }

    /// Let AI applications connect over MCP (or not).
    pub fn set_mcp(&self, on: bool) {
        self.mcp.on.store(on, Ordering::Relaxed);
    }

    /// AI applications may connect over MCP.
    #[must_use]
    pub fn mcp_on(&self) -> bool {
        self.mcp.on.load(Ordering::Relaxed)
    }

    /// The next MCP tool call or resource read waiting, if any.
    #[must_use]
    pub fn try_next_job(&self) -> Option<Job> {
        self.jobs.try_recv().ok()
    }

    /// The next MCP job, waiting up to `timeout` for one.
    #[must_use]
    pub fn next_job_timeout(&self, timeout: Duration) -> Option<Job> {
        self.jobs.recv_timeout(timeout).ok()
    }

    /// The AI applications that called, most recent first.
    #[must_use]
    pub fn mcp_clients(&self) -> Vec<crate::mcpserve::Seen> {
        self.mcp.clients.list()
    }

    /// The port it listens on.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The key clients send first.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The connection file, when one was written.
    #[must_use]
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// The next command waiting, if any.
    #[must_use]
    pub fn try_next(&self) -> Option<Request> {
        self.requests.try_recv().ok()
    }

    /// The next command, waiting up to `timeout` for one.
    #[must_use]
    pub fn next_timeout(&self, timeout: Duration) -> Option<Request> {
        self.requests.recv_timeout(timeout).ok()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The accept thread sees the flag within one poll and drops the
        // listener; waiting for it frees the port, so a server started
        // right after on the same port binds (a restart after
        // `api.serve`).
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
        if let Some(f) = &self.file {
            let _ = std::fs::remove_file(f);
        }
    }
}

fn accept_loop(
    listener: &TcpListener,
    stop: &Arc<AtomicBool>,
    token: &str,
    tx: &Mutex<Sender<Request>>,
    wake: &Arc<dyn Fn() + Send + Sync>,
    mcp: &Arc<McpShared>,
) {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, addr)) => {
                if !addr.ip().is_loopback() {
                    continue;
                }
                let Ok(sender) = tx.lock().map(|s| s.clone()) else {
                    return;
                };
                let (stop, token, wake, mcp) = (
                    Arc::clone(stop),
                    token.to_owned(),
                    Arc::clone(wake),
                    Arc::clone(mcp),
                );
                let _ = std::thread::Builder::new()
                    .name("openstation-api-client".to_owned())
                    .spawn(move || serve_client(stream, &stop, &token, &sender, &wake, &mcp));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// One line, at most [`MAX_LINE`] bytes; `None` at the end or on an error.
fn read_line(reader: &mut BufReader<&TcpStream>) -> Option<String> {
    let mut buf = Vec::new();
    let n = reader
        .by_ref()
        .take(MAX_LINE)
        .read_until(b'\n', &mut buf)
        .ok()?;
    if n == 0 || (n as u64 == MAX_LINE && !buf.ends_with(b"\n")) {
        return None;
    }
    String::from_utf8(buf)
        .ok()
        .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
}

fn send_line(out: &mut impl Write, line: &str) -> bool {
    out.write_all(line.as_bytes())
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
        .is_ok()
}

/// The MCP handler of one connection: its calls go to the window.
fn proxy(mcp: &McpShared, wake: &Arc<dyn Fn() + Send + Sync>) -> Option<WindowProxy> {
    let jobs = mcp.jobs.lock().ok()?.clone();
    Some(WindowProxy {
        jobs,
        wake: Arc::clone(wake),
        clients: Arc::clone(&mcp.clients),
    })
}

/// Why MCP did not answer.
const MCP_OFF: &str = "MCP is off in this OpenStation window (Preferences, AI applications)";

fn serve_client(
    stream: TcpStream,
    stop: &Arc<AtomicBool>,
    token: &str,
    tx: &Sender<Request>,
    wake: &Arc<dyn Fn() + Send + Sync>,
    mcp: &Arc<McpShared>,
) {
    let _ = stream.set_nonblocking(false);
    // One socket handle reads and writes (`&TcpStream` does both). A
    // `try_clone` copy would be a second handle, and on Windows that copy
    // is inheritable: a program the window starts meanwhile (git, Python,
    // an extension's process) would keep the connection open after this
    // side closes it, and the client would wait until that program ended
    // and then get a reset.
    let mut out = &stream;
    let mut reader = BufReader::new(&stream);
    let first = read_line(&mut reader).unwrap_or_default();
    // MCP's Streamable HTTP (`POST /mcp`).
    if mcp::http::is_request_line(&first) {
        serve_http(first, reader, out, wake, mcp);
        return;
    }
    // The key first.
    let given = first
        .trim()
        .strip_prefix("token")
        .map(str::trim)
        .unwrap_or_default();
    if !constant_time_eq(given.as_bytes(), token.as_bytes()) {
        let _ = send_line(
            &mut out,
            &reply_json(
                false,
                "send `token <key>` first (the key is in api.txt beside the settings)",
                &[],
            ),
        );
        return;
    }
    if !send_line(
        &mut out,
        &reply_json(
            true,
            &format!("OpenStation {} ready", env!("CARGO_PKG_VERSION")),
            &[],
        ),
    ) {
        return;
    }
    while !stop.load(Ordering::Relaxed) {
        let Some(line) = read_line(&mut reader) else {
            return;
        };
        if line.trim().is_empty() {
            continue;
        }
        // From here on, MCP over lines (what `--mcp` forwards).
        if line.trim() == "mcp" {
            if !mcp.on.load(Ordering::Relaxed) {
                if !send_line(&mut out, &reply_json(false, MCP_OFF, &[])) {
                    return;
                }
                continue;
            }
            let Some(mut handler) = proxy(mcp, wake) else {
                return;
            };
            if !send_line(&mut out, &reply_json(true, "mcp", &[])) {
                return;
            }
            let _ = mcp::stdio::serve(reader, out, &mut handler);
            return;
        }
        let (reply, answer) = mpsc::channel();
        if tx.send(Request { text: line, reply }).is_err() {
            return;
        }
        wake();
        let Ok(json) = answer.recv() else {
            return;
        };
        if !send_line(&mut out, &json) {
            return;
        }
    }
}

/// MCP's Streamable HTTP on one connection (keep-alive: several requests).
fn serve_http(
    first: String,
    mut reader: BufReader<&TcpStream>,
    mut out: &TcpStream,
    wake: &Arc<dyn Fn() + Send + Sync>,
    mcp: &Arc<McpShared>,
) {
    let _ = reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(300)));
    let mut first = Some(first);
    loop {
        let req = match mcp::http::read_request(&mut reader, first.take()) {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(e) => {
                let _ = mcp::http::HttpResponse::json(400, &mcp::json!({"error": e.to_string()}))
                    .write_to(&mut out, false);
                return;
            }
        };
        let keep = req.keep_alive();
        let path = req.target.split('?').next().unwrap_or("");
        let resp = if path != "/mcp" && path != "/mcp/" {
            // A browser's page or anything else: nothing is done.
            mcp::http::HttpResponse::json(404, &mcp::json!({"error": "the MCP endpoint is /mcp"}))
        } else if mcp.on.load(Ordering::Relaxed) {
            match proxy(mcp, wake) {
                Some(mut handler) => mcp.endpoint.handle(&req, &mut handler),
                None => return,
            }
        } else {
            mcp::http::HttpResponse::json(503, &mcp::json!({"error": MCP_OFF}))
        };
        if resp.write_to(&mut out, keep).is_err() || !keep {
            return;
        }
    }
}

/// Equal keys, compared without stopping at the first difference.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Run a request's commands with `ctx` and answer it: the last command's
/// outcome, or the first failure (the rest are not run). The user's hooks
/// run around each command ([`crate::api::run_hooked`]).
pub fn answer_with(ctx: &mut crate::api::Ctx<'_>, request: Request) {
    let json = match crate::api::parse_script(&request.text) {
        Err(e) => reply_json(false, &e.message, &[]),
        Ok(calls) => {
            let mut last = reply_json(true, "", &[]);
            for (_, call) in calls {
                match crate::api::run_hooked(ctx, &call) {
                    Ok(o) => last = reply_json(true, &o.message, &o.rows),
                    Err(e) => {
                        last = reply_json(false, &format!("{}: {}", call.name, e.message), &[]);
                        break;
                    }
                }
            }
            last
        }
    };
    request.answer(json);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn client(port: u16) -> (BufReader<TcpStream>, TcpStream) {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        (BufReader::new(s.try_clone().unwrap()), s)
    }

    fn line(r: &mut BufReader<TcpStream>) -> String {
        let mut s = String::new();
        r.read_line(&mut s).unwrap();
        s
    }

    /// A server on a free port of this computer. The local API is allowed
    /// in this test process (the network guard; the refusal is tested in a
    /// process of its own).
    fn start() -> Server {
        netguard::allow(|p| p.local_api = true);
        Server::start(0, None, Arc::new(|| {}), netguard::Purpose::LocalApi).unwrap()
    }

    #[test]
    fn a_client_with_the_key_runs_commands_and_one_without_is_turned_away() {
        let server = start();
        let port = server.port();
        // The window's side: answer whatever comes, through the engine.
        let token = server.token().to_owned();
        let worker = std::thread::spawn(move || {
            let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
            let mut served = 0;
            while served < 3 {
                if let Some(r) = server.next_timeout(Duration::from_secs(10)) {
                    let mut ctx = crate::api::Ctx {
                        app: &mut app,
                        settings: None,
                    };
                    answer_with(&mut ctx, r);
                    served += 1;
                } else {
                    break;
                }
            }
            app.state.target_by_name("viaApi").is_some()
        });
        // Wrong key: turned away.
        let (mut r, mut w) = client(port);
        w.write_all(b"token nope\n").unwrap();
        assert!(line(&mut r).contains("\"ok\":false"));
        // The key: ready, then commands.
        let (mut r, mut w) = client(port);
        w.write_all(format!("token {token}\n").as_bytes()).unwrap();
        assert!(line(&mut r).contains("ready"));
        w.write_all(b"target.create name=viaApi at=1500,0,800\n")
            .unwrap();
        let a = line(&mut r);
        assert!(a.contains("\"ok\":true") && a.contains("viaApi"), "{a}");
        w.write_all(b"list what=targets\n").unwrap();
        assert!(line(&mut r).contains("viaApi"));
        w.write_all(b"no.such.command\n").unwrap();
        assert!(line(&mut r).contains("\"ok\":false"));
        assert!(worker.join().unwrap(), "the command changed the station");
    }

    /// The marker that makes [`a_child_that_waits`] wait.
    const WAIT_MARK: &str = "openstation-server-child-waits";

    /// Run by [`a_closed_connection_is_not_held_open_by_a_child_process`] as
    /// a program of its own (this test binary with the marker): it waits
    /// six seconds. Without the marker it ends at once.
    #[test]
    fn a_child_that_waits() {
        if std::env::args().any(|a| a == WAIT_MARK) {
            std::thread::sleep(Duration::from_secs(6));
        }
    }

    /// A program the window starts while a client is connected does not
    /// keep that client's connection: when the server closes it, the client
    /// sees the end at once, not when the program ends. (A socket handle the
    /// program inherited held it open and then reset it: on Windows a
    /// `try_clone` copy of a socket is inheritable.)
    #[test]
    fn a_closed_connection_is_not_held_open_by_a_child_process() {
        let server = start();
        let (mut r, mut w) = client(server.port());
        w.write_all(format!("token {}\n", server.token()).as_bytes())
            .unwrap();
        assert!(line(&mut r).contains("ready"));
        // The server's thread for this client waits for a line now; a
        // program started now gets every handle that can be inherited.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "server::tests::a_child_that_waits", WAIT_MARK])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // The client ends its side; the server's thread ends and closes.
        w.shutdown(std::net::Shutdown::Write).unwrap();
        let started = std::time::Instant::now();
        let mut rest = Vec::new();
        let read = r.read_to_end(&mut rest);
        let waited = started.elapsed();
        let _ = child.kill();
        let _ = child.wait();
        assert!(read.is_ok(), "{read:?} after {waited:?}");
        assert!(
            waited < Duration::from_secs(3),
            "the connection stayed open for {waited:?}"
        );
    }

    #[test]
    fn the_api_key_is_registered_with_the_redactor_when_the_server_starts() {
        let server = start();
        let token = server.token().to_owned();
        drop(server);
        assert_eq!(
            ai_core::secrets::Redactor::scrub(&format!("token {token}")),
            "token ••••"
        );
    }

    /// `api.serve` stops the running server and starts one on the same
    /// port straight away: the port must be free once the old one is
    /// dropped (it was not while the accept thread still held the
    /// listener).
    #[test]
    fn a_server_started_right_after_one_is_dropped_binds_the_same_port() {
        let on = |port| Server::start(port, None, Arc::new(|| {}), netguard::Purpose::LocalApi);
        let mut server = start();
        let port = server.port();
        // While one runs the port is taken (so this test cannot pass by
        // the port simply being free).
        assert!(on(port).is_err(), "a second server bound a taken port");
        for round in 0..5 {
            drop(server);
            server =
                on(port).unwrap_or_else(|e| panic!("round {round}: port {port} still taken: {e}"));
            assert_eq!(server.port(), port);
        }
    }

    #[test]
    fn a_running_server_on_the_wanted_port_is_kept() {
        assert!(needs_restart(None, DEFAULT_PORT));
        assert!(needs_restart(None, 0));
        assert!(!needs_restart(Some(DEFAULT_PORT), DEFAULT_PORT));
        assert!(!needs_restart(Some(50_123), 0));
        assert!(needs_restart(Some(DEFAULT_PORT), DEFAULT_PORT + 1));
    }

    #[test]
    fn keys_differ_and_compare_whole() {
        assert_ne!(new_token(), new_token());
        assert_eq!(new_token().len(), 32);
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
