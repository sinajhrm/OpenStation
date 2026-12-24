//! The managed runtime: a pinned `uv`, the private CPython it installs and
//! the `ruff` it keeps, all in OpenStation's own folder
//! ([`ExtPaths::runtime`]), and the Python an extension runs with.
//!
//! OpenStation fetches `uv` itself (decision D7, not the launcher: people
//! who run the prebuilt program never run the launcher): the release asset
//! for this system from GitHub, checked against the SHA-256 pinned here,
//! unpacked with the system's `tar`. Then `uv python install` and
//! `uv tool install` put Python and ruff into the runtime folder, without
//! touching PATH or the Windows registry. Those three steps are the only
//! ones that use the network, and only inside Install or Update, which the
//! user starts; every other call of `uv` gets `UV_OFFLINE=1`.
//!
//! Every program start goes through a [`Runner`]; the real one
//! ([`SystemRunner`]) asks the network guard first, with the purpose the
//! caller names: `PythonSetup` for an online `uv`, `Spawn` for everything
//! that stays on this computer. Tests use a scripted runner and never start
//! `uv`, `python` or `tar`.
//!
//! The full story: docs/decisions.md, package M8-4a1.

use super::source::ExtSource;
use super::{Env, ExtError, ExtPaths};
use crate::i18n::{WorkText as W, tw};
use crate::jobs::Progress;
use netguard::{Purpose, Reach};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

// ASSUMPTION: the pinned versions. uv 0.14.0 was the latest release on
// 2026-12-23 (GitHub releases and PyPI); Python 3.14 is OpenStation's
// choice of line (python-build-standalone builds of 3.14 need Windows 10 or
// newer); ruff 0.17.8 was the latest on PyPI on 2026-12-17. Which patch of
// 3.14 uv 0.14.0 installs is known only once it runs. docs/decisions.md,
// package M8-4a1.
/// The uv release OpenStation downloads.
pub const UV_VERSION: &str = "0.14.0";
/// The Python line the managed runtime installs (`uv python install 3.14`).
pub const PYTHON_REQUEST: &str = "3.14";
/// The ruff release kept for linting extensions.
pub const RUFF_VERSION: &str = "0.17.8";

/// Where uv's release assets are downloaded from: `<base>/<version>/<file>`
/// (the address of the published `<file>.sha256` files without the suffix).
pub const UV_DOWNLOAD_BASE: &str = "https://github.com/astral-sh/uv/releases/download";

/// One release asset of uv and its published SHA-256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UvAsset {
    /// The system (`std::env::consts::OS`).
    pub os: &'static str,
    /// The processor (`std::env::consts::ARCH`).
    pub arch: &'static str,
    /// The asset's file name.
    pub file: &'static str,
    /// Its SHA-256, lowercase hex.
    pub sha256: &'static str,
}

// ASSUMPTION: the SHA-256 values published beside uv 0.14.0's assets
// (`<asset>.sha256`), read 2026-12-23; the Windows zip was downloaded once
// and matched. docs/decisions.md, package M8-4a1.
/// uv 0.14.0's assets for the systems OpenStation builds for, with their
/// published SHA-256. Linux takes the glibc build (the musl one has no
/// value pinned here).
pub const UV_ASSETS: [UvAsset; 4] = [
    UvAsset {
        os: "windows",
        arch: "x86_64",
        file: "uv-x86_64-pc-windows-msvc.zip",
        sha256: "4599e5fcab7f4eb1c1524c2ead0a95f825971b5d32015cdc22477193b4b7e27f",
    },
    UvAsset {
        os: "macos",
        arch: "aarch64",
        file: "uv-aarch64-apple-darwin.tar.gz",
        sha256: "9f29a3f22aff771cb5695eb5e3f77e359177e6d09ea0278b0aa3928ec6b63fb1",
    },
    UvAsset {
        os: "macos",
        arch: "x86_64",
        file: "uv-x86_64-apple-darwin.tar.gz",
        sha256: "07fdb9ee2c47f75a690aa112499a47795d16f4d4c6003e1fb039d129a7f75f45",
    },
    UvAsset {
        os: "linux",
        arch: "x86_64",
        file: "uv-x86_64-unknown-linux-gnu.tar.gz",
        sha256: "5ef099434875a9c9178db4c6d058b829f9b0619aaf9258ee38dec848acc216b9",
    },
];

/// The size of the Windows asset, bytes (measured when its hash was
/// checked); the install card names it.
pub const UV_WINDOWS_ZIP_BYTES: u64 = 15_809_813;

/// The most a download may be: a bigger answer is not uv.
const MAX_DOWNLOAD: usize = 128 * 1024 * 1024;

/// The most kept of what a program writes to one stream.
const MAX_OUTPUT: usize = 8 * 1024 * 1024;

/// How much of a failed program's error stream an error shows.
const ERROR_TAIL: usize = 1500;

/// The asset for a system, when uv publishes one OpenStation pins.
#[must_use]
pub fn uv_asset(os: &str, arch: &str) -> Option<&'static UvAsset> {
    UV_ASSETS.iter().find(|a| a.os == os && a.arch == arch)
}

/// The address of an asset.
#[must_use]
pub fn uv_url(asset: &UvAsset) -> String {
    format!("{UV_DOWNLOAD_BASE}/{UV_VERSION}/{}", asset.file)
}

/// The request that downloads an asset: a `GET`, for the purpose the
/// network guard allows only inside Install or Update with the Developer
/// switch on (the default purpose, a provider call, would be refused while
/// the assistant is off).
#[must_use]
pub fn uv_download_request(asset: &UvAsset) -> ai_core::http::HttpRequest {
    ai_core::http::HttpRequest {
        method: "GET".to_owned(),
        url: uv_url(asset),
        headers: Vec::new(),
        body: Vec::new(),
        purpose: Purpose::PythonSetup,
        // The transport's own limit on a silent connection (five minutes).
        ..Default::default()
    }
}

/// The program's file name on a system (`uv.exe` on Windows).
#[must_use]
pub fn uv_file_name(os: &str) -> &'static str {
    if os == "windows" { "uv.exe" } else { "uv" }
}

/// The `uv` variables [`uv_command`] sets or removes itself.
const UV_VARS: [&str; 13] = [
    "UV_PYTHON_INSTALL_DIR",
    "UV_CACHE_DIR",
    "UV_PYTHON_CACHE_DIR",
    "UV_TOOL_DIR",
    "UV_TOOL_BIN_DIR",
    "UV_NO_CONFIG",
    "UV_NO_PROGRESS",
    "UV_PYTHON_INSTALL_BIN",
    "UV_PYTHON_INSTALL_REGISTRY",
    "UV_PYTHON_NO_REGISTRY",
    "UV_SYSTEM_CERTS",
    "UV_MANAGED_PYTHON",
    "UV_OFFLINE",
];

