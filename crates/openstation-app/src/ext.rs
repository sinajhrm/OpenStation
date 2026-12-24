//! Python extensions (M8 stage 4): the folders they and their Python live
//! in, the errors of that work, and the two parts built so far:
//!
//! - [`runtime`]: the managed runtime. OpenStation itself downloads a
//!   pinned, hash-checked `uv`, which installs a private CPython and `ruff`
//!   into OpenStation's own folder; finding the Python an extension runs
//!   with; building an extension's environment from its inline block;
//! - [`source`]: reading an extension's declaration (the PEP 723 block and
//!   its `[tool.openstation]` table) without running any of its code;
//! - the extension's process and its protocol (M8-4a2-1): [`conn`] (the
//!   process, its streams, the framing of messages, its log), [`registry`]
//!   (what extensions contribute, checked), [`drive`] (one run: the
//!   request, the extension's calls served by their command's kind,
//!   Cancel), [`reads`] (what an extension reads of the station) and
//!   [`host`] (the extensions of this process: start on first use, one run
//!   at a time, crashes, the window's bridge).
//!
//! The rule of the network (decision D7): only Install, Update, or the
//! user's approval of an extension's libraries go online, each started by
//! the user; every other call of `uv` is told to stay offline. Every
//! download and every program start passes the network guard (`netguard`)
//! with its purpose.
//!
//! Tests never touch the user's folders or environment: everything here
//! takes its folders ([`ExtPaths`]) and its environment ([`Env`]) as values,
//! and the settings can carry both for a run ([`Sandbox`]).
//!
//! The full story: docs/decisions.md, package M8-4a1.

pub mod runtime;
pub mod source;
// The extension's process, protocol and run loop (M8-4a2-1).
pub mod conn;
pub mod drive;
pub mod host;
pub mod reads;
pub mod registry;

pub use drive::{Allow, ExtUi, NoWindow, Request, RunReply, Station, allow};
pub use host::ExtHost;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::jobs::Progress;

/// Where extensions, their Python and their logs live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtPaths {
    /// The user's extensions (in the roaming profile folder).
    pub extensions: PathBuf,
    /// The managed runtime: `uv`, the Python installs, uv's cache (in the
    /// folder that is not copied between computers: it is large).
    pub runtime: PathBuf,
    /// The extensions' logs.
    pub logs: PathBuf,
    /// The SDK files written for this version of OpenStation.
    pub sdk: PathBuf,
}

impl ExtPaths {
    /// The user's folders (`None` when the environment names none):
    /// `%APPDATA%\OpenStation\extensions` and `%LOCALAPPDATA%\OpenStation\…`
    /// on Windows; `~/Library/Application Support/OpenStation` and
    /// `~/Library/Caches/OpenStation` on macOS; `$XDG_CONFIG_HOME/openstation`
    /// and `$XDG_DATA_HOME/openstation` elsewhere ([UNVERIFIED] off Windows
    /// until a CI run).
    #[must_use]
    pub fn default_for_user() -> Option<Self> {
        Self::for_env(std::env::consts::OS, &Env::Process)
    }

    /// The folders `env` names on `os` (`std::env::consts::OS` words).
    #[must_use]
    pub fn for_env(os: &str, env: &Env) -> Option<Self> {
        let var = |k: &str| env.get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let (profile, local) = match os {
            "windows" => (
                var("APPDATA")?.join("OpenStation"),
                var("LOCALAPPDATA")?.join("OpenStation"),
            ),
            "macos" => {
                let home = var("HOME")?;
                (
                    home.join("Library")
                        .join("Application Support")
                        .join("OpenStation"),
                    home.join("Library").join("Caches").join("OpenStation"),
                )
            }
            _ => {
                // The XDG defaults when the variables are not set (an
                // OpenStation choice following the XDG base directories).
                let home = var("HOME");
                let config =
                    var("XDG_CONFIG_HOME").or_else(|| home.clone().map(|h| h.join(".config")))?;
                let data = var("XDG_DATA_HOME")
                    .or_else(|| home.map(|h| h.join(".local").join("share")))?;
                (config.join("openstation"), data.join("openstation"))
            }
        };
        Some(Self::under(&profile, &local))
    }

    /// Everything under one folder: what every test uses.
    #[must_use]
    pub fn temp(root: &Path) -> Self {
        Self::under(root, root)
    }

    fn under(profile: &Path, local: &Path) -> Self {
        Self {
            extensions: profile.join("extensions"),
            runtime: local.join("python"),
            logs: local.join("extension-logs"),
            sdk: local.join("sdk").join(env!("CARGO_PKG_VERSION")),
        }
    }
}

