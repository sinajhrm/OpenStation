//! The user's hooks (M8 stage 5): OpenStation's own commands run when
//! something happens ([`crate::events`]) — after a station is opened or
//! saved, after a run, before an export, before an AI client's tool call.
//!
//! The rules (docs/decisions.md, package M8-5b2):
//!
//! - **Only the user sets hooks.** The `hook.*` commands are hidden from AI
//!   clients ([`crate::agent`]); the hooks live in `hooks.json` beside the
//!   settings, never in a station file. A run that keeps its settings in
//!   memory keeps its hooks in memory.
//! - **A hook runs OpenStation's commands**, through the engine's
//!   [`crate::api::run`], in order, on the same thread, never in the
//!   background. A failure stops that hook's later commands.
//! - **The injection guard.** A hook's run line is read into commands
//!   first ([`crate::api::parse_script`]); only then are `${name}` words
//!   filled in, and only inside argument values. A path holding
//!   `; open path=x` stays one value.
//! - **No hook fires a hook** (a flag while hooks run), and a copy of the
//!   station made to try something holds none
//!   ([`crate::hook::AppAutomation::trial_copy`]).
//! - **What a hook may run.** Never `open`, `recent.open`, `station.new`,
//!   `import` or `backup.restore` (they replace the station in the middle
//!   of an event), nor `ai.*`, `mcp.*` or `hook.*`. Before a tool call
//!   (`tool.before`) only commands that read ([`crate::agent::is_reading`])
//!   and name no file: a check before a tool call changes nothing.
//! - **What a hook may stop.** Only `export.before` and `tool.before`, and
//!   only a hook marked `blocks`: it stops the export or the call when one
//!   of its commands fails. Hooks only tighten: they never approve a
//!   change and never lift Plan or the questions about files.
//! - `selection.changed` and `station.changed` fire too often for a hook
//!   (an extension can follow them).

use crate::api::{self, ApiError, Call, Ctx};
use crate::events::{Event, EventKind, Fired, Ran, Verdict};
use crate::hook::AppAutomation;
use crate::jsonio::{self, Json};
use crate::settings::Settings;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The format word of `hooks.json`.
const FORMAT: &str = "openstation-hooks";

/// Most hooks kept.
pub const MAX_HOOKS: usize = 100;

/// Most characters of a hook's name.
pub const MAX_NAME: usize = 64;

/// Most characters of a hook's run line.
pub const MAX_RUN: usize = 4000;

/// Most hook lines kept for the window to show ([`HookSet::take_unshown`]).
const MAX_UNSHOWN: usize = 100;

/// The refusal of a noisy event.
pub const TOO_OFTEN: &str =
    "this event fires too often for a hook; an extension can use @on(\"selection\")";

/// One hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    /// Its name (unique, case ignored).
    pub name: String,
    /// When it runs.
    pub event: EventKind,
    /// One or more command lines, `;` between them; `${name}` words of the
    /// event in argument values.
    pub run: String,
    /// `tool.before` only: the tools it runs for, a name pattern with `*`
    /// (a tool's name, `target_create`, or its command's, `target.create`);
    /// every tool when not given.
    pub when: Option<String>,
    /// It stops the export or the tool call when a command fails
    /// (`export.before`, `tool.before`).
    pub blocks: bool,
    /// It runs (off: kept, not run).
    pub enabled: bool,
}

impl Hook {
    /// It follows this event: its kind, and for a tool call its `when`
    /// pattern.
    #[must_use]
    pub fn follows(&self, ev: &Event) -> bool {
        if !self.enabled || self.event != ev.kind {
            return false;
        }
        match (&self.when, ev.kind) {
            (Some(pattern), EventKind::ToolBefore) => {
                let tool = ev.get("tool").unwrap_or("");
                let command = crate::agent::spec_of(tool).map_or("", |s| s.name);
                api::glob(pattern, tool) || (!command.is_empty() && api::glob(pattern, command))
            }
            _ => true,
        }
    }

    /// One line for `hook.list` and the Preferences table.
    #[must_use]
    pub fn row(&self) -> String {
        let mut row = format!("{}  {}", self.name, self.event.id());
        if let Some(w) = &self.when {
            row.push_str(&format!("  when {w}"));
        }
        if self.blocks {
            row.push_str("  blocks");
        }
        if !self.enabled {
            row.push_str("  off");
        }
        row.push_str(&format!("  run: {}", api::masked_line(&self.run)));
        row
    }