/// A `uv` command with OpenStation's environment: every folder uv writes
/// to inside the runtime folder, no configuration files read, no progress
/// bars, nothing put on PATH or into the registry, Pythons on the registry
/// and the Microsoft Store not looked at, the system's certificates used;
/// only OpenStation's Python when `managed`; and the network off unless
/// `online` (Install, Update, an approved library install). Every other
/// `UV_*` variable `env` has is removed from the command (a mirror, an
/// index, `UV_PYTHON_DOWNLOADS=never` set for the user's own uv would
/// change where OpenStation's uv downloads from, or stop it).
#[must_use]
pub fn uv_command(paths: &ExtPaths, uv: &Path, online: bool, managed: bool, env: &Env) -> Command {
    let r = &paths.runtime;
    let mut cmd = Command::new(uv);
    for name in env.names() {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if upper.starts_with("UV_") && !UV_VARS.contains(&upper.as_str()) {
            cmd.env_remove(&name);
        }
    }
    cmd.env("UV_PYTHON_INSTALL_DIR", r.join("installs"))
        .env("UV_CACHE_DIR", r.join("cache"))
        .env("UV_PYTHON_CACHE_DIR", r.join("python-cache"))
        .env("UV_TOOL_DIR", r.join("tools"))
        .env("UV_TOOL_BIN_DIR", r.join("tool-bin"))
        .env("UV_NO_CONFIG", "1")
        .env("UV_NO_PROGRESS", "1")
        .env("UV_PYTHON_INSTALL_BIN", "0")
        .env("UV_PYTHON_INSTALL_REGISTRY", "0")
        .env("UV_PYTHON_NO_REGISTRY", "1")
        .env("UV_SYSTEM_CERTS", "1");
    if managed {
        cmd.env("UV_MANAGED_PYTHON", "1");
    } else {
        cmd.env_remove("UV_MANAGED_PYTHON");
    }
    if online {
        // Not even one set in the user's environment.
        cmd.env_remove("UV_OFFLINE");
    } else {
        cmd.env("UV_OFFLINE", "1");
    }
    no_window(&mut cmd);
    cmd
}

/// No console window for a console program started from the window (the
/// optimized Windows program has no console to share with it; `mcpserve`
/// starts the agent registry's program through here too).
pub(crate) fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// `CREATE_NO_WINDOW` (Process Creation Flags).
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// What a program wrote and how it ended.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunOutput {
    /// Its exit code (`None`: ended by a signal).
    pub code: Option<i32>,
    /// Its output.
    pub stdout: String,
    /// Its error stream.
    pub stderr: String,
}

/// Starts programs: the system, or a script in tests.
pub trait Runner: Send + Sync {
    /// Run `cmd` to its end for `purpose` (the network guard's word for
    /// it); `progress` asks it to stop.
    ///
    /// # Errors
    /// Refused by the network guard, not started, or stopped.
    fn run(
        &self,
        cmd: Command,
        purpose: Purpose,
        progress: &Progress,
    ) -> Result<RunOutput, ExtError>;
}

/// The system: asks the network guard, starts the program with its streams
/// read on their own threads (a full pipe would stop it), and ends it when
/// stopping is asked for.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRunner;

/// Everything a stream gives, the first [`MAX_OUTPUT`] bytes kept.
fn drain(stream: Option<impl Read>) -> Vec<u8> {
    let mut kept = Vec::new();
    let Some(mut s) = stream else {
        return kept;
    };
    let mut buf = [0u8; 8192];
    while let Ok(n) = s.read(&mut buf) {
        if n == 0 {
            break;
        }
        let room = MAX_OUTPUT.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
    }
    kept
}

impl Runner for SystemRunner {
    fn run(
        &self,
        mut cmd: Command,
        purpose: Purpose,
        progress: &Progress,
    ) -> Result<RunOutput, ExtError> {
        let program = Path::new(cmd.get_program())
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        netguard::check(
            purpose,
            Reach::Spawn {
                program: program.clone(),
            },
        )?;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| ExtError::Io(format!("{program} could not be started: {e}")))?;
        let out = child.stdout.take();
        let err = child.stderr.take();
        let out = std::thread::spawn(move || drain(out));
        let err = std::thread::spawn(move || drain(err));
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if progress.cancelled() => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(ExtError::Cancelled);
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => {
                    let _ = child.kill();
                    break Err(ExtError::Io(format!("{program}: {e}")));
                }
            }
        };
        let stdout = out.join().unwrap_or_default();
        let stderr = err.join().unwrap_or_default();
        let status = status?;
        Ok(RunOutput {
            code: status.code(),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }
}

/// The base Python an extension runs with, and where it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interpreter {
    /// OpenStation's own (`uv python find`).
    Managed(PathBuf),
    /// The one chosen in Preferences ("Use another Python").
    Chosen(PathBuf),
    /// The one `OPENSTATION_PYTHON` names.
    Env(PathBuf),
}

impl Interpreter {
    /// The interpreter's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Managed(p) | Self::Chosen(p) | Self::Env(p) => p,
        }
    }

    /// Where it came from, in words.
    #[must_use]
    pub fn source(&self) -> &'static str {
        match self {
            Self::Managed(_) => "managed by OpenStation",
            Self::Chosen(_) => "chosen in Preferences",
            Self::Env(_) => "named by OPENSTATION_PYTHON",
        }
    }
}

/// The environment variable that names a Python for every extension
/// (tests, power users); it comes before every other choice.
pub const PYTHON_VAR: &str = "OPENSTATION_PYTHON";

/// The interpreter an extension starts with, and the folder of its
/// environment when it has libraries (the host adds that environment's
/// site-packages; it is never started through the environment's own
/// `python`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvSite {
    /// The base interpreter.
    pub base: Interpreter,
    /// The extension's environment, when it needs libraries.
    pub env_dir: Option<PathBuf>,
}

/// What the runtime folder holds and which Python would be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeStatus {
    /// uv publishes a build OpenStation pins for this system.
    pub supported: bool,
    /// `uv` is in the runtime folder.
    pub uv_present: bool,
    /// The uv version the last install recorded.
    pub uv: Option<String>,
    /// The ruff version the last install recorded.
    pub ruff: Option<String>,
    /// The Python an extension would run with now.
    pub python: Option<Interpreter>,
    /// Anything else worth knowing (a variable that names no file).
    pub notes: Vec<String>,
}

impl RuntimeStatus {
    /// An extension could start now.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.python.is_some()
    }

    /// The status as lines for people.
    #[must_use]
    pub fn rows(&self) -> Vec<String> {
        let mut rows = Vec::new();
        rows.push(match &self.python {
            Some(p) => format!("Python: {} ({})", p.path().display(), p.source()),
            None => "Python: none found".to_owned(),
        });
        rows.push(match (&self.uv, self.uv_present) {
            (Some(v), true) => format!("uv: {v}"),
            (None, true) => "uv: present (version not recorded)".to_owned(),
            (_, false) => "uv: not installed".to_owned(),
        });
        rows.push(match &self.ruff {
            Some(v) => format!("ruff: {v}"),
            None => "ruff: not installed".to_owned(),
        });
        rows.push(format!(
            "pinned: uv {UV_VERSION}, Python {PYTHON_REQUEST}, ruff {RUFF_VERSION}{}",
            if self.supported {
                ""
            } else {
                " (no uv build is pinned for this system: choose a Python with ext.python action=use)"
            }
        ));
        rows.extend(self.notes.iter().cloned());
        rows
    }
}

