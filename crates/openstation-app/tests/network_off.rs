//! SC-M8-10: with the assistant, MCP and the local API off (the defaults),
//! a whole session opens no network connection.
//!
//! One test in a test binary of its own: the network guard keeps one state
//! per process, and every other test file that needs a site allowed turns
//! it on for its whole process. Here nothing turns anything on.
//!
//! - **In this process:** a session through the engine (`api::run`) with
//!   settings in memory builds, checks, simulates, measures, saves, opens
//!   and exports a station and a controller backup, sets up providers of
//!   every preset, and is refused `ai.test` and `ai.ask` for each before
//!   any transport. The guard records nothing at all. Then every kind of
//!   site the session could reach without a window is called directly, past
//!   the commands' own refusal: the system's HTTP transport, a chat turn of
//!   every wire format and every way of signing in (keys, AWS signatures for
//!   Amazon Bedrock, Google's Application Default Credentials, the Azure
//!   CLI, the AWS CLI, a token command, an OAuth renewal), the local API's
//!   and MCP's listener and the sign-in listener. The guard refuses each and
//!   records it, and nothing is allowed.
//! - **In a child process:** the real program runs the same session from a
//!   script (`--script`) in a temporary profile, with more simulations so
//!   that its run outlasts an endpoint listing, `ai.test` last. It must end
//!   with the refusal, and the network report it writes at exit
//!   (`OPENSTATION_NET_REPORT`) must list no attempt. On Windows the
//!   system's list of TCP and UDP endpoints (`netstat -ano`, IPv4 and IPv6)
//!   is read back to back while the child runs: no row may belong to it.
//!   macOS and Linux have no such listing here; the in-process record and
//!   the report file are the evidence there.
//!
//! What it cannot prove: commands the session does not run; the window
//! (graphics driver, file dialogs, accessibility); name lookups the
//! system's own service makes; a connection shorter than the time between
//! two listings (the guard's record catches those). The test never changes
//! its own environment, and its child gets a temporary profile with keys
//! kept in memory: nothing of this computer's settings, key store or
//! documents is read or written. The full story: docs/decisions.md,
//! package M8-3c2.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stdout
)]

use ai_core::auth::{CmdOut, Env, MapEnv, RunLimits, SystemEnv};
use ai_core::http::{HttpError, HttpHead, HttpRequest, Transport, Url};
use ai_core::oauth::{
    Endpoints, LoopHost, Loopback, OAuth, OAuthError, Profile, Record, Redirect, TokenSet,
};
use ai_core::providers::{Auth, AwsSource, KeyPlace, Provider};
use ai_core::secrets::{Helpers, MemoryStore, SecretStore, key_name};
use netguard::{ASSISTANT_OFF, Purpose, Reach};
use openstation_app::api::{self, Call, Ctx};
use openstation_app::hook::AppAutomation;
use openstation_app::settings::Settings;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A fresh, empty folder for this test.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openstation-netoff-{tag}-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The session, one command per line: build, check, simulate, measure,
/// save, open and export a station (files into `out`), open and export the
/// backup at `cell`, set up a provider on this computer, look at providers,
/// spending and the network report, and last ask for a provider test, which
/// the assistant switch refuses.
fn session(out: &Path, cell: &Path) -> Vec<String> {
    let at = |name: &str| out.join(name).display().to_string();
    vec![
        "station.new name=Offline table=true".to_owned(),
        "target.create name=pA at=1500,0,730".to_owned(),
        "target.create name=pB at=1600,0,730".to_owned(),
        "path.new name=Cut".to_owned(),
        "path.add path=Cut target=pA kind=j".to_owned(),
        "path.add path=Cut target=pB".to_owned(),
        "program.check".to_owned(),
        "simulate".to_owned(),
        "reach.check".to_owned(),
        "measure a=target:pA b=target:pB keep=true".to_owned(),
        format!("measure.export file=\"{}\"", at("m.csv")),
        format!("export.program path=\"{}\"", at("p.tar")),
        format!("save path=\"{}\"", at("s.ostation")),
        format!("open path=\"{}\"", at("s.ostation")),
        format!("open path=\"{}\"", cell.display()),
        "program.check".to_owned(),
        format!("export.backup path=\"{}\"", at("cell-out")),
        "ai.provider.add id=local kind=anthropic url=http://127.0.0.1:9 model=m auth=none"
            .to_owned(),
        "ai.provider.list".to_owned(),
        format!("ai.usage path=\"{}\"", at("usage.csv")),
        "net.report".to_owned(),
        "ai.test".to_owned(),
    ]
}