    fn to_json(&self) -> Json {
        Json::Obj(vec![
            ("name".to_owned(), Json::Str(self.name.clone())),
            ("event".to_owned(), Json::Str(self.event.id().to_owned())),
            ("run".to_owned(), Json::Str(self.run.clone())),
            (
                "when".to_owned(),
                self.when.clone().map_or(Json::Null, Json::Str),
            ),
            ("blocks".to_owned(), Json::Bool(self.blocks)),
            ("enabled".to_owned(), Json::Bool(self.enabled)),
        ])
    }

    fn from_json(v: &Json) -> Result<Self, String> {
        let text = |k: &str| v.get(k).and_then(Json::str);
        let name = text("name").ok_or("a hook without a name")?.to_owned();
        let event_id = text("event").ok_or_else(|| format!("hook {name} has no event"))?;
        let event = EventKind::from_id(event_id)
            .ok_or_else(|| format!("hook {name}: there is no event {event_id}"))?;
        let run = text("run")
            .ok_or_else(|| format!("hook {name} has no run line"))?
            .to_owned();
        Ok(Self {
            name,
            event,
            run,
            when: text("when").map(str::to_owned),
            blocks: v.get("blocks").and_then(Json::boolean).unwrap_or(false),
            enabled: v.get("enabled").and_then(Json::boolean).unwrap_or(true),
        })
    }
}

/// The hooks of this run of OpenStation, on [`AppAutomation::hooks`].
///
/// Cheap to clone (the list is shared). A copy of the station made to try
/// something gets [`HookSet::default`]: empty, in memory, so nothing done on
/// a copy fires a hook.
#[derive(Debug, Clone, Default)]
pub struct HookSet {
    hooks: Arc<Vec<Hook>>,
    /// Hooks are running: no hook fires another.
    firing: bool,
    /// `hooks.json`, or `None` in memory.
    store: Option<PathBuf>,
    /// Why the file could not be read (nothing is written over it then).
    problem: Option<String>,
    /// Lines of hooks that ran where nothing could show them (a tool call
    /// in the window): the window takes them each frame.
    unshown: Vec<Ran>,
}

/// Where the user's hooks are: `hooks.json` beside the settings.
#[must_use]
pub fn default_store() -> Option<PathBuf> {
    crate::settings::default_store().map(|p| p.with_file_name("hooks.json"))
}

impl HookSet {
    /// No hooks, kept in memory.
    #[must_use]
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The hooks kept in `store` (none when it does not exist yet). A file
    /// that cannot be read leaves no hooks, and says why
    /// ([`HookSet::problem`]); it is not written over.
    #[must_use]
    pub fn load(store: PathBuf) -> Self {
        let mut set = Self {
            store: Some(store),
            ..Self::default()
        };
        set.reload();
        set
    }

    /// The user's hooks (the window run normally, `--mcp`, `--serve`,
    /// `--script`, `--exec`); in memory when there is no settings folder.
    #[must_use]
    pub fn user() -> Self {
        default_store().map_or_else(Self::in_memory, Self::load)
    }

    /// Read the file again (another OpenStation may have changed it).
    pub fn reload(&mut self) {
        let Some(store) = &self.store else {
            return;
        };
        match read_file(store) {
            Ok(hooks) => {
                self.hooks = Arc::new(hooks);
                self.problem = None;
            }
            Err(e) => {
                log::warn!(target: "hooks", "the hooks file could not be read: {e}");
                self.hooks = Arc::new(Vec::new());
                self.problem = Some(e);
            }
        }
    }

    /// The hooks, in the order they run.
    #[must_use]
    pub fn hooks(&self) -> &[Hook] {
        &self.hooks
    }

