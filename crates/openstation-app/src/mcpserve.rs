//! The MCP server's ways in (M8, ADR-013): how an AI application reaches
//! the station.
//!
//! - **`openstation-app --mcp`** (stdio; the AI application starts it):
//!   when an OpenStation window runs with MCP on, the process only
//!   forwards lines between the application and the window's local API
//!   ([`bridge`]): the window's station is changed, live, under the
//!   user's eyes. Otherwise it serves a headless OpenStation itself
//!   ([`Headless`]), on an empty station or the file `--open` names.
//! - **The window** answers MCP on its local-API port: a connection that
//!   sends `mcp` after the key speaks MCP over lines (the bridge), and
//!   `POST /mcp` with the key as a bearer token is Streamable HTTP. The
//!   protocol runs on the connection's thread; each tool call and resource
//!   read goes to the window's thread as a [`Job`] ([`WindowProxy`]),
//!   where the user can be asked before anything changes.
//! - [`setup`]: adding OpenStation to Claude Code, Claude Desktop, VS
//!   Code, Codex or Cursor.

use crate::agent::{self, Env, Next};
use crate::hook::AppAutomation;
use crate::settings::PermissionMode;
use mcp::{Handler, Map, ServerInfo, ToolCall, ToolReply, ToolResult, Value};
use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A headless OpenStation answering one MCP client.
pub struct Headless {
    /// The station (or backup) it works on.
    pub app: AppAutomation,
    /// What may change without asking.
    pub mode: PermissionMode,
}

impl Handler for Headless {
    fn info(&self) -> ServerInfo {
        agent::info()
    }

    fn tools(&mut self) -> Vec<Value> {
        agent::tools()
    }

    fn call_tool(&mut self, call: &ToolCall) -> ToolReply {
        let env = Env {
            mode: self.mode,
            window: false,
        };
        match agent::call(&mut self.app, &env, call) {
            Next::Reply(r) => r,
            Next::Run { call, changes } => {
                ToolReply::Done(agent::run_live(&mut self.app, &call, &changes))
            }
            // Without a window these do not come back; answer plainly if
            // they ever do.
            Next::Approve(a) => ToolReply::Done(ToolResult::error(format!(
                "{} needs the user's approval, and there is no window to ask in",
                a.call
            ))),
            Next::AskHere { questions, .. } => ToolReply::Done(ToolResult::error(
                questions
                    .iter()
                    .map(|q| q.message.clone())
                    .collect::<Vec<_>>()
                    .join("\n"),
            )),
            // A picture drawn offscreen; the station's camera stays.
            Next::Capture { view, fit } => ToolReply::Done(crate::render::offscreen::view_result(
                &self.app,
                &view,
                fit.as_deref(),
            )),
        }
    }

    fn resources(&mut self) -> Vec<Value> {
        agent::resources()
    }

    fn resource_templates(&mut self) -> Vec<Value> {
        agent::resource_templates()
    }

    fn read_resource(&mut self, uri: &str) -> Option<Vec<Value>> {
        agent::read_resource(&mut self.app, uri)
    }

    fn prompts(&mut self) -> Vec<Value> {
        agent::prompts()
    }

    fn get_prompt(&mut self, name: &str, args: &Map<String, Value>) -> Result<Value, String> {
        agent::get_prompt(name, args)
    }
}

/// Answer a job with a headless OpenStation (`--serve`: MCP over the
/// local API's port without a window).
pub fn answer_job(h: &mut Headless, job: Job) {
    match job {
        Job::Tool { call, reply } => {
            let _ = reply.send(h.call_tool(&call));
        }
        Job::Resource { uri, reply } => {
            let _ = reply.send(h.read_resource(&uri));
        }
    }
}

/// How `--mcp` served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Served {
    /// It forwarded to the open window.
    Window,
    /// It served a headless OpenStation.
    Headless,
}