/// Where environment variables are read: this process's environment, or a
/// fixed list (tests, a sandboxed run).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Env {
    /// The process's environment.
    #[default]
    Process,
    /// Only these variables exist.
    Map(BTreeMap<String, String>),
}

impl Env {
    /// The variable's value, when set.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<OsString> {
        match self {
            Self::Process => std::env::var_os(name),
            Self::Map(m) => m.get(name).map(OsString::from),
        }
    }

    /// The names of the variables that are set.
    #[must_use]
    pub fn names(&self) -> Vec<OsString> {
        match self {
            Self::Process => std::env::vars_os().map(|(k, _)| k).collect(),
            Self::Map(m) => m.keys().map(OsString::from).collect(),
        }
    }
}

/// Folders and environment for one run, in place of the user's: tests (and
/// any run that must not touch the user's folders) put one in the settings
/// ([`crate::settings::Settings::set_ext_sandbox`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    /// The folders.
    pub paths: ExtPaths,
    /// The only environment variables there are.
    pub env: BTreeMap<String, String>,
}

/// Why extension work did not happen; each one a sentence for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtError {
    /// The network guard refused (its sentence).
    Denied(String),
    /// This setup cannot do it (no pinned uv for the system, no folder).
    Unsupported(String),
    /// A download failed.
    Download(String),
    /// A downloaded file is not the one pinned.
    Hash {
        /// The file.
        file: String,
        /// The pinned SHA-256.
        want: String,
        /// What it has.
        got: String,
    },
    /// A program ended with an error.
    Program {
        /// What was run, in words (`uv python install`).
        what: String,
        /// Its exit code (`None`: ended by a signal).
        code: Option<i32>,
        /// The end of what it wrote to its error stream.
        stderr: String,
    },
    /// Reading or writing a file failed.
    Io(String),
    /// An extension's declaration cannot be read.
    Source(String),
    /// Stopped by the user.
    Cancelled,
    /// The extension's process ended during a run or its start (the
    /// sentence, with the end of its error stream: the traceback).
    Crashed(String),
    /// The extension answered with an error (its message and traceback).
    Failed(String),
    /// The extension is running another request, or stopped after crashes.
    Busy(String),
    /// The extension broke the protocol (a sentence).
    Protocol(String),
}

impl std::fmt::Display for ExtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Denied(s)
            | Self::Unsupported(s)
            | Self::Download(s)
            | Self::Io(s)
            | Self::Source(s)
            | Self::Crashed(s)
            | Self::Failed(s)
            | Self::Busy(s)
            | Self::Protocol(s) => f.write_str(s),
            Self::Hash { file, want, got } => write!(
                f,
                "{file} is not the file OpenStation pins (SHA-256 {got}, expected {want}): \
                 it was not used"
            ),
            Self::Program { what, code, stderr } => {
                match code {
                    Some(c) => write!(f, "{what} failed (exit code {c})")?,
                    None => write!(f, "{what} was ended before it finished")?,
                }
                let tail = stderr.trim();
                if tail.is_empty() {
                    Ok(())
                } else {
                    write!(f, ": {tail}")
                }
            }
            Self::Cancelled => f.write_str("stopped"),
        }
    }
}

impl std::error::Error for ExtError {}

impl From<netguard::Denied> for ExtError {
    fn from(d: netguard::Denied) -> Self {
        Self::Denied(d.why.to_owned())
    }
}

/// The folders and environment the extension commands use with these
/// settings: their sandbox when they carry one; the user's folders for
/// settings kept on disk (the window run normally, `--exec`, `--script`);
/// none for settings kept in memory without a sandbox (verification runs
/// must not change the user's folders).
///
/// # Errors
/// [`ExtError::Unsupported`] when there are no folders to use.
pub fn place(settings: &crate::settings::Settings) -> Result<(ExtPaths, Env), ExtError> {
    if let Some(s) = settings.ext_sandbox() {
        return Ok((s.paths.clone(), Env::Map(s.env.clone())));
    }
    if !settings.kept_on_disk() {
        return Err(ExtError::Unsupported(
            "this run keeps its settings in memory (a verification run), so it has no folder \
             for extensions and their Python"
                .to_owned(),
        ));
    }
    ExtPaths::default_for_user()
        .map(|p| (p, Env::Process))
        .ok_or_else(|| {
            ExtError::Unsupported(
                "there is no folder for extensions on this computer (LOCALAPPDATA and APPDATA \
                 on Windows, HOME elsewhere, are not set)"
                    .to_owned(),
            )
        })
}

