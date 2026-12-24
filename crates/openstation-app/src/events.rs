//! The one event bus (decision D14): the moments other parts of OpenStation
//! can follow. Today the user's hooks ([`crate::hooks`]) follow the first
//! five; extensions (`@on(...)` of the Python SDK) are to follow them all
//! through the same [`emit`], which is the single way in: every moment is
//! one call of `emit`, in the engine ([`crate::api::run_hooked`]), the tool
//! layer ([`crate::agent::call`]) and the window's own paths.
//!
//! UI-agnostic: no window type is named here. What an event carries are
//! words (`vars`): a hook's command line names them as `${name}`, and they
//! are filled in only inside the values of commands already read, never
//! as command text (the injection guard of [`crate::hooks`]).

use crate::api::{ApiError, Call, Outcome};
use crate::hook::AppAutomation;
use crate::settings::Settings;

/// A moment that can be followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    /// A station, a station file or a controller backup became what is
    /// open (`open`, `recent.open`, `station.new`, File menu, a backup read
    /// in the background).
    StationOpened,
    /// The station was saved to its file (`save`, File, Save).
    StationSaved,
    /// Something is about to be exported (`export.*`, the window's export
    /// windows): a hook may stop it.
    ExportBefore,
    /// A run of the program ended and was kept (station or backup; one that
    /// stopped on a program error too).
    SimulationFinished,
    /// An AI client (the built-in assistant, an MCP client) is about to
    /// call a tool: a hook may stop it.
    ToolBefore,
    /// The selection changed. Not hookable (it fires too often); for
    /// extensions.
    Selection,
    /// The station changed (a user's edit command). Not hookable; for
    /// extensions.
    Changed,
}

impl EventKind {
    /// Every kind, in the order the engine's ids are documented.
    pub const ALL: [Self; 7] = [
        Self::StationOpened,
        Self::StationSaved,
        Self::ExportBefore,
        Self::SimulationFinished,
        Self::ToolBefore,
        Self::Selection,
        Self::Changed,
    ];

    /// The engine's name of the event (`hook.add event=`).
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::StationOpened => "station.opened",
            Self::StationSaved => "station.saved",
            Self::ExportBefore => "export.before",
            Self::SimulationFinished => "simulation.finished",
            Self::ToolBefore => "tool.before",
            Self::Selection => "selection.changed",
            Self::Changed => "station.changed",
        }
    }

    /// The Python SDK's name of the event (`@on("opened")`), where the SDK
    /// has one (docs/plan/m8-s4-ext.md names `opened`, `saved`, `selection`,
    /// `simulated`, `changed`): the export and tool-call checks are hooks
    /// only.
    #[must_use]
    pub fn sdk_name(self) -> Option<&'static str> {
        match self {
            Self::StationOpened => Some("opened"),
            Self::StationSaved => Some("saved"),
            Self::SimulationFinished => Some("simulated"),
            Self::Selection => Some("selection"),
            Self::Changed => Some("changed"),
            Self::ExportBefore | Self::ToolBefore => None,
        }
    }

    /// A user's hook may follow it (the first five).
    #[must_use]
    pub fn hookable(self) -> bool {
        !matches!(self, Self::Selection | Self::Changed)
    }

    /// A hook marked `blocks` stops what follows when one of its commands
    /// fails.
    #[must_use]
    pub fn can_block(self) -> bool {
        matches!(self, Self::ExportBefore | Self::ToolBefore)
    }

    /// The words an event of this kind carries (`${name}` in a hook).
    #[must_use]
    pub fn vars(self) -> &'static [&'static str] {
        match self {
            Self::StationOpened => &["path", "source"],
            Self::StationSaved => &["path"],
            Self::ExportBefore => &["command", "path"],
            Self::SimulationFinished => &["ok", "cycle_s", "moves"],
            Self::ToolBefore => &["tool", "client", "args"],
            Self::Selection => &["names"],
            Self::Changed => &["command"],
        }
    }

    /// The kind of an engine id, case ignored.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|k| k.id().eq_ignore_ascii_case(id.trim()))
    }
}