/// The runtime folder and how programs are started in it.
pub struct Runtime {
    paths: ExtPaths,
    env: Env,
    os: &'static str,
    arch: &'static str,
    runner: Arc<dyn Runner>,
}

/// The last line of `text` that is not empty, trimmed.
fn last_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).rfind(|l| !l.is_empty())
}

/// The end of a program's error stream, for an error.
fn tail(text: &str) -> String {
    let t = text.trim();
    let mut start = t.len().saturating_sub(ERROR_TAIL);
    while !t.is_char_boundary(start) {
        start += 1;
    }
    t[start..].to_owned()
}

fn io(path: &Path, e: &std::io::Error) -> ExtError {
    ExtError::Io(format!("{}: {e}", path.display()))
}

impl Runtime {
    /// The runtime in `paths`, reading variables from `env`, for this
    /// system, starting programs through `runner`.
    #[must_use]
    pub fn new(paths: ExtPaths, env: Env, runner: Arc<dyn Runner>) -> Self {
        Self {
            paths,
            env,
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            runner,
        }
    }

    /// The same runtime as if on another system (tests of the per-system
    /// choices).
    #[must_use]
    pub fn on(mut self, os: &'static str, arch: &'static str) -> Self {
        self.os = os;
        self.arch = arch;
        self
    }

    /// The folders.
    #[must_use]
    pub fn paths(&self) -> &ExtPaths {
        &self.paths
    }

    /// Where `uv` is (or will be).
    #[must_use]
    pub fn uv(&self) -> PathBuf {
        self.paths.runtime.join(uv_file_name(self.os))
    }

    fn record_file(&self) -> PathBuf {
        self.paths.runtime.join("runtime.json")
    }

    fn envs_file(&self) -> PathBuf {
        self.paths.runtime.join("envs.json")
    }