    /// The hook of this name (case ignored).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Hook> {
        self.hooks
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name.trim()))
    }

    /// Where they are kept (`None`: in memory).
    #[must_use]
    pub fn store(&self) -> Option<&Path> {
        self.store.as_deref()
    }

    /// Why the file could not be read.
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Hooks are running now.
    #[must_use]
    pub fn firing(&self) -> bool {
        self.firing
    }

    /// Keep `hooks` (the file first, when there is one): the one way a
    /// `hook.*` command changes them.
    ///
    /// # Errors
    /// The file could not be read before (it is not written over) or could
    /// not be written; nothing changed then.
    pub fn replace(&mut self, hooks: Vec<Hook>) -> Result<(), String> {
        if let Some(problem) = &self.problem {
            return Err(format!(
                "the hooks file could not be read ({problem}): fix or remove it first; nothing \
                 changed"
            ));
        }
        if let Some(store) = &self.store {
            write_file(store, &hooks)?;
        }
        self.hooks = Arc::new(hooks);
        Ok(())
    }

    /// Lines of hooks that ran where nothing showed them, oldest first; the
    /// list is empty afterwards.
    pub fn take_unshown(&mut self) -> Vec<Ran> {
        std::mem::take(&mut self.unshown)
    }

    /// Keep lines for the window to show (the newest [`MAX_UNSHOWN`]).
    pub fn keep_unshown(&mut self, ran: Vec<Ran>) {
        self.unshown.extend(ran);
        if self.unshown.len() > MAX_UNSHOWN {
            let extra = self.unshown.len() - MAX_UNSHOWN;
            self.unshown.drain(..extra);
        }
    }
}

fn read_file(store: &Path) -> Result<Vec<Hook>, String> {
    let text = match std::fs::read_to_string(store) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", store.display())),
    };
    let doc = jsonio::parse(&text).map_err(|e| format!("{}: {e}", store.display()))?;
    if doc.get("format").and_then(Json::str) != Some(FORMAT) {
        return Err(format!("{} is not a hooks file", store.display()));
    }
    let list = doc
        .get("hooks")
        .and_then(Json::arr)
        .ok_or_else(|| format!("{} has no list of hooks", store.display()))?;
    list.iter()
        .take(MAX_HOOKS)
        .map(Hook::from_json)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{}: {e}", store.display()))
}

fn write_file(store: &Path, hooks: &[Hook]) -> Result<(), String> {
    let doc = Json::Obj(vec![
        ("format".to_owned(), Json::Str(FORMAT.to_owned())),
        ("version".to_owned(), Json::Num(1.0)),
        (
            "hooks".to_owned(),
            Json::Arr(hooks.iter().map(Hook::to_json).collect()),
        ),
    ]);
    let text = jsonio::write(&doc).map_err(|e| e.to_string())?;
    if let Some(dir) = store.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("{} could not be made: {e}", dir.display()))?;
    }
    crate::fsutil::write_atomic(store, text.as_bytes())
        .map_err(|e| format!("{} could not be written: {e}", store.display()))
}

// ---- What a hook may run ---------------------------------------------------

/// Commands no hook runs: they replace the station in the middle of an
/// event, or belong to the assistant, AI clients or hooks themselves.
fn forbidden(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    if matches!(
        n.as_str(),
        "open" | "recent.open" | "station.new" | "import" | "backup.restore"
    ) {
        Some("it replaces or adds to the station in the middle of an event")
    } else if n.starts_with("ai.") || n.starts_with("mcp.") || n.starts_with("hook.") {
        Some("the assistant's, AI clients' and hooks' own commands are not for hooks")
    } else {
        None
    }
}

/// `call` may run in a hook of `event`.
///
/// # Errors
/// Why not, in a sentence.
pub fn allowed(event: EventKind, call: &Call) -> Result<(), ApiError> {
    if let Some(why) = forbidden(&call.name) {
        return Err(ApiError::new(format!(
            "a hook may not run {}: {why}",
            call.name
        )));
    }
    if event == EventKind::ToolBefore
        && let Some(spec) = api::find(&call.name)
    {
        if !crate::agent::is_reading(spec) {
            return Err(ApiError::new(format!(
                "a tool.before hook may only run commands that read; {} does not",
                spec.name
            )));
        }
        if crate::agent::names_files(spec, call) {
            return Err(ApiError::new(format!(
                "a tool.before hook may not name a file ({} would read or write one)",
                spec.name
            )));
        }
    }
    Ok(())
}