/// How many times the child's script simulates and checks reach again after
/// the session's own `reach.check`: the real program's run must outlast an
/// endpoint listing by a wide margin, or on a slow system no listing would
/// lie wholly within it (one `netstat -ano` took 16 to 95 ms on the
/// development PC, the session alone 201 to 382 ms; with 80 more pairs
/// the run lasts over a second there, about ten listings long).
const PAD: usize = 80;

/// The session as the child's script runs it: [`session`] with [`PAD`]
/// more `simulate` and `reach.check` lines after its `reach.check`, so the
/// station is still the one simulated.
fn child_session(out: &Path, cell: &Path) -> Vec<String> {
    let mut lines = session(out, cell);
    let after = lines
        .iter()
        .position(|l| l == "reach.check")
        .map_or(0, |i| i + 1);
    let pad = (0..PAD).flat_map(|_| ["simulate".to_owned(), "reach.check".to_owned()]);
    lines.splice(after..after, pad);
    lines
}

/// A request's purpose and the host it was meant for, as a transport saw
/// it.
type Sent = (Purpose, String);

/// The system's transport, with every request sent to `127.0.0.1:port` (a
/// listener of this test) in place of its own address. The network guard
/// sits inside the system transport and asks about the request's purpose,
/// so moving the address changes only where a request would go if the
/// guard let it pass: never off this computer (a sign-in's own address,
/// Google's token endpoint say, is fixed in the code). What each request
/// was meant for is kept, so the test sees that every flow reached its
/// transport with the right purpose, on every system.
struct ToLoopback {
    port: u16,
    inner: Box<dyn Transport>,
    sent: Mutex<Vec<Sent>>,
}

impl Transport for ToLoopback {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        let url = Url::parse(&req.url)?;
        self.sent.lock().unwrap().push((req.purpose, url.host));
        let moved = HttpRequest {
            url: format!("http://127.0.0.1:{}{}", self.port, url.path),
            ..req.clone()
        };
        self.inner.send(&moved, sink, cancel)
    }
}

/// A program that does not exist: what [`Harmless`] starts in place of a
/// credential program.
const NO_SUCH_PROGRAM: &str = "openstation-netoff-no-such-program";

/// The sign-in environment of the direct calls: variables and files from
/// memory (fake AWS keys, a fake Google credentials file), and programs
/// started through the real system code, which asks the network guard
/// first, but always a program that does not exist. If the guard let a
/// start pass, nothing of this computer's (the Azure CLI, the AWS CLI)
/// would run.
struct Harmless(MapEnv);

impl Env for Harmless {
    fn var(&self, name: &str) -> Option<String> {
        self.0.var(name)
    }
    fn home(&self) -> Option<PathBuf> {
        self.0.home()
    }
    fn read(&self, path: &Path) -> Option<String> {
        self.0.read(path)
    }
    fn write_atomic(&self, path: &Path, text: &str) -> Result<(), String> {
        self.0.write_atomic(path, text)
    }
    fn run(&self, _: &[String], shell: bool) -> Result<CmdOut, String> {
        SystemEnv.run(&[NO_SUCH_PROGRAM.to_owned()], shell)
    }
    fn run_limited(&self, _: &[String], limits: &RunLimits<'_>) -> Result<CmdOut, String> {
        SystemEnv.run_limited(&[NO_SUCH_PROGRAM.to_owned()], limits)
    }
}

/// What a site is expected to record: its purpose and its kind of reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Did {
    Connect,
    Listen,
    Spawn,
}

fn did(r: &Reach) -> Did {
    match r {
        Reach::Connect { .. } => Did::Connect,
        Reach::Listen { .. } => Did::Listen,
        Reach::Spawn { .. } => Did::Spawn,
    }
}

/// A listener of this test on `127.0.0.1` (not through the guard: the test's
/// own), for requests that must never arrive.
fn own_listener() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// Nothing connected to `listener`.
fn untouched(listener: &TcpListener) {
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        listener.accept().map(|_| ()).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "something connected past the network guard"
    );
}

fn ok(ctx: &mut Ctx<'_>, line: &str) -> api::Outcome {
    api::run(ctx, &Call::parse(line).unwrap()).unwrap_or_else(|e| panic!("{line}: {}", e.message))
}