thread_local! {
    /// The progress the work on this thread reports to (a window task's).
    static PROGRESS: RefCell<Option<Arc<Progress>>> = const { RefCell::new(None) };
}

/// Run `f` with `progress` as what extension work on this thread reports
/// to and is cancelled by (a window task runs an engine command this way).
pub fn with_progress<R>(progress: Arc<Progress>, f: impl FnOnce() -> R) -> R {
    let before = PROGRESS.with(|p| p.replace(Some(progress)));
    let out = f();
    PROGRESS.with(|p| *p.borrow_mut() = before);
    out
}

/// The progress set by [`with_progress`] on this thread, else a new one
/// nobody watches (a headless command runs to its end).
#[must_use]
pub fn current_progress() -> Arc<Progress> {
    PROGRESS
        .with(|p| p.borrow().clone())
        .unwrap_or_else(|| Arc::new(Progress::new()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> Env {
        Env::Map(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn folders_follow_the_system_and_its_variables() {
        let w = ExtPaths::for_env(
            "windows",
            &map(&[("APPDATA", "R:\\roam"), ("LOCALAPPDATA", "L:\\local")]),
        )
        .unwrap();
        let roam = PathBuf::from("R:\\roam").join("OpenStation");
        let local = PathBuf::from("L:\\local").join("OpenStation");
        assert_eq!(w.extensions, roam.join("extensions"));
        assert_eq!(w.runtime, local.join("python"));
        assert_eq!(w.logs, local.join("extension-logs"));
        assert!(w.sdk.starts_with(local.join("sdk")));
        // Without the local folder's variable: none (never a guess).
        assert!(ExtPaths::for_env("windows", &map(&[("APPDATA", "R:\\roam")])).is_none());
        let m = ExtPaths::for_env("macos", &map(&[("HOME", "/h")])).unwrap();
        assert_eq!(
            m.runtime,
            PathBuf::from("/h/Library/Caches/OpenStation/python")
        );
        let l = ExtPaths::for_env("linux", &map(&[("HOME", "/h")])).unwrap();
        assert_eq!(
            l.extensions,
            PathBuf::from("/h/.config/openstation/extensions")
        );
        assert_eq!(
            l.runtime,
            PathBuf::from("/h/.local/share/openstation/python")
        );
        let x = ExtPaths::for_env(
            "linux",
            &map(&[("XDG_DATA_HOME", "/d"), ("XDG_CONFIG_HOME", "/c")]),
        )
        .unwrap();
        assert_eq!(x.runtime, PathBuf::from("/d/openstation/python"));
        let t = ExtPaths::temp(Path::new("/t"));
        assert_eq!(t.extensions, PathBuf::from("/t/extensions"));
        assert_eq!(t.runtime, PathBuf::from("/t/python"));
    }

    #[test]
    fn settings_in_memory_have_no_folders_unless_sandboxed() {
        let mut s = crate::settings::Settings::in_memory();
        let e = place(&s).unwrap_err();
        assert!(e.to_string().contains("in memory"), "{e}");
        let paths = ExtPaths::temp(Path::new("/sandbox"));
        s.set_ext_sandbox(Some(Sandbox {
            paths: paths.clone(),
            env: BTreeMap::from([("A".to_owned(), "1".to_owned())]),
        }));
        let (p, env) = place(&s).unwrap();
        assert_eq!(p, paths);
        assert_eq!(env.get("A"), Some(OsString::from("1")));
        assert_eq!(env.get("PATH"), None, "only the sandbox's variables");
    }

    #[test]
    fn progress_is_per_thread_and_restored() {
        let p = Arc::new(Progress::new());
        p.set_phase("outer");
        with_progress(Arc::clone(&p), || {
            assert_eq!(current_progress().phase(), "outer");
            std::thread::spawn(|| assert_eq!(current_progress().phase(), ""))
                .join()
                .unwrap();
        });
        assert_eq!(current_progress().phase(), "");
    }

    #[test]
    fn errors_are_sentences() {
        let e = ExtError::Program {
            what: "uv python install".to_owned(),
            code: Some(2),
            stderr: "error: no network\n".to_owned(),
        };
        assert_eq!(
            e.to_string(),
            "uv python install failed (exit code 2): error: no network"
        );
        let h = ExtError::Hash {
            file: "uv.zip".to_owned(),
            want: "aa".to_owned(),
            got: "bb".to_owned(),
        };
        assert!(
            h.to_string()
                .starts_with("uv.zip is not the file OpenStation pins")
        );
    }
}