/// `${name}` words in `value` filled in from the event; a name the event
/// does not carry stays as written.
#[must_use]
pub fn fill_vars(value: &str, ev: &Event) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match ev.get(name) {
                    Some(v) if is_var_name(name) => out.push_str(v),
                    _ => {
                        out.push_str("${");
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[at..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_var_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The `${name}` words of a text.
fn vars_named(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        let after = &rest[at + 2..];
        let Some(end) = after.find('}') else { break };
        out.push(after[..end].to_owned());
        rest = &after[end + 1..];
    }
    out
}

/// A hook's commands for `ev`: its run line read into commands first, then
/// the event's words filled into argument values only (the injection
/// guard: a value can never become a command or an argument's name).
///
/// # Errors
/// The run line cannot be read.
pub fn commands_for(hook: &Hook, ev: &Event) -> Result<Vec<Call>, ApiError> {
    let calls = api::parse_script(&hook.run)?;
    Ok(calls
        .into_iter()
        .map(|(_, mut call)| {
            for (_, v) in &mut call.args {
                *v = fill_vars(v, ev);
            }
            call
        })
        .collect())
}

/// Check a hook before it is kept (`hook.add`): a name, a hookable event, a
/// run line of known commands a hook may run with words its event carries,
/// `when` only before a tool call, `blocks` only where it can stop
/// something.
///
/// # Errors
/// What is wrong, in a sentence that says what to change.
pub fn check(hook: &Hook) -> Result<(), ApiError> {
    let name = hook.name.trim();
    if name.is_empty() {
        return Err(ApiError::new("a hook needs a name (name=…)"));
    }
    if name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(ApiError::new(format!(
            "a hook's name is at most {MAX_NAME} characters, without control characters"
        )));
    }
    if !hook.event.hookable() {
        return Err(ApiError::new(TOO_OFTEN));
    }
    if hook.run.chars().count() > MAX_RUN {
        return Err(ApiError::new(format!(
            "a hook's run line is at most {MAX_RUN} characters"
        )));
    }
    let calls = api::parse_script(&hook.run)
        .map_err(|e| ApiError::new(format!("run= cannot be read: {}", e.message)))?;
    if calls.is_empty() {
        return Err(ApiError::new(
            "run= holds no command (give one or more, ; between them)",
        ));
    }
    for (_, call) in &calls {
        allowed(hook.event, call)?;
        api::check_call(call).map_err(|e| ApiError::new(format!("run=: {}", e.message)))?;
        for (_, value) in &call.args {
            for var in vars_named(value) {
                if !hook
                    .event
                    .vars()
                    .iter()
                    .any(|v| v.eq_ignore_ascii_case(&var))
                {
                    return Err(ApiError::new(format!(
                        "${{{var}}} is no word of {} (it has {})",
                        hook.event.id(),
                        hook.event
                            .vars()
                            .iter()
                            .map(|v| format!("${{{v}}}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                }
            }
        }
    }
    if hook.when.is_some() && hook.event != EventKind::ToolBefore {
        return Err(ApiError::new(
            "when= names tools: it is for tool.before hooks only",
        ));
    }
    if hook.blocks && !hook.event.can_block() {
        return Err(ApiError::new(format!(
            "{} cannot be stopped: blocks=true is for export.before and tool.before",
            hook.event.id()
        )));
    }
    Ok(())
}

// ---- Running ----------------------------------------------------------------

/// Run the hooks that follow `ev`, in order (called only from
/// [`crate::events::emit`]). Each hook's commands run through the engine
/// ([`api::run`]); a failure stops that hook. A blocking hook of an event
/// that can be stopped returns [`Verdict::Block`] at its first failure, and
/// the hooks after it do not run. While hooks run, nothing fires them again.
pub fn fire(app: &mut AppAutomation, mut settings: Option<&mut Settings>, ev: &Event) -> Fired {
    let mut fired = Fired::default();
    if app.hooks.firing || !ev.kind.hookable() || app.hooks.hooks.is_empty() {
        return fired;
    }
    let hooks = Arc::clone(&app.hooks.hooks);
    app.hooks.firing = true;
    for hook in hooks.iter().filter(|h| h.follows(ev)) {
        let failed = run_one(app, settings.as_deref_mut(), hook, ev, &mut fired.ran);
        log::info!(
            target: "hooks",
            "hook {} on {}: {}",
            crate::diag::named(&hook.name),
            ev.kind.id(),
            if failed.is_some() { "a command failed" } else { "ran" }
        );
        if let Some(why) = failed
            && hook.blocks
            && ev.kind.can_block()
        {
            fired.verdict = Verdict::Block {
                hook: hook.name.clone(),
                why,
            };
            break;
        }
    }
    app.hooks.firing = false;
    fired
}

/// One hook's commands; why the first that failed did, if one did.
fn run_one(
    app: &mut AppAutomation,
    mut settings: Option<&mut Settings>,
    hook: &Hook,
    ev: &Event,
    out: &mut Vec<Ran>,
) -> Option<String> {
    let calls = match commands_for(hook, ev) {
        Ok(c) => c,
        Err(e) => {
            let why = e.message.clone();
            out.push(Ran {
                hook: hook.name.clone(),
                call: None,
                result: Err(e),
            });
            return Some(why);
        }
    };
    for call in calls {
        let result = allowed(hook.event, &call).and_then(|()| {
            let mut ctx = Ctx {
                app: &mut *app,
                settings: settings.as_deref_mut(),
            };
            api::run(&mut ctx, &call)
        });
        let failed = result
            .as_ref()
            .err()
            .map(|e| format!("{}: {}", call.name, e.message));
        out.push(Ran {
            hook: hook.name.clone(),
            call: Some(call),
            result,
        });
        if failed.is_some() {
            return failed;
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::api::Outcome;
    use crate::state::AppState;
    use automation_api::AutomationHook as _;

    fn hook(name: &str, event: EventKind, run: &str) -> Hook {
        Hook {
            name: name.to_owned(),
            event,
            run: run.to_owned(),
            when: None,
            blocks: false,
            enabled: true,
        }
    }

    fn app_with(hooks: Vec<Hook>) -> AppAutomation {
        let mut app = AppAutomation::new(AppState::demo());
        app.hooks.replace(hooks).unwrap();
        app
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-hooks-{tag}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn variables_substitute_only_inside_values() {
        // A path that reads like more commands stays one value of the one
        // command the hook wrote.
        let evil = r"C:\cells\x; open path=C:\other.ostation # done";
        let ev = crate::events::saved(Path::new(evil));
        let h = hook(
            "copy",
            EventKind::StationSaved,
            "find text=${path}; measure.list",
        );
        let calls = commands_for(&h, &ev).unwrap();
        let names: Vec<&str> = calls.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["find", "measure.list"]);
        assert_eq!(calls[0].args, [("text".to_owned(), evil.to_owned())]);
        assert!(calls[1].args.is_empty());
        // A word in a name's place is never filled in; an unknown word and
        // an unclosed one stay as written.
        let h = hook(
            "names",
            EventKind::StationSaved,
            "find text=\"${nope} and ${path\"",
        );
        let calls = commands_for(&h, &ev).unwrap();
        assert_eq!(calls[0].get("text"), Some("${nope} and ${path"));
        assert_eq!(fill_vars("a${path}b", &ev), format!("a{evil}b"));
        // Run on a station: the hook ran find once, with the whole path as
        // its text, and nothing was opened.
        let mut app = app_with(vec![hook(
            "copy",
            EventKind::StationSaved,
            "find text=${path}",
        )]);
        let before = crate::agent::Snapshot::take(&app.state);
        let fired = crate::events::emit(&mut app, None, &ev);
        assert_eq!(fired.ran.len(), 1, "{:?}", fired.ran);
        assert_eq!(fired.ran[0].call.as_ref().unwrap().get("text"), Some(evil));
        assert_eq!(crate::agent::Snapshot::take(&app.state), before);
    }

    #[test]
    fn non_blocking_hook_failure_does_not_stop() {
        // A hook that fails but does not block: the export goes on; the
        // hook's later command does not run; the next hook does.
        let mut first = hook(
            "first",
            EventKind::ExportBefore,
            "get name=NoSuchThing; measure.list",
        );
        first.blocks = false;
        let second = hook("second", EventKind::ExportBefore, "measure.list");
        let mut app = app_with(vec![first, second]);
        let fired = crate::events::emit(
            &mut app,
            None,
            &crate::events::export_before("export.program", "a.tar"),
        );
        assert_eq!(fired.verdict, Verdict::Go);
        let lines: Vec<String> = fired.ran.iter().map(Ran::line).collect();
        assert_eq!(fired.ran.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("hook first: get name=NoSuchThing - failed: "));
        assert!(lines[1].starts_with("hook second: measure.list - "));
        // The same hook marked blocks stops it, and the next hook does not
        // run.
        let mut first = hook("first", EventKind::ExportBefore, "get name=NoSuchThing");
        first.blocks = true;
        let mut app = app_with(vec![
            first,
            hook("second", EventKind::ExportBefore, "measure.list"),
        ]);
        let fired = crate::events::emit(
            &mut app,
            None,
            &crate::events::export_before("export.program", "a.tar"),
        );
        match &fired.verdict {
            Verdict::Block { hook, why } => {
                assert_eq!(hook, "first");
                assert!(why.starts_with("get: "), "{why}");
            }
            Verdict::Go => panic!("not blocked"),
        }
        assert_eq!(fired.ran.len(), 1);
        // blocks on an event that cannot be stopped is refused when kept,
        // and does nothing if a file holds it anyway.
        let mut saved = hook("saved", EventKind::StationSaved, "get name=NoSuchThing");
        saved.blocks = true;
        assert!(check(&saved).is_err());
        let mut app = app_with(vec![saved]);
        let fired = crate::events::emit(
            &mut app,
            None,
            &crate::events::saved(Path::new("a.ostation")),
        );
        assert_eq!(fired.verdict, Verdict::Go);
    }

    #[test]
    fn hooks_do_not_fire_hooks() {
        // A hook whose own command runs a program: no second firing (it
        // runs through the engine, which fires nothing, and the flag holds
        // while hooks run).
        let mut app = app_with(vec![hook(
            "again",
            EventKind::SimulationFinished,
            "simulate collisions=false",
        )]);
        app.simulate(&automation_api::SimulationRequest {
            entry: "main".to_owned(),
            timeout_s: 30.0,
        })
        .unwrap();
        let ev = crate::events::simulation_finished(&app.last_sim.as_ref().unwrap().report);
        let fired = crate::events::emit(&mut app, None, &ev);
        assert_eq!(fired.ran.len(), 1, "{:?}", fired.ran);
        assert!(fired.ran[0].result.is_ok(), "{:?}", fired.ran[0].result);
        assert!(!app.hooks.firing());
        // While hooks run, an event fires nothing.
        app.hooks.firing = true;
        assert!(crate::events::emit(&mut app, None, &ev).ran.is_empty());
        app.hooks.firing = false;
        // A trial copy holds no hooks at all.
        let mut copy = app.trial_copy();
        assert!(copy.hooks.hooks().is_empty());
        assert!(crate::events::emit(&mut copy, None, &ev).ran.is_empty());
        // Off: kept, not run.
        let mut off = hook("off", EventKind::SimulationFinished, "measure.list");
        off.enabled = false;
        let mut app = app_with(vec![off]);
        assert!(crate::events::emit(&mut app, None, &ev).ran.is_empty());
    }

    #[test]
    fn tool_before_hook_may_only_run_reading_commands() {
        let ev = crate::events::tool_before("overview", "test", &Call::new("overview"));
        // Kept: reading commands only, and none naming a file.
        for (run, ok) in [
            ("overview", true),
            ("program.check strict=true", true),
            ("find text=${args}", true),
            ("measure.list", true),
            ("save", false),
            ("simulate", false),
            ("target.flip targets=@all", false),
            ("settings.trace mode=stays", false),
            ("export.program path=a.tar", false),
            ("diagnostics.save path=x.zip", false),
        ] {
            let h = hook("t", EventKind::ToolBefore, run);
            assert_eq!(check(&h).is_ok(), ok, "{run}: {:?}", check(&h));
        }
        // A file edited by hand that holds a changing command: the command
        // is refused when the hook runs, nothing changes, and a blocking
        // hook stops the call.
        let mut h = hook("t", EventKind::ToolBefore, "move targets=@all d=0,0,5");
        h.blocks = true;
        let mut app = app_with(vec![h]);
        let before = crate::agent::Snapshot::take(&app.state);
        let fired = crate::events::emit(&mut app, None, &ev);
        assert!(matches!(fired.verdict, Verdict::Block { .. }));
        let e = fired.ran[0].result.as_ref().unwrap_err();
        assert!(e.message.contains("may only run commands that read"), "{e}");
        assert_eq!(crate::agent::Snapshot::take(&app.state), before);
        assert_eq!(app.state.journal.undo_len(), 0);
        // `when` picks tools by the tool's or the command's name.
        let mut h = hook("w", EventKind::ToolBefore, "overview");
        h.when = Some("target.*".to_owned());
        assert!(h.follows(&crate::events::tool_before(
            "target_create",
            "c",
            &Call::new("target.create")
        )));
        assert!(!h.follows(&ev));
        h.when = Some("over*".to_owned());
        assert!(h.follows(&ev));
    }

    #[test]
    fn hook_add_refuses_open_import_ai_mcp_hook() {
        for run in [
            "open path=x.ostation",
            "import path=part.stl",
            "station.new",
            "recent.open n=1",
            "backup.restore path=a.osbackup to=b",
            "ai.usage",
            "mcp.mode mode=auto",
            "hook.list",
            "measure.list; ai.chat.list",
        ] {
            let h = hook("bad", EventKind::StationSaved, run);
            let e = check(&h).unwrap_err();
            assert!(e.message.starts_with("a hook may not run "), "{run}: {e}");
        }
        // Unknown commands, arguments and words are refused in words.
        let e = check(&hook("x", EventKind::StationSaved, "nope")).unwrap_err();
        assert!(e.message.contains("there is no command 'nope'"), "{e}");
        let e = check(&hook("x", EventKind::StationSaved, "find txt=a")).unwrap_err();
        assert!(e.message.contains("has no argument txt="), "{e}");
        let e = check(&hook("x", EventKind::StationSaved, "find text=${tool}")).unwrap_err();
        assert!(
            e.message.contains("${tool} is no word of station.saved"),
            "{e}"
        );
        assert!(e.message.contains("${path}"), "{e}");
        let e = check(&hook("x", EventKind::StationSaved, "  ")).unwrap_err();
        assert!(e.message.contains("holds no command"), "{e}");
        let mut w = hook("x", EventKind::StationSaved, "overview");
        w.when = Some("*".to_owned());
        assert!(check(&w).is_err());
        assert!(check(&hook("", EventKind::StationSaved, "overview")).is_err());
        assert!(
            check(&hook(
                "x",
                EventKind::StationSaved,
                "overview; measure.list"
            ))
            .is_ok()
        );
    }

    #[test]
    fn hook_add_refuses_selection_and_changed_events() {
        for kind in [EventKind::Selection, EventKind::Changed] {
            let e = check(&hook("noisy", kind, "overview")).unwrap_err();
            assert_eq!(e.message, TOO_OFTEN);
            // Neither is ever fired to hooks, whatever a file holds.
            let mut app = app_with(vec![hook("noisy", kind, "measure.list")]);
            let fired = crate::events::emit(&mut app, None, &Event::new(kind));
            assert!(fired.ran.is_empty());
        }
    }

    #[test]
    fn the_hooks_file_reads_back_and_a_bad_one_is_not_written_over() {
        let dir = scratch("file");
        let store = dir.join("hooks.json");
        // None yet: no hooks, no problem.
        let mut set = HookSet::load(store.clone());
        assert!(set.hooks().is_empty() && set.problem().is_none());
        let mut h = hook(
            "check",
            EventKind::ExportBefore,
            "program.check strict=true",
        );
        h.blocks = true;
        let mut w = hook("look", EventKind::ToolBefore, "overview");
        w.when = Some("target_*".to_owned());
        w.enabled = false;
        set.replace(vec![h.clone(), w.clone()]).unwrap();
        assert_eq!(HookSet::load(store.clone()).hooks(), [h.clone(), w]);
        // A file that cannot be read: no hooks, the reason, and nothing
        // written over it.
        std::fs::write(&store, "{ not json").unwrap();
        let mut bad = HookSet::load(store.clone());
        assert!(bad.hooks().is_empty());
        assert!(bad.problem().unwrap().contains("hooks.json"));
        let e = bad.replace(vec![h]).unwrap_err();
        assert!(e.contains("fix or remove it first"), "{e}");
        assert_eq!(std::fs::read_to_string(&store).unwrap(), "{ not json");
        // In memory: nothing is written anywhere.
        let mut mem = HookSet::in_memory();
        mem.replace(vec![hook("m", EventKind::StationSaved, "overview")])
            .unwrap();
        assert!(mem.store().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unshown_lines_are_capped_and_taken_once() {
        let mut set = HookSet::in_memory();
        let line = |i: usize| Ran {
            hook: format!("h{i}"),
            call: None,
            result: Ok(Outcome::default()),
        };
        set.keep_unshown((0..MAX_UNSHOWN + 5).map(line).collect());
        let taken = set.take_unshown();
        assert_eq!(taken.len(), MAX_UNSHOWN);
        assert_eq!(taken[0].hook, "h5");
        assert!(set.take_unshown().is_empty());
    }
}
