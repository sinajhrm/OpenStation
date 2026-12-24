//! The extensions of one OpenStation process: which there are (the
//! extensions folder, read without running anything), their processes
//! (started on first use, one each), what each contributes, and the rules
//! that keep a broken one from harming the rest.
//!
//! - An extension starts with the base Python ([`super::runtime`]: the one
//!   `OPENSTATION_PYTHON` names, the one chosen in Preferences, or
//!   OpenStation's own) and the SDK's host program (`_host.py`), never the
//!   environment's own `python`; an extension with libraries gets its
//!   environment's site-packages added (`--env`).
//! - Its process answers `initialize` with what it contributes
//!   ([`super::registry`]); one that does not within [`HANDSHAKE_WAIT`], or
//!   ends, is listed as broken with why.
//! - One run at a time per extension; a second is refused as busy.
//! - A crash (the process ends during a run) leaves OpenStation running; the
//!   next use starts the extension again. [`CRASH_LIMIT`] crashes within
//!   [`CRASH_WINDOW`] stop it until its file changes or it is reloaded.
//! - A run in the window works in the background: what the extension asks
//!   of the station is handed to the window's thread through the
//!   [`Bridge`], which the window serves every frame.
//!
//! The full story: docs/decisions.md, package M8-4a2-1.

use super::conn::{self, Launch, LogBook, Process};
use super::drive::{self, ExtUi, Request, Run, RunReply, Station};
use super::registry::{self, DynSpec, ExtRegistry, ExtState};
use super::runtime::{Runner, Runtime};
use super::source::{self, Access, ExtSource};
use super::{Env, ExtError, ExtPaths};
use crate::api::{ApiError, Call, Outcome};
use crate::hook::AppAutomation;
use crate::jobs::Progress;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

/// How long a starting extension has to answer `initialize`.
// ASSUMPTION: an OpenStation choice: Python itself starts in well under a
// second; an extension that imports large libraries at start may take
// several (docs/decisions.md, package M8-4a2-1).
pub const HANDSHAKE_WAIT: Duration = Duration::from_secs(30);

/// How long an extension has to end by itself after `shutdown`.
pub const SHUTDOWN_WAIT: Duration = Duration::from_millis(500);

/// Crashes within [`CRASH_WINDOW`] that stop an extension.
pub const CRASH_LIMIT: usize = 3;

/// The time [`CRASH_LIMIT`] crashes must fall within to stop an extension.
pub const CRASH_WINDOW: Duration = Duration::from_secs(60);

/// The SDK's files the host needs (embedded, written next to the runtime
/// when missing or different, so the program works alone).
const SDK_FILES: [(&str, &str); 4] = [
    (
        "__init__.py",
        include_str!("../../../../sdk/python/openstation/__init__.py"),
    ),
    (
        "_rpc.py",
        include_str!("../../../../sdk/python/openstation/_rpc.py"),
    ),
    (
        "_registry.py",
        include_str!("../../../../sdk/python/openstation/_registry.py"),
    ),
    (
        "_host.py",
        include_str!("../../../../sdk/python/openstation/_host.py"),
    ),
];

/// Write the SDK's files into `sdk/openstation` where they differ.
///
/// # Errors
/// A file that cannot be written.
pub fn write_sdk(sdk: &Path) -> Result<PathBuf, ExtError> {
    let dir = sdk.join("openstation");
    std::fs::create_dir_all(&dir).map_err(|e| ExtError::Io(format!("{}: {e}", dir.display())))?;
    for (name, text) in SDK_FILES {
        let file = dir.join(name);
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text) {
            std::fs::write(&file, text)
                .map_err(|e| ExtError::Io(format!("{}: {e}", file.display())))?;
        }
    }
    Ok(dir.join("_host.py"))
}

/// One running extension process.
pub struct Proc {
    process: Process,
    /// A run is going on.
    busy: AtomicBool,
    /// The hash of the files it was started from.
    hash: String,
    access: Access,
}

impl Proc {
    /// Its process.
    #[must_use]
    pub fn process(&self) -> &Process {
        &self.process
    }
}

