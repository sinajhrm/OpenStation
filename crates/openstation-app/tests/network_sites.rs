//! Every place in OpenStation's sources that can open a connection, listen
//! on a port or start a program is guarded by the network guard (`netguard`)
//! and listed here with its purpose; a new one fails this test until it is
//! guarded and listed. A second check keeps HTTP and socket crates out of
//! the build (HTTPS on every system goes through the system: WinHTTP on
//! Windows, the system's `curl` program elsewhere, decision D8).
//!
//! The rule (docs/decisions.md, package M8-3c1): a site calls
//! `netguard::check` with its purpose immediately before the system call.
//! A package that adds a site adds its row to `SITES` in the same commit,
//! and a package that reaches the network through a system call this scan
//! does not know adds the call to `PATTERNS` as well.
//!
//! Paths are built from their parts and compared with `/` on every system.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

/// The calls that open a socket, look a name up, open WinHTTP, start a
/// program or open something through the shell.
const PATTERNS: [&str; 9] = [
    "TcpListener::bind",
    "TcpStream::connect",
    "UdpSocket::bind",
    "WinHttpOpen",
    "WinHttpConnect",
    "ShellExecuteW",
    "ToSocketAddrs",
    "Command::new",
    "process::Command",
];

/// Every guarded site: the file (from `crates/`), the call, and the purpose
/// its guard asks about. `request` means the purpose the HTTP request
/// carries (`HttpRequest::purpose`): provider calls, sign-ins; `caller`
/// means the purpose its caller passes in (`Server::start`: `LocalApi`, or
/// `McpHttp` for MCP alone).
const SITES: &[(&str, &str, &str)] = &[
    // ai-core: the system transport (WinHTTP).
    ("ai-core/src/winhttp.rs", "WinHttpOpen", "request"),
    ("ai-core/src/winhttp.rs", "WinHttpConnect", "request"),
    // ai-core: the system transport off Windows (the `curl` program): a
    // request with the purpose it carries, `curl --version` as a program
    // that opens no connection. One start for both.
    ("ai-core/src/curl.rs", "Command::new", "request"),
    ("ai-core/src/curl.rs", "Command::new", "Spawn"),
    // ai-core: the one start of a credential program (credential_process,
    // the AWS and Azure command-line tools) and the `auth=helper:` token
    // command.
    ("ai-core/src/auth/process.rs", "Command::new", "TokenHelper"),
    // Its start without a console window (`process::CommandExt`).
    (
        "ai-core/src/auth/process.rs",
        "process::Command",
        "TokenHelper",
    ),
    (
        "ai-core/src/secrets/mod.rs",
        "process::Command",
        "TokenHelper",
    ),
    ("ai-core/src/secrets/mod.rs", "Command::new", "TokenHelper"),
    // ai-core: the key stores' programs off Windows (`security` on macOS,
    // `secret-tool` elsewhere): local programs that open no connection,
    // started in one place.
    ("ai-core/src/secrets/child.rs", "Command::new", "Spawn"),
    // ai-core: OAuth sign-ins (the browser's answer, the browser itself,
    // the mock sign-in server and its plain transport).
    (
        "ai-core/src/oauth/loopback.rs",
        "TcpListener::bind",
        "SignIn",
    ),
    ("ai-core/src/oauth/browser.rs", "ShellExecuteW", "SignIn"),
    ("ai-core/src/oauth/browser.rs", "Command::new", "SignIn"),
    ("ai-core/src/oauth/mock.rs", "TcpListener::bind", "SignIn"),
    ("ai-core/src/oauth/mock.rs", "TcpStream::connect", "request"),
    ("ai-core/src/oauth/mock.rs", "ToSocketAddrs", "request"),
    // controller-comms: Robot Web Services and the mock controller.
    (
        "controller-comms/src/net.rs",
        "TcpStream::connect",
        "Controller",
    ),
    (
        "controller-comms/src/net.rs",
        "TcpListener::bind",
        "Controller",
    ),
    ("controller-comms/src/net.rs", "ToSocketAddrs", "Controller"),
    // The application: the local API (and MCP over HTTP), the `--mcp`
    // bridge to the window, Windows' agent registry.
    (
        "openstation-app/src/server.rs",
        "TcpListener::bind",
        "caller",
    ),
    (
        "openstation-app/src/mcpserve.rs",
        "TcpStream::connect",
        "McpBridge",
    ),
    (
        "openstation-app/src/mcpserve.rs",
        "process::Command",
        "Spawn",
    ),
    ("openstation-app/src/mcpserve.rs", "Command::new", "Spawn"),
    // The application: the managed Python for extensions (M8-4a1). `uv`
    // online (Install, Update, an approved library install) is Python
    // setup; `uv` offline and `tar` are local starts. The download of uv
    // itself goes through the system transport with the purpose on the
    // request (`PythonSetup`).
    (
        "openstation-app/src/ext/runtime.rs",
        "Command::new",
        "Spawn",
    ),
    (
        "openstation-app/src/ext/runtime.rs",
        "Command::new",
        "PythonSetup",
    ),
    (
        "openstation-app/src/ext/runtime.rs",
        "process::Command",
        "Spawn",
    ),
    // The application: an extension's Python process (M8-4a2-1), a local
    // program that opens no connection itself, started in one function.
    ("openstation-app/src/ext/conn.rs", "Command::new", "Spawn"),
    // The application: Help, Open the log folder (the system's file
    // manager; `log.folder` in the window).
    ("openstation-app/src/diag.rs", "process::Command", "Spawn"),
    ("openstation-app/src/diag.rs", "Command::new", "Spawn"),
    // The application: source mode (M8-6a1). git and the programs
    // `dev.source.exec` starts, all through one function, on this computer
    // (no git subcommand that contacts another computer is on its
    // allow-list); the `process::Command` row is its import of the Windows
    // flag that keeps a console window from opening.
    ("openstation-app/src/source.rs", "Command::new", "Spawn"),
    ("openstation-app/src/source.rs", "process::Command", "Spawn"),
];