/// `--mcp`: forward to the open window when it takes MCP, otherwise serve
/// headless on standard input and output until the client closes them.
/// `log` writes a line to the error stream (the client's MCP log).
///
/// # Errors
/// The file to open cannot be opened, or reading or writing failed.
pub fn run_stdio(
    open: Option<&std::path::Path>,
    headless_only: bool,
    api_file: Option<&std::path::Path>,
    log: &dyn Fn(&str),
) -> Result<Served, String> {
    // This process is the MCP server an AI application started: the bridge
    // to the window is its purpose. The rest follows the settings, as in
    // every headless run.
    netguard::set_policy(
        crate::settings::default_store()
            .map(crate::settings::Settings::load)
            .map_or_else(netguard::Policy::default, |s| s.net_policy()),
    );
    netguard::allow(|p| p.mcp_process = true);
    if !headless_only {
        match bridge(api_file, log) {
            Ok(true) => return Ok(Served::Window),
            Ok(false) => {}
            Err(e) => log(&format!(
                "OpenStation MCP: the window did not answer ({e}); serving headless"
            )),
        }
    }
    let mut app = AppAutomation {
        // `diagnostics` reads this run's log and crash folders.
        diag: crate::diag::DiagDirs::user_default(),
        // The user's hooks (`hooks.json` beside the settings).
        hooks: crate::hooks::HookSet::user(),
        // The user's Python extensions, with the Developer section on.
        ext: crate::ext::ExtHost::for_user(),
        ..AppAutomation::default()
    };
    if let Some(p) = open {
        let mut ctx = crate::api::Ctx {
            app: &mut app,
            settings: None,
        };
        crate::api::run_hooked(
            &mut ctx,
            &crate::api::Call::new("open").with("path", p.display()),
        )
        .map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let saved = crate::settings::default_store().map(crate::settings::Settings::load);
    // Pictures of the 3D view take the saved look (theme, lines).
    if let Some(s) = &saved {
        crate::render::offscreen::use_settings(s);
    }
    let mode = saved.map_or(PermissionMode::Ask, |s| s.ai_mode());
    log(&format!(
        "OpenStation MCP {} headless ({} mode): no window with MCP on",
        env!("CARGO_PKG_VERSION"),
        mode.id()
    ));
    let mut handler = Headless { app, mode };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    ::log::info!(target: "mcp", "MCP session started (headless, {} mode)", mode.id());
    let served = mcp::stdio::serve(stdin.lock(), stdout.lock(), &mut handler);
    ::log::info!(target: "mcp", "MCP session ended");
    served.map_err(|e| e.to_string())?;
    Ok(Served::Headless)
}

/// The port and key of the window running now (its `api.txt`, or the
/// file `--api-file` names).
fn window_api(file: Option<&std::path::Path>) -> Option<(u16, String)> {
    let path = match file {
        Some(f) => f.to_path_buf(),
        None => crate::server::default_file()?,
    };
    let text = std::fs::read_to_string(path).ok()?;
    let value = |k: &str| {
        text.lines()
            .filter_map(|l| l.split_once('='))
            .find(|(a, _)| a.trim() == k)
            .map(|(_, v)| v.trim().to_owned())
    };
    Some((value("port")?.parse().ok()?, value("token")?))
}

/// Forward standard input and output to the window's MCP. `Ok(false)` when
/// no window runs or its MCP is off.
fn bridge(file: Option<&std::path::Path>, log: &dyn Fn(&str)) -> std::io::Result<bool> {
    let Some((port, token)) = window_api(file) else {
        return Ok(false);
    };
    netguard::check(
        netguard::Purpose::McpBridge,
        netguard::Reach::Connect {
            host: "127.0.0.1".to_owned(),
            port,
        },
    )
    .map_err(|d| std::io::Error::new(std::io::ErrorKind::PermissionDenied, d.why))?;
    let Ok(stream) = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(800),
    ) else {
        return Ok(false);
    };
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut out = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    out.write_all(format!("token {token}\nmcp\n").as_bytes())?;
    out.flush()?;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if !line.contains("\"ok\":true") {
        return Ok(false);
    }
    line.clear();
    reader.read_line(&mut line)?;
    if !line.contains("\"ok\":true") {
        log("OpenStation MCP: the open window has MCP off (Preferences, AI applications)");
        return Ok(false);
    }
    reader.get_ref().set_read_timeout(None)?;
    log(&format!(
        "OpenStation MCP {}: working in the open window (port {port})",
        env!("CARGO_PKG_VERSION")
    ));
    // The client's lines to the window, on their own thread.
    let mut to_window = out;
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut lines = stdin.lock();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match lines.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if to_window
                        .write_all(&buf)
                        .and_then(|()| to_window.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
        let _ = to_window.shutdown(std::net::Shutdown::Write);
    });
    // The window's lines to the client.
    let stdout = std::io::stdout();
    let mut w = stdout.lock();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        w.write_all(&buf)?;
        w.flush()?;
    }
    Ok(true)
}