/// The crashes of one extension.
#[derive(Debug, Default)]
struct Crashes {
    times: Vec<Instant>,
    /// Stopped after crashes while its files had this hash.
    stopped: Option<String>,
}

/// What the host reads of the settings.
#[derive(Debug, Clone, Default)]
struct Config {
    python: Option<PathBuf>,
    disabled: Vec<String>,
}

/// The extensions of this process (see the module comment).
pub struct ExtHost {
    paths: ExtPaths,
    env: Env,
    runner: Arc<dyn Runner>,
    config: Mutex<Config>,
    registry: RwLock<ExtRegistry>,
    procs: Mutex<BTreeMap<String, Arc<Proc>>>,
    crashes: Mutex<BTreeMap<String, Crashes>>,
    bridge: Bridge,
    seq: AtomicU64,
}

/// A mutex's content, whatever a thread that panicked holding it left.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Split `x.<extension>.<name>` (case ignored).
#[must_use]
pub fn split_name(name: &str) -> Option<(String, String)> {
    let lower = name.to_ascii_lowercase();
    let rest = lower.strip_prefix("x.")?;
    let (ext, cmd) = rest.split_once('.')?;
    (!ext.is_empty() && !cmd.is_empty()).then(|| (ext.to_owned(), cmd.to_owned()))
}

/// The refusals of a call of an extension's command before it runs, in the
/// engine's words: an argument it does not take, a required one missing.
///
/// # Errors
/// That refusal.
pub fn check_args(spec: &DynSpec, call: &Call) -> Result<(), String> {
    for (k, _) in &call.args {
        if spec.param(k).is_none() {
            let keys: Vec<&str> = spec.params.iter().map(|p| p.key.as_str()).collect();
            return Err(if keys.is_empty() {
                format!("{} takes no arguments ({k}=…)", spec.name)
            } else {
                format!(
                    "{} has no argument {k}= (it takes {})",
                    spec.name,
                    keys.join(", ")
                )
            });
        }
    }
    for p in spec.params.iter().filter(|p| p.required) {
        if call.get(&p.key).is_none_or(|v| v.trim().is_empty()) {
            return Err(format!("{} needs {}=… ({})", spec.name, p.key, p.help));
        }
    }
    Ok(())
}

impl ExtHost {
    /// The extensions in `paths`, their variables read from `env`, uv and
    /// Python asked through `runner`. Nothing is started yet.
    #[must_use]
    pub fn new(paths: ExtPaths, env: Env, runner: Arc<dyn Runner>) -> Self {
        Self {
            paths,
            env,
            runner,
            config: Mutex::new(Config::default()),
            registry: RwLock::new(ExtRegistry::default()),
            procs: Mutex::new(BTreeMap::new()),
            crashes: Mutex::new(BTreeMap::new()),
            bridge: Bridge::default(),
            seq: AtomicU64::new(1),
        }
    }

    /// The extensions of a run without a window (`--exec`, `--script`,
    /// `--serve`, `--mcp` headless): the user's, when the settings on disk
    /// have the Developer section on; else none (made later if the switch is
    /// turned on during the run). Nothing is started.
    #[must_use]
    pub fn for_user() -> Option<Arc<Self>> {
        let s = crate::settings::Settings::load(crate::settings::default_store()?);
        if !s.dev_enabled() {
            return None;
        }
        let (paths, env) = super::place(&s).ok()?;
        let host = Self::new(paths, env, Arc::new(super::runtime::SystemRunner));
        host.set_config(
            s.python_path().map(Path::to_path_buf),
            s.ext_disabled().to_vec(),
        );
        Some(Arc::new(host))
    }

    /// Take the settings' Python and switched-off extensions.
    pub fn set_config(&self, python: Option<PathBuf>, disabled: Vec<String>) {
        *lock(&self.config) = Config { python, disabled };
    }

    /// The folders.
    #[must_use]
    pub fn paths(&self) -> &ExtPaths {
        &self.paths
    }

    /// The bridge to the window's thread.
    #[must_use]
    pub fn bridge(&self) -> &Bridge {
        &self.bridge
    }

