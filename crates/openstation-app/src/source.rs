//! Source mode (M8 stage 6), its core: where OpenStation's own sources are,
//! one git worktree per branch of the user's (`my/<name>`), the file tools
//! that read and change a branch's files, its diff, and the allow-list of
//! the programs source mode starts.
//!
//! - **Layout** (one folder, [`SourceEnv::local`]; on Windows
//!   `%LOCALAPPDATA%\OpenStation\source`): the state file `source.json`
//!   ([`State`]); `work/<slug>/`, a worktree per branch; `target/<slug>/`,
//!   the build folder of one branch; `builds/` and `handoff/` for the later
//!   parts of source mode; `repo/`, the private repository made for sources
//!   that came without git history (a transfer archive).
//! - **The allow-list** ([`Run`]): every program source mode starts is a
//!   [`GitCmd`] or a [`LauncherCmd`] that builds its own argument list for
//!   `std::process::Command`; nothing goes through a shell, and each start
//!   asks the network guard first ([`netguard::Purpose::Spawn`]). The git
//!   subcommands here work on this computer only: no fetch, pull, push or
//!   clone. `dev.source.exec`, the one way to start anything else, takes a
//!   program and its arguments as a list too ([`run_program`]).
//! - **Paths** a file tool is given stay inside the branch's worktree
//!   ([`inside`]): the backup crate's checker of archive names
//!   (`backup::safe_path::check`: no `..`, no root, no drive, no device
//!   name) first, then links resolved on disk.
//! - **Tests** never touch the user's folders or the user's git settings:
//!   [`SourceEnv::sandbox`] puts everything in a folder of the test's own,
//!   and [`SourceEnv::git_env`] gives git its isolating environment.
//!
//! The full story: docs/decisions.md, package M8-6a1.

use netguard::{Purpose, Reach};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The state file's name in [`SourceEnv::local`].
pub const STATE_FILE: &str = "source.json";

/// Added to the state file's name when `dev.source.init` moves a damaged
/// one aside.
pub const DAMAGED_SUFFIX: &str = ".damaged";

/// Every branch of the user's starts with this.
pub const BRANCH_PREFIX: &str = "my/";

/// The branch of the private repository that holds the official sources
/// of an install without git history.
pub const OFFICIAL_BRANCH: &str = "official";

/// The sentence every source-mode command gives when git cannot be started.
pub const GIT_MISSING: &str = "Git is not installed (or not on the PATH): install Git from \
                               git-scm.com, then try again; nothing was done";

/// The sentence when source mode has not been set up.
pub const NOT_SET_UP: &str = "source mode is not set up: dev.source.init root=<the folder of \
                              OpenStation's sources> sets it up";

/// The sentence of a run that keeps away from the user's source folders.
pub const NOT_HERE: &str = "source mode is not available in this run of OpenStation \
                            (verification runs, trial copies and the local API server keep away \
                            from your source folders)";

/// The longest a git command may take before it is ended.
const GIT_TIMEOUT: Duration = Duration::from_secs(300);

/// The longest a program started with `dev.source.exec` may take.
pub const EXEC_TIMEOUT: Duration = Duration::from_secs(120);

/// The most bytes of a program's output that are kept, per stream.
const MAX_OUTPUT: usize = 256 * 1024;

/// The largest file the file tools read.
pub const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// The largest file `dev.source.search` looks into.
const MAX_SEARCH_FILE_BYTES: u64 = 1024 * 1024;

/// Variables that would point git at another repository than the one
/// source mode names with `-C`: removed from every git command's
/// environment (they are set, for example, when a program runs inside a
/// git hook).
const GIT_LOCATION_VARS: [&str; 10] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
];

/// The identity of the commits OpenStation itself makes in the private
/// repository of an install without git history (the official sources,
/// never the user's work). `.invalid` is the top-level name reserved so that
/// it never names a real address (RFC 2606, section 2).
// ASSUMPTION: an OpenStation choice; the user's own commits use the user's
// git identity and are refused without one (docs/decisions.md, package
// M8-6a1).
const OPENSTATION_IDENTITY: (&str, &str) = ("OpenStation", "source-mode@openstation.invalid");

/// The system source mode runs on: how the launcher is started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    /// Windows: `powershell.exe` from the system folder starts the
    /// launcher's script, as `openstation.cmd` does.
    Windows {
        /// `%SystemRoot%`, where `powershell.exe` is found.
        system_root: Option<PathBuf>,
    },
    /// macOS and Linux: `sh openstation.sh`.
    Unix,
}

impl Host {
    /// The system this program runs on.
    #[must_use]
    pub fn this() -> Self {
        if cfg!(windows) {
            Self::Windows {
                system_root: std::env::var_os("SystemRoot")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from),
            }
        } else {
            Self::Unix
        }
    }
}

/// Where source mode keeps its files and how it starts git: the user's
/// folders ([`SourceEnv::for_user`]), or a folder of a test's own
/// ([`SourceEnv::sandbox`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEnv {
    /// The folder of source mode's state, worktrees, build folders and
    /// builds.
    pub local: PathBuf,
    /// The git program (`git`: found on the PATH).
    pub git: PathBuf,
    /// Variables added to every git command's environment: tests point
    /// `GIT_CONFIG_GLOBAL` at an empty file, set `GIT_CONFIG_NOSYSTEM` and a
    /// fixed author; empty for the user.
    pub git_env: Vec<(String, String)>,
    /// The official program (the one running when source mode was set up).
    pub official_exe: Option<PathBuf>,
    /// How the launcher is started.
    pub host: Host,
}

impl SourceEnv {
    /// The user's: the folder that is not copied between computers
    /// (`%LOCALAPPDATA%\OpenStation\source` on Windows, beside the managed
    /// Python of extensions on the other systems), `git` from the PATH,
    /// this program as the official one. `None` when the environment names
    /// no such folder.
    #[must_use]
    pub fn for_user() -> Option<Self> {
        // The extensions' runtime folder is `<local>/python`: its parent is
        // OpenStation's own folder that is not copied between computers.
        let paths = crate::ext::ExtPaths::default_for_user()?;
        let local = paths.runtime.parent()?.join("source");
        Some(Self {
            local,
            git: PathBuf::from("git"),
            git_env: Vec::new(),
            official_exe: std::env::current_exe().ok(),
            host: Host::this(),
        })
    }

    /// Everything under `local` (tests): `git` from the PATH, no official
    /// program, the launcher of this system.
    #[must_use]
    pub fn sandbox(local: PathBuf) -> Self {
        Self {
            local,
            git: PathBuf::from("git"),
            git_env: Vec::new(),
            official_exe: None,
            host: Host::this(),
        }
    }

    /// The state file.
    #[must_use]
    pub fn state_path(&self) -> PathBuf {
        self.local.join(STATE_FILE)
    }

    /// The worktree of a branch.
    #[must_use]
    pub fn work_dir(&self, branch: &str) -> PathBuf {
        self.local.join("work").join(slug(branch))
    }

    /// The build folder (`CARGO_TARGET_DIR`) of one branch.
    #[must_use]
    pub fn target_dir(&self, branch: &str) -> PathBuf {
        self.local.join("target").join(slug(branch))
    }

    /// The folder of copied builds.
    #[must_use]
    pub fn builds_dir(&self) -> PathBuf {
        self.local.join("builds")
    }

    /// The private repository of an install without git history.
    #[must_use]
    pub fn private_repo(&self) -> PathBuf {
        self.local.join("repo")
    }
}

/// Where the source-mode commands of one run of OpenStation look.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Place {
    /// Nowhere: tests by default, verification runs, trial copies and the
    /// local API server (the commands refuse with [`NOT_HERE`]).
    #[default]
    Off,
    /// The user's folders ([`SourceEnv::for_user`]): the window run
    /// normally, `--exec` and `--script`.
    User,
    /// These (tests).
    At(SourceEnv),
}

/// The folders the source-mode commands use for `place`, with the run's
/// settings when it has some (settings kept in memory, a verification run,
/// never reach the user's folders).
///
/// # Errors
/// A sentence: source mode is not available here, or there is no folder.
pub fn env_of(
    place: &Place,
    settings: Option<&crate::settings::Settings>,
) -> Result<SourceEnv, String> {
    match place {
        Place::At(env) => Ok(env.clone()),
        Place::Off => Err(NOT_HERE.to_owned()),
        Place::User => {
            if settings.is_some_and(|s| !s.kept_on_disk()) {
                return Err(NOT_HERE.to_owned());
            }
            SourceEnv::for_user().ok_or_else(|| {
                "there is no folder for source mode on this computer (LOCALAPPDATA on Windows, \
                 HOME elsewhere, is not set)"
                    .to_owned()
            })
        }
    }
}

/// Source mode is set up for `place` (its state file is there and reads).
#[must_use]
pub fn set_up(place: &Place) -> bool {
    env_of(place, None)
        .ok()
        .and_then(|env| State::load(&env).ok().flatten())
        .is_some()
}

/// A branch's folder name: `my/plate-labels` -> `my-plate-labels`.
#[must_use]
pub fn slug(branch: &str) -> String {
    branch.replace('/', "-")
}

// ---- The state file ------------------------------------------------------

/// What the user's sources are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeKind {
    /// A git checkout: branches are made in it.
    Git,
    /// Sources without git history (a transfer archive): a private
    /// repository ([`SourceEnv::private_repo`]) holds them.
    Imported,
}

impl TreeKind {
    fn word(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Imported => "imported",
        }
    }
}

/// The official sources and program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Official {
    /// The branch (or commit) the user's branches start from.
    pub reference: String,
    /// Its commit when source mode was set up.
    pub commit: String,
    /// The official program.
    pub exe: Option<PathBuf>,
}

/// One branch of the user's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// `my/<name>`.
    pub name: String,
    /// Its worktree.
    pub worktree: PathBuf,
    /// The commit it started from: its diff is against this.
    pub base: String,
}

/// `source.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// The sources' folder.
    pub root: PathBuf,
    /// What they are.
    pub kind: TreeKind,
    /// The official sources and program.
    pub official: Official,
    /// The user's branches.
    pub branches: Vec<Branch>,
    /// What runs now: `official` or a branch's name.
    pub current: String,
    /// SHA-256 of changes the user approved to build and test.
    pub approved: Vec<String>,
    /// Starts of a branch's build that did not get ready.
    pub failed_starts: BTreeMap<String, u32>,
}