    /// What the last install recorded (`runtime.json`).
    #[must_use]
    pub fn record(&self) -> Option<serde_json::Value> {
        let text = std::fs::read_to_string(self.record_file()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn recorded(&self, key: &str) -> Option<String> {
        self.record()?.get(key)?.as_str().map(str::to_owned)
    }

    /// What there is and which Python would be used (`chosen`: the path
    /// from Preferences).
    #[must_use]
    pub fn status(&self, chosen: Option<&Path>) -> RuntimeStatus {
        let uv_present = self.uv().is_file();
        let mut notes = Vec::new();
        if let Some(v) = self.env.get(PYTHON_VAR).filter(|v| !v.is_empty())
            && !Path::new(&v).is_file()
        {
            notes.push(format!(
                "{PYTHON_VAR} names {}, which is not a file: it is not used",
                Path::new(&v).display()
            ));
        }
        if let Some(c) = chosen
            && !c.is_file()
        {
            notes.push(format!(
                "the Python chosen in Preferences ({}) is not a file: it is not used",
                c.display()
            ));
        }
        RuntimeStatus {
            supported: uv_asset(self.os, self.arch).is_some(),
            uv_present,
            uv: uv_present.then(|| self.recorded("uv")).flatten(),
            ruff: self.recorded("ruff"),
            python: self.base_python(chosen),
            notes,
        }
    }

    /// The Python an extension starts with: the one `OPENSTATION_PYTHON`
    /// names, else the one chosen in Preferences, else OpenStation's own
    /// (asked of uv, offline), else none. A choice that names no file is
    /// passed over.
    #[must_use]
    pub fn base_python(&self, chosen: Option<&Path>) -> Option<Interpreter> {
        if let Some(v) = self.env.get(PYTHON_VAR).filter(|v| !v.is_empty()) {
            let p = PathBuf::from(v);
            if p.is_file() {
                return Some(Interpreter::Env(p));
            }
        }
        if let Some(c) = chosen.filter(|c| c.is_file()) {
            return Some(Interpreter::Chosen(c.to_path_buf()));
        }
        if !self.uv().is_file() {
            return None;
        }
        let mut cmd = uv_command(&self.paths, &self.uv(), false, true, &self.env);
        cmd.args(["python", "find", PYTHON_REQUEST]);
        let out = self
            .runner
            .run(cmd, Purpose::Spawn, &Progress::new())
            .ok()?;
        if out.code != Some(0) {
            return None;
        }
        let p = PathBuf::from(last_line(&out.stdout)?);
        p.is_file().then_some(Interpreter::Managed(p))
    }

    /// Run a `uv` command; a failure is an error naming `what`.
    fn uv_run(
        &self,
        args: &[&std::ffi::OsStr],
        online: bool,
        managed: bool,
        what: &str,
        p: &Progress,
    ) -> Result<RunOutput, ExtError> {
        let mut cmd = uv_command(&self.paths, &self.uv(), online, managed, &self.env);
        cmd.args(args);
        let purpose = if online {
            Purpose::PythonSetup
        } else {
            Purpose::Spawn
        };
        let out = self.runner.run(cmd, purpose, p)?;
        if out.code == Some(0) {
            Ok(out)
        } else {
            let mut stderr = tail(&out.stderr);
            if online {
                stderr.push_str(
                    " (uv reaches the network on its own: behind a proxy it needs HTTPS_PROXY set)",
                );
            }
            Err(ExtError::Program {
                what: what.to_owned(),
                code: out.code,
                stderr,
            })
        }
    }

    /// Install (or bring up to the pins) the runtime: uv, then Python, then
    /// ruff, then the record. uv is downloaded only when the folder does
    /// not hold the pinned version already. Stopping is checked between
    /// the steps and ends a running uv. Returns what was done, one line
    /// each.
    ///
    /// The caller holds the network guard's permit for Python setup.
    ///
    /// # Errors
    /// No uv for this system, a failed download or a wrong hash, a failed
    /// step (with uv's own words), a file that cannot be written, or
    /// [`ExtError::Cancelled`].
    pub fn install(
        &self,
        http: &dyn ai_core::http::Transport,
        p: &Progress,
    ) -> Result<Vec<String>, ExtError> {
        let asset = uv_asset(self.os, self.arch).ok_or_else(|| {
            ExtError::Unsupported(format!(
                "OpenStation pins no uv build for this system ({} {}): choose a Python with \
                 ext.python action=use path=<python>",
                self.os, self.arch
            ))
        })?;
        self.install_with(asset, http, p)
    }

    /// [`Runtime::install`] with this asset (tests give one whose hash is
    /// that of their bytes).
    fn install_with(
        &self,
        asset: &UvAsset,
        http: &dyn ai_core::http::Transport,
        p: &Progress,
    ) -> Result<Vec<String>, ExtError> {
        let stop = || {
            if p.cancelled() {
                Err(ExtError::Cancelled)
            } else {
                Ok(())
            }
        };
        let mut done = Vec::new();
        std::fs::create_dir_all(&self.paths.runtime).map_err(|e| io(&self.paths.runtime, &e))?;
        let have_uv = self.uv().is_file() && self.recorded("uv").as_deref() == Some(UV_VERSION);
        if have_uv {
            done.push(format!("uv {UV_VERSION} is already in place"));
        } else {
            p.set_phase(tw(W::ExtPhaseDownload));
            let archive = self.download(asset, http, p)?;
            stop()?;
            p.set_phase(tw(W::ExtPhaseUnpack));
            self.unpack(&archive, p)?;
            done.push(format!(
                "uv {UV_VERSION} downloaded, SHA-256 checked, unpacked"
            ));
        }
        stop()?;
        p.set_phase(tw(W::ExtPhasePython));
        self.uv_run(
            &[
                "python".as_ref(),
                "install".as_ref(),
                PYTHON_REQUEST.as_ref(),
                "--no-bin".as_ref(),
                "--no-registry".as_ref(),
            ],
            true,
            true,
            "uv python install",
            p,
        )?;
        done.push(format!("Python {PYTHON_REQUEST} installed"));
        stop()?;
        p.set_phase(tw(W::ExtPhaseRuff));
        let ruff = format!("ruff=={RUFF_VERSION}");
        self.uv_run(
            &["tool".as_ref(), "install".as_ref(), ruff.as_ref()],
            true,
            true,
            "uv tool install ruff",
            p,
        )?;
        done.push(format!("ruff {RUFF_VERSION} installed"));
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let record = serde_json::json!({
            "uv": UV_VERSION,
            "python": PYTHON_REQUEST,
            "ruff": RUFF_VERSION,
            "installed_unix_s": at,
        });
        let file = self.record_file();
        std::fs::write(&file, record.to_string()).map_err(|e| io(&file, &e))?;
        Ok(done)
    }

    /// Download the asset into `runtime/download/` and check its hash.
    fn download(
        &self,
        asset: &UvAsset,
        http: &dyn ai_core::http::Transport,
        p: &Progress,
    ) -> Result<PathBuf, ExtError> {
        let req = uv_download_request(asset);
        let mut body = Vec::new();
        let mut too_big = false;
        // GitHub answers a release address with a redirect to another host,
        // and no transport follows one: each hop is its own request through
        // the network guard (docs/decisions.md, package M8-3c5).
        let sent = ai_core::http::send_following(
            http,
            &req,
            5,
            &mut |chunk| {
                if body.len() + chunk.len() > MAX_DOWNLOAD {
                    too_big = true;
                    return false;
                }
                body.extend_from_slice(chunk);
                true
            },
            p.cancel_flag(),
        );
        // A refused chunk ends the transfer as stopped in every transport:
        // too big is decided first, so it is not reported as a Cancel.
        if too_big {
            return Err(ExtError::Download(format!(
                "{} is larger than {} MB: it is not uv, and was not kept",
                req.url,
                MAX_DOWNLOAD / (1024 * 1024)
            )));
        }
        let head = sent.map_err(|e| match e {
            ai_core::http::HttpError::Cancelled => ExtError::Cancelled,
            ai_core::http::HttpError::Denied(s) => ExtError::Denied(s),
            other => ExtError::Download(format!("downloading {} failed: {other}", req.url)),
        })?;
        if p.cancelled() {
            return Err(ExtError::Cancelled);
        }
        if head.status != 200 {
            return Err(ExtError::Download(format!(
                "downloading {} failed: the server answered HTTP {}",
                req.url, head.status
            )));
        }
        let got = codec::hex::encode(&codec::hash::sha256(&body));
        if got != asset.sha256 {
            return Err(ExtError::Hash {
                file: asset.file.to_owned(),
                want: asset.sha256.to_owned(),
                got,
            });
        }
        let dir = self.paths.runtime.join("download");
        std::fs::create_dir_all(&dir).map_err(|e| io(&dir, &e))?;
        let file = dir.join(asset.file);
        std::fs::write(&file, &body).map_err(|e| io(&file, &e))?;
        Ok(file)
    }

    /// Unpack the archive with the system's `tar` and put `uv` in the
    /// runtime folder.
    fn unpack(&self, archive: &Path, p: &Progress) -> Result<(), ExtError> {
        let dest = self.paths.runtime.join("download").join("unpacked");
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).map_err(|e| io(&dest, &e))?;
        let mut cmd = if self.os == "windows" {
            // Windows' own tar.exe reads zip archives.
            let root = self.env.get("SystemRoot").ok_or_else(|| {
                ExtError::Unsupported(
                    "SystemRoot is not set, so Windows' tar.exe cannot be found to unpack uv"
                        .to_owned(),
                )
            })?;
            let mut c = Command::new(PathBuf::from(root).join("System32").join("tar.exe"));
            c.arg("-xf");
            c
        } else {
            let mut c = Command::new("tar");
            c.arg("-xzf");
            c
        };
        cmd.arg(archive).arg("-C").arg(&dest);
        no_window(&mut cmd);
        let out = self.runner.run(cmd, Purpose::Spawn, p)?;
        if out.code != Some(0) {
            return Err(ExtError::Program {
                what: "tar (unpacking uv)".to_owned(),
                code: out.code,
                stderr: tail(&out.stderr),
            });
        }
        let name = uv_file_name(self.os);
        // ASSUMPTION: the Windows zip holds uv.exe at its root (listed when
        // its hash was checked); the layout of the .tar.gz assets was not
        // read, so uv is also looked for one folder down.
        // docs/decisions.md, package M8-4a1.
        let found = std::iter::once(dest.join(name))
            .chain(
                std::fs::read_dir(&dest)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path().join(name)),
            )
            .find(|p| p.is_file())
            .ok_or_else(|| {
                ExtError::Io(format!(
                    "{} holds no {name}: it was not unpacked as expected",
                    archive.display()
                ))
            })?;
        let target = self.uv();
        let _ = std::fs::remove_file(&target);
        if std::fs::rename(&found, &target).is_err() {
            std::fs::copy(&found, &target).map_err(|e| io(&target, &e))?;
        }
        let _ = std::fs::remove_dir_all(&dest);
        Ok(())
    }