/// Crates that must not be in the build at all (no exception: decision D8
/// is approved, so no HTTPS crate is added for any system).
const FORBIDDEN_CRATES: [&str; 6] = ["reqwest", "hyper", "ureq", "curl", "socket2", "mio"];

/// The text of a line without what can hide a brace: the inside of string
/// literals on that line, character literals of a brace, and a trailing
/// `//` comment.
fn code_of(line: &str) -> String {
    let line = line.replace("'{'", "").replace("'}'", "");
    let mut out = String::with_capacity(line.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut prev = ' ';
    for c in line.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
                out.push('"');
            }
        } else if c == '"' {
            in_string = true;
            out.push('"');
        } else if c == '/' && prev == '/' {
            out.pop();
            break;
        } else {
            out.push(c);
        }
        prev = c;
    }
    out
}

/// The lines of `text` that are code outside `#[cfg(test)]` items, with
/// their numbers (from 1): comment lines and every item marked
/// `#[cfg(test)]` (a test module, a test helper, a statement) are left out.
fn code_lines(text: &str) -> Vec<(usize, &str)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        if t.starts_with("#[cfg(test)]") {
            // The attribute and the item it marks: up to the brace that
            // closes the item's first one, or a `;` before any brace.
            let mut depth = 0i64;
            let mut opened = false;
            let mut j = i;
            while j < lines.len() {
                let code = code_of(lines[j]);
                for c in code.chars() {
                    match c {
                        '{' => {
                            depth += 1;
                            opened = true;
                        }
                        '}' => depth -= 1,
                        _ => {}
                    }
                }
                if opened && depth <= 0 {
                    break;
                }
                if !opened && j > i && code.trim_end().ends_with(';') {
                    break;
                }
                j += 1;
            }
            i = j + 1;
            continue;
        }
        if !t.starts_with("//") {
            out.push((i + 1, lines[i]));
        }
        i += 1;
    }
    out
}

/// Every `(line, pattern)` of `text`'s code.
fn uses(text: &str) -> Vec<(usize, &'static str)> {
    let mut found = Vec::new();
    for (n, line) in code_lines(text) {
        for p in PATTERNS {
            if line.contains(p) {
                found.push((n, p));
            }
        }
    }
    found
}

/// Whether `text`'s code asks the network guard.
fn guarded(text: &str) -> bool {
    code_lines(text).iter().any(|(_, l)| {
        l.contains("netguard::check")
            || l.contains("netguard::permit(")
            || l.contains("netguard::permit_once(")
    })
}

/// What is wrong with one file (`rel`, from `crates/`, with `/`): a call
/// that is not listed, or a listed file that does not ask the guard about
/// the purpose its rows give.
fn problems(rel: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let found = uses(text);
    for (n, p) in &found {
        if !SITES.iter().any(|(f, sp, _)| *f == rel && sp == p) {
            out.push(format!(
                "{rel}:{n}: {p} is not a listed site: call netguard::check with its purpose \
                 right before it, and add a row to SITES"
            ));
        }
    }
    let rows: Vec<&(&str, &str, &str)> = SITES.iter().filter(|(f, ..)| *f == rel).collect();
    if !rows.is_empty() && !found.is_empty() && !guarded(text) {
        out.push(format!("{rel}: no netguard::check in the file"));
    }
    for (_, p, purpose) in rows {
        if !found.iter().any(|(_, f)| f == p) {
            out.push(format!(
                "{rel}: the row for {p} names a call the file no longer makes: remove it"
            ));
        }
        let mark = match *purpose {
            "request" => ".purpose".to_owned(),
            "caller" => "netguard::Purpose".to_owned(),
            p => format!("Purpose::{p}"),
        };
        if !code_lines(text).iter().any(|(_, l)| l.contains(&mark)) {
            out.push(format!(
                "{rel}: listed for {purpose}, but its code never names {mark}"
            ));
        }
    }
    out
}