impl State {
    /// The repository branches are made in.
    #[must_use]
    pub fn repo(&self, env: &SourceEnv) -> PathBuf {
        match self.kind {
            TreeKind::Git => self.root.clone(),
            TreeKind::Imported => env.private_repo(),
        }
    }

    /// The branch called `name` (`my/x` or `x`).
    #[must_use]
    pub fn branch(&self, name: &str) -> Option<&Branch> {
        let full = full_branch_name(name);
        self.branches.iter().find(|b| b.name == full)
    }

    /// The branch a command works on: the one named, else the one running
    /// now, else the only one.
    ///
    /// # Errors
    /// A sentence naming the branches to choose from.
    pub fn pick(&self, given: Option<&str>) -> Result<&Branch, String> {
        if let Some(name) = given {
            return self.branch(name).ok_or_else(|| {
                format!(
                    "there is no branch {}: {}",
                    full_branch_name(name),
                    self.branch_list()
                )
            });
        }
        if let Some(b) = self.branch(&self.current) {
            return Ok(b);
        }
        match self.branches.as_slice() {
            [only] => Ok(only),
            [] => Err("there is no branch yet: dev.source.branch name=<name> makes one".to_owned()),
            _ => Err(format!(
                "name the branch with branch=: {}",
                self.branch_list()
            )),
        }
    }

    fn branch_list(&self) -> String {
        if self.branches.is_empty() {
            "there are none yet".to_owned()
        } else {
            let names: Vec<&str> = self.branches.iter().map(|b| b.name.as_str()).collect();
            format!("the branches are {}", names.join(", "))
        }
    }

    /// The JSON text.
    #[must_use]
    pub fn to_json(&self) -> String {
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let branches: Vec<serde_json::Value> = self
            .branches
            .iter()
            .map(|b| {
                serde_json::json!({
                    "name": b.name,
                    "worktree": path(&b.worktree),
                    "base": b.base,
                })
            })
            .collect();
        let v = serde_json::json!({
            "format": 1,
            "root": path(&self.root),
            "kind": self.kind.word(),
            "official": {
                "ref": self.official.reference,
                "commit": self.official.commit,
                "exe": self.official.exe.as_deref().map(path),
            },
            "branches": branches,
            "current": self.current,
            "approved": self.approved,
            "failed_starts": self.failed_starts,
        });
        let mut text = serde_json::to_string_pretty(&v).unwrap_or_default();
        text.push('\n');
        text
    }

    /// Read the JSON text.
    ///
    /// # Errors
    /// What is missing or wrong, in words.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("it is not JSON ({e})"))?;
        let s = |v: &serde_json::Value, key: &str| -> Result<String, String> {
            v.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("{key} is missing"))
        };
        let kind = match s(&v, "kind")?.as_str() {
            "git" => TreeKind::Git,
            "imported" => TreeKind::Imported,
            other => return Err(format!("kind {other:?} is neither git nor imported")),
        };
        let official = v.get("official").ok_or("official is missing")?;
        let mut branches = Vec::new();
        for b in v
            .get("branches")
            .and_then(serde_json::Value::as_array)
            .ok_or("branches is missing")?
        {
            let name = s(b, "name")?;
            if branch_short_name(&name).is_none() {
                return Err(format!("{name:?} is not a branch name source mode makes"));
            }
            branches.push(Branch {
                name,
                worktree: PathBuf::from(s(b, "worktree")?),
                base: s(b, "base")?,
            });
        }
        let approved = v
            .get("approved")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let failed_starts = v
            .get("failed_starts")
            .and_then(serde_json::Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, n)| {
                        n.as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .map(|n| (k.clone(), n))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            root: PathBuf::from(s(&v, "root")?),
            kind,
            official: Official {
                reference: s(official, "ref")?,
                commit: s(official, "commit")?,
                exe: official
                    .get("exe")
                    .and_then(serde_json::Value::as_str)
                    .map(PathBuf::from),
            },
            branches,
            current: s(&v, "current").unwrap_or_else(|_| OFFICIAL_BRANCH.to_owned()),
            approved,
            failed_starts,
        })
    }

    /// The state kept in `env`'s folder (`None`: not set up).
    ///
    /// # Errors
    /// The file is there but cannot be read.
    pub fn load(env: &SourceEnv) -> Result<Option<Self>, String> {
        let path = env.state_path();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{} cannot be read: {e}", path.display())),
        };
        Self::from_json(&text).map(Some).map_err(|why| {
            format!(
                "{} cannot be read ({why}): set source mode up again with dev.source.init (it \
                 keeps the damaged file as {STATE_FILE}{DAMAGED_SUFFIX})",
                path.display()
            )
        })
    }

    /// [`State::load`] for setting up: a state file that cannot be read is
    /// moved aside (`source.json.damaged`, replacing an earlier one) and
    /// taken as not set up. Returns the state, and where a damaged file
    /// went.
    ///
    /// # Errors
    /// The damaged file cannot be moved aside.
    fn load_for_init(env: &SourceEnv) -> Result<(Option<Self>, Option<PathBuf>), String> {
        match Self::load(env) {
            Ok(s) => Ok((s, None)),
            Err(why) => {
                let path = env.state_path();
                let aside = env.local.join(format!("{STATE_FILE}{DAMAGED_SUFFIX}"));
                std::fs::rename(&path, &aside).map_err(|e| {
                    format!(
                        "{why}; it cannot be moved aside to {} either ({e}): remove it, then \
                         set source mode up again",
                        aside.display()
                    )
                })?;
                Ok((None, Some(aside)))
            }
        }
    }

    /// Keep it in `env`'s folder (written whole or not at all).
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn save(&self, env: &SourceEnv) -> Result<(), String> {
        let path = env.state_path();
        std::fs::create_dir_all(&env.local)
            .and_then(|()| crate::fsutil::write_atomic(&path, self.to_json().as_bytes()))
            .map_err(|e| format!("{} cannot be written: {e}", path.display()))
    }
}

// ---- Names ---------------------------------------------------------------

/// The longest name of a branch of the user's (after `my/`).
const MAX_BRANCH_NAME: usize = 48;

/// Check a new branch's name: lower-case letters, digits and `-`, not at
/// either end; `my/` in front is allowed.
///
/// # Errors
/// What is wrong with it, in words.
pub fn check_branch_name(name: &str) -> Result<String, String> {
    let short = name.trim();
    let short = short.strip_prefix(BRANCH_PREFIX).unwrap_or(short);
    if short.is_empty() {
        return Err("give the branch a name (name=plate-labels)".to_owned());
    }
    if short.len() > MAX_BRANCH_NAME {
        return Err(format!(
            "name={short} is longer than {MAX_BRANCH_NAME} characters"
        ));
    }
    if let Some(c) = short
        .chars()
        .find(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-'))
    {
        return Err(format!(
            "name={short} has {c:?}: a branch name takes lower-case letters a-z, digits and -"
        ));
    }
    if short.starts_with('-') || short.ends_with('-') {
        return Err(format!("name={short} may not start or end with -"));
    }
    Ok(format!("{BRANCH_PREFIX}{short}"))
}

/// `my/<name>` for `name` or `my/name`.
#[must_use]
pub fn full_branch_name(name: &str) -> String {
    let t = name.trim();
    if t.starts_with(BRANCH_PREFIX) {
        t.to_owned()
    } else {
        format!("{BRANCH_PREFIX}{t}")
    }
}

/// The part after `my/` of a branch source mode makes, when it is one.
#[must_use]
pub fn branch_short_name(full: &str) -> Option<&str> {
    let short = full.strip_prefix(BRANCH_PREFIX)?;
    check_branch_name(short).ok().map(|_| short)
}

/// Check a revision given by the user (`from=`): a branch, tag or commit
/// name of letters, digits and `_ . / -`, never starting with `-` (git
/// would read it as an option) and without `..`.
///
/// # Errors
/// What is wrong with it, in words.
pub fn check_revision(rev: &str) -> Result<&str, String> {
    let r = rev.trim();
    if r.is_empty() {
        return Err("from= is empty".to_owned());
    }
    if r.starts_with('-') || r.contains("..") || r.len() > 200 {
        return Err(format!("from={r} is not a branch or commit name"));
    }
    if let Some(c) = r
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-')))
    {
        return Err(format!(
            "from={r} has {c:?}: a branch or commit name takes letters, digits and _ . / -"
        ));
    }
    Ok(r)
}

/// Check a package name for `test -p` (letters, digits and `_ . -`, not
/// starting with `-`).
///
/// # Errors
/// What is wrong with it, in words.
pub fn check_package(name: &str) -> Result<&str, String> {
    let n = name.trim();
    let ok = !n.is_empty()
        && !n.starts_with('-')
        && n.len() <= 64
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    if ok {
        Ok(n)
    } else {
        Err(format!(
            "package={n} is not a package name (letters, digits and _ . -)"
        ))
    }
}

// ---- Paths inside a worktree ---------------------------------------------

/// A path a file tool was given, found inside a branch's worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inside {
    /// The file on disk (the worktree joined with [`Inside::rel`]).
    pub abs: PathBuf,
    /// The path from the worktree, parts joined with `/`.
    pub rel: String,
}

/// `path` with links resolved: the deepest part that exists is
/// canonicalized and the parts that do not exist yet are put back.
fn resolved(path: &Path) -> std::io::Result<PathBuf> {
    let mut missing: Vec<OsString> = Vec::new();
    let mut at = path.to_path_buf();
    loop {
        match std::fs::canonicalize(&at) {
            Ok(mut real) => {
                for part in missing.iter().rev() {
                    real.push(part);
                }
                return Ok(real);
            }
            Err(e) => {
                let (Some(name), Some(parent)) = (at.file_name(), at.parent()) else {
                    return Err(e);
                };
                missing.push(name.to_owned());
                at = parent.to_path_buf();
            }
        }
    }
}