// ---- The window's side ---------------------------------------------------

/// A tool call or resource read for the window's thread.
pub enum Job {
    /// Run a tool; answer when done (the user may be asked first).
    Tool {
        /// The call.
        call: ToolCall,
        /// Where the answer goes.
        reply: Sender<ToolReply>,
    },
    /// Read a resource.
    Resource {
        /// Its URI.
        uri: String,
        /// Where the contents go (`None`: no such resource).
        reply: Sender<Option<Vec<Value>>>,
    },
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tool { call, .. } => write!(f, "Job::Tool({})", call.name),
            Self::Resource { uri, .. } => write!(f, "Job::Resource({uri})"),
        }
    }
}

/// An AI application seen lately.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// Its name, as it gave it.
    pub name: String,
    /// When it last called.
    pub at: Instant,
    /// Calls made.
    pub calls: usize,
}

/// The AI applications that called the window.
#[derive(Debug, Default)]
pub struct Clients(Mutex<Vec<Seen>>);

impl Clients {
    /// One more call from `name`.
    pub fn note(&self, name: &str) {
        let name = if name.is_empty() {
            "an AI application"
        } else {
            name
        };
        if let Ok(mut v) = self.0.lock() {
            match v.iter_mut().find(|s| s.name == name) {
                Some(s) => {
                    s.at = Instant::now();
                    s.calls += 1;
                }
                None => v.push(Seen {
                    name: name.to_owned(),
                    at: Instant::now(),
                    calls: 1,
                }),
            }
        }
    }

    /// Who called, most recent first.
    #[must_use]
    pub fn list(&self) -> Vec<Seen> {
        let mut v = self.0.lock().map(|v| v.clone()).unwrap_or_default();
        v.sort_by_key(|s| std::cmp::Reverse(s.at));
        v
    }
}

/// The protocol's [`Handler`] on a connection's thread: tool calls and
/// resource reads go to the window's thread and wait for its answer.
pub struct WindowProxy {
    /// To the window's thread.
    pub jobs: Sender<Job>,
    /// Ask the window for a frame (it picks jobs up each frame).
    pub wake: Arc<dyn Fn() + Send + Sync>,
    /// Who called.
    pub clients: Arc<Clients>,
}

impl Handler for WindowProxy {
    fn info(&self) -> ServerInfo {
        agent::info()
    }

    fn tools(&mut self) -> Vec<Value> {
        agent::tools()
    }

    fn call_tool(&mut self, call: &ToolCall) -> ToolReply {
        self.clients.note(&call.client);
        let (tx, rx) = mpsc::channel();
        if self
            .jobs
            .send(Job::Tool {
                call: call.clone(),
                reply: tx,
            })
            .is_err()
        {
            return ToolReply::Done(ToolResult::error("the OpenStation window closed"));
        }
        (self.wake)();
        rx.recv()
            .unwrap_or_else(|_| ToolReply::Done(ToolResult::error("the OpenStation window closed")))
    }

    fn resources(&mut self) -> Vec<Value> {
        agent::resources()
    }

    fn resource_templates(&mut self) -> Vec<Value> {
        agent::resource_templates()
    }

    fn read_resource(&mut self, uri: &str) -> Option<Vec<Value>> {
        let (tx, rx) = mpsc::channel();
        self.jobs
            .send(Job::Resource {
                uri: uri.to_owned(),
                reply: tx,
            })
            .ok()?;
        (self.wake)();
        rx.recv().ok().flatten()
    }