    /// The environment of an extension: none when it declares no libraries;
    /// for a single file with libraries, uv's environment for its inline
    /// block, built (`uv sync --script`) only when the block or the base
    /// Python changed or the environment is gone, and found with `uv python find --script`; for a
    /// folder, `uv sync --project` and its `.venv`. Offline unless `online`
    /// (the user approved installing the extension's libraries).
    ///
    /// # Errors
    /// No uv, a failed `uv` (offline: the libraries are not in uv's cache),
    /// or a record that cannot be written.
    pub fn env_for(
        &self,
        ext: &ExtSource,
        base: &Interpreter,
        online: bool,
        p: &Progress,
    ) -> Result<EnvSite, ExtError> {
        let none = EnvSite {
            base: base.clone(),
            env_dir: None,
        };
        if ext.deps.is_empty() && !ext.folder {
            return Ok(none);
        }
        if !self.uv().is_file() {
            return Err(ExtError::Unsupported(format!(
                "{} needs libraries ({}), and uv is not installed: Install Python in \
                 Preferences, Developer (ext.python action=install)",
                ext.name,
                ext.deps.join(", ")
            )));
        }
        let managed = matches!(base, Interpreter::Managed(_));
        let python = base.path().as_os_str();
        let offline_hint = |e: ExtError| match e {
            ExtError::Program { what, code, stderr } if !online => ExtError::Program {
                what,
                code,
                stderr: format!(
                    "{stderr} (offline, uv uses only libraries already in its cache: install \
                     this extension's libraries with the network once)"
                ),
            },
            other => other,
        };
        if ext.folder {
            self.uv_run(
                &[
                    "sync".as_ref(),
                    "--project".as_ref(),
                    ext.path.as_os_str(),
                    "--python".as_ref(),
                    python,
                ],
                online,
                managed,
                "uv sync --project",
                p,
            )
            .map_err(offline_hint)?;
            return Ok(EnvSite {
                base: base.clone(),
                env_dir: Some(ext.path.join(".venv")),
            });
        }
        let block = ext.block.clone().unwrap_or_default();
        let hash = codec::hex::encode(&codec::hash::sha256(block.as_bytes()));
        // The environment belongs to the base Python it was built with: a
        // Python chosen since gets its own (another version's compiled
        // libraries would not import).
        let base_key = base.path().to_string_lossy().into_owned();
        let mut envs = self.envs();
        if let Some(known) = envs.get(&ext.name)
            && known.get("hash").and_then(serde_json::Value::as_str) == Some(hash.as_str())
            && known.get("python").and_then(serde_json::Value::as_str) == Some(base_key.as_str())
            && let Some(dir) = known.get("env").and_then(serde_json::Value::as_str)
            && Path::new(dir).is_dir()
        {
            return Ok(EnvSite {
                base: base.clone(),
                env_dir: Some(PathBuf::from(dir)),
            });
        }
        self.uv_run(
            &[
                "sync".as_ref(),
                "--script".as_ref(),
                ext.path.as_os_str(),
                "--python".as_ref(),
                python,
            ],
            online,
            managed,
            "uv sync --script",
            p,
        )
        .map_err(offline_hint)?;
        let found = self.uv_run(
            &[
                "python".as_ref(),
                "find".as_ref(),
                "--script".as_ref(),
                ext.path.as_os_str(),
            ],
            false,
            managed,
            "uv python find --script",
            p,
        )?;
        // ASSUMPTION: the environment's interpreter is `<env>\Scripts\python.exe`
        // on Windows and `<env>/bin/python` elsewhere (the standard venv
        // layout; not stated for uv's script environments).
        // docs/decisions.md, package M8-4a1.
        let env_dir = last_line(&found.stdout)
            .map(PathBuf::from)
            .and_then(|py| py.parent().and_then(Path::parent).map(Path::to_path_buf))
            .ok_or_else(|| {
                ExtError::Io(format!(
                    "uv python find --script named no interpreter for {}",
                    ext.name
                ))
            })?;
        envs.insert(
            ext.name.clone(),
            serde_json::json!({
                "hash": hash,
                "python": base_key,
                "env": env_dir.to_string_lossy(),
            }),
        );
        let file = self.envs_file();
        std::fs::write(&file, serde_json::Value::Object(envs).to_string())
            .map_err(|e| io(&file, &e))?;
        Ok(EnvSite {
            base: base.clone(),
            env_dir: Some(env_dir),
        })
    }