/// Find `given` (from the worktree, or an absolute path inside it; `\` or
/// `/` between parts) inside `worktree`. The path is checked with the
/// backup crate's rule for archive names (`backup::safe_path::check`: no
/// `..` or `.` part, no root, no drive, no device name Windows reserves,
/// no character Windows refuses), git's own `.git` is refused, and then
/// links are resolved on disk: the file must still be inside the worktree.
///
/// # Errors
/// A sentence that names the path and the reason.
pub fn inside(worktree: &Path, given: &str) -> Result<Inside, String> {
    let shown = backup::safe_path::shown(given);
    let refuse = |why: &str| format!("path {shown} is refused: {why}; nothing was done");
    let root = std::fs::canonicalize(worktree).map_err(|e| {
        format!(
            "the branch's folder {} cannot be found ({e}); nothing was done",
            worktree.display()
        )
    })?;
    let t = given.trim();
    let as_path = Path::new(t);
    let rel = if as_path.is_absolute() || t.starts_with('/') || t.starts_with('\\') {
        let real = resolved(as_path).map_err(|e| refuse(&format!("it cannot be found ({e})")))?;
        let tail = real.strip_prefix(&root).map_err(|_| {
            refuse(&format!(
                "it is outside the branch's folder {}",
                worktree.display()
            ))
        })?;
        tail.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    } else {
        t.replace('\\', "/")
    };
    backup::safe_path::check(&rel, &backup::safe_path::Limits::DEFAULT)
        .map_err(|p| refuse(&p.to_string()))?;
    if rel
        .split('/')
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(".git"))
    {
        return Err(refuse(
            "it is git's own record of the branch, which source mode never changes",
        ));
    }
    let abs = worktree.join(&rel);
    let real = resolved(&abs).map_err(|e| refuse(&format!("it cannot be found ({e})")))?;
    if !real.starts_with(&root) {
        return Err(refuse(&format!(
            "a link in it leads outside the branch's folder {}",
            worktree.display()
        )));
    }
    Ok(Inside { abs, rel })
}

// ---- Text ----------------------------------------------------------------

/// `text` with `old` replaced by `new`: `old` must be there exactly once,
/// or `all` replaces every one. A file with Windows line ends is matched
/// when `old` was given with plain ones. Returns the new text and how many
/// places changed.
///
/// # Errors
/// `old` is empty, not there, or there more than once without `all`.
pub fn replace_text(
    text: &str,
    old: &str,
    new: &str,
    all: bool,
) -> Result<(String, usize), String> {
    if old.is_empty() {
        return Err("old= is empty: give the text to replace".to_owned());
    }
    let crlf = |s: &str| s.replace("\r\n", "\n").replace('\n', "\r\n");
    let (old, new) = if !text.contains(old) && text.contains("\r\n") && old.contains('\n') {
        (crlf(old), crlf(new))
    } else {
        (old.to_owned(), new.to_owned())
    };
    let n = text.matches(old.as_str()).count();
    match n {
        0 => Err(
            "old= is not in the file (it must match exactly, spaces and line ends too); nothing \
             was changed"
                .to_owned(),
        ),
        1 => Ok((text.replacen(old.as_str(), &new, 1), 1)),
        _ if all => Ok((text.replace(old.as_str(), &new), n)),
        _ => Err(format!(
            "old= is in the file {n} times: give more of the text around it, or all=true to \
             change every one; nothing was changed"
        )),
    }
}

/// The lines of a change from `old` to `new` for a card: the lines both
/// share at the start and the end are left out, the rest shown with `-` and
/// `+`, at most `cap` lines.
#[must_use]
pub fn change_rows(old: &str, new: &str, cap: usize) -> Vec<String> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let gone = &a[head..a.len() - tail];
    let came = &b[head..b.len() - tail];
    if gone.is_empty() && came.is_empty() {
        return vec!["no change in the file's lines".to_owned()];
    }
    let mut rows = vec![format!("@@ from line {}", head + 1)];
    rows.extend(gone.iter().map(|l| format!("- {l}")));
    rows.extend(came.iter().map(|l| format!("+ {l}")));
    cap_rows(rows, cap)
}

/// At most `cap` rows, the last saying how many were left out.
#[must_use]
pub fn cap_rows(mut rows: Vec<String>, cap: usize) -> Vec<String> {
    if rows.len() > cap {
        let more = rows.len() - cap;
        rows.truncate(cap);
        rows.push(format!("... and {more} more lines"));
    }
    rows
}

/// A file's text for the file tools: not larger than [`MAX_FILE_BYTES`],
/// UTF-8, no NUL.
///
/// # Errors
/// A sentence naming the file.
pub fn read_text(file: &Inside) -> Result<String, String> {
    let meta =
        std::fs::metadata(&file.abs).map_err(|e| format!("{} cannot be read: {e}", file.rel))?;
    if meta.is_dir() {
        return Err(format!("{} is a folder, not a file", file.rel));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{} is {} bytes, more than the {MAX_FILE_BYTES} the file tools read",
            file.rel,
            meta.len()
        ));
    }
    let bytes =
        std::fs::read(&file.abs).map_err(|e| format!("{} cannot be read: {e}", file.rel))?;
    match String::from_utf8(bytes) {
        Ok(t) if !t.contains('\0') => Ok(t),
        _ => Err(format!(
            "{} is not a text file (not UTF-8): the file tools read and change text only",
            file.rel
        )),
    }
}

/// A line range `a-b` (1-based, both included), `a-` or `a`.
///
/// # Errors
/// It is not one.
pub fn parse_lines(text: &str) -> Result<(usize, Option<usize>), String> {
    let bad = || format!("lines={text} is not a range like 10-40");
    let t = text.trim();
    let (a, b) = match t.split_once('-') {
        Some((a, b)) => (a.trim(), Some(b.trim())),
        None => (t, None),
    };
    let first: usize = a.parse().map_err(|_| bad())?;
    if first == 0 {
        return Err(bad());
    }
    let last = match b {
        None => Some(first),
        Some("") => None,
        Some(b) => Some(b.parse::<usize>().map_err(|_| bad())?),
    };
    if last.is_some_and(|l| l < first) {
        return Err(bad());
    }
    Ok((first, last))
}

/// Does `rel` (parts joined with `/`) match `glob`? `*` and `?` stay inside
/// one part, `**` crosses parts; a glob without `/` is matched against the
/// file name alone.
///
/// The match takes time in proportion to the glob's length times the
/// path's (a table, row by row), however many stars the glob holds.
#[must_use]
pub fn glob_match(glob: &str, rel: &str) -> bool {
    /// One part of a glob.
    #[derive(Clone, Copy)]
    enum Tok {
        /// `**` (with the `/` after it): any text, `/` included.
        Any,
        /// `*`: any text inside one part.
        Star,
        /// `?`: one character other than `/`.
        One,
        /// That character.
        Char(char),
    }
    let glob = glob.replace('\\', "/");
    let subject = if glob.contains('/') {
        rel
    } else {
        rel.rsplit('/').next().unwrap_or(rel)
    };
    let mut toks = Vec::new();
    let mut chars = glob.chars().peekable();
    while let Some(c) = chars.next() {
        toks.push(match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    chars.next();
                }
                Tok::Any
            }
            '*' => Tok::Star,
            '?' => Tok::One,
            c => Tok::Char(c),
        });
    }
    let s: Vec<char> = subject.chars().collect();
    // `next[j]`: the glob from the token after this one matches `s[j..]`;
    // filled from the last token back to the first.
    let n = s.len();
    let mut next = vec![false; n + 1];
    next[n] = true;
    for tok in toks.iter().rev() {
        let mut row = vec![false; n + 1];
        for j in (0..=n).rev() {
            row[j] = match *tok {
                Tok::Any => next[j] || (j < n && row[j + 1]),
                Tok::Star => next[j] || (j < n && s[j] != '/' && row[j + 1]),
                Tok::One => j < n && s[j] != '/' && next[j + 1],
                Tok::Char(c) => j < n && s[j] == c && next[j + 1],
            };
        }
        next = row;
    }
    next[0]
}

/// Lines of the files under `root` that hold `text` (plain text, case as
/// given), as `path:line: text`; files matching `glob` only when one is
/// given. Folders `.git`, `target` and `dist` and files larger than 1 MB
/// or not UTF-8 are skipped. Returns at most `cap` rows and how many there
/// were in all.
#[must_use]
pub fn search(root: &Path, text: &str, glob: Option<&str>, cap: usize) -> (Vec<String>, usize) {
    let mut rows = Vec::new();
    let mut total = 0usize;
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel_dir)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        // Folders are visited after the files of this one, in name order.
        let mut folders = Vec::new();
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if rel_dir.is_empty() {
                name.clone()
            } else {
                format!("{rel_dir}/{name}")
            };
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if !matches!(name.as_str(), ".git" | "target" | "dist") {
                    folders.push((e.path(), rel));
                }
                continue;
            }
            if !kind.is_file() || glob.is_some_and(|g| !glob_match(g, &rel)) {
                continue;
            }
            match e.metadata() {
                Ok(m) if m.len() <= MAX_SEARCH_FILE_BYTES => {}
                _ => continue,
            }
            let Ok(body) = std::fs::read_to_string(e.path()) else {
                continue;
            };
            for (n, line) in body.lines().enumerate() {
                if line.contains(text) {
                    total += 1;
                    if rows.len() < cap {
                        let shown: String = line.trim().chars().take(200).collect();
                        rows.push(format!("{rel}:{}: {shown}", n + 1));
                    }
                }
            }
        }
        folders.reverse();
        stack.extend(folders);
    }
    (rows, total)
}

// ---- The allow-list ------------------------------------------------------

/// A git command source mode runs (the allow-list): each builds its own
/// argument list. None of them contacts another computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitCmd {
    /// `--version`: is git there.
    Version,
    /// `rev-parse --show-toplevel`.
    TopLevel,
    /// `rev-parse --verify --quiet <rev>^{commit}`: the commit of a name.
    Resolve {
        /// The name.
        rev: String,
    },
    /// `symbolic-ref --quiet --short HEAD`: the branch checked out.
    CurrentBranch,
    /// `rev-parse --verify --quiet MERGE_HEAD`: a merge in progress.
    MergeHead,
    /// `status --porcelain=v1 -z --untracked-files=all` (without optional
    /// locks; each new file listed, not its folder).
    Status,
    /// `add -A`: every change, new files included, staged.
    AddAll,
    /// `diff --cached <base>` (`--stat`, or `--binary` for the hash).
    Diff {
        /// The commit the branch started from.
        base: String,
        /// Only the list of files and line counts.
        stat: bool,
        /// Binary files whole (the approval hash).
        binary: bool,
    },
    /// `commit -q -m <message>`.
    Commit {
        /// The message.
        message: String,
        /// OpenStation's own identity (the official sources of an install
        /// without git history), not the user's.
        as_openstation: bool,
    },
    /// `worktree add -b <branch> <path> <from>`.
    WorktreeAdd {
        /// The new branch.
        branch: String,
        /// Its folder.
        path: PathBuf,
        /// The commit it starts from.
        from: String,
    },
    /// `worktree remove [--force] <path>`.
    WorktreeRemove {
        /// The folder.
        path: PathBuf,
        /// Also with uncommitted changes.
        force: bool,
    },
    /// `worktree prune`: forget worktrees whose folder is gone.
    WorktreePrune,
    /// `branch -D <branch>`.
    BranchDelete {
        /// The branch.
        branch: String,
    },
    /// `merge --abort`.
    MergeAbort,
    /// `init -q`.
    Init,
    /// `symbolic-ref HEAD refs/heads/<branch>`: the first branch of a new
    /// repository.
    FirstBranch {
        /// The branch.
        branch: String,
    },
    /// `config --get <key>` of `user.email` or `user.name`.
    ConfigGet {
        /// The key.
        key: &'static str,
    },
    /// `log -1 --format=%s`: the subject of the last commit.
    LastSubject,
    /// `rev-parse --git-path index`: where the worktree's index is (copied
    /// for a diff, so reading never stages anything in the real one).
    IndexPath,
    /// `diff --name-only --diff-filter=U -z`: the files git still holds as
    /// unmerged (conflicts of a merge).
    DiffUnmerged,
}