    fn prompts(&mut self) -> Vec<Value> {
        agent::prompts()
    }

    fn get_prompt(&mut self, name: &str, args: &Map<String, Value>) -> Result<Value, String> {
        agent::get_prompt(name, args)
    }
}

pub mod setup {
    //! Adding OpenStation to an AI application: the command, settings entry
    //! or registration that starts `openstation-app --mcp`, per each
    //! application's own documentation (decisions.md: M8 stage 1 and
    //! "Microsoft Copilot"). Cursor's format could not be checked: it is
    //! shown, not written. (Microsoft 365 Copilot and Copilot Studio reach
    //! only servers on the internet, so they are not offered.)

    use mcp::{Handler, NoPeer, ServerInfo, Session, ToolCall, ToolReply, Value, json};
    use std::path::{Path, PathBuf};

    /// An AI application.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Client {
        /// Claude Code (`claude mcp add`).
        ClaudeCode,
        /// Claude Desktop (`claude_desktop_config.json`).
        ClaudeDesktop,
        /// OpenAI Codex (`~/.codex/config.toml`).
        Codex,
        /// Cursor (shown only).
        Cursor,
        /// GitHub Copilot in VS Code and its CLI
        /// (`~/.copilot/mcp-config.json`).
        GitHubCopilot,
        /// GitHub Copilot in Visual Studio (`%USERPROFILE%\.mcp.json`).
        VisualStudio,
        /// Agents on Windows that use the on-device agent registry
        /// (`odr.exe mcp add` with an MCPB manifest).
        WindowsAgents,
    }

    impl Client {
        /// Every application, in menu order.
        pub const ALL: [Self; 7] = [
            Self::ClaudeCode,
            Self::ClaudeDesktop,
            Self::Codex,
            Self::Cursor,
            Self::GitHubCopilot,
            Self::VisualStudio,
            Self::WindowsAgents,
        ];

        /// Its name in commands.
        #[must_use]
        pub fn id(self) -> &'static str {
            match self {
                Self::ClaudeCode => "claude-code",
                Self::ClaudeDesktop => "claude-desktop",
                Self::Codex => "codex",
                Self::Cursor => "cursor",
                Self::GitHubCopilot => "github-copilot",
                Self::VisualStudio => "visual-studio",
                Self::WindowsAgents => "windows",
            }
        }

        /// Its display name.
        #[must_use]
        pub fn title(self) -> &'static str {
            match self {
                Self::ClaudeCode => "Claude Code",
                Self::ClaudeDesktop => "Claude Desktop",
                Self::Codex => "OpenAI Codex",
                Self::Cursor => "Cursor",
                Self::GitHubCopilot => "GitHub Copilot (VS Code, CLI)",
                Self::VisualStudio => "Visual Studio (GitHub Copilot)",
                Self::WindowsAgents => "Windows agents (on-device registry)",
            }
        }

        /// One of Microsoft's Copilots (shown together).
        #[must_use]
        pub fn microsoft(self) -> bool {
            matches!(
                self,
                Self::GitHubCopilot | Self::VisualStudio | Self::WindowsAgents
            )
        }

        /// The application a name means (`vscode` is GitHub Copilot's).
        #[must_use]
        pub fn from_id(id: &str) -> Option<Self> {
            let id = id.trim();
            if id.eq_ignore_ascii_case("vscode") {
                return Some(Self::GitHubCopilot);
            }
            Self::ALL
                .into_iter()
                .find(|c| c.id().eq_ignore_ascii_case(id))
        }

        /// OpenStation writes its settings itself (Claude Code adds servers
        /// with its own command; Cursor's format is not checked).
        #[must_use]
        pub fn writable(self) -> bool {
            matches!(
                self,
                Self::ClaudeDesktop
                    | Self::Codex
                    | Self::GitHubCopilot
                    | Self::VisualStudio
                    | Self::WindowsAgents
            )
        }
    }

    /// What to do, as text.
    #[derive(Debug, Clone, PartialEq, Eq, Default)]
    pub struct Shown {
        /// One sentence.
        pub title: String,
        /// The command or settings lines to copy (none: nothing to copy).
        pub lines: Vec<String>,
        /// More to know, after the title.
        pub note: String,
    }

    fn var(k: &str) -> Option<PathBuf> {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    fn home() -> Option<PathBuf> {
        if cfg!(windows) {
            var("USERPROFILE").or_else(|| var("HOME"))
        } else {
            var("HOME")
        }
    }

    /// The settings file the application reads (for Windows agents: the
    /// manifest OpenStation writes beside its own settings).
    #[must_use]
    pub fn config_path(c: Client) -> Option<PathBuf> {
        match c {
            Client::ClaudeCode => None,
            Client::ClaudeDesktop => {
                if cfg!(windows) {
                    var("APPDATA").map(|d| d.join("Claude").join("claude_desktop_config.json"))
                } else if cfg!(target_os = "macos") {
                    home().map(|h| {
                        h.join("Library")
                            .join("Application Support")
                            .join("Claude")
                            .join("claude_desktop_config.json")
                    })
                } else {
                    var("XDG_CONFIG_HOME")
                        .or_else(|| home().map(|h| h.join(".config")))
                        .map(|d| d.join("Claude").join("claude_desktop_config.json"))
                }
            }
            Client::GitHubCopilot => var("COPILOT_HOME")
                .or_else(|| home().map(|h| h.join(".copilot")))
                .map(|d| d.join("mcp-config.json")),
            Client::VisualStudio => home().map(|h| h.join(".mcp.json")),
            Client::WindowsAgents => crate::settings::default_store()
                .and_then(|s| s.parent().map(Path::to_path_buf))
                .map(|d| d.join("mcp-bundle").join("manifest.json")),
            Client::Codex => home().map(|h| h.join(".codex").join("config.toml")),
            Client::Cursor => home().map(|h| h.join(".cursor").join("mcp.json")),
        }
    }

    /// The object that holds the servers in the application's JSON.
    fn servers_key(c: Client) -> &'static str {
        match c {
            Client::VisualStudio => "servers",
            _ => "mcpServers",
        }
    }

    fn entry(c: Client, exe: &Path) -> Value {
        let exe = exe.display().to_string();
        match c {
            Client::GitHubCopilot => {
                json!({"type": "stdio", "command": exe, "args": ["--mcp"], "tools": ["*"]})
            }
            Client::VisualStudio => json!({"type": "stdio", "command": exe, "args": ["--mcp"]}),
            _ => json!({"command": exe, "args": ["--mcp"]}),
        }
    }

    /// The Codex settings section.
    #[must_use]
    pub fn codex_section(exe: &Path) -> String {
        let exe = exe.display().to_string();
        // A TOML literal string needs no escapes (unless it holds a ').
        let quoted = if exe.contains('\'') {
            format!("\"{}\"", exe.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            format!("'{exe}'")
        };
        format!("[mcp_servers.openstation]\ncommand = {quoted}\nargs = [\"--mcp\"]\n")
    }

    /// The JSON settings text with OpenStation added under `key`
    /// (`mcpServers` or `servers`; other servers and settings kept).
    ///
    /// # Errors
    /// The existing text is not a JSON object.
    pub fn merge_json(existing: Option<&str>, key: &str, server: Value) -> Result<String, String> {
        let mut root: Value = match existing.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => serde_json::from_str(t)
                .map_err(|e| format!("the settings file is not JSON ({e})"))?,
            None => json!({}),
        };
        let Some(obj) = root.as_object_mut() else {
            return Err("the settings file is not a JSON object".to_owned());
        };
        let servers = obj.entry(key.to_owned()).or_insert_with(|| json!({}));
        let Some(servers) = servers.as_object_mut() else {
            return Err(format!("{key} in the settings file is not an object"));
        };
        servers.insert("openstation".to_owned(), server);
        serde_json::to_string_pretty(&root).map_err(|e| e.to_string())
    }

    /// The server's own answers, for the Windows manifest.
    struct Answers;

    impl Handler for Answers {
        fn info(&self) -> ServerInfo {
            crate::agent::info()
        }
        fn tools(&mut self) -> Vec<Value> {
            crate::agent::tools()
        }
        fn call_tool(&mut self, _: &ToolCall) -> ToolReply {
            ToolReply::Unknown
        }
    }

    /// The MCPB manifest (spec 0.3) Windows' on-device agent registry
    /// takes for a local server: a binary started as `<exe> --mcp`, with
    /// the `_meta` Windows requires — the server's own answers to
    /// `initialize` and `tools/list` — and the server's name and version,
    /// which must match what it answers.
    #[must_use]
    pub fn windows_manifest(exe: &Path) -> Value {
        let mut s = Session::new();
        let init = s
            .request(
                "initialize",
                &json!({"protocolVersion": mcp::LEGACY[0], "capabilities": {}, "clientInfo": {"name": "Windows"}}),
                &mut Answers,
                &mut NoPeer,
            )
            .unwrap_or_default();
        let tools = s
            .request("tools/list", &json!({}), &mut Answers, &mut NoPeer)
            .unwrap_or_default();
        let info = crate::agent::info();
        // Windows reads this manifest, and the path may be a Windows one
        // whatever system this runs on: take the name after the last
        // separator of either kind.
        let shown = exe.to_string_lossy();
        let file = shown
            .rsplit(['\\', '/'])
            .next()
            .filter(|name| !name.is_empty())
            .map_or_else(|| "openstation-app.exe".to_owned(), str::to_owned);
        json!({
            "manifest_version": "0.3",
            "name": info.name,
            "display_name": info.title,
            "version": info.version,
            "description": info.description,
            "author": {"name": "OpenStation"},
            "server": {
                "type": "binary",
                "entry_point": file,
                "mcp_config": {"command": exe.display().to_string(), "args": ["--mcp"], "env": {}}
            },
            "compatibility": {"platforms": ["win32"]},
            "_meta": {"com.microsoft.windows": {"static_responses": {
                "initialize": init,
                "tools/list": tools
            }}}
        })
    }

    /// Windows' registry tool, when this Windows has one.
    fn odr() -> Option<PathBuf> {
        let on_path = std::env::var_os("PATH").and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join("odr.exe"))
                .find(|f| f.is_file())
        });
        on_path.or_else(|| {
            var("WINDIR")
                .map(|w| w.join("System32").join("odr.exe"))
                .filter(|f| f.is_file())
        })
    }

    /// The command or settings entry, as text.
    #[must_use]
    pub fn show(c: Client, exe: &Path) -> Shown {
        let path = config_path(c).map_or_else(|| "?".to_owned(), |p| p.display().to_string());
        let json_lines = |c: Client| -> Vec<String> {
            merge_json(None, servers_key(c), entry(c, exe))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        };
        match c {
            Client::ClaudeCode => Shown {
                title: "Claude Code: run this in a terminal".to_owned(),
                lines: vec![format!(
                    "claude mcp add --transport stdio --scope user openstation -- \"{}\" --mcp",
                    exe.display()
                )],
                note: String::new(),
            },
            Client::Codex => Shown {
                title: format!("OpenAI Codex: add this to {path}"),
                lines: codex_section(exe).lines().map(str::to_owned).collect(),
                note: String::new(),
            },
            Client::Cursor => Shown {
                title: format!(
                    "Cursor: add this in Cursor's MCP settings ({path})"
                ),
                lines: json_lines(c),
                note: "Cursor's format could not be checked against its documentation.".to_owned(),
            },
            Client::VisualStudio => Shown {
                title: format!(
                    "Visual Studio 2026 or 2022 (17.14 or later), GitHub Copilot agent mode: add this to {path}"
                ),
                lines: json_lines(c),
                note: String::new(),
            },
            Client::WindowsAgents => Shown {
                title: "Windows agents (GitHub Copilot in Visual Studio and VS Code, Windows' own connectors) find MCP servers in Windows' on-device agent registry: Windows build 26220.7262 or later, in preview. Write its settings writes OpenStation's manifest and runs".to_owned(),
                lines: vec![format!("odr.exe mcp add \"{path}\"")],
                note: "OpenStation is not an MSIX package, so Windows runs it only with Settings > System > Advanced > AI components > Reduce protections for agent connectors on.".to_owned(),
            },
            _ => Shown {
                title: format!("{}: add this to {path}", c.title()),
                lines: json_lines(c),
                note: String::new(),
            },
        }
    }

    /// Write OpenStation into the application's settings file (other
    /// settings kept), or for Windows agents write the manifest and
    /// register it. Says what it did.
    ///
    /// # Errors
    /// The application is not one OpenStation writes for, there is no
    /// home folder, or the file cannot be read, parsed or written.
    pub fn write(c: Client, exe: &Path) -> Result<String, String> {
        if !c.writable() {
            let s = show(c, exe);
            return Err(format!("{}. {} {}", s.title, s.note, s.lines.join(" "))
                .trim()
                .to_owned());
        }
        let path = config_path(c).ok_or("there is no home folder to find the settings in")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        if c == Client::WindowsAgents {
            let text =
                serde_json::to_string_pretty(&windows_manifest(exe)).map_err(|e| e.to_string())?;
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            let Some(tool) = odr() else {
                return Ok(format!(
                    "OpenStation's manifest is written ({}), but this Windows has no on-device agent registry (odr.exe; Windows build 26220.7262 or later, in preview): register it with odr.exe mcp add when it does",
                    path.display()
                ));
            };
            // A program on this computer (the agent registry): recorded by
            // the network guard, which always allows such a start.
            netguard::check(
                netguard::Purpose::Spawn,
                netguard::Reach::Spawn {
                    program: "odr.exe".to_owned(),
                },
            )
            .map_err(|d| d.to_string())?;
            let mut cmd = std::process::Command::new(&tool);
            cmd.args(["mcp", "add"]).arg(&path);
            // A console program: no console window flashes up from the
            // window (the optimized program has no console to share).
            crate::ext::runtime::no_window(&mut cmd);
            let out = cmd
                .output()
                .map_err(|e| format!("{}: {e}", tool.display()))?;
            let said = String::from_utf8_lossy(if out.status.success() {
                &out.stdout
            } else {
                &out.stderr
            })
            .trim()
            .to_owned();
            return if out.status.success() {
                Ok(format!(
                    "registered with Windows' on-device agent registry ({said}); if agents do not list it, turn on Settings > System > Advanced > AI components > Reduce protections for agent connectors"
                ))
            } else {
                Err(format!("odr.exe did not register OpenStation: {said}"))
            };
        }
        let existing = match std::fs::read_to_string(&path) {
            Ok(t) => Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let text = match c {
            Client::Codex => {
                let old = existing.unwrap_or_default();
                if old.contains("[mcp_servers.openstation]") {
                    return Ok(format!(
                        "{} already names OpenStation (left as it is)",
                        path.display()
                    ));
                }
                let sep = if old.is_empty() || old.ends_with("\n\n") {
                    ""
                } else if old.ends_with('\n') {
                    "\n"
                } else {
                    "\n\n"
                };
                format!("{old}{sep}{}", codex_section(exe))
            }
            _ => merge_json(existing.as_deref(), servers_key(c), entry(c, exe))?,
        };
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(format!(
            "{} will start OpenStation's MCP server (written to {}; restart {} to load it)",
            c.title(),
            path.display(),
            c.title()
        ))
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    mod tests {
        use super::*;

        #[test]
        fn settings_entries_keep_what_was_there() {
            let exe = Path::new(r"C:\Program Files\OpenStation\openstation-app.exe");
            let merged = merge_json(
                Some(r#"{"theme":"dark","mcpServers":{"other":{"command":"x"}}}"#),
                "mcpServers",
                entry(Client::ClaudeDesktop, exe),
            )
            .unwrap();
            let v: Value = serde_json::from_str(&merged).unwrap();
            assert_eq!(v["theme"], "dark");
            assert_eq!(v["mcpServers"]["other"]["command"], "x");
            assert_eq!(v["mcpServers"]["openstation"]["args"][0], "--mcp");
            assert_eq!(
                v["mcpServers"]["openstation"]["command"],
                r"C:\Program Files\OpenStation\openstation-app.exe"
            );
            assert!(merge_json(Some("[1]"), "mcpServers", json!({})).is_err());
            let codex = codex_section(exe);
            assert!(
                codex.contains(r"command = 'C:\Program Files\OpenStation\openstation-app.exe'")
            );
            assert!(show(Client::ClaudeCode, exe).lines[0].starts_with("claude mcp add"));
            assert!(write(Client::Cursor, exe).is_err());
            assert_eq!(Client::from_id("VSCode"), Some(Client::GitHubCopilot));
        }

        #[test]
        fn microsofts_copilots() {
            let exe = Path::new(r"C:\Program Files\OpenStation\openstation-app.exe");
            // Visual Studio: `servers` with a stdio entry.
            let vs: Value = serde_json::from_str(
                &merge_json(
                    None,
                    servers_key(Client::VisualStudio),
                    entry(Client::VisualStudio, exe),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(vs["servers"]["openstation"]["type"], "stdio");
            assert_eq!(vs["servers"]["openstation"]["args"][0], "--mcp");
            // Windows: an MCPB 0.3 binary manifest whose name and version
            // are what the server answers, with its answers in _meta.
            let m = windows_manifest(exe);
            assert_eq!(m["manifest_version"], "0.3");
            assert_eq!(m["server"]["type"], "binary");
            assert_eq!(m["server"]["entry_point"], "openstation-app.exe");
            assert_eq!(m["server"]["mcp_config"]["args"][0], "--mcp");
            let answers = &m["_meta"]["com.microsoft.windows"]["static_responses"];
            assert_eq!(answers["initialize"]["serverInfo"]["name"], m["name"]);
            assert_eq!(answers["initialize"]["serverInfo"]["version"], m["version"]);
            assert!(answers["tools/list"]["tools"].as_array().unwrap().len() > 60);
            assert_eq!(
                Client::ALL.iter().filter(|c| c.microsoft()).count(),
                3,
                "the Microsoft Copilot section"
            );
            assert!(
                Client::from_id("microsoft-365").is_none(),
                "not offered: internet servers only"
            );
        }
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_window_proxy_waits_for_the_windows_answer() {
        let (tx, rx) = mpsc::channel::<Job>();
        let clients = Arc::new(Clients::default());
        let mut proxy = WindowProxy {
            jobs: tx,
            wake: Arc::new(|| {}),
            clients: Arc::clone(&clients),
        };
        let window = std::thread::spawn(move || {
            let mut app = AppAutomation::new(crate::state::AppState::demo());
            for _ in 0..2 {
                match rx.recv().unwrap() {
                    Job::Tool { call, reply } => {
                        let env = Env {
                            mode: PermissionMode::Auto,
                            window: true,
                        };
                        let r = match agent::call(&mut app, &env, &call) {
                            Next::Run { call, changes } => {
                                ToolReply::Done(agent::run_live(&mut app, &call, &changes))
                            }
                            Next::Reply(r) => r,
                            other => panic!("{other:?}"),
                        };
                        reply.send(r).unwrap();
                    }
                    Job::Resource { uri, reply } => {
                        reply.send(agent::read_resource(&mut app, &uri)).unwrap();
                    }
                }
            }
        });
        let r = proxy.call_tool(&ToolCall {
            name: "find".into(),
            arguments: mcp::json!({"text": "table"}).as_object().cloned().unwrap(),
            answers: Map::new(),
            can_ask: false,
            client: "Claude Code".into(),
        });
        let ToolReply::Done(r) = r else { panic!() };
        assert!(
            r.to_json()["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Table")
        );
        assert!(proxy.read_resource("openstation://guide").is_some());
        window.join().unwrap();
        assert_eq!(clients.list()[0].name, "Claude Code");
    }
}