/// One moment, with its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// What happened.
    pub kind: EventKind,
    /// Its words, by name ([`EventKind::vars`]).
    pub vars: Vec<(&'static str, String)>,
}

impl Event {
    /// An event with no words yet.
    #[must_use]
    pub fn new(kind: EventKind) -> Self {
        Self {
            kind,
            vars: Vec::new(),
        }
    }

    /// The event with one more word.
    #[must_use]
    pub fn with(mut self, key: &'static str, value: impl std::fmt::Display) -> Self {
        self.vars.push((key, value.to_string()));
        self
    }

    /// A word's value, when the event carries it.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

/// What the followers of an event decided.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Verdict {
    /// Go on.
    #[default]
    Go,
    /// Stop what was about to happen (only [`EventKind::can_block`]).
    Block {
        /// The hook that stopped it.
        hook: String,
        /// Why: the failed command and its refusal.
        why: String,
    },
}

/// One command a hook ran (or could not run).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// The hook's name.
    pub hook: String,
    /// The command, its `${vars}` filled in; `None` when the hook's run line
    /// could not be read.
    pub call: Option<Call>,
    /// What it did, or why not.
    pub result: Result<Outcome, ApiError>,
}

impl Ran {
    /// The Command line's line for it: `hook <name>: <command> - <said>`,
    /// the command with its secret values hidden.
    #[must_use]
    pub fn line(&self) -> String {
        let command = self
            .call
            .as_ref()
            .map_or_else(|| "(its run line)".to_owned(), Call::masked);
        let said = match &self.result {
            Ok(o) => o.message.clone(),
            Err(e) => format!("failed: {}", e.message),
        };
        format!("hook {}: {command} - {said}", self.hook)
    }
}

/// What an [`emit`] did: the verdict and every command run for it, in order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fired {
    /// Go on, or stop.
    pub verdict: Verdict,
    /// The commands the hooks ran.
    pub ran: Vec<Ran>,
}

/// Tell every follower of `ev`. The single entry of the bus: the user's
/// hooks for a hookable kind ([`crate::hooks::fire`]); extension handlers
/// are to be added here. A copy of the station made to try something
/// ([`AppAutomation::trial_copy`]) holds no hooks, so nothing done on it
/// fires anything.
pub fn emit(app: &mut AppAutomation, settings: Option<&mut Settings>, ev: &Event) -> Fired {
    if ev.kind.hookable() {
        crate::hooks::fire(app, settings, ev)
    } else {
        Fired::default()
    }
}

// ---- The events of the engine's commands -----------------------------------

/// The word `source` of a station opened from `path`: `backup` for a
/// controller backup (folder or `.tar`), `ostation` for a station file.
#[must_use]
pub fn source_of(path: &std::path::Path) -> &'static str {
    if crate::state::is_backup_path(path) {
        "backup"
    } else {
        "ostation"
    }
}

/// `station.opened` for what was opened from `path` (`None`: a new empty
/// station).
#[must_use]
pub fn opened(path: Option<&std::path::Path>) -> Event {
    let ev = Event::new(EventKind::StationOpened);
    match path {
        Some(p) => ev.with("path", p.display()).with("source", source_of(p)),
        None => ev.with("path", "").with("source", "new"),
    }
}

/// `station.saved` for a station saved to `path`.
#[must_use]
pub fn saved(path: &std::path::Path) -> Event {
    Event::new(EventKind::StationSaved).with("path", path.display())
}

/// `export.before` for the export `command` (`export.program` …) to `path`.
#[must_use]
pub fn export_before(command: &str, path: &str) -> Event {
    Event::new(EventKind::ExportBefore)
        .with("command", command)
        .with("path", path)
}