impl GitCmd {
    /// The subcommand in words, for messages and the log (never a value of
    /// the user's).
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::Version => "--version",
            Self::TopLevel | Self::Resolve { .. } | Self::MergeHead | Self::IndexPath => {
                "rev-parse"
            }
            Self::CurrentBranch | Self::FirstBranch { .. } => "symbolic-ref",
            Self::Status => "status",
            Self::AddAll => "add",
            Self::Diff { .. } | Self::DiffUnmerged => "diff",
            Self::Commit { .. } => "commit",
            Self::WorktreeAdd { .. } => "worktree add",
            Self::WorktreeRemove { .. } => "worktree remove",
            Self::WorktreePrune => "worktree prune",
            Self::BranchDelete { .. } => "branch -D",
            Self::MergeAbort => "merge --abort",
            Self::Init => "init",
            Self::ConfigGet { .. } => "config --get",
            Self::LastSubject => "log",
        }
    }

    /// The arguments after `git -C <dir>`.
    #[must_use]
    pub fn args(&self) -> Vec<OsString> {
        let s = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        match self {
            Self::Version => s(&["--version"]),
            Self::TopLevel => s(&["rev-parse", "--show-toplevel"]),
            Self::Resolve { rev } => {
                let mut a = s(&["rev-parse", "--verify", "--quiet"]);
                a.push(OsString::from(format!("{rev}^{{commit}}")));
                a
            }
            Self::CurrentBranch => s(&["symbolic-ref", "--quiet", "--short", "HEAD"]),
            Self::MergeHead => s(&["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]),
            Self::Status => s(&[
                "--no-optional-locks",
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
            ]),
            Self::AddAll => s(&["add", "-A"]),
            Self::Diff { base, stat, binary } => {
                let mut a = s(&[
                    "diff",
                    "--cached",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                ]);
                if *stat {
                    a.push("--stat".into());
                }
                if *binary {
                    a.push("--binary".into());
                }
                a.push(base.into());
                a
            }
            Self::Commit {
                message,
                as_openstation,
            } => {
                let mut a = Vec::new();
                if *as_openstation {
                    let (name, email) = OPENSTATION_IDENTITY;
                    a.extend(s(&["-c"]));
                    a.push(format!("user.name={name}").into());
                    a.extend(s(&["-c"]));
                    a.push(format!("user.email={email}").into());
                }
                a.extend(s(&["commit", "-q", "-m"]));
                a.push(message.into());
                a
            }
            Self::WorktreeAdd { branch, path, from } => {
                let mut a = s(&["worktree", "add", "-b"]);
                a.push(branch.into());
                a.push(path.into());
                a.push(from.into());
                a
            }
            Self::WorktreeRemove { path, force } => {
                let mut a = s(&["worktree", "remove"]);
                if *force {
                    a.push("--force".into());
                }
                a.push(path.into());
                a
            }
            Self::WorktreePrune => s(&["worktree", "prune"]),
            Self::BranchDelete { branch } => {
                let mut a = s(&["branch", "-D"]);
                a.push(branch.into());
                a
            }
            Self::MergeAbort => s(&["merge", "--abort"]),
            Self::Init => s(&["init", "-q"]),
            Self::FirstBranch { branch } => {
                let mut a = s(&["symbolic-ref", "HEAD"]);
                a.push(format!("refs/heads/{branch}").into());
                a
            }
            Self::ConfigGet { key } => s(&["config", "--get", key]),
            Self::LastSubject => s(&["log", "-1", "--format=%s"]),
            Self::IndexPath => s(&["rev-parse", "--git-path", "index"]),
            Self::DiffUnmerged => s(&[
                "diff",
                "--name-only",
                "--diff-filter=U",
                "-z",
                "--no-color",
                "--no-ext-diff",
            ]),
        }
    }
}

/// A launcher command source mode runs in a branch's worktree (the
/// launcher of that worktree, so a branch builds its own sources). Only
/// the argument lists are built here; the runs come with the next part of
/// source mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherCmd {
    /// `build --release`.
    Build,
    /// `test [-p <package>]`.
    Test {
        /// One package only.
        package: Option<String>,
    },
    /// `check` (format check, lints, tests).
    Check,
    /// `lint` (lints only).
    Lint,
    /// `fmt` (format the sources).
    Fmt,
    /// `doctor`.
    Doctor,
}

impl LauncherCmd {
    /// The launcher's words.
    #[must_use]
    pub fn words(&self) -> Vec<String> {
        match self {
            Self::Build => vec!["build".to_owned(), "--release".to_owned()],
            Self::Test { package } => {
                let mut w = vec!["test".to_owned()];
                if let Some(p) = package {
                    w.push("-p".to_owned());
                    w.push(p.clone());
                }
                w
            }
            Self::Check => vec!["check".to_owned()],
            Self::Lint => vec!["lint".to_owned()],
            Self::Fmt => vec!["fmt".to_owned()],
            Self::Doctor => vec!["doctor".to_owned()],
        }
    }
}

/// A program, its arguments one by one, and its working folder: what
/// `std::process::Command` is given (never a shell's command line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Argv {
    /// The program.
    pub program: PathBuf,
    /// Its arguments, each passed as it is.
    pub args: Vec<OsString>,
    /// The working folder.
    pub cwd: PathBuf,
}

/// A run source mode may start without asking for anything else: git, or
/// the worktree's launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Run {
    /// The launcher of a worktree.
    Launcher(LauncherCmd),
    /// git in a folder.
    Git(GitCmd),
}

impl Run {
    /// The program and its arguments, run in `dir` (a worktree, or the
    /// repository): `git -C <dir> ...`; on Windows `powershell.exe -NoLogo
    /// -NoProfile -ExecutionPolicy Bypass -File <dir>/scripts/openstation.ps1
    /// ...` (what `openstation.cmd` starts); elsewhere `sh
    /// <dir>/openstation.sh ...`.
    #[must_use]
    pub fn argv(&self, env: &SourceEnv, dir: &Path) -> Argv {
        match self {
            Self::Git(g) => {
                let mut args: Vec<OsString> = vec![
                    "-C".into(),
                    dir.into(),
                    "-c".into(),
                    "core.quotepath=off".into(),
                ];
                args.extend(g.args());
                Argv {
                    program: env.git.clone(),
                    args,
                    cwd: dir.to_path_buf(),
                }
            }
            Self::Launcher(l) => {
                let words = l.words().into_iter().map(OsString::from);
                match &env.host {
                    Host::Windows { system_root } => {
                        let program = system_root.as_ref().map_or_else(
                            || PathBuf::from("powershell.exe"),
                            |r| {
                                r.join("System32")
                                    .join("WindowsPowerShell")
                                    .join("v1.0")
                                    .join("powershell.exe")
                            },
                        );
                        let mut args: Vec<OsString> = [
                            "-NoLogo",
                            "-NoProfile",
                            "-ExecutionPolicy",
                            "Bypass",
                            "-File",
                        ]
                        .iter()
                        .map(OsString::from)
                        .collect();
                        args.push(dir.join("scripts").join("openstation.ps1").into());
                        args.extend(words);
                        Argv {
                            program,
                            args,
                            cwd: dir.to_path_buf(),
                        }
                    }
                    Host::Unix => {
                        let mut args: Vec<OsString> = vec![dir.join("openstation.sh").into()];
                        args.extend(words);
                        Argv {
                            program: PathBuf::from("sh"),
                            args,
                            cwd: dir.to_path_buf(),
                        }
                    }
                }
            }
        }
    }
}

// ---- Starting programs ---------------------------------------------------

/// What a program left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// Its exit code (`None`: ended by a signal, or by OpenStation after
    /// its time ran out).
    pub code: Option<i32>,
    /// Its output (the first [`MAX_OUTPUT`] bytes).
    pub stdout: Vec<u8>,
    /// Its error output (the first [`MAX_OUTPUT`] bytes).
    pub stderr: Vec<u8>,
    /// It was ended because its time ran out.
    pub timed_out: bool,
    /// Its output streams were still open a moment after it ended: a
    /// program it started holds them and may still be running (what that
    /// program writes later is not kept).
    pub held: bool,
}