fn refused(ctx: &mut Ctx<'_>, line: &str) -> String {
    match api::run(ctx, &Call::parse(line).unwrap()) {
        Ok(o) => panic!("{line} should be refused, it said {}", o.message),
        Err(e) => e.message,
    }
}

/// A preset's provider, sent to the test's listener.
fn preset(id: &str, port: u16) -> Provider {
    let mut p = ai_core::providers::presets()
        .into_iter()
        .find(|x| x.provider.id == id)
        .unwrap_or_else(|| panic!("no preset {id}"))
        .provider;
    p.base_url = format!("http://127.0.0.1:{port}");
    p
}

/// The providers of the direct calls: every wire format, both cloud routes
/// and every way of signing in. Each with the purpose of the request or
/// program start the guard must refuse, and what it does.
fn direct_cases(port: u16) -> Vec<(Provider, Purpose, Did)> {
    let with_auth = |id: &str, auth: Auth| {
        let mut p = preset(id, port);
        p.auth = auth;
        p
    };
    let oauth = {
        let mut p = preset("anthropic", port);
        p.id = "oauth-sign-in".to_owned();
        p.auth = Auth::OAuth(Box::new(OAuth {
            profile: Profile::Oidc,
            client_id: "openstation-netoff".to_owned(),
            scopes: Vec::new(),
            resource: None,
            endpoints: Endpoints::Fixed {
                authorize: format!("http://127.0.0.1:{port}/authorize"),
                token: format!("http://127.0.0.1:{port}/token"),
                device: None,
                revoke: None,
                issuer: None,
                jwks: None,
                iss_param: false,
            },
            redirect: Redirect {
                host: LoopHost::Ip4,
                path: "/cb".to_owned(),
                preferred_port: 0,
            },
            place: KeyPlace::Bearer,
            device: false,
        }));
        p
    };
    vec![
        // A provider call of each wire format, with a kept key or none.
        (preset("anthropic", port), Purpose::AiProvider, Did::Connect),
        (preset("openai", port), Purpose::AiProvider, Did::Connect),
        (preset("gemini", port), Purpose::AiProvider, Did::Connect),
        (preset("ollama", port), Purpose::AiProvider, Did::Connect),
        // Amazon Bedrock: Claude's route with a Bedrock key, and AWS
        // signatures with the keys of the environment (both formats).
        (
            preset("bedrock-claude-key", port),
            Purpose::AiProvider,
            Did::Connect,
        ),
        (
            preset("bedrock-claude", port),
            Purpose::AiProvider,
            Did::Connect,
        ),
        (
            preset("bedrock-converse", port),
            Purpose::AiProvider,
            Did::Connect,
        ),
        // Google Cloud (both formats): the sign-in with Application
        // Default Credentials asks Google's token endpoint first.
        (preset("vertex-claude", port), Purpose::SignIn, Did::Connect),
        (preset("vertex-gemini", port), Purpose::SignIn, Did::Connect),
        // An OAuth sign-in whose access token ran out is renewed first.
        (oauth, Purpose::SignIn, Did::Connect),
        // Credential programs: a token command, the Azure CLI, the AWS CLI.
        (
            with_auth(
                "anthropic-console",
                Auth::Helper {
                    command: "exit 0".to_owned(),
                    place: KeyPlace::Bearer,
                    ttl_s: 300,
                },
            ),
            Purpose::TokenHelper,
            Did::Spawn,
        ),
        (
            with_auth(
                "azure-openai",
                Auth::AzureCli {
                    resource: "https://ai.azure.com".to_owned(),
                },
            ),
            Purpose::TokenHelper,
            Did::Spawn,
        ),
        (
            with_auth(
                "bedrock-claude",
                Auth::AwsSigV4 {
                    source: AwsSource::Cli("default".to_owned()),
                    region: "us-east-1".to_owned(),
                    service: "bedrock".to_owned(),
                },
            ),
            Purpose::TokenHelper,
            Did::Spawn,
        ),
    ]
}