/// Every `.rs` file under `dir`.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `path` from `base`, its parts joined with `/`.
fn relative(base: &Path, path: &Path) -> String {
    path.strip_prefix(base)
        .unwrap()
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

#[test]
fn every_network_site_is_guarded() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    let mut all = Vec::new();
    let mut seen = Vec::new();
    for f in &files {
        let rel = relative(crates, f);
        let text = std::fs::read_to_string(f).unwrap();
        all.extend(problems(&rel, &text));
        seen.push(rel);
    }
    // The scan read the tree it means to: every listed file is there.
    for (f, ..) in SITES {
        assert!(seen.iter().any(|s| s == f), "{f} was not scanned");
    }
    assert!(seen.len() > 100, "only {} files were scanned", seen.len());
    assert!(all.is_empty(), "{all:#?}");
}

#[test]
fn no_network_crate_in_the_lock_file() {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("Cargo.lock");
    let text = std::fs::read_to_string(&lock).unwrap();
    let names: Vec<&str> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("name = \""))
        .filter_map(|l| l.strip_suffix('"'))
        .collect();
    // The scan reads the file it means to.
    assert!(names.contains(&"netguard"), "no package list in {lock:?}");
    let bad: Vec<&&str> = names
        .iter()
        .filter(|n| FORBIDDEN_CRATES.contains(n))
        .collect();
    assert!(
        bad.is_empty(),
        "{bad:?} must not be in the build (decision D8: HTTPS through the system)"
    );
}

/// The scan can fail: a new connection without a guard is reported, also
/// in a file that is listed for something else; the same call in a test
/// module or a comment is not.
#[test]
fn a_new_unguarded_site_is_reported() {
    let unguarded = "fn f(addr: std::net::SocketAddr) {\n\
                     \x20   let s = TcpStream::connect(addr);\n\
                     }\n\
                     // A comment that names TcpListener::bind.\n\
                     #[cfg(test)]\n\
                     mod tests {\n\
                     \x20   fn g() { let _ = TcpStream::connect(\"127.0.0.1:1\"); let c = '{'; }\n\
                     }\n";
    let found = problems("x/src/new.rs", unguarded);
    assert_eq!(
        found,
        [
            "x/src/new.rs:2: TcpStream::connect is not a listed site: call netguard::check with \
          its purpose right before it, and add a row to SITES"
        ]
    );
    // A listed file whose guard is gone.
    let net = "fn connect() {\n    TcpStream::connect(a);\n    TcpListener::bind(b);\n    \
               let _ = (h, p).to_socket_addrs(); // ToSocketAddrs\n}\nuse std::net::ToSocketAddrs;\n\
               // netguard::check in a comment does not count, nor Purpose::Controller\n";
    let found = problems("controller-comms/src/net.rs", net);
    assert!(
        found
            .iter()
            .any(|p| p.ends_with("no netguard::check in the file")),
        "{found:#?}"
    );
    assert!(
        found
            .iter()
            .any(|p| p.contains("never names Purpose::Controller")),
        "{found:#?}"
    );
    assert!(
        !found.iter().any(|p| p.contains("not a listed site")),
        "{found:#?}"
    );
    // A listed file that dropped a call: its row is stale.
    let found = problems(
        "openstation-app/src/mcpserve.rs",
        "fn bridge() {\n    netguard::check(Purpose::McpBridge, r)?;\n    TcpStream::connect(a);\n}\n",
    );
    assert!(
        found
            .iter()
            .any(|p| p.contains("the row for Command::new names a call the file no longer makes")),
        "{found:#?}"
    );
    // A statement marked for tests only is left out; the code after it is
    // read again.
    let text = "fn f() {\n    #[cfg(test)]\n    hold();\n    Command::new(\"x\");\n}\n";
    assert_eq!(uses(text), [(4, "Command::new")]);
    // A brace in a string does not end the test module early.
    let text = "#[cfg(test)]\nmod tests {\n    fn g() { let s = \"}\"; Command::new(s); }\n}\n";
    assert!(uses(text).is_empty());
}