impl Ran {
    /// It ended with exit code 0.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// The output as text.
    #[must_use]
    pub fn out(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// The error output as text.
    #[must_use]
    pub fn err(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// Why a program did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// The program is not there (not installed, not on the PATH).
    NotFound,
    /// Anything else, in words.
    Other(String),
}

/// How long, after a program ended (or was ended), its streams are still
/// read: a program it started that holds them open (a background process,
/// a compiler under cargo, a git hook's helper) does not keep the caller
/// waiting past this.
const STREAM_GRACE: Duration = Duration::from_secs(2);

/// What a stream gave so far (the first [`MAX_OUTPUT`] bytes), shared with
/// the thread that reads it.
type Kept = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

/// Read a stream on a thread of its own into a shared buffer, the first
/// [`MAX_OUTPUT`] bytes kept; `done` is dropped when the stream ends.
fn drain(stream: Option<impl Read + Send + 'static>, done: std::sync::mpsc::Sender<()>) -> Kept {
    let kept: Kept = Kept::default();
    let Some(mut s) = stream else {
        return kept;
    };
    let into = std::sync::Arc::clone(&kept);
    std::thread::spawn(move || {
        let _done = done;
        let mut buf = [0u8; 8192];
        while let Ok(n) = s.read(&mut buf) {
            if n == 0 {
                break;
            }
            let mut k = into
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let room = MAX_OUTPUT.saturating_sub(k.len());
            k.extend_from_slice(&buf[..n.min(room)]);
        }
    });
    kept
}

/// What a shared buffer holds now.
fn taken(kept: &Kept) -> Vec<u8> {
    kept.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// No console window for a console program started from the window.
fn no_window(cmd: &mut Command) {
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

/// Start `argv` (asking the network guard first, as a program that opens
/// no connection), stdin empty, its output read on threads of their own,
/// and wait at most `timeout` for it to end.
///
/// # Errors
/// [`StartError`]: refused, not there, or not started.
pub fn run_program(
    argv: &Argv,
    set: &[(String, String)],
    remove: &[&str],
    timeout: Duration,
) -> Result<Ran, StartError> {
    if !argv.cwd.is_dir() {
        return Err(StartError::Other(format!(
            "the folder {} is not there",
            argv.cwd.display()
        )));
    }
    let program = argv
        .program
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    netguard::check(
        Purpose::Spawn,
        Reach::Spawn {
            program: program.clone(),
        },
    )
    .map_err(|d| StartError::Other(d.why.to_owned()))?;
    let mut cmd = Command::new(&argv.program);
    cmd.args(&argv.args)
        .current_dir(&argv.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for k in remove {
        cmd.env_remove(k);
    }
    for (k, v) in set {
        cmd.env(k, v);
    }
    no_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            StartError::NotFound
        } else {
            StartError::Other(format!("{program} could not be started: {e}"))
        }
    })?;
    // Both readers hold a sender; when both streams have ended, the
    // receiver hears that every sender is gone.
    let (done, ended) = std::sync::mpsc::channel::<()>();
    let out = drain(child.stdout.take(), done.clone());
    let err = drain(child.stderr.take(), done);
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                timed_out = true;
                let _ = child.kill();
                break child.wait().ok();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => {
                let _ = child.kill();
                return Err(StartError::Other(format!("{program}: {e}")));
            }
        }
    };
    // The streams end when every program holding them has ended: wait a
    // little for that, never longer, and keep what came.
    // NOTE: only the program itself is ended at its deadline; programs it
    // started keep running (ending a whole process tree needs a job object
    // on Windows and a process group elsewhere: M8-4a2-1's `procjob`, used
    // from M8-6a2 on).
    let grace_end = Instant::now() + STREAM_GRACE;
    let held = loop {
        let left = grace_end.saturating_duration_since(Instant::now());
        match ended.recv_timeout(left) {
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break false,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break true,
            Ok(()) => {}
        }
    };
    Ok(Ran {
        code: if timed_out {
            None
        } else {
            status.and_then(|s| s.code())
        },
        stdout: taken(&out),
        stderr: taken(&err),
        timed_out,
        held,
    })
}

/// Run one git command in `dir` with source mode's environment: no prompt
/// (`GIT_TERMINAL_PROMPT=0`, stdin empty), no variable that points git at
/// another repository, `env`'s own variables added.
///
/// # Errors
/// [`GIT_MISSING`] when git cannot be started, else what went wrong.
pub fn git(env: &SourceEnv, dir: &Path, cmd: &GitCmd) -> Result<Ran, String> {
    git_with(env, dir, cmd, &[])
}

/// [`git`] with more variables of source mode's own (set after the ones
/// that point git elsewhere are removed: a scratch index for a diff).
fn git_with(
    env: &SourceEnv,
    dir: &Path,
    cmd: &GitCmd,
    more: &[(String, String)],
) -> Result<Ran, String> {
    let argv = Run::Git(cmd.clone()).argv(env, dir);
    // ASSUMPTION: `GIT_TERMINAL_PROMPT=0` keeps git from asking on the
    // terminal, and the variables of `GIT_LOCATION_VARS` are the ones that
    // point git at a repository (git(1), section ENVIRONMENT, as known to
    // the author; not re-read for this package: docs/decisions.md, package
    // M8-6a1). No git subcommand on the allow-list contacts another
    // computer, so nothing would prompt for a password; stdin is empty too.
    let mut set = vec![("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned())];
    set.extend(env.git_env.iter().cloned());
    set.extend(more.iter().cloned());
    let ran = run_program(&argv, &set, &GIT_LOCATION_VARS, GIT_TIMEOUT).map_err(|e| match e {
        StartError::NotFound => GIT_MISSING.to_owned(),
        StartError::Other(why) => why,
    })?;
    log::debug!(
        target: "source",
        "git {} ended with {}",
        cmd.word(),
        ran.code.map_or_else(|| "no exit code".to_owned(), |c| c.to_string())
    );
    if ran.timed_out {
        return Err(format!(
            "git {} took longer than {} s and was ended",
            cmd.word(),
            GIT_TIMEOUT.as_secs()
        ));
    }
    Ok(ran)
}

/// [`git`], and an exit code other than 0 is an error that quotes the end
/// of git's own message.
///
/// # Errors
/// As [`git`], or git's failure.
pub fn git_ok(env: &SourceEnv, dir: &Path, cmd: &GitCmd) -> Result<Ran, String> {
    git_ok_with(env, dir, cmd, &[])
}

/// [`git_ok`] with more variables ([`git_with`]).
fn git_ok_with(
    env: &SourceEnv,
    dir: &Path,
    cmd: &GitCmd,
    more: &[(String, String)],
) -> Result<Ran, String> {
    let ran = git_with(env, dir, cmd, more)?;
    if ran.ok() {
        return Ok(ran);
    }
    let said = ran.err();
    let tail: Vec<&str> = said
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let tail = tail[tail.len().saturating_sub(3)..].join(" ");
    Err(if tail.is_empty() {
        format!("git {} failed", cmd.word())
    } else {
        format!("git {} failed: {tail}", cmd.word())
    })
}

/// Git can be started.
///
/// # Errors
/// [`GIT_MISSING`], or why it did not answer.
pub fn require_git(env: &SourceEnv) -> Result<(), String> {
    let dir = std::env::temp_dir();
    git_ok(env, &dir, &GitCmd::Version).map(|_| ())
}

/// The commit `rev` names in `repo`.
///
/// # Errors
/// It names none.
pub fn commit_of(env: &SourceEnv, repo: &Path, rev: &str) -> Result<String, String> {
    let ran = git(
        env,
        repo,
        &GitCmd::Resolve {
            rev: rev.to_owned(),
        },
    )?;
    let sha = ran.out().trim().to_owned();
    if ran.ok() && !sha.is_empty() {
        Ok(sha)
    } else {
        Err(format!("{rev} names no commit in {}", repo.display()))
    }
}

/// The first 7 characters of a commit.
#[must_use]
pub fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// One entry of `git status --porcelain=v1 -z`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    /// The two status letters (`XY`).
    pub status: String,
    /// The path from the worktree.
    pub path: String,
}

impl Changed {
    /// An unmerged file (a conflict to resolve).
    #[must_use]
    pub fn conflicted(&self) -> bool {
        self.status.contains('U') || self.status == "AA" || self.status == "DD"
    }
}

/// Read `git status --porcelain=v1 -z`: entries `XY path`, a rename or
/// copy followed by its old path.
#[must_use]
pub fn parse_status(out: &[u8]) -> Vec<Changed> {
    let text = String::from_utf8_lossy(out);
    let mut parts = text.split('\0');
    let mut found = Vec::new();
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue;
        }
        let status = entry.get(..2).unwrap_or_default().to_owned();
        let path = entry.get(3..).unwrap_or_default().to_owned();
        if status.starts_with('R') || status.starts_with('C') {
            let _ = parts.next();
        }
        found.push(Changed { status, path });
    }
    found
}

/// The changes in a worktree that are not committed.
///
/// # Errors
/// git could not tell.
pub fn changes(env: &SourceEnv, wt: &Path) -> Result<Vec<Changed>, String> {
    git_ok(env, wt, &GitCmd::Status).map(|r| parse_status(&r.stdout))
}

/// A merge is in progress in the worktree.
///
/// # Errors
/// git could not tell.
pub fn merging(env: &SourceEnv, wt: &Path) -> Result<bool, String> {
    Ok(git(env, wt, &GitCmd::MergeHead)?.ok())
}

/// The files git still holds as unmerged in a worktree (the conflicts of a
/// merge), whatever `git status` makes of them.
///
/// # Errors
/// git could not tell.
pub fn unmerged(env: &SourceEnv, wt: &Path) -> Result<Vec<String>, String> {
    let ran = git_ok(env, wt, &GitCmd::DiffUnmerged)?;
    let mut paths: Vec<String> = String::from_utf8_lossy(&ran.stdout)
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    paths.dedup();
    Ok(paths)
}

/// A copy of a worktree's index in the temporary folder, removed when it
/// is dropped: what reading commands stage into, so the real index (the
/// conflicts of a merge, what the user staged) is never changed by them.
struct ScratchIndex(PathBuf);

impl ScratchIndex {
    /// Copy `wt`'s index (a missing one starts empty).
    fn of(env: &SourceEnv, wt: &Path) -> Result<Self, String> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let said = git_ok(env, wt, &GitCmd::IndexPath)?.out();
        let real = PathBuf::from(said.trim());
        let real = if real.is_absolute() {
            real
        } else {
            wt.join(real)
        };
        let copy = std::env::temp_dir().join(format!(
            "openstation-source-index-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        if real.is_file() {
            std::fs::copy(&real, &copy).map_err(|e| {
                format!(
                    "the index of {} cannot be copied to {}: {e}",
                    wt.display(),
                    copy.display()
                )
            })?;
        }
        Ok(Self(copy))
    }

    /// The variable that points git at the copy.
    fn var(&self) -> [(String, String); 1] {
        [(
            "GIT_INDEX_FILE".to_owned(),
            self.0.to_string_lossy().into_owned(),
        )]
    }
}

impl Drop for ScratchIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock));
    }
}