/// The in-process half; returns the test's listener (kept open for the
/// child half's check of the endpoint listing).
fn in_process(input: &Path, out: &Path) -> (TcpListener, u16) {
    // Everything off: what a new installation starts with.
    netguard::set_policy(netguard::Policy::default());
    assert_eq!(netguard::policy(), netguard::Policy::default());

    let cell = input.join("cell");
    openstation_app::imported::write_sample_backup(&cell).unwrap();
    let mut app = AppAutomation::default();
    // Settings in memory (no file of this computer's is read or written),
    // as the window's verification runs keep them.
    let mut settings = Settings::in_memory();
    let mut ctx = Ctx {
        app: &mut app,
        settings: Some(&mut settings),
    };
    let lines = session(out, &cell);
    let (last, rest) = lines.split_last().unwrap();
    for line in rest {
        ok(&mut ctx, line);
    }
    assert!(out.join("p.tar").is_file());
    assert!(out.join("cell-out").join("RAPID").is_dir());
    assert_eq!(refused(&mut ctx, last), ASSISTANT_OFF);
    // A provider of every preset (every wire format, both cloud routes,
    // every way of signing in), each sent to this computer; every request
    // to any of them is refused before anything is built.
    for p in ai_core::providers::presets() {
        let id = &p.provider.id;
        ok(
            &mut ctx,
            &format!("ai.provider.add preset={id} url=http://127.0.0.1:9"),
        );
        for line in [
            format!("ai.test provider={id}"),
            format!("ai.ask provider={id} text=hello"),
        ] {
            assert_eq!(refused(&mut ctx, &line), ASSISTANT_OFF, "{line}");
        }
    }
    // The Developer section is off as well, as a new installation has it:
    // the one command that downloads programs (the managed Python) is
    // refused before anything is asked of the guard, also with `yes=true`.
    for line in [
        "ext.python action=install yes=true",
        "ext.python action=update yes=true",
    ] {
        assert_eq!(
            refused(&mut ctx, line),
            openstation_app::api::DEV_OFF,
            "{line}"
        );
    }
    // The whole session asked the guard for nothing.
    let o = ok(&mut ctx, "net.report");
    assert_eq!(o.message, "no network attempt in this session");
    assert_eq!(o.rows, ["switches: assistant off, local API off, MCP off"]);
    assert!(
        netguard::attempts().is_empty(),
        "{:?}",
        netguard::attempts()
    );

    // Past the commands: every kind of site, called directly.
    let (listener, port) = own_listener();
    let idle = AtomicBool::new(false);
    let mut want: Vec<(Purpose, Did)> = Vec::new();

    // The system's transport. Windows has one (WinHTTP); macOS and Linux
    // have none yet, which sends nothing and so asks nothing.
    let direct = HttpRequest::post_json(
        format!("http://127.0.0.1:{port}/v1/messages"),
        &serde_json::json!({}),
    );
    let transport = match ai_core::http::system().send(&direct, &mut |_| true, &idle) {
        Err(HttpError::Denied(why)) => {
            assert_eq!(why, ASSISTANT_OFF);
            want.push((Purpose::AiProvider, Did::Connect));
            true
        }
        Err(HttpError::Unsupported(_)) if !cfg!(windows) => false,
        other => panic!("the system transport was not refused by the guard: {other:?}"),
    };

    // A chat turn of every case, through the system transport.
    let store = MemoryStore::default();
    for id in ["anthropic", "openai", "gemini", "bedrock-claude-key"] {
        store
            .set(&key_name(id), "osk-netoff-not-a-real-key")
            .unwrap();
    }
    // An OAuth sign-in kept from before, its access token run out.
    ai_core::oauth::store::save(
        &store,
        "oauth-sign-in",
        &Record {
            tokens: Some(TokenSet {
                access_token: "netoff-expired-access".to_owned(),
                token_type: "Bearer".to_owned(),
                saved_at: 1,
                expires_at: Some(2),
                refresh_token: Some("netoff-refresh".to_owned()),
                id_token: None,
                scope: None,
                earliest_refresh_at: None,
            }),
            client_id: None,
            account: None,
            subject: None,
            plan_usage: None,
        },
    )
    .unwrap();
    let adc = "netoff-application-default-credentials.json";
    let env = Harmless(
        MapEnv::empty()
            .with_var("AWS_ACCESS_KEY_ID", "AKIANETOFFTEST")
            .with_var("AWS_SECRET_ACCESS_KEY", "netoff-not-a-real-secret")
            .with_var("GOOGLE_APPLICATION_CREDENTIALS", adc)
            .with_file(
                adc,
                r#"{"type": "authorized_user", "client_id": "netoff.apps",
                    "client_secret": "netoff-not-a-secret", "refresh_token": "netoff-refresh"}"#,
            ),
    );
    let loopback = ToLoopback {
        port,
        inner: ai_core::http::system(),
        sent: Mutex::new(Vec::new()),
    };
    let helpers = Helpers::default();
    let client = ai_core::Client {
        transport: &loopback,
        secrets: &store,
        helpers: &helpers,
        env: &env,
    };
    let msgs = [ai_core::Message::user("hello")];
    let mut meant: Vec<Sent> = Vec::new();
    for (p, purpose, kind) in direct_cases(port) {
        let answered = client.turn(
            &p,
            &ai_core::ChatRequest {
                model: &p.model,
                system: "",
                messages: &msgs,
                tools: &[],
                max_output: 64,
                effort: None,
            },
            &idle,
            &mut |_| {},
        );
        let e = match answered {
            Ok(_) => panic!("{}: a chat turn was answered past the network guard", p.id),
            Err(e) => e.to_string(),
        };
        let refused_here = kind == Did::Spawn || transport;
        if refused_here {
            want.push((purpose, kind));
            assert!(
                e.contains(ASSISTANT_OFF.trim_end_matches('.')),
                "{}: {e}",
                p.id
            );
        } else {
            assert!(e.contains("not built for this system"), "{}: {e}", p.id);
        }
        if kind == Did::Connect {
            let host = Url::parse(&p.base_url).unwrap().host;
            meant.push((
                purpose,
                if p.id.starts_with("vertex-") {
                    "oauth2.googleapis.com".to_owned()
                } else {
                    host
                },
            ));
        }
    }
    // Every flow that sends a request reached its transport once, with the
    // purpose the guard judges by (Google's sign-in at Google's address).
    assert_eq!(*loopback.sent.lock().unwrap(), meant);

    // The listeners: the local API's (and MCP's), and the sign-in's.
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
    for (why, sentence) in [
        (
            Purpose::LocalApi,
            "The local API is off (Preferences, Automation).",
        ),
        (
            Purpose::McpHttp,
            "MCP for AI applications is off (Preferences, AI applications).",
        ),
    ] {
        let e = match openstation_app::server::Server::start(0, None, wake.clone(), why) {
            Ok(s) => panic!(
                "the {} listener opened past the network guard (port {})",
                why.id(),
                s.port()
            ),
            Err(e) => e,
        };
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(e.to_string(), sentence);
        want.push((why, Did::Listen));
    }
    match Loopback::bind(LoopHost::Ip4, 0, "/cb") {
        Err(OAuthError::Local(why)) => {
            assert!(why.contains(ASSISTANT_OFF.trim_end_matches('.')), "{why}");
        }
        other => panic!("the sign-in listener was not refused by the guard: {other:?}"),
    }
    want.push((Purpose::SignIn, Did::Listen));

    untouched(&listener);
    // Each site was refused and recorded, in order; nothing was allowed.
    let seen = netguard::attempts();
    assert!(seen.iter().all(|a| !a.allowed), "{seen:?}");
    let got: Vec<(Purpose, Did)> = seen.iter().map(|a| (a.purpose, did(&a.reach))).collect();
    assert_eq!(got, want);
    for a in &seen {
        if let Reach::Connect { host, .. } = &a.reach {
            assert_eq!(host, "127.0.0.1", "{a:?}");
        }
    }
    let o = ok(&mut ctx, "net.report");
    assert_eq!(
        o.message,
        format!(
            "{n} network attempt(s) in this session: 0 allowed, {n} refused",
            n = want.len()
        )
    );
    (listener, port)
}