/// `simulation.finished` for a run's report: `ok` (no program error),
/// `cycle_s` (robot time, 3 decimals), `moves` (the moves executed).
#[must_use]
pub fn simulation_finished(report: &virtual_controller::exec::RunReport) -> Event {
    let moves = report
        .marks
        .iter()
        .filter(|m| m.speed_override.is_some())
        .count();
    Event::new(EventKind::SimulationFinished)
        .with("ok", report.error.is_none())
        .with("cycle_s", format!("{:.3}", report.cycle_time_s))
        .with("moves", moves)
}

/// `tool.before` for an AI client's tool call: the tool's name, the
/// client's name and the call as command text, secret values hidden.
#[must_use]
pub fn tool_before(tool: &str, client: &str, call: &Call) -> Event {
    let args = call
        .masked()
        .split_once(' ')
        .map(|(_, rest)| rest.to_owned())
        .unwrap_or_default();
    Event::new(EventKind::ToolBefore)
        .with("tool", tool)
        .with("client", client)
        .with("args", args)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn event_kinds_map_to_engine_ids_and_sdk_names() {
        let table: Vec<(&str, Option<&str>, bool, bool)> = EventKind::ALL
            .into_iter()
            .map(|k| (k.id(), k.sdk_name(), k.hookable(), k.can_block()))
            .collect();
        assert_eq!(
            table,
            [
                ("station.opened", Some("opened"), true, false),
                ("station.saved", Some("saved"), true, false),
                ("export.before", None, true, true),
                ("simulation.finished", Some("simulated"), true, false),
                ("tool.before", None, true, true),
                ("selection.changed", Some("selection"), false, false),
                ("station.changed", Some("changed"), false, false),
            ]
        );
        // m8-s4-ext's five SDK names are all there, each once.
        let mut sdk: Vec<&str> = EventKind::ALL
            .into_iter()
            .filter_map(EventKind::sdk_name)
            .collect();
        sdk.sort_unstable();
        assert_eq!(
            sdk,
            ["changed", "opened", "saved", "selection", "simulated"]
        );
        // Ids read back, case ignored; anything else is no event.
        for k in EventKind::ALL {
            assert_eq!(EventKind::from_id(k.id()), Some(k));
            assert_eq!(EventKind::from_id(&k.id().to_ascii_uppercase()), Some(k));
        }
        assert_eq!(EventKind::from_id("opened"), None);
        assert_eq!(EventKind::from_id(""), None);
        // Every event made here carries exactly the words its kind names.
        let p = std::path::Path::new("cell.ostation");
        for ev in [
            opened(Some(p)),
            opened(None),
            saved(p),
            export_before("export.program", "a.tar"),
            tool_before("overview", "test", &Call::new("overview")),
        ] {
            let keys: Vec<&str> = ev.vars.iter().map(|(k, _)| *k).collect();
            assert_eq!(keys, ev.kind.vars(), "{:?}", ev.kind);
        }
        assert_eq!(opened(None).get("source"), Some("new"));
        assert_eq!(opened(Some(p)).get("source"), Some("ostation"));
        assert_eq!(
            opened(Some(std::path::Path::new("Backup.tar"))).get("source"),
            Some("backup")
        );
    }

    #[test]
    fn a_tool_call_event_hides_secret_values() {
        let call = Call::new("ai.key")
            .with("provider", "x")
            .with("key", "sk-secret-1");
        let ev = tool_before("ai_key", "client", &call);
        assert_eq!(ev.get("args"), Some("provider=x key=••••"));
        assert!(!format!("{ev:?}").contains("sk-secret-1"));
    }

    #[test]
    fn a_ran_line_names_hook_command_and_outcome() {
        let ok = Ran {
            hook: "check".to_owned(),
            call: Some(Call::new("measure.list")),
            result: Ok(Outcome::say("2 kept measurements")),
        };
        assert_eq!(ok.line(), "hook check: measure.list - 2 kept measurements");
        let failed = Ran {
            hook: "check".to_owned(),
            call: None,
            result: Err(ApiError::new("line 1: a quote is not closed")),
        };
        assert_eq!(
            failed.line(),
            "hook check: (its run line) - failed: line 1: a quote is not closed"
        );
    }
}