/// The diffs against `base` of every change in a worktree, new files
/// included: everything staged into a copy of its index (never into the
/// real one), then `git diff --cached <base>` once per `(stat, binary)`
/// asked for. The bytes of each, in order.
///
/// # Errors
/// git failed, or the index cannot be copied.
pub fn change_diffs(
    env: &SourceEnv,
    wt: &Path,
    base: &str,
    kinds: &[(bool, bool)],
) -> Result<Vec<Vec<u8>>, String> {
    let index = ScratchIndex::of(env, wt)?;
    let var = index.var();
    git_ok_with(env, wt, &GitCmd::AddAll, &var)?;
    kinds
        .iter()
        .map(|&(stat, binary)| {
            git_ok_with(
                env,
                wt,
                &GitCmd::Diff {
                    base: base.to_owned(),
                    stat,
                    binary,
                },
                &var,
            )
            .map(|r| r.stdout)
        })
        .collect()
}

/// The SHA-256 (hex) of the branch's whole change against `base`: the
/// bytes of `git diff --cached --binary <base>` over a copy of the index
/// with every change staged ([`change_diffs`]: new files count, the real
/// index is untouched), hashed with the backup crate's SHA-256. Any edit
/// gives another hash.
///
/// # Errors
/// git failed.
pub fn change_hash(env: &SourceEnv, wt: &Path, base: &str) -> Result<String, String> {
    let diff = change_diffs(env, wt, base, &[(false, true)])?;
    Ok(backup::sha256::hex_digest(
        diff.first().map(Vec::as_slice).unwrap_or_default(),
    ))
}

/// Git knows an e-mail address for the user's commits: `user.email` in
/// git's settings, or both commit e-mail variables in the environment git
/// gets. Source mode never makes one up.
///
/// # Errors
/// git could not be asked.
pub fn has_identity(env: &SourceEnv, wt: &Path) -> Result<bool, String> {
    let ran = git(env, wt, &GitCmd::ConfigGet { key: "user.email" })?;
    if ran.ok() && !ran.out().trim().is_empty() {
        return Ok(true);
    }
    let var = |name: &str| {
        env.git_env
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var(name).ok())
            .is_some_and(|v| !v.trim().is_empty())
    };
    Ok(var("GIT_AUTHOR_EMAIL") && var("GIT_COMMITTER_EMAIL"))
}

// ---- Setting up ----------------------------------------------------------

/// The guess of where the sources are: up from the official program, the
/// first folder with a `Cargo.toml` beside `crates/openstation-app` (a
/// checkout's `target/...` folder, or the transfer archive's
/// `OpenStation/bin/<system>/`).
#[must_use]
pub fn guess_root(exe: Option<&Path>) -> Option<PathBuf> {
    let mut at = exe?.parent();
    while let Some(dir) = at {
        if is_source_root(dir) {
            return Some(dir.to_path_buf());
        }
        at = dir.parent();
    }
    None
}

/// `dir` holds OpenStation's sources: a `Cargo.toml` beside
/// `crates/openstation-app`.
#[must_use]
pub fn is_source_root(dir: &Path) -> bool {
    dir.join("Cargo.toml").is_file() && dir.join("crates").join("openstation-app").is_dir()
}

/// The version the sources say (`version = "..."` in the root
/// `Cargo.toml`), else `unknown version`.
fn version_of(root: &Path) -> String {
    std::fs::read_to_string(root.join("Cargo.toml"))
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let rest = l.trim().strip_prefix("version")?.trim_start();
                let rest = rest.strip_prefix('=')?.trim();
                rest.strip_prefix('"')?.split('"').next().map(str::to_owned)
            })
        })
        .unwrap_or_else(|| "unknown version".to_owned())
}

/// What a transfer archive's `TRANSFER.md` says it was made from (its
/// line `Made <when> from <what>.`).
fn made_from(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("TRANSFER.md")).ok()?;
    text.lines().find_map(|l| {
        let l = l.trim();
        if !l.starts_with("Made ") {
            return None;
        }
        let (_, from) = l.rsplit_once(" from ")?;
        Some(from.trim_end_matches('.').trim().to_owned())
    })
}

/// Copy the files of `src` into `dst`, without the folders a build or an
/// install adds at the top (`target`, `dist`, `bin`) and without git's
/// folder anywhere; links are not followed.
fn copy_tree(src: &Path, dst: &Path, top: bool) -> std::io::Result<usize> {
    std::fs::create_dir_all(dst)?;
    let mut n = 0;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let name = e.file_name();
        let word = name.to_string_lossy();
        let kind = e.file_type()?;
        if word == ".git" || (top && matches!(word.as_ref(), "target" | "dist" | "bin")) {
            continue;
        }
        if kind.is_dir() {
            n += copy_tree(&e.path(), &dst.join(&name), false)?;
        } else if kind.is_file() {
            std::fs::copy(e.path(), dst.join(&name))?;
            n += 1;
        }
    }
    Ok(n)
}

/// What setting up found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetUp {
    /// The state written.
    pub state: State,
    /// It was set up before (for this folder): nothing new was made.
    pub again: bool,
    /// Files copied into the private repository.
    pub copied: usize,
    /// Where a state file that could not be read was moved aside to.
    pub damaged: Option<PathBuf>,
}

/// Set source mode up for the sources in `root`: a git checkout is used as
/// it is; a folder without git history is copied into a private repository
/// and committed on the branch `official`.
///
/// # Errors
/// A sentence: not OpenStation's sources, git failed, the state cannot be
/// written, or source mode is set up for another folder with branches.
pub fn init(env: &SourceEnv, root: &Path) -> Result<SetUp, String> {
    let root = std::fs::canonicalize(root)
        .map_err(|e| format!("root={} cannot be found ({e})", root.display()))?;
    if !is_source_root(&root) {
        return Err(format!(
            "root={} is not a folder of OpenStation's sources (no Cargo.toml beside \
             crates/openstation-app)",
            root.display()
        ));
    }
    let (before, damaged) = State::load_for_init(env)?;
    if let Some(s) = &before {
        if s.root == root {
            let mut s = s.clone();
            if let Some(exe) = official_exe(env) {
                s.official.exe = Some(exe);
            }
            s.save(env)?;
            return Ok(SetUp {
                state: s,
                again: true,
                copied: 0,
                damaged: None,
            });
        }
        if !s.branches.is_empty() {
            return Err(format!(
                "source mode is set up for {} with {} branch(es): delete them first \
                 (dev.source.delete), then set it up for another folder",
                s.root.display(),
                s.branches.len()
            ));
        }
    }
    let top = git(env, &root, &GitCmd::TopLevel)?;
    let is_checkout = top.ok() && std::fs::canonicalize(top.out().trim()).is_ok_and(|t| t == root);
    let (kind, reference, commit, copied) = if is_checkout {
        let commit = commit_of(env, &root, "HEAD").map_err(|_| {
            format!(
                "{} is a git checkout without a commit yet: commit the sources first",
                root.display()
            )
        })?;
        let branch = git(env, &root, &GitCmd::CurrentBranch)?;
        let reference = if branch.ok() && !branch.out().trim().is_empty() {
            branch.out().trim().to_owned()
        } else {
            commit.clone()
        };
        (TreeKind::Git, reference, commit, 0)
    } else {
        let repo = env.private_repo();
        if resolved(&repo)
            .unwrap_or_else(|_| repo.clone())
            .starts_with(&root)
        {
            return Err(format!(
                "source mode's folder {} is inside the sources {}: it cannot copy them into \
                 itself",
                env.local.display(),
                root.display()
            ));
        }
        // A private copy made for another folder earlier holds no branch
        // of the user's any more (refused above): it is made again.
        if repo.exists() {
            std::fs::remove_dir_all(&repo).map_err(|e| {
                format!(
                    "the earlier private copy {} cannot be removed: {e}",
                    repo.display()
                )
            })?;
        }
        let copied = copy_tree(&root, &repo, true)
            .map_err(|e| format!("the sources cannot be copied into {}: {e}", repo.display()))?;
        git_ok(env, &repo, &GitCmd::Init)?;
        git_ok(
            env,
            &repo,
            &GitCmd::FirstBranch {
                branch: OFFICIAL_BRANCH.to_owned(),
            },
        )?;
        git_ok(env, &repo, &GitCmd::AddAll)?;
        let message = match made_from(&root) {
            Some(from) => format!("{OFFICIAL_BRANCH} {} ({from})", version_of(&root)),
            None => format!("{OFFICIAL_BRANCH} {}", version_of(&root)),
        };
        git_ok(
            env,
            &repo,
            &GitCmd::Commit {
                message,
                as_openstation: true,
            },
        )?;
        let commit = commit_of(env, &repo, "HEAD")?;
        (
            TreeKind::Imported,
            OFFICIAL_BRANCH.to_owned(),
            commit,
            copied,
        )
    };
    let state = State {
        root,
        kind,
        official: Official {
            reference,
            commit,
            exe: official_exe(env),
        },
        branches: Vec::new(),
        current: OFFICIAL_BRANCH.to_owned(),
        approved: Vec::new(),
        failed_starts: BTreeMap::new(),
    };
    state.save(env)?;
    Ok(SetUp {
        state,
        again: false,
        copied,
        damaged,
    })
}

/// The official program: the one `env` names, unless it is one of source
/// mode's own builds.
fn official_exe(env: &SourceEnv) -> Option<PathBuf> {
    let exe = env.official_exe.clone()?;
    let builds = env.builds_dir();
    if exe.starts_with(&builds) {
        None
    } else {
        Some(exe)
    }
}