/// The rows of a `netstat -ano` listing that belong to process `pid`: a TCP
/// or UDP row whose last column is the process id.
fn rows_of(listing: &str, pid: u32) -> Vec<String> {
    listing
        .lines()
        .filter(|l| {
            let mut words = l.split_whitespace();
            let proto = words.next().unwrap_or("");
            (proto.eq_ignore_ascii_case("TCP") || proto.eq_ignore_ascii_case("UDP"))
                && words.last().and_then(|w| w.parse::<u32>().ok()) == Some(pid)
        })
        .map(str::to_owned)
        .collect()
}

/// One listing of every TCP connection and TCP and UDP listener, IPv4 and
/// IPv6, with process ids (`netstat -ano`, no `-p`: that would narrow it to
/// one protocol).
fn netstat() -> String {
    let out = Command::new("netstat")
        .arg("-ano")
        .output()
        .expect("netstat -ano could not be started");
    assert!(out.status.success(), "netstat -ano failed: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The child half: the real program runs the session from a script.
fn child_half(input: &Path, profile: &Path, out: &Path, own_port: u16) {
    let home = profile.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let cell = input.join("cell");
    let lines = child_session(out, &cell);
    let script = input.join("session.oscmd");
    std::fs::write(&script, lines.join("\n") + "\n").unwrap();
    let report = out.join("net.json");

    if cfg!(windows) {
        // The listing is read correctly: this test's own listener is in it
        // under this process's id.
        let mine = rows_of(&netstat(), std::process::id());
        assert!(
            mine.iter().any(|r| r.contains(&format!(":{own_port} "))),
            "this test's listener on port {own_port} is not in the listing: {mine:?}"
        );
    }

    let mut child = Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        .arg("--script")
        .arg(&script)
        // The settings folder of every system, and the home folders, in
        // the temporary profile; keys in memory only.
        .env("APPDATA", profile)
        .env("LOCALAPPDATA", profile.join("local"))
        .env("XDG_CONFIG_HOME", profile)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("OPENSTATION_SECRET_STORE", "memory")
        .env("OPENSTATION_NET_REPORT", &report)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_string(&mut text);
            }
            text
        })
    };
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as _));
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as _));

    // Windows: the endpoint listing, back to back, while the child runs.
    let started = Instant::now();
    let mut polls = 0_u32;
    let mut during = 0_u32;
    let mut longest = Duration::ZERO;
    let mut found: Vec<String> = Vec::new();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if !cfg!(windows) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let one = Instant::now();
        let listing = netstat();
        longest = longest.max(one.elapsed());
        polls += 1;
        found.extend(rows_of(&listing, pid));
        // A listing taken wholly while the child was alive.
        if child.try_wait().unwrap().is_none() {
            during += 1;
        }
    };
    let ran = started.elapsed();
    let stdout = stdout.join().unwrap();
    let stderr = stderr.join().unwrap();

    assert_eq!(
        status.code(),
        Some(1),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    // The session ran to its last line, which was refused.
    assert!(
        stderr.contains(&format!("line {}: ai.test: {ASSISTANT_OFF}", lines.len())),
        "stderr:\n{stderr}"
    );
    for done in [
        "ran main",
        "builds",
        "1 measurements written",
        "provider local set up",
    ] {
        assert!(
            stdout.contains(done),
            "{done:?} missing in stdout:\n{stdout}"
        );
    }
    assert!(out.join("cell-out").join("RAPID").is_dir());

    // Every kind of evidence is judged, and every problem is shown.
    let mut problems = Vec::new();
    // What the session's own `net.report` said.
    for said in [
        "no network attempt in this session",
        "switches: assistant off, local API off, MCP off",
    ] {
        if !stdout.contains(said) {
            problems.push(format!("net.report did not say {said:?}"));
        }
    }
    // The report the program wrote at its exit lists no attempt at all.
    match std::fs::read_to_string(&report) {
        Ok(text) if text == "{\"attempts\":[]}" => {}
        Ok(text) => problems.push(format!("the network report lists attempts: {text}")),
        Err(e) => problems.push(format!("no network report was written: {e}")),
    }
    if cfg!(windows) {
        println!(
            "netstat -ano: {polls} listings in {} ms while the session ran ({} ms apart on \
             average), {during} of them wholly within it; the longest listing took {} ms, the \
             session ran {:.1} times as long",
            ran.as_millis(),
            ran.as_millis() / u128::from(polls.max(1)),
            longest.as_millis(),
            ran.as_secs_f64() / longest.as_secs_f64().max(1e-3)
        );
        if during == 0 {
            problems.push(format!(
                "no endpoint listing was taken wholly while the session ran ({polls} listings in \
                 {} ms, the longest {} ms): the check saw nothing; raise PAD",
                ran.as_millis(),
                longest.as_millis()
            ));
        }
        if !found.is_empty() {
            problems.push(format!(
                "endpoints of the session's process {pid}:\n{}",
                found.join("\n")
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_full_session_with_the_assistant_and_mcp_off_opens_no_connection() {
    let input = scratch("input");
    let profile = scratch("profile");
    let out_here = scratch("out-here");
    let out_child = scratch("out-child");
    let (listener, port) = in_process(&input, &out_here);
    child_half(&input, &profile, &out_child, port);
    drop(listener);
    for dir in [&input, &profile, &out_here, &out_child] {
        let _ = std::fs::remove_dir_all(dir);
    }
}