    /// `envs.json`: per extension, its block's hash, the base Python and
    /// its environment.
    fn envs(&self) -> serde_json::Map<String, serde_json::Value> {
        std::fs::read_to_string(self.envs_file())
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-extruntime-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// One program start the script saw.
    #[derive(Debug, Clone)]
    struct Seen {
        program: String,
        args: Vec<String>,
        purpose: Purpose,
        envs: BTreeMap<String, Option<String>>,
    }

    type Answer = Box<dyn Fn(&Seen) -> RunOutput + Send + Sync>;

    /// A runner that starts nothing: it records each start and answers as
    /// told.
    struct Script {
        seen: Mutex<Vec<Seen>>,
        answer: Answer,
    }

    impl Script {
        fn new(answer: impl Fn(&Seen) -> RunOutput + Send + Sync + 'static) -> Arc<Self> {
            Arc::new(Self {
                seen: Mutex::new(Vec::new()),
                answer: Box::new(answer),
            })
        }

        fn seen(&self) -> Vec<Seen> {
            self.seen.lock().unwrap().clone()
        }
    }

    fn ok(stdout: &str) -> RunOutput {
        RunOutput {
            code: Some(0),
            stdout: stdout.to_owned(),
            stderr: String::new(),
        }
    }

    impl Runner for Script {
        fn run(&self, cmd: Command, purpose: Purpose, _: &Progress) -> Result<RunOutput, ExtError> {
            let s = Seen {
                program: cmd.get_program().to_string_lossy().into_owned(),
                args: cmd
                    .get_args()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
                purpose,
                envs: cmd
                    .get_envs()
                    .map(|(k, v)| {
                        (
                            k.to_string_lossy().into_owned(),
                            v.map(|v| v.to_string_lossy().into_owned()),
                        )
                    })
                    .collect(),
            };
            let out = (self.answer)(&s);
            self.seen.lock().unwrap().push(s);
            Ok(out)
        }
    }

    /// A transport that serves fixed bytes and keeps the request.
    struct Serve {
        status: u16,
        body: Vec<u8>,
        got: Mutex<Vec<ai_core::http::HttpRequest>>,
    }

    impl ai_core::http::Transport for Serve {
        fn send(
            &self,
            req: &ai_core::http::HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _: &AtomicBool,
        ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
            self.got.lock().unwrap().push(req.clone());
            for chunk in self.body.chunks(1000) {
                // A sink that refuses more ends the transfer as stopped,
                // as WinHTTP and curl both answer then.
                if !sink(chunk) {
                    return Err(ai_core::http::HttpError::Cancelled);
                }
            }
            Ok(ai_core::http::HttpHead {
                status: self.status,
                headers: Vec::new(),
            })
        }
    }

    /// A transport whose answer never ends: 1 MiB at a time until the sink
    /// refuses (then stopped, as the real transports answer).
    struct Endless;

    impl ai_core::http::Transport for Endless {
        fn send(
            &self,
            _: &ai_core::http::HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _: &AtomicBool,
        ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
            let chunk = vec![0u8; 1024 * 1024];
            // Far more than any limit; the sink stops it long before.
            for _ in 0..1024 {
                if !sink(&chunk) {
                    return Err(ai_core::http::HttpError::Cancelled);
                }
            }
            Ok(ai_core::http::HttpHead {
                status: 200,
                headers: Vec::new(),
            })
        }
    }

    /// GitHub's answer to a release address: a redirect to another host,
    /// whose answer is the file.
    struct Redirecting {
        body: Vec<u8>,
        got: Mutex<Vec<String>>,
    }

    impl ai_core::http::Transport for Redirecting {
        fn send(
            &self,
            req: &ai_core::http::HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _: &AtomicBool,
        ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
            let first = {
                let mut got = self.got.lock().unwrap();
                got.push(req.url.clone());
                got.len() == 1
            };
            if first {
                return Ok(ai_core::http::HttpHead {
                    status: 302,
                    headers: vec![(
                        "Location".to_owned(),
                        "https://objects.example.invalid/uv/release.zip".to_owned(),
                    )],
                });
            }
            if !sink(&self.body) {
                return Err(ai_core::http::HttpError::Cancelled);
            }
            Ok(ai_core::http::HttpHead {
                status: 200,
                headers: Vec::new(),
            })
        }
    }

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::Map(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn uv_assets_and_hashes_per_platform() {
        let w = uv_asset("windows", "x86_64").unwrap();
        assert_eq!(w.file, "uv-x86_64-pc-windows-msvc.zip");
        assert_eq!(
            w.sha256,
            "4599e5fcab7f4eb1c1524c2ead0a95f825971b5d32015cdc22477193b4b7e27f"
        );
        assert_eq!(
            uv_url(w),
            "https://github.com/astral-sh/uv/releases/download/0.14.0/uv-x86_64-pc-windows-msvc.zip"
        );
        assert_eq!(
            uv_asset("macos", "aarch64").unwrap().sha256,
            "9f29a3f22aff771cb5695eb5e3f77e359177e6d09ea0278b0aa3928ec6b63fb1"
        );
        assert_eq!(
            uv_asset("macos", "x86_64").unwrap().sha256,
            "07fdb9ee2c47f75a690aa112499a47795d16f4d4c6003e1fb039d129a7f75f45"
        );
        let l = uv_asset("linux", "x86_64").unwrap();
        assert_eq!(l.file, "uv-x86_64-unknown-linux-gnu.tar.gz");
        assert_eq!(
            l.sha256,
            "5ef099434875a9c9178db4c6d058b829f9b0619aaf9258ee38dec848acc216b9"
        );
        // Every value is a SHA-256 in lowercase hex, every file distinct.
        for a in &UV_ASSETS {
            assert_eq!(a.sha256.len(), 64, "{}", a.file);
            assert!(
                a.sha256
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            );
            assert!(a.file.starts_with("uv-"));
        }
        // Systems without a pinned build get none (never a guess).
        assert!(uv_asset("windows", "aarch64").is_none());
        assert!(uv_asset("linux", "aarch64").is_none());
        assert_eq!(uv_file_name("windows"), "uv.exe");
        assert_eq!(uv_file_name("linux"), "uv");
        // Install refuses on such a system, with a way out, before any
        // download.
        let dir = scratch("nouv");
        let serve = Serve {
            status: 200,
            body: Vec::new(),
            got: Mutex::new(Vec::new()),
        };
        let rt = Runtime::new(ExtPaths::temp(&dir), env(&[]), Script::new(|_| ok("")))
            .on("linux", "riscv64");
        let e = rt.install(&serve, &Progress::new()).unwrap_err();
        assert!(e.to_string().contains("ext.python action=use"), "{e}");
        assert!(serve.got.lock().unwrap().is_empty());
        assert!(!rt.status(None).supported);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn uv_environment_is_contained() {
        let paths = ExtPaths::temp(Path::new("/rt-root"));
        let uv = paths.runtime.join("uv");
        let none = env(&[]);
        let envs = |online: bool, managed: bool| -> BTreeMap<String, Option<String>> {
            uv_command(&paths, &uv, online, managed, &none)
                .get_envs()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.map(|v| v.to_string_lossy().into_owned()),
                    )
                })
                .collect()
        };
        let set = |m: &BTreeMap<String, Option<String>>, k: &str| m.get(k).cloned().flatten();
        let folder = |sub: &str| Some(paths.runtime.join(sub).to_string_lossy().into_owned());
        for (online, managed) in [(false, true), (true, true), (false, false), (true, false)] {
            let m = envs(online, managed);
            assert_eq!(set(&m, "UV_PYTHON_INSTALL_DIR"), folder("installs"));
            assert_eq!(set(&m, "UV_CACHE_DIR"), folder("cache"));
            assert_eq!(set(&m, "UV_PYTHON_CACHE_DIR"), folder("python-cache"));
            assert_eq!(set(&m, "UV_TOOL_DIR"), folder("tools"));
            assert_eq!(set(&m, "UV_TOOL_BIN_DIR"), folder("tool-bin"));
            for (k, v) in [
                ("UV_NO_CONFIG", "1"),
                ("UV_NO_PROGRESS", "1"),
                ("UV_PYTHON_INSTALL_BIN", "0"),
                ("UV_PYTHON_INSTALL_REGISTRY", "0"),
                ("UV_PYTHON_NO_REGISTRY", "1"),
                ("UV_SYSTEM_CERTS", "1"),
            ] {
                assert_eq!(set(&m, k).as_deref(), Some(v), "{k} online={online}");
            }
            // Offline unless online, and an inherited UV_OFFLINE removed for
            // an online step.
            if online {
                assert_eq!(m.get("UV_OFFLINE"), Some(&None));
            } else {
                assert_eq!(set(&m, "UV_OFFLINE").as_deref(), Some("1"));
            }
            if managed {
                assert_eq!(set(&m, "UV_MANAGED_PYTHON").as_deref(), Some("1"));
            } else {
                assert_eq!(m.get("UV_MANAGED_PYTHON"), Some(&None));
            }
            // Nothing else is set.
            assert_eq!(m.len(), 13, "{m:?}");
        }
        assert_eq!(
            uv_command(&paths, &uv, false, true, &none).get_program(),
            uv.as_os_str()
        );
        // Every other `UV_*` variable of the environment is removed (in any
        // case of letters); the listed ones are set as above whatever the
        // environment says; variables of other programs stay as they are.
        let user = env(&[
            ("UV_PYTHON_DOWNLOADS", "never"),
            ("UV_PYTHON_INSTALL_MIRROR", "https://mirror.invalid/python"),
            ("uv_index_url", "https://index.invalid/simple"),
            ("UV_CACHE_DIR", "/elsewhere"),
            ("UV_OFFLINE", "1"),
            ("PATH", "/bin"),
        ]);
        let m: BTreeMap<String, Option<String>> = uv_command(&paths, &uv, true, true, &user)
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().to_ascii_uppercase(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        for k in [
            "UV_PYTHON_DOWNLOADS",
            "UV_PYTHON_INSTALL_MIRROR",
            "UV_INDEX_URL",
            "UV_OFFLINE",
        ] {
            assert_eq!(m.get(k), Some(&None), "{k} removed: {m:?}");
        }
        assert_eq!(set(&m, "UV_CACHE_DIR"), folder("cache"));
        assert!(!m.contains_key("PATH"), "{m:?}");
        assert_eq!(m.len(), 16, "{m:?}");
    }

    #[test]
    fn uv_download_uses_the_python_setup_purpose() {
        let w = uv_asset("windows", "x86_64").unwrap();
        let req = uv_download_request(w);
        assert_eq!(req.purpose, Purpose::PythonSetup);
        assert_eq!(req.method, "GET");
        assert_eq!(req.url, uv_url(w));
        assert!(req.body.is_empty());
        // What install sends is that request; bytes that are not the
        // pinned file are refused and nothing is unpacked or kept.
        let dir = scratch("download");
        let serve = Serve {
            status: 200,
            body: b"not uv".to_vec(),
            got: Mutex::new(Vec::new()),
        };
        let script = Script::new(|_| ok(""));
        let rt = Runtime::new(
            ExtPaths::temp(&dir),
            env(&[("SystemRoot", "C:\\Windows")]),
            script.clone(),
        )
        .on("windows", "x86_64");
        let e = rt.install(&serve, &Progress::new()).unwrap_err();
        assert!(matches!(e, ExtError::Hash { .. }), "{e}");
        let sent = serve.got.lock().unwrap().clone();
        assert_eq!(sent, [req]);
        assert!(script.seen().is_empty(), "no program was started");
        assert!(!rt.uv().exists());
        assert!(!dir.join("python").join("download").join(w.file).exists());
        // A refusal of the guard is the guard's sentence; an HTTP error
        // names the status.
        let serve = Serve {
            status: 404,
            body: Vec::new(),
            got: Mutex::new(Vec::new()),
        };
        let e = rt.install(&serve, &Progress::new()).unwrap_err();
        assert!(e.to_string().contains("HTTP 404"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A download over the size limit says so, although the transport ends
    /// it as stopped (the sink refused more); nothing is kept.
    #[test]
    fn a_download_over_the_limit_is_too_big_not_stopped() {
        let dir = scratch("toobig");
        let rt = Runtime::new(
            ExtPaths::temp(&dir),
            env(&[("SystemRoot", "C:\\Windows")]),
            Script::new(|_| ok("")),
        )
        .on("windows", "x86_64");
        let e = rt.install(&Endless, &Progress::new()).unwrap_err();
        assert!(
            e.to_string().contains("is larger than 128 MB"),
            "{e} ({e:?})"
        );
        assert_ne!(e, ExtError::Cancelled);
        assert!(!rt.uv().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// GitHub redirects a release address to another host: the download
    /// follows it hop by hop (two requests) and keeps the pinned bytes.
    #[test]
    fn a_redirected_download_is_followed_to_the_pinned_bytes() {
        let dir = scratch("redirect");
        let bytes = b"the pinned uv archive".to_vec();
        let hash = codec::hex::encode(&codec::hash::sha256(&bytes));
        let asset = UvAsset {
            os: "windows",
            arch: "x86_64",
            file: "uv-x86_64-pc-windows-msvc.zip",
            sha256: Box::leak(hash.into_boxed_str()),
        };
        let rt = Runtime::new(ExtPaths::temp(&dir), env(&[]), Script::new(|_| ok("")))
            .on("windows", "x86_64");
        let transport = Redirecting {
            body: bytes.clone(),
            got: Mutex::new(Vec::new()),
        };
        let file = rt.download(&asset, &transport, &Progress::new()).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        let got = transport.got.lock().unwrap().clone();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0], uv_url(&asset));
        assert_eq!(got[1], "https://objects.example.invalid/uv/release.zip");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole install with a scripted transport and runner: the hash
    /// checked, tar run on the archive, uv moved into place, Python and
    /// ruff installed online through uv, the record written; a second
    /// install downloads nothing.
    #[test]
    fn install_runs_the_steps_in_order() {
        let dir = scratch("install");
        let paths = ExtPaths::temp(&dir);
        let bytes = b"a uv archive".to_vec();
        let hash = codec::hex::encode(&codec::hash::sha256(&bytes));
        let asset = UvAsset {
            os: "windows",
            arch: "x86_64",
            file: "uv-x86_64-pc-windows-msvc.zip",
            sha256: Box::leak(hash.into_boxed_str()),
        };
        let script = Script::new(|s| {
            // tar: "unpack" a uv.exe into the folder after -C.
            if s.program.ends_with("tar.exe") {
                let dest = s.args.last().unwrap();
                std::fs::write(Path::new(dest).join("uv.exe"), b"uv").unwrap();
            }
            ok("")
        });
        let rt = Runtime::new(
            paths.clone(),
            env(&[("SystemRoot", "C:\\Windows")]),
            script.clone(),
        )
        .on("windows", "x86_64");
        let serve = Serve {
            status: 200,
            body: bytes,
            got: Mutex::new(Vec::new()),
        };
        let done = rt.install_with(&asset, &serve, &Progress::new()).unwrap();
        assert_eq!(done.len(), 3, "{done:?}");
        let seen = script.seen();
        assert_eq!(seen.len(), 3, "{seen:?}");
        let tar = &seen[0];
        assert_eq!(
            PathBuf::from(&tar.program),
            PathBuf::from("C:\\Windows")
                .join("System32")
                .join("tar.exe")
        );
        assert_eq!(tar.args[0], "-xf");
        assert!(tar.args[1].ends_with("uv-x86_64-pc-windows-msvc.zip"));
        assert_eq!(tar.purpose, Purpose::Spawn);
        assert_eq!(
            seen[1].args,
            ["python", "install", "3.14", "--no-bin", "--no-registry"]
        );
        assert_eq!(seen[2].args, ["tool", "install", "ruff==0.17.8"]);
        for s in &seen[1..] {
            assert_eq!(PathBuf::from(&s.program), rt.uv());
            assert_eq!(s.purpose, Purpose::PythonSetup, "{:?}", s.args);
            assert_eq!(s.envs.get("UV_OFFLINE"), Some(&None));
        }
        assert!(rt.uv().is_file());
        // The status asks the new uv for its Python (offline).
        let st = rt.status(None);
        assert_eq!(st.uv.as_deref(), Some("0.14.0"));
        assert_eq!(st.ruff.as_deref(), Some("0.17.8"));
        assert_eq!(script.seen()[3].args, ["python", "find", "3.14"]);
        // Again: uv is in place, so only the two uv steps run.
        let done = rt.install_with(&asset, &serve, &Progress::new()).unwrap();
        assert!(done[0].contains("already in place"), "{done:?}");
        assert_eq!(serve.got.lock().unwrap().len(), 1, "downloaded once");
        assert_eq!(script.seen().len(), 6);
        // Stopped before it starts: nothing more runs.
        let p = Progress::new();
        p.cancel();
        assert_eq!(
            rt.install_with(&asset, &serve, &p).unwrap_err(),
            ExtError::Cancelled
        );
        assert_eq!(script.seen().len(), 6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn python_lookup_order() {
        let dir = scratch("lookup");
        let paths = ExtPaths::temp(&dir);
        std::fs::create_dir_all(&paths.runtime).unwrap();
        let file = |n: &str| {
            let p = dir.join(n);
            std::fs::write(&p, b"").unwrap();
            p
        };
        let from_env = file("env-python");
        let chosen = file("chosen-python");
        let managed = file("managed-python");
        let answer = managed.to_string_lossy().into_owned();
        let script = Script::new(move |_| ok(&format!("warming up\n{answer}\n")));
        let var = from_env.to_string_lossy().into_owned();
        let rt = |e: Env| Runtime::new(paths.clone(), e, script.clone()).on("windows", "x86_64");
        let with_var = rt(env(&[(PYTHON_VAR, &var)]));
        let without = rt(env(&[]));
        // uv is not there yet: no managed Python, and uv is not asked.
        assert_eq!(
            with_var.base_python(Some(&chosen)),
            Some(Interpreter::Env(from_env.clone()))
        );
        assert_eq!(
            without.base_python(Some(&chosen)),
            Some(Interpreter::Chosen(chosen.clone()))
        );
        assert_eq!(without.base_python(None), None);
        assert!(script.seen().is_empty());
        // With uv: it is asked offline, for the pinned line.
        std::fs::write(without.uv(), b"").unwrap();
        assert_eq!(
            with_var.base_python(Some(&chosen)),
            Some(Interpreter::Env(from_env.clone())),
            "the variable comes first"
        );
        assert_eq!(
            without.base_python(Some(&chosen)),
            Some(Interpreter::Chosen(chosen.clone())),
            "then the choice in Preferences"
        );
        assert_eq!(
            without.base_python(None),
            Some(Interpreter::Managed(managed.clone()))
        );
        let asked = script.seen();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].args, ["python", "find", "3.14"]);
        assert_eq!(asked[0].purpose, Purpose::Spawn);
        assert_eq!(asked[0].envs.get("UV_OFFLINE"), Some(&Some("1".to_owned())));
        assert_eq!(
            asked[0].envs.get("UV_MANAGED_PYTHON"),
            Some(&Some("1".to_owned()))
        );
        // Choices that name no file are passed over, and the status says so.
        let gone = dir.join("gone-python");
        let bad = rt(env(&[(PYTHON_VAR, &gone.to_string_lossy())]));
        assert_eq!(
            bad.base_python(Some(&gone)),
            Some(Interpreter::Managed(managed.clone()))
        );
        let st = bad.status(Some(&gone));
        assert_eq!(st.notes.len(), 2, "{:?}", st.notes);
        assert!(
            st.rows()[0].contains("managed by OpenStation"),
            "{:?}",
            st.rows()
        );
        // uv answers with a path that is not a file, or fails: none.
        std::fs::remove_file(&managed).unwrap();
        assert_eq!(without.base_python(None), None);
        let failing = Runtime::new(
            paths.clone(),
            env(&[]),
            Script::new(|_| RunOutput {
                code: Some(2),
                stdout: String::new(),
                stderr: "error: no interpreter found".to_owned(),
            }),
        )
        .on("windows", "x86_64");
        assert_eq!(failing.base_python(None), None);
        assert_eq!(failing.status(None).rows()[0], "Python: none found");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn environment_is_built_once_per_block() {
        let dir = scratch("envs");
        let paths = ExtPaths::temp(&dir);
        std::fs::create_dir_all(&paths.runtime).unwrap();
        let env_dir = dir.join("cache").join("env-1");
        let scripts = env_dir.join("Scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let py = scripts.join("python.exe").to_string_lossy().into_owned();
        let script = Script::new(move |s| {
            if s.args.first().map(String::as_str) == Some("python") {
                ok(&py)
            } else {
                ok("")
            }
        });
        let rt = Runtime::new(paths.clone(), env(&[]), script.clone()).on("windows", "x86_64");
        let ext_file = dir.join("grid_tools.py");
        let write = |deps: &str| {
            std::fs::write(
                &ext_file,
                format!("# /// script\n# dependencies = [{deps}]\n# ///\nx = 1\n"),
            )
            .unwrap();
            super::super::source::read_file(&ext_file).unwrap()
        };
        let base = Interpreter::Chosen(dir.join("python.exe"));
        // No libraries: no environment, nothing started.
        let site = rt
            .env_for(&write(""), &base, false, &Progress::new())
            .unwrap();
        assert_eq!(site.env_dir, None);
        // Libraries but no uv: refused with the way to install it.
        let ext = write("\"numpy\"");
        let e = rt
            .env_for(&ext, &base, false, &Progress::new())
            .unwrap_err();
        assert!(e.to_string().contains("ext.python action=install"), "{e}");
        assert!(script.seen().is_empty());
        std::fs::write(rt.uv(), b"").unwrap();
        // Built offline once: sync, then find.
        let site = rt.env_for(&ext, &base, false, &Progress::new()).unwrap();
        assert_eq!(site.env_dir.as_deref(), Some(env_dir.as_path()));
        let seen = script.seen();
        assert_eq!(seen.len(), 2);
        let file = ext_file.to_string_lossy().into_owned();
        let base_s = base.path().to_string_lossy().into_owned();
        assert_eq!(
            seen[0].args,
            ["sync", "--script", &file, "--python", &base_s]
        );
        assert_eq!(seen[1].args, ["python", "find", "--script", &file]);
        for s in &seen {
            assert_eq!(s.purpose, Purpose::Spawn);
            assert_eq!(s.envs.get("UV_OFFLINE"), Some(&Some("1".to_owned())));
            // A chosen Python is not uv's own.
            assert_eq!(s.envs.get("UV_MANAGED_PYTHON"), Some(&None));
        }
        // The same block: nothing is run again.
        rt.env_for(&ext, &base, false, &Progress::new()).unwrap();
        assert_eq!(script.seen().len(), 2);
        // The same block with another base Python: built again for it.
        let other = Interpreter::Chosen(dir.join("python3.12.exe"));
        rt.env_for(&ext, &other, false, &Progress::new()).unwrap();
        let seen = script.seen();
        assert_eq!(seen.len(), 4);
        let other_s = other.path().to_string_lossy().into_owned();
        assert_eq!(
            seen[2].args,
            ["sync", "--script", &file, "--python", &other_s]
        );
        rt.env_for(&ext, &other, false, &Progress::new()).unwrap();
        assert_eq!(script.seen().len(), 4, "then kept for that Python");
        // A changed block: built again; the user's approval goes online.
        let ext = write("\"numpy\", \"scipy\"");
        rt.env_for(&ext, &other, true, &Progress::new()).unwrap();
        let seen = script.seen();
        assert_eq!(seen.len(), 6);
        assert_eq!(seen[4].purpose, Purpose::PythonSetup);
        assert_eq!(seen[4].envs.get("UV_OFFLINE"), Some(&None));
        assert_eq!(seen[5].purpose, Purpose::Spawn, "finding stays offline");
        // The environment gone: built again.
        std::fs::remove_dir_all(&env_dir).unwrap();
        let _ = rt.env_for(&ext, &other, false, &Progress::new());
        assert_eq!(script.seen().len(), 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An offline sync that fails says why the libraries are missing.
    #[test]
    fn a_failed_offline_sync_names_the_cache() {
        let dir = scratch("offline");
        let paths = ExtPaths::temp(&dir);
        std::fs::create_dir_all(&paths.runtime).unwrap();
        let rt = Runtime::new(
            paths,
            env(&[]),
            Script::new(|_| RunOutput {
                code: Some(1),
                stdout: String::new(),
                stderr: "error: network is disabled".to_owned(),
            }),
        )
        .on("linux", "x86_64");
        std::fs::write(rt.uv(), b"").unwrap();
        let f = dir.join("holes.py");
        std::fs::write(&f, "# /// script\n# dependencies = [\"numpy\"]\n# ///\n").unwrap();
        let ext = super::super::source::read_file(&f).unwrap();
        let e = rt
            .env_for(
                &ext,
                &Interpreter::Env(dir.join("python")),
                false,
                &Progress::new(),
            )
            .unwrap_err()
            .to_string();
        assert!(
            e.starts_with("uv sync --script failed (exit code 1): error: network is disabled"),
            "{e}"
        );
        assert!(e.contains("already in its cache"), "{e}");
        assert_eq!(tail(&"x".repeat(5000)).len(), ERROR_TAIL);
        assert_eq!(last_line("a\nb\n\n"), Some("b"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