/// Split `dev.source.exec`'s `args=` into arguments: spaces separate,
/// double quotes keep spaces, `""` inside quotes is a quote. Nothing else
/// is special: no variables, no wildcards, no pipes (no shell reads it).
///
/// # Errors
/// A quote is not closed.
pub fn split_args(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            in_word = true;
            loop {
                match chars.next() {
                    Some('"') if chars.peek() == Some(&'"') => {
                        chars.next();
                        word.push('"');
                    }
                    Some('"') => break,
                    Some(ch) => word.push(ch),
                    None => return Err("args=: a quote is not closed".to_owned()),
                }
            }
        } else if c.is_whitespace() {
            if in_word {
                out.push(std::mem::take(&mut word));
                in_word = false;
            }
        } else {
            in_word = true;
            word.push(c);
        }
    }
    if in_word {
        out.push(word);
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A fresh folder of this test's own.
    fn scratch(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "openstation-source-unit-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Git kept away from the user's settings: no system file, an empty
    /// global file, no prompt, a fixed author.
    fn isolated(dir: &Path) -> SourceEnv {
        let cfg = dir.join("gitconfig");
        std::fs::write(&cfg, "").unwrap();
        let mut env = SourceEnv::sandbox(dir.join("local"));
        env.git_env = vec![
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            (
                "GIT_CONFIG_GLOBAL".into(),
                cfg.to_string_lossy().into_owned(),
            ),
            (
                "GIT_CEILING_DIRECTORIES".into(),
                dir.to_string_lossy().into_owned(),
            ),
            ("GIT_AUTHOR_NAME".into(), "OpenStation Test".into()),
            ("GIT_AUTHOR_EMAIL".into(), "test@openstation.invalid".into()),
            ("GIT_COMMITTER_NAME".into(), "OpenStation Test".into()),
            (
                "GIT_COMMITTER_EMAIL".into(),
                "test@openstation.invalid".into(),
            ),
        ];
        env
    }

    #[test]
    fn branch_names_are_validated() {
        assert_eq!(
            check_branch_name("plate-labels").unwrap(),
            "my/plate-labels"
        );
        assert_eq!(check_branch_name("my/hello2").unwrap(), "my/hello2");
        for bad in [
            "",
            "my/",
            "Plate",
            "plate labels",
            "plate_labels",
            "-x",
            "x-",
            "a/b",
            "../x",
            "x;rm",
            "\u{e9}t\u{e9}",
        ] {
            let e = check_branch_name(bad).unwrap_err();
            assert!(!e.is_empty(), "{bad:?}");
        }
        assert!(check_branch_name(&"a".repeat(49)).is_err());
        assert!(check_branch_name(&"a".repeat(48)).is_ok());
        assert_eq!(full_branch_name("x"), "my/x");
        assert_eq!(full_branch_name("my/x"), "my/x");
        assert_eq!(branch_short_name("my/x"), Some("x"));
        assert_eq!(branch_short_name("main"), None);
        assert_eq!(slug("my/plate-labels"), "my-plate-labels");
        // Revisions and packages: never an option, never `..`.
        assert_eq!(check_revision("main").unwrap(), "main");
        assert_eq!(check_revision("my/x").unwrap(), "my/x");
        assert_eq!(check_revision("a1b2c3d").unwrap(), "a1b2c3d");
        for bad in ["-x", "--upload-pack=x", "a..b", "a b", "x;y", ""] {
            assert!(check_revision(bad).is_err(), "{bad:?}");
        }
        assert_eq!(check_package("openstation-app").unwrap(), "openstation-app");
        for bad in ["", "-p", "a b", "a/b", "x;y"] {
            assert!(check_package(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn paths_stay_inside_the_worktree() {
        let dir = scratch("inside");
        let wt = dir.join("wt");
        std::fs::create_dir_all(wt.join("crates").join("a")).unwrap();
        std::fs::write(wt.join("crates").join("a").join("lib.rs"), "x").unwrap();
        // Inside: as given, with either separator, a new file, an absolute
        // path inside.
        let i = inside(&wt, "crates/a/lib.rs").unwrap();
        assert_eq!(i.rel, "crates/a/lib.rs");
        assert_eq!(i.abs, wt.join("crates/a/lib.rs"));
        assert_eq!(
            inside(&wt, "crates\\a\\lib.rs").unwrap().rel,
            "crates/a/lib.rs"
        );
        assert_eq!(
            inside(&wt, "crates/new/x.rs").unwrap().rel,
            "crates/new/x.rs"
        );
        let abs = wt.join("crates").join("a").join("lib.rs");
        assert_eq!(
            inside(&wt, &abs.to_string_lossy()).unwrap().rel,
            "crates/a/lib.rs"
        );
        // Outside: each refusal names the path and the reason.
        for (bad, why) in [
            ("../x.rs", "'..'"),
            ("crates/../../x.rs", "'..'"),
            ("./x", "'..'"),
            (".git/config", "git's own record"),
            (".GIT/hooks/pre-commit", "git's own record"),
            ("", "empty part"),
            ("a//b", "empty part"),
            ("CON", "device name"),
            ("x.rs:stream", "hidden stream"),
        ] {
            let e = inside(&wt, bad).unwrap_err();
            assert!(e.contains(why), "{bad:?}: {e}");
            assert!(e.contains(&backup::safe_path::shown(bad)), "{bad:?}: {e}");
        }
        // A drive: an absolute path on Windows (outside), a drive name
        // elsewhere; refused either way.
        let e = inside(&wt, "C:/Windows/x").unwrap_err();
        assert!(e.contains("drive") || e.contains("outside"), "{e}");
        let elsewhere = dir.join("elsewhere.rs");
        std::fs::write(&elsewhere, "x").unwrap();
        let e = inside(&wt, &elsewhere.to_string_lossy()).unwrap_err();
        assert!(e.contains("outside the branch's folder"), "{e}");
        // A link inside the worktree that leads out: refused once resolved.
        // (Making a link needs a right Windows gives only to some accounts:
        // where it cannot be made, this part is left to the CI runners of
        // Linux and macOS, which always can.)
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, wt.join("out")).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&outside, wt.join("out")).is_ok();
        if linked {
            let e = inside(&wt, "out/x.rs").unwrap_err();
            assert!(e.contains("a link in it leads outside"), "{e}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edit_requires_one_match() {
        let text = "fn a() {}\nfn b() {}\nfn a() {}\n";
        let e = replace_text(text, "fn a() {}", "fn c() {}", false).unwrap_err();
        assert!(e.contains("2 times"), "{e}");
        let (all, n) = replace_text(text, "fn a() {}", "fn c() {}", true).unwrap();
        assert_eq!((all.as_str(), n), ("fn c() {}\nfn b() {}\nfn c() {}\n", 2));
        let (one, n) = replace_text(text, "fn b() {}", "fn d() {}", false).unwrap();
        assert_eq!((one.as_str(), n), ("fn a() {}\nfn d() {}\nfn a() {}\n", 1));
        assert!(
            replace_text(text, "fn z", "x", false)
                .unwrap_err()
                .contains("not in the file")
        );
        assert!(
            replace_text(text, "", "x", true)
                .unwrap_err()
                .contains("empty")
        );
        // A file with Windows line ends, old text with plain ones.
        let crlf = "a\r\nb\r\nc\r\n";
        let (t, _) = replace_text(crlf, "a\nb", "x\ny", false).unwrap();
        assert_eq!(t, "x\r\ny\r\nc\r\n");
        // The card of a change.
        let rows = change_rows("a\nb\nc\n", "a\nB\nc\n", 10);
        assert_eq!(rows, ["@@ from line 2", "- b", "+ B"]);
        let rows = change_rows("", &"x\n".repeat(30), 5);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[5], "... and 26 more lines");
    }

    #[test]
    fn argv_never_goes_through_a_shell() {
        let wt = PathBuf::from("work").join("my-x");
        let mut env = SourceEnv::sandbox(PathBuf::from("local"));
        // Windows: the launcher's script through powershell.exe from the
        // system folder, as openstation.cmd starts it.
        env.host = Host::Windows {
            system_root: Some(PathBuf::from("W")),
        };
        let a = Run::Launcher(LauncherCmd::Build).argv(&env, &wt);
        assert_eq!(
            a.program,
            PathBuf::from("W")
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        );
        let want: Vec<OsString> = [
            OsString::from("-NoLogo"),
            "-NoProfile".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            wt.join("scripts").join("openstation.ps1").into(),
            "build".into(),
            "--release".into(),
        ]
        .into();
        assert_eq!(a.args, want);
        assert_eq!(a.cwd, wt);
        let t = Run::Launcher(LauncherCmd::Test {
            package: Some("openstation-app".into()),
        })
        .argv(&env, &wt);
        assert_eq!(
            t.args[6..],
            [
                OsString::from("test"),
                "-p".into(),
                "openstation-app".into()
            ]
        );
        // Elsewhere: sh with the worktree's openstation.sh.
        env.host = Host::Unix;
        let a = Run::Launcher(LauncherCmd::Lint).argv(&env, &wt);
        assert_eq!(a.program, PathBuf::from("sh"));
        assert_eq!(
            a.args,
            [OsString::from(wt.join("openstation.sh")), "lint".into()]
        );
        // git: the program itself, `-C <dir>` first; a message with what a
        // shell would read stays one argument, as it is.
        let tricky = "fix \"labels\" && del /q * ; $(rm -rf ~) | x";
        let g = Run::Git(GitCmd::Commit {
            message: tricky.to_owned(),
            as_openstation: false,
        })
        .argv(&env, &wt);
        assert_eq!(g.program, PathBuf::from("git"));
        assert_eq!(g.args[..2], [OsString::from("-C"), wt.clone().into()]);
        assert_eq!(g.args.last(), Some(&OsString::from(tricky)));
        assert_eq!(
            g.args
                .iter()
                .filter(|a| a.to_string_lossy().contains("&&"))
                .count(),
            1
        );
        // No run starts a shell or hands it a command line.
        let every_git = [
            GitCmd::Version,
            GitCmd::TopLevel,
            GitCmd::Status,
            GitCmd::AddAll,
            GitCmd::MergeAbort,
            GitCmd::Init,
            GitCmd::LastSubject,
            GitCmd::IndexPath,
            GitCmd::DiffUnmerged,
            GitCmd::Diff {
                base: "abc".into(),
                stat: true,
                binary: false,
            },
            GitCmd::WorktreeAdd {
                branch: "my/x".into(),
                path: wt.clone(),
                from: "abc".into(),
            },
        ];
        let every_launcher = [
            LauncherCmd::Build,
            LauncherCmd::Check,
            LauncherCmd::Lint,
            LauncherCmd::Fmt,
            LauncherCmd::Doctor,
            LauncherCmd::Test { package: None },
        ];
        for host in [Host::Unix, Host::Windows { system_root: None }] {
            env.host = host;
            let runs = every_git
                .iter()
                .cloned()
                .map(Run::Git)
                .chain(every_launcher.iter().cloned().map(Run::Launcher));
            for r in runs {
                let a = r.argv(&env, &wt);
                let program = a
                    .program
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_lowercase();
                assert!(
                    !matches!(
                        program.as_str(),
                        "cmd" | "cmd.exe" | "bash" | "zsh" | "pwsh"
                    ),
                    "{r:?} starts {program}"
                );
                let words: Vec<String> = a
                    .args
                    .iter()
                    .map(|w| w.to_string_lossy().into_owned())
                    .collect();
                assert!(
                    !words
                        .iter()
                        .any(|w| w == "/C" || w == "/c" || w == "-Command"),
                    "{r:?}: {words:?}"
                );
                if program == "sh" {
                    // sh runs the script file, never `-c <text>`.
                    assert!(words[0].ends_with("openstation.sh"), "{words:?}");
                }
            }
        }
        // The arguments of `dev.source.exec`, split without a shell.
        assert_eq!(
            split_args("test -p \"open station\" a\"\"b $HOME *").unwrap(),
            ["test", "-p", "open station", "ab", "$HOME", "*"]
        );
        assert_eq!(
            split_args("say \"a \"\"q\"\"\"").unwrap(),
            ["say", "a \"q\""]
        );
        assert!(split_args("\"open").is_err());
    }

    #[test]
    fn state_file_round_trips() {
        let dir = scratch("state");
        let env = SourceEnv::sandbox(dir.join("local"));
        assert_eq!(State::load(&env).unwrap(), None);
        let mut failed = BTreeMap::new();
        failed.insert("my/plate-labels".to_owned(), 1);
        let s = State {
            root: dir.join("src tree"),
            kind: TreeKind::Imported,
            official: Official {
                reference: "official".into(),
                commit: "0123456789abcdef0123456789abcdef01234567".into(),
                exe: Some(dir.join("bin").join("openstation-app.exe")),
            },
            branches: vec![Branch {
                name: "my/plate-labels".into(),
                worktree: env.work_dir("my/plate-labels"),
                base: "0123456789abcdef0123456789abcdef01234567".into(),
            }],
            current: "my/plate-labels".into(),
            approved: vec!["ab".repeat(32)],
            failed_starts: failed,
        };
        s.save(&env).unwrap();
        assert_eq!(State::load(&env).unwrap(), Some(s.clone()));
        let text = std::fs::read_to_string(env.state_path()).unwrap();
        assert!(text.contains("\"kind\": \"imported\""), "{text}");
        assert!(text.contains("\"ref\": \"official\""), "{text}");
        assert_eq!(State::from_json(&s.to_json()).unwrap(), s);
        // A damaged file is refused with a sentence, never a panic.
        std::fs::write(env.state_path(), "{ not json").unwrap();
        let e = State::load(&env).unwrap_err();
        assert!(e.contains("dev.source.init"), "{e}");
        assert!(e.contains("source.json.damaged"), "{e}");
        // Setting up takes it as not set up and keeps it aside.
        let (s, aside) = State::load_for_init(&env).unwrap();
        assert_eq!(s, None);
        let aside = aside.unwrap();
        assert_eq!(aside, env.local.join("source.json.damaged"));
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{ not json");
        assert_eq!(State::load(&env).unwrap(), None);
        let e = State::from_json(r#"{"root":"x","kind":"svn","official":{},"branches":[]}"#)
            .unwrap_err();
        assert!(e.contains("svn"), "{e}");
        let e = State::from_json(
            r#"{"root":"x","kind":"git","official":{"ref":"main","commit":"c"},
                "branches":[{"name":"main","worktree":"w","base":"c"}]}"#,
        )
        .unwrap_err();
        assert!(e.contains("not a branch name"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn diff_hash_changes_with_any_edit() {
        let dir = scratch("hash");
        let env = isolated(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git_ok(&env, &repo, &GitCmd::Init).unwrap();
        git_ok(&env, &repo, &GitCmd::AddAll).unwrap();
        git_ok(
            &env,
            &repo,
            &GitCmd::Commit {
                message: "base".into(),
                as_openstation: false,
            },
        )
        .unwrap();
        let base = commit_of(&env, &repo, "HEAD").unwrap();
        let empty = change_hash(&env, &repo, &base).unwrap();
        assert_eq!(empty.len(), 64);
        // Nothing changed: the same hash again.
        assert_eq!(change_hash(&env, &repo, &base).unwrap(), empty);
        // A tracked file changed.
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        let edited = change_hash(&env, &repo, &base).unwrap();
        assert_ne!(edited, empty);
        // A new file nobody told git about (a build script would run).
        std::fs::create_dir_all(repo.join("crates").join("x")).unwrap();
        std::fs::write(
            repo.join("crates").join("x").join("build.rs"),
            "fn main(){}\n",
        )
        .unwrap();
        let added = change_hash(&env, &repo, &base).unwrap();
        assert_ne!(added, edited);
        // A binary file's bytes count too.
        std::fs::write(repo.join("blob.bin"), [0u8, 1, 2, 255]).unwrap();
        let binary = change_hash(&env, &repo, &base).unwrap();
        assert_ne!(binary, added);
        std::fs::write(repo.join("blob.bin"), [0u8, 1, 3, 255]).unwrap();
        assert_ne!(change_hash(&env, &repo, &base).unwrap(), binary);
        // Back as it was: the hash of no change again.
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        std::fs::remove_dir_all(repo.join("crates")).unwrap();
        std::fs::remove_file(repo.join("blob.bin")).unwrap();
        assert_eq!(change_hash(&env, &repo, &base).unwrap(), empty);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A program that leaves another one running with its output open
    /// does not keep the caller waiting past a short grace, and one that
    /// outlives its time is ended at it.
    #[test]
    fn a_program_left_running_by_the_one_started_does_not_hold_the_caller() {
        let dir = scratch("held");
        let argv = |program: &str, args: &[&str]| Argv {
            program: PathBuf::from(program),
            args: args.iter().map(OsString::from).collect(),
            cwd: dir.clone(),
        };
        // It starts a program in the background that holds its output for
        // 20 s, and ends at once.
        #[cfg(windows)]
        let left_behind = argv(
            "cmd.exe",
            &[
                "/d",
                "/c",
                "start",
                "/b",
                "powershell",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep",
                "20",
            ],
        );
        #[cfg(not(windows))]
        let left_behind = argv("sh", &["-c", "sleep 20 &"]);
        let t = Instant::now();
        let ran = run_program(&left_behind, &[], &[], Duration::from_secs(60)).unwrap();
        let took = t.elapsed();
        assert!(took < Duration::from_secs(12), "waited {took:?}");
        assert_eq!(ran.code, Some(0), "{ran:?}");
        assert!(!ran.timed_out && ran.held, "{ran:?}");
        // A program that takes longer than its time: ended at it.
        #[cfg(windows)]
        let slow = argv(
            "powershell",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep",
                "20",
            ],
        );
        #[cfg(not(windows))]
        let slow = argv("sleep", &["20"]);
        let t = Instant::now();
        let ran = run_program(&slow, &[], &[], Duration::from_secs(1)).unwrap();
        let took = t.elapsed();
        assert!(took < Duration::from_secs(12), "waited {took:?}");
        assert!(ran.timed_out && ran.code.is_none(), "{ran:?}");
        // A program that ends with its output: all of it, nothing held.
        let env = isolated(&dir);
        let ran = git(&env, &dir, &GitCmd::Version).unwrap();
        assert!(ran.ok() && !ran.held, "{ran:?}");
        assert!(ran.out().starts_with("git version"), "{ran:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Reading a change never stages anything: the real index keeps a
    /// merge's conflicts (and what the user staged).
    #[test]
    fn reading_the_change_leaves_the_index_alone() {
        let dir = scratch("index");
        let env = isolated(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git_ok(&env, &repo, &GitCmd::Init).unwrap();
        git_ok(&env, &repo, &GitCmd::AddAll).unwrap();
        git_ok(
            &env,
            &repo,
            &GitCmd::Commit {
                message: "base".into(),
                as_openstation: false,
            },
        )
        .unwrap();
        let base = commit_of(&env, &repo, "HEAD").unwrap();
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        std::fs::write(repo.join("new.txt"), "new\n").unwrap();
        let before = changes(&env, &repo).unwrap();
        let d = change_diffs(&env, &repo, &base, &[(true, false), (false, false)]).unwrap();
        let full = String::from_utf8_lossy(&d[1]).into_owned();
        assert!(full.contains("+two") && full.contains("+new"), "{full}");
        assert!(String::from_utf8_lossy(&d[0]).contains("new.txt"));
        let _ = change_hash(&env, &repo, &base).unwrap();
        // The same status as before: nothing staged, the new file still
        // untracked.
        assert_eq!(changes(&env, &repo).unwrap(), before);
        assert!(
            before
                .iter()
                .any(|c| c.status == "??" && c.path == "new.txt"),
            "{before:?}"
        );
        assert!(unmerged(&env, &repo).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_and_globs_read_as_git_and_people_write_them() {
        let out = b" M crates/a.rs\0?? new file.rs\0R  b.rs\0old b.rs\0UU c.rs\0";
        let c = parse_status(out);
        let paths: Vec<&str> = c.iter().map(|x| x.path.as_str()).collect();
        assert_eq!(paths, ["crates/a.rs", "new file.rs", "b.rs", "c.rs"]);
        assert!(c[3].conflicted() && !c[0].conflicted());
        assert!(glob_match("*.rs", "crates/a/lib.rs"));
        assert!(!glob_match("*.rs", "crates/a/lib.toml"));
        assert!(glob_match(
            "crates/**/i18n.rs",
            "crates/openstation-app/src/i18n.rs"
        ));
        assert!(!glob_match(
            "crates/*/i18n.rs",
            "crates/openstation-app/src/i18n.rs"
        ));
        assert!(glob_match(
            "crates/*/src/i18n.rs",
            "crates/openstation-app/src/i18n.rs"
        ));
        assert!(glob_match("lib.r?", "a/lib.rs"));
        assert!(glob_match("**/lib.rs", "lib.rs"));
        assert!(glob_match("crates/**", "crates/a/b/c.rs"));
        assert!(!glob_match("crates/?", "crates/ab"));
        assert!(!glob_match("crates/*", "crates/a/b.rs"));
        // Many stars: a table, not a search of every split (that took
        // longer than any test may wait).
        let stars = format!("{}**b", "**a".repeat(10));
        let long = format!("crates/{}", "a".repeat(80));
        let t = Instant::now();
        assert!(!glob_match(&stars, &long));
        assert!(glob_match(&stars, &format!("{long}b")));
        let one_part = format!("{}*b", "*a".repeat(10));
        assert!(!glob_match(&one_part, &"a".repeat(80)));
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert_eq!(parse_lines("10-40").unwrap(), (10, Some(40)));
        assert_eq!(parse_lines("7").unwrap(), (7, Some(7)));
        assert_eq!(parse_lines("7-").unwrap(), (7, None));
        for bad in ["0-3", "5-2", "a-b", ""] {
            assert!(parse_lines(bad).is_err(), "{bad:?}");
        }
    }
}