    /// What is known of the extensions now (a copy).
    #[must_use]
    pub fn registry(&self) -> ExtRegistry {
        self.registry
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn registry_mut(&self) -> std::sync::RwLockWriteGuard<'_, ExtRegistry> {
        self.registry
            .write()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Read the extensions folder again.
    pub fn rescan(&self) {
        let found = source::scan(&self.paths.extensions);
        let disabled = lock(&self.config).disabled.clone();
        self.registry_mut().refresh(found, &disabled);
    }

    /// The log file of extension `name`.
    #[must_use]
    pub fn log_file(&self, name: &str) -> PathBuf {
        self.paths.logs.join(format!("{name}.log"))
    }

    /// The process of `name`, started if it is not running (or if its
    /// files changed since).
    ///
    /// # Errors
    /// No such extension, switched off, stopped after crashes, no Python,
    /// its environment or SDK files cannot be made, or it did not start
    /// (why, with its traceback).
    pub fn start(&self, name: &str, progress: &Progress) -> Result<Arc<Proc>, ExtError> {
        self.rescan();
        let ext = self.registry().ext(name).cloned().ok_or_else(|| {
            ExtError::Source(format!(
                "there is no extension {name} in {} (ext.list shows them)",
                self.paths.extensions.display()
            ))
        })?;
        if ext.state == ExtState::Disabled {
            return Err(ExtError::Unsupported(format!(
                "{name} is switched off (ext.enable name={name})"
            )));
        }
        {
            let mut crashes = lock(&self.crashes);
            let c = crashes.entry(name.to_owned()).or_default();
            match &c.stopped {
                Some(h) if *h == ext.source.hash => {
                    return Err(ExtError::Busy(stopped_sentence(name)));
                }
                Some(_) => *c = Crashes::default(),
                None => {}
            }
        }
        let running = lock(&self.procs).get(name).cloned();
        if let Some(p) = running {
            if p.hash == ext.source.hash && !p.process.exited() {
                return Ok(p);
            }
            if p.busy.load(Ordering::SeqCst) {
                return Err(ExtError::Busy(busy_sentence(name)));
            }
            self.stop(name);
        }
        let proc = self.launch(&ext.source, progress);
        match proc {
            Ok(p) => {
                lock(&self.procs).insert(name.to_owned(), Arc::clone(&p));
                Ok(p)
            }
            Err(e) => {
                if matches!(e, ExtError::Crashed(_)) {
                    self.crashed(name, &ext.source.hash);
                }
                let stopped = lock(&self.crashes)
                    .get(name)
                    .is_some_and(|c| c.stopped.is_some());
                if !matches!(e, ExtError::Cancelled) && !stopped {
                    self.registry_mut()
                        .set_state(name, ExtState::Broken(e.to_string()));
                }
                Err(e)
            }
        }
    }

    /// Start the process of `ext` and take its contributions.
    fn launch(&self, ext: &ExtSource, progress: &Progress) -> Result<Arc<Proc>, ExtError> {
        let name = ext.name.as_str();
        let python = lock(&self.config).python.clone();
        let rt = Runtime::new(
            self.paths.clone(),
            self.env.clone(),
            Arc::clone(&self.runner),
        );
        let base = rt.base_python(python.as_deref()).ok_or_else(|| {
            ExtError::Unsupported(format!(
                "{name} cannot start: no Python for extensions (set {}, choose one with \
                 ext.python action=use path=<python>, or install OpenStation's own with \
                 ext.python action=install yes=true)",
                super::runtime::PYTHON_VAR
            ))
        })?;
        let site = rt.env_for(ext, &base, false, progress)?;
        let host_py = write_sdk(&self.paths.sdk)?;
        let dir = if ext.folder {
            ext.path.clone()
        } else {
            ext.path
                .parent()
                .map_or_else(|| self.paths.extensions.clone(), Path::to_path_buf)
        };
        let mut args: Vec<std::ffi::OsString> = ["-I", "-B", "-X", "utf8", "-u"]
            .iter()
            .map(Into::into)
            .collect();
        args.push(host_py.into_os_string());
        args.push("--ext".into());
        args.push(ext.entry.clone().into_os_string());
        args.push("--name".into());
        args.push(name.into());
        if ext.folder {
            args.push("--folder".into());
            args.push(ext.path.clone().into_os_string());
        }
        if let Some(env) = &site.env_dir {
            args.push("--env".into());
            args.push(env.clone().into_os_string());
        }
        let book = Arc::new(Mutex::new(LogBook::new(Some(self.log_file(name)))));
        conn::lock(&book).push(&format!(
            "OpenStation: starting {name} with {} ({})",
            site.base.path().display(),
            site.base.source()
        ));
        let launch = Launch {
            program: site.base.path().to_path_buf(),
            args,
            dir,
        };
        let process = Process::spawn(&launch, Arc::clone(&book))?;
        let mark = conn::lock(&book).count();
        let stderr = || {
            settle_log(&process);
            conn::lock(&book)
                .since(mark, drive::TRACEBACK_LINES)
                .join("\n")
        };
        let answer = drive::ask_plain(
            &process,
            name,
            "initialize",
            json!({
                "protocol": drive::PROTOCOL,
                "openstation": env!("CARGO_PKG_VERSION"),
                "name": name,
                "path": ext.entry,
                "access": ext.access.id(),
                "mode": "run",
            }),
            HANDSHAKE_WAIT,
            progress,
            &stderr,
        );
        let answer = match answer {
            Ok(a) => a,
            Err(e) => {
                process.kill();
                return Err(match e {
                    ExtError::Failed(s) => ExtError::Failed(format!("{name} could not start: {s}")),
                    other => other,
                });
            }
        };
        let empty = json!({});
        let found = answer.get("contributions").unwrap_or(&empty);
        let contributions = {
            let reg = self.registry();
            registry::contributions(name, ext.access, found, &|tool| reg.tool_owner(tool, name))
        };
        for p in &contributions.problems {
            conn::lock(&book).push(&format!("OpenStation: {p}"));
        }
        self.registry_mut().set_ready(name, contributions);
        Ok(Arc::new(Proc {
            process,
            busy: AtomicBool::new(false),
            hash: ext.hash.clone(),
            access: ext.access,
        }))
    }

    /// Record a crash of `name` (files with `hash`); the third within the
    /// window stops it.
    fn crashed(&self, name: &str, hash: &str) {
        let mut all = lock(&self.crashes);
        let c = all.entry(name.to_owned()).or_default();
        let now = Instant::now();
        c.times.retain(|t| now.duration_since(*t) < CRASH_WINDOW);
        c.times.push(now);
        if c.times.len() >= CRASH_LIMIT {
            c.stopped = Some(hash.to_owned());
            drop(all);
            self.registry_mut()
                .set_state(name, ExtState::Stopped(stopped_sentence(name)));
        }
    }

    /// End the process of `name` (asked first, then its tree ended), if it
    /// runs.
    pub fn stop(&self, name: &str) {
        let Some(p) = lock(&self.procs).remove(name) else {
            return;
        };
        let _ = drive::ask_plain(
            &p.process,
            name,
            "shutdown",
            json!({}),
            SHUTDOWN_WAIT,
            &Progress::new(),
            &String::new,
        );
        p.process.kill();
    }

    /// End the process tree of `name` at once, if it runs (nothing waits:
    /// the window's thread calls this when an extension is switched off).
    pub fn end(&self, name: &str) {
        if let Some(p) = lock(&self.procs).remove(name) {
            p.process.kill();
        }
    }

    /// End every extension process at once (the Developer section switched
    /// off).
    pub fn stop_all(&self) {
        let names: Vec<String> = lock(&self.procs).keys().cloned().collect();
        for n in names {
            self.end(&n);
        }
    }

    /// Run `request` on extension `name`, serving its calls on `station`.
    ///
    /// # Errors
    /// It cannot start, it is busy, Cancel, its error, a crash.
    pub fn run(
        &self,
        name: &str,
        request: &Request,
        station: &mut dyn Station,
        ui: &dyn ExtUi,
        progress: &Progress,
    ) -> Result<RunReply, ExtError> {
        let proc = self.start(name, progress)?;
        self.drive_on(name, &proc, request, station, ui, progress)
    }

    fn drive_on(
        &self,
        name: &str,
        proc: &Arc<Proc>,
        request: &Request,
        station: &mut dyn Station,
        ui: &dyn ExtUi,
        progress: &Progress,
    ) -> Result<RunReply, ExtError> {
        if proc.busy.swap(true, Ordering::SeqCst) {
            return Err(ExtError::Busy(busy_sentence(name)));
        }
        let book = Arc::clone(proc.process.log());
        let mark = conn::lock(&book).count();
        let stderr = || {
            settle_log(&proc.process);
            conn::lock(&book)
                .since(mark, drive::TRACEBACK_LINES)
                .join("\n")
        };
        let log = |line: &str| conn::lock(&book).push(line);
        let kill = || proc.process.kill();
        let run = Run {
            ext: name,
            id: format!("{name}-{}", self.seq.fetch_add(1, Ordering::SeqCst)),
            access: proc.access,
            progress,
            ui,
            log: &log,
            stderr: &stderr,
            kill: &kill,
        };
        let result = drive::drive(&proc.process, &run, request, station);
        proc.busy.store(false, Ordering::SeqCst);
        let crash = matches!(result, Err(ExtError::Crashed(_)));
        if crash {
            // Its output closed: whatever is left of it is ended and waited
            // for (the process may not have ended quite yet).
            proc.process.kill();
        }
        if crash || (result.is_err() && proc.process.exited()) {
            // Ended (a crash, or killed after Cancel): the next use starts it
            // again.
            let mut procs = lock(&self.procs);
            if procs.get(name).is_some_and(|p| Arc::ptr_eq(p, proc)) {
                procs.remove(name);
            }
            drop(procs);
            self.registry_mut().set_state(name, ExtState::NotStarted);
        }
        if crash {
            self.crashed(name, &proc.hash);
        }
        result
    }

    /// `ext.run line=...`: an extension's command (`x.<ext>.<name> k=v ...`)
    /// or a panel's button (`panel <ext> <panel> <button>`). Returns what it
    /// ran (`x.demo.hello`) and the answer.
    ///
    /// # Errors
    /// A line that names nothing an extension has, the engine's refusals of
    /// its arguments, and every error of [`ExtHost::run`].
    pub fn run_line(
        &self,
        line: &str,
        station: &mut dyn Station,
        ui: &dyn ExtUi,
        progress: &Progress,
    ) -> Result<(String, RunReply), ExtError> {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words
            .first()
            .is_some_and(|w| w.eq_ignore_ascii_case("panel"))
        {
            let [_, ext, panel, button] = words.as_slice() else {
                return Err(ExtError::Source(
                    "a panel's button is pressed as: panel <extension> <panel> <button>".to_owned(),
                ));
            };
            let ext = ext.to_ascii_lowercase();
            let proc = self.start(&ext, progress)?;
            let known = self
                .registry()
                .ext(&ext)
                .is_some_and(|e| e.contributions.panels.iter().any(|p| p.id == *panel));
            if !known {
                return Err(ExtError::Source(format!("{ext} has no panel {panel}")));
            }
            let request = Request::Panel {
                panel: (*panel).to_owned(),
                button: (*button).to_owned(),
                values: json!({}),
            };
            let reply = self.drive_on(&ext, &proc, &request, station, ui, progress)?;
            return Ok((format!("panel {ext} {panel} {button}"), reply));
        }
        let call = Call::parse(line).map_err(|e| ExtError::Source(e.message))?;
        let (ext, short) = split_name(&call.name).ok_or_else(|| {
            ExtError::Source(format!(
                "{} is no extension's command: they are named x.<extension>.<command> \
                 (ext.list shows them)",
                call.name
            ))
        })?;
        let proc = self.start(&ext, progress)?;
        let spec = self
            .registry()
            .command(&format!("x.{ext}.{short}"))
            .cloned()
            .ok_or_else(|| {
                let have: Vec<String> = self
                    .registry()
                    .ext(&ext)
                    .map(|e| {
                        e.contributions
                            .commands
                            .iter()
                            .map(|d| d.name.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                ExtError::Source(if have.is_empty() {
                    format!("{ext} adds no commands")
                } else {
                    format!("{ext} has no command {short} (it has {})", have.join(", "))
                })
            })?;
        check_args(&spec, &call).map_err(ExtError::Source)?;
        let args = station
            .prepare(&spec, &call)
            .map_err(|e| ExtError::Source(e.message))?;
        let request = Request::Command {
            command: spec.short.clone(),
            args,
        };
        let reply = self.drive_on(&ext, &proc, &request, station, ui, progress)?;
        Ok((spec.name, reply))
    }

    /// Start `names` again (all when empty): each is asked to end, its tree
    /// ended, its crash record cleared, and started; one row each.
    ///
    /// # Errors
    /// An unknown name, or one busy with a run.
    pub fn reload(&self, names: &[String], progress: &Progress) -> Result<Vec<String>, ExtError> {
        self.rescan();
        let reg = self.registry();
        let list: Vec<String> = if names.is_empty() {
            reg.exts()
                .iter()
                .filter(|e| e.state != ExtState::Disabled)
                .map(|e| e.source.name.clone())
                .collect()
        } else {
            for n in names {
                if reg.ext(n).is_none() {
                    return Err(ExtError::Source(format!(
                        "there is no extension {n} (ext.list shows them)"
                    )));
                }
            }
            names.to_vec()
        };
        for n in &list {
            if lock(&self.procs)
                .get(n)
                .is_some_and(|p| p.busy.load(Ordering::SeqCst))
            {
                return Err(ExtError::Busy(busy_sentence(n)));
            }
        }
        let mut rows = Vec::new();
        for n in list {
            self.stop(&n);
            lock(&self.crashes).remove(&n);
            self.registry_mut().set_state(&n, ExtState::NotStarted);
            match self.start(&n, progress) {
                Ok(_) => {
                    let count = self
                        .registry()
                        .ext(&n)
                        .map_or(0, |e| e.contributions.commands.len());
                    rows.push(format!("Reloaded {n}: {count} commands"));
                }
                Err(ExtError::Cancelled) => return Err(ExtError::Cancelled),
                Err(e) => rows.push(format!("{n} did not start: {e}")),
            }
        }
        Ok(rows)
    }

    /// The process of `name` while it runs.
    #[must_use]
    pub fn process(&self, name: &str) -> Option<Arc<Proc>> {
        lock(&self.procs).get(name).cloned()
    }

    /// One row per extension (state, access, commands), the files that are
    /// no extension, and what was left out of the started ones.
    #[must_use]
    pub fn list(&self) -> Vec<String> {
        self.rescan();
        let reg = self.registry();
        let mut rows = Vec::new();
        for e in reg.exts() {
            let commands: Vec<&str> = e
                .contributions
                .commands
                .iter()
                .map(|d| d.name.as_str())
                .collect();
            let mut row = format!(
                "{} - {}, access {}",
                e.source.name,
                e.state.word(),
                e.source.access.id()
            );
            if !commands.is_empty() {
                row.push_str(&format!(", commands {}", commands.join(", ")));
            }
            if e.source.title != e.source.name {
                row.push_str(&format!(" ({})", e.source.title));
            }
            rows.push(row);
            match &e.state {
                ExtState::Broken(why) | ExtState::Stopped(why) => {
                    rows.push(format!("  {}", why.lines().next().unwrap_or("")));
                }
                _ => {}
            }
            for p in &e.contributions.problems {
                rows.push(format!("  {p}"));
            }
        }
        for (path, why) in reg.skipped() {
            let file = path
                .file_name()
                .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
            rows.push(format!("{file} - not loaded: {why}"));
        }
        rows
    }

    /// The last `lines` lines of `name`'s log file.
    ///
    /// # Errors
    /// No such extension.
    pub fn log_tail(&self, name: &str, lines: usize) -> Result<Vec<String>, ExtError> {
        self.rescan();
        if self.registry().ext(name).is_none() && !self.log_file(name).is_file() {
            return Err(ExtError::Source(format!(
                "there is no extension {name} (ext.list shows them)"
            )));
        }
        let file = self.log_file(name);
        let mut all: Vec<String> = Vec::new();
        for f in [file.with_extension("log.1"), file] {
            if let Ok(t) = std::fs::read_to_string(&f) {
                all.extend(t.lines().map(str::to_owned));
            }
        }
        let from = all.len().saturating_sub(lines);
        Ok(all[from..].to_vec())
    }
}

impl Drop for ExtHost {
    fn drop(&mut self) {
        // Each process's own drop ends its tree; nothing waits here.
        lock(&self.procs).clear();
    }
}

/// Before a crash's last lines are quoted (its output has closed): the end
/// of its error stream, at most a second (a child it started may hold the
/// stream open).
fn settle_log(p: &Process) {
    p.wait_log_end(Duration::from_secs(1));
}

fn busy_sentence(name: &str) -> String {
    format!("{name} is busy with another run: wait for it, or Cancel it")
}

fn stopped_sentence(name: &str) -> String {
    format!(
        "{name} was stopped after {CRASH_LIMIT} crashes within {} s: change its file, or \
         ext.reload name={name}, to start it again (ext.log name={name} shows why)",
        CRASH_WINDOW.as_secs()
    )
}

// ---- The window's side ------------------------------------------------------

/// What a run in the background asks of the window's thread.
enum Ask {
    Call(Call),
    Read(String, Value),
    Prepare(Box<DynSpec>, Call),
}

/// The window's answer.
enum Answer {
    Call(Result<Outcome, ApiError>),
    Read(Result<Value, String>),
    Prepare(Result<Value, ApiError>),
}

/// The line between runs in the background and the window's thread: a run
/// puts what it asks of the station here and waits; the window answers it
/// on its own thread each frame ([`Bridge::serve`]) on the live station.
#[derive(Default)]
pub struct Bridge {
    queue: Mutex<VecDeque<(u64, Ask, mpsc::Sender<Answer>)>>,
    seq: AtomicU64,
}

/// What [`Bridge::serve`] answered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Served {
    /// Calls of engine commands.
    pub calls: usize,
    /// Some of them changed the station or the backup.
    pub edits: bool,
}

impl Bridge {
    /// Answer everything waiting, on `app` (the window's thread).
    pub fn serve(&self, app: &mut AppAutomation) -> Served {
        let mut served = Served::default();
        loop {
            let next = lock(&self.queue).pop_front();
            let Some((_, ask, tx)) = next else {
                return served;
            };
            let answer = match ask {
                Ask::Call(call) => {
                    let r = app.call(&call);
                    served.calls += 1;
                    if r.is_ok() && crate::api::find(&call.name).is_some_and(|s| s.edits) {
                        served.edits = true;
                    }
                    Answer::Call(r)
                }
                Ask::Read(what, params) => Answer::Read(app.read(&what, &params)),
                Ask::Prepare(spec, call) => Answer::Prepare(app.prepare(&spec, &call)),
            };
            // The run may have been cancelled meanwhile: nobody waits then.
            let _ = tx.send(answer);
        }
    }

    /// Something waits for the window.
    #[must_use]
    pub fn waiting(&self) -> bool {
        !lock(&self.queue).is_empty()
    }

    /// Hand `ask` to the window and wait for its answer; `None` when Cancel
    /// was pressed first (what was asked is then taken back) or the window
    /// is gone.
    fn ask(&self, ask: Ask, progress: &Progress) -> Option<Answer> {
        let (tx, rx) = mpsc::channel();
        let id = self.seq.fetch_add(1, Ordering::SeqCst);
        lock(&self.queue).push_back((id, ask, tx));
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(a) => return Some(a),
                Err(mpsc::RecvTimeoutError::Timeout) if progress.cancelled() => {
                    lock(&self.queue).retain(|(i, ..)| *i != id);
                    return rx.try_recv().ok();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

/// The station of a run in the background: every call goes to the window's
/// thread through the [`Bridge`].
pub struct BridgeStation<'a> {
    /// The bridge.
    pub bridge: &'a Bridge,
    /// The run's progress (Cancel stops waiting).
    pub progress: &'a Progress,
}

const STOPPED_WAITING: &str = "stopped before the window took the extension's call";

impl Station for BridgeStation<'_> {
    fn call(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        match self.bridge.ask(Ask::Call(call.clone()), self.progress) {
            Some(Answer::Call(r)) => r,
            _ => Err(ApiError::new(STOPPED_WAITING)),
        }
    }

    fn read(&mut self, what: &str, params: &Value) -> Result<Value, String> {
        match self
            .bridge
            .ask(Ask::Read(what.to_owned(), params.clone()), self.progress)
        {
            Some(Answer::Read(r)) => r,
            _ => Err(STOPPED_WAITING.to_owned()),
        }
    }

    fn prepare(&mut self, spec: &DynSpec, call: &Call) -> Result<Value, ApiError> {
        match self.bridge.ask(
            Ask::Prepare(Box::new(spec.clone()), call.clone()),
            self.progress,
        ) {
            Some(Answer::Prepare(r)) => r,
            _ => Err(ApiError::new(STOPPED_WAITING)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::state::AppState;

    #[test]
    fn names_split_and_arguments_are_checked_in_the_engines_words() {
        assert_eq!(
            split_name("X.Grid-Tools.Make-Grid"),
            Some(("grid-tools".to_owned(), "make-grid".to_owned()))
        );
        assert_eq!(split_name("x.grid"), None);
        assert_eq!(split_name("target.flip"), None);
        let spec = registry::contributions(
            "demo",
            Access::Read,
            &json!({"commands": [{"name": "hello", "params": [
                {"key": "count", "kind": "integer", "required": true, "help": "how many"}]}]}),
            &|_| None,
        )
        .commands
        .remove(0);
        let call = |l: &str| Call::parse(l).unwrap();
        assert_eq!(
            check_args(&spec, &call("x.demo.hello cuont=2")).unwrap_err(),
            "x.demo.hello has no argument cuont= (it takes count)"
        );
        assert_eq!(
            check_args(&spec, &call("x.demo.hello")).unwrap_err(),
            "x.demo.hello needs count=… (how many)"
        );
        assert!(check_args(&spec, &call("x.demo.hello count=2")).is_ok());
    }

    #[test]
    fn the_bridge_answers_on_the_window_thread_and_cancel_takes_a_call_back() {
        let bridge = Arc::new(Bridge::default());
        let b = Arc::clone(&bridge);
        let worker = std::thread::spawn(move || {
            let p = Progress::new();
            let mut s = BridgeStation {
                bridge: &b,
                progress: &p,
            };
            let o = s.call(&Call::new("overview")).unwrap();
            let parts = s.read("parts", &json!({})).unwrap();
            (o.rows.len(), parts.as_array().map_or(0, Vec::len))
        });
        let mut app = AppAutomation::new(AppState::demo());
        let mut served = Served::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !worker.is_finished() && Instant::now() < deadline {
            let s = bridge.serve(&mut app);
            served.calls += s.calls;
            std::thread::sleep(Duration::from_millis(5));
        }
        let (rows, parts) = worker.join().unwrap();
        assert!(rows > 0 && parts > 0);
        assert_eq!(served.calls, 1);
        // Cancel while nobody serves: the call is taken back, never run.
        let p = Progress::new();
        p.cancel();
        let mut s = BridgeStation {
            bridge: &bridge,
            progress: &p,
        };
        let before = app.state.journal.undo_len();
        let e = s
            .call(&Call::parse("target.flip targets=@all").unwrap())
            .unwrap_err();
        assert_eq!(e.message, STOPPED_WAITING);
        assert!(!bridge.waiting());
        assert_eq!(bridge.serve(&mut app), Served::default());
        assert_eq!(app.state.journal.undo_len(), before);
    }

    #[test]
    fn the_sdk_files_are_written_once_and_kept_current() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-exthost-sdk-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let host = write_sdk(&dir).unwrap();
        assert!(host.ends_with("openstation/_host.py") || host.ends_with("openstation\\_host.py"));
        for (name, text) in SDK_FILES {
            assert_eq!(
                std::fs::read_to_string(dir.join("openstation").join(name)).unwrap(),
                text
            );
        }
        // A changed file is written again.
        std::fs::write(dir.join("openstation").join("_rpc.py"), "changed").unwrap();
        write_sdk(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("openstation").join("_rpc.py")).unwrap(),
            SDK_FILES[1].1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
