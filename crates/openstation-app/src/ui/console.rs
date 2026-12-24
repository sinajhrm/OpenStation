//! The Command line: the OpenStation API ([`crate::api`]) typed, with
//! completion, history and `help` — and the place where every command the
//! windows run is shown, so what a click did can be typed again or put in
//! a script (`run path=file.oscmd`).
//!
//! Besides the engine's commands it runs the window's own commands by
//! their shortcut ids (`view.top`, `edit.move_window`; `ui.` in front
//! when an engine command has the same name), `clear` and `run`.

use super::OpenStationApp;
use super::shell::{Command, fill};
use crate::api::{self, ApiError, Call, Ctx, Outcome};
use crate::i18n::{WorkText as W, tw};
use eframe::egui;

/// Lines kept in the log.
const MAX_LOG: usize = 400;

/// Where a local API request's answer goes (its JSON line).
pub(super) type ApiAnswer = Box<dyn FnOnce(String) + Send>;

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    /// A command as run (its text form).
    Command(String),
    /// What it did.
    Said(String),
    /// A row of a listing.
    Row(String),
    /// Why it did not run.
    Failed(String),
}

/// The Command line's state.
#[derive(Debug, Default)]
pub(super) struct ConsoleUi {
    /// Shown at the bottom of the window.
    pub open: bool,
    /// What is typed.
    pub(super) input: String,
    log: Vec<Line>,
    history: Vec<String>,
    /// Where Up/Down is in the history.
    back: Option<usize>,
    /// Put the keyboard in the input next frame.
    focus: bool,
    /// Commands waiting for a background task to finish.
    queue: std::collections::VecDeque<Call>,
}

impl ConsoleUi {
    /// Add a line, scrubbed of every registered secret
    /// ([`ai_core::secrets::Redactor`]): with a station or a backup open,
    /// whatever the line came from.
    fn push(&mut self, mut line: Line) {
        let (Line::Command(text) | Line::Said(text) | Line::Row(text) | Line::Failed(text)) =
            &mut line;
        if let std::borrow::Cow::Owned(clean) = ai_core::secrets::Redactor::scrub(text) {
            *text = clean;
        }
        self.log.push(line);
        if self.log.len() > MAX_LOG {
            let extra = self.log.len() - MAX_LOG;
            self.log.drain(..extra);
        }
    }

    fn record(&mut self, call: &Call, result: &Result<Outcome, ApiError>) {
        self.push(Line::Command(call.masked()));
        match result {
            Ok(o) => {
                if !o.message.is_empty() {
                    self.push(Line::Said(o.message.clone()));
                }
                for r in &o.rows {
                    self.push(Line::Row(r.clone()));
                }
            }
            Err(e) => self.push(Line::Failed(e.message.clone())),
        }
    }

    /// A command one of the user's hooks ran: `hook <name>: <command> -
    /// <said>`, in red when it failed.
    pub(super) fn hook_line(&mut self, ran: &crate::events::Ran) {
        let line = ran.line();
        self.push(if ran.result.is_ok() {
            Line::Said(line)
        } else {
            Line::Failed(line)
        });
    }

    /// Every line of the log, oldest first, as shown (without the marks in
    /// front).
    pub(super) fn lines(&self) -> Vec<String> {
        self.log
            .iter()
            .map(|l| match l {
                Line::Command(t) | Line::Said(t) | Line::Row(t) | Line::Failed(t) => t.clone(),
            })
            .collect()
    }

    /// Commands wait for a background task to finish (they run then).
    pub(super) fn waiting(&self) -> bool {
        !self.queue.is_empty()
    }

    /// This call waits in the queue (REL-a5: an answered `sample.open`).
    pub(super) fn queued(&self, call: &Call) -> bool {
        self.queue.contains(call)
    }

    /// The commands the log shows, oldest first, as run (their text form).
    pub(super) fn commands(&self) -> Vec<String> {
        self.log
            .iter()
            .filter_map(|l| match l {
                Line::Command(c) => Some(c.clone()),
                _ => None,
            })
            .collect()
    }

    /// Open it with the keyboard in the input.
    pub(super) fn show(&mut self) {
        self.open = true;
        self.focus = true;
    }
}

/// A window command by its shortcut id (`ui.` in front allowed).
fn window_command(name: &str) -> Option<Command> {
    let id = name.strip_prefix("ui.").unwrap_or(name);
    super::keys::ALL
        .iter()
        .copied()
        .find(|c| c.id().eq_ignore_ascii_case(id))
}

impl OpenStationApp {
    /// Run a command as the windows do: through the engine, shown in the
    /// Command line, its sentence in the status bar. Opening, a new
    /// station and simulating go through the window's own paths (they
    /// reset views, run in the background and play back).
    pub(super) fn run_call(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        // An opacity or colour drag still waiting to be written comes
        // first, so the Command line keeps the order things happened in.
        self.finish_display_drag();
        // A key kept or forgotten: the key store is asked in the background
        // (`start_key_store_call` writes the call's log lines and shows its
        // end); the answer now is that it started.
        if api::key_store_in_background(call) {
            return self
                .start_key_store_call(call, Box::new(|_, _| {}))
                .map(|()| Outcome::say(self.status.clone()));
        }
        // The window's own run of a program: `simulate` of main at 100 %,
        // with nothing to write and nothing to answer but the run. A run
        // that writes its log or report, or whose program may stop with an
        // error, is the engine's run, as one at another speed is: its files
        // and its answer are there when the call returns.
        let window_run = |c: &Call| {
            c.get("speed").is_none()
                && c.get("log").is_none()
                && c.get("report").is_none()
                && c.get("allow_failure").is_none()
                && c.get("entry")
                    .is_none_or(|e| e.eq_ignore_ascii_case("main"))
        };
        let name = call.name.to_ascii_lowercase();
        // A bundled sample replaces what is open, as `open` does: unsaved
        // work is asked about first, and the call runs (through the engine,
        // which writes its log lines) after the answer. A call the engine
        // refuses is refused at once, without the question; a call whose
        // question was answered (it may have waited in the queue) does not
        // ask again (REL-a5).
        if name == "sample.open"
            && api::check_call(call).is_ok()
            && !self.take_sample_answer(call)
            && self.ask_first(super::guard::Pending::Call(call.clone()))
        {
            self.status = tw(W::WelcomeAsks).to_owned();
            let result = Ok(Outcome::say(self.status.clone()));
            self.console.record(call, &result);
            return result;
        }
        // The branches that run a command's parts here and not through the
        // engine's `run`: the engine's refusals come first (an unknown
        // argument, a missing value) and its log lines are written here,
        // each call once.
        let own = matches!(name.as_str(), "open" | "recent.open")
            || super::assistant::WINDOW_COMMANDS.contains(&name.as_str())
            || (name == "simulate" && window_run(call));
        if own {
            api::log_call(call);
            if let Err(e) = api::check_call(call) {
                api::log_failure(call, &e);
                let result = Err(e);
                self.after_call(call, &result);
                return result;
            }
        }
        // What the user's hooks ran around an engine command (the engine's
        // branch below), and what the window's own paths fire while the
        // command runs: shown after the command's own lines.
        let mut hook_runs = Vec::new();
        let mut in_background = false;
        self.hooks_call_started();
        let result = match name.as_str() {
            "open" => match call.get("path") {
                Some(p) => self.open_in_window(std::path::Path::new(p)),
                None => Err(ApiError::new("open needs path=…")),
            },
            // Open recent opens as `open` does here; which file, and a file
            // that is gone, are the engine's (`recent.open`).
            "recent.open" => {
                crate::api::recent_path_to_open(&mut self.automation.recent, call.get("n"))
                    .and_then(|path| self.open_in_window(&path))
            }
            n if super::assistant::WINDOW_COMMANDS.contains(&n) => self.assistant_call(call),
            // Install and Update of Python for extensions ask with a card,
            // then run in the background (M8-4a1).
            _ if api::is_python_setup(call) => match self.ext_python_in_window(call) {
                // Gone to the background: shown when it ends.
                Ok(None) => {
                    in_background = true;
                    Ok(Outcome::say(self.status.clone()))
                }
                Ok(Some(o)) => Ok(o),
                Err(e) => Err(e),
            },
            // Runs of Python extensions work in the background (M8-4a2-1):
            // the branch writes the call's log lines itself.
            _ if api::ext_runs_in_background(call) => match self.ext_call_in_window(call) {
                Ok(None) => {
                    in_background = true;
                    Ok(Outcome::say(self.status.clone()))
                }
                Ok(Some(o)) => Ok(o),
                Err(e) => Err(e),
            },
            // (A run at a speed override of its own, or one that writes its
            // files, goes through the engine: the window's Simulate runs at
            // 100 % and writes none.)
            "simulate" if window_run(call) => {
                // The window's own run; a station's run is then checked for
                // collisions in the background unless `collisions=false`
                // (an opened backup's runs are not checked by themselves).
                match crate::api::collision_check_after_run(call) {
                    Ok(check) => {
                        if self.automation.state.cell.is_none() {
                            self.run_station_simulation(check);
                        } else {
                            let ctx = self.egui.clone();
                            self.run_command(&ctx, Command::Simulate);
                        }
                        Ok(Outcome::say(self.status.clone()))
                    }
                    Err(e) => Err(e),
                }
            }
            // Any other run of a station (a speed of its own, files to
            // write, a program error allowed): the engine's
            // run without its collision check, which follows in the
            // background as after the window's own runs, never on the
            // window's thread inside the call.
            "simulate" if self.automation.state.cell.is_none() => {
                let (result, check) = self.engine_station_run(call);
                if check {
                    self.check_after_station_run(true);
                }
                result
            }
            // The engine's run, with the user's hooks around it (an export
            // a blocking hook stops is not run). The branches above are
            // the window's own paths: each fires its moment itself
            // (`open` when the station is replaced, a run when it is kept),
            // so nothing fires twice.
            _ => {
                let mut ctx = Ctx {
                    app: &mut self.automation,
                    settings: Some(&mut self.settings),
                };
                let (result, ran) = api::run_hooked_parts(&mut ctx, call);
                hook_runs = ran;
                result
            }
        };
        if in_background {
            self.hooks_call_done();
            return result;
        }
        if own && let Err(e) = &result {
            api::log_failure(call, e);
        }
        self.after_call(call, &result);
        self.after_hook_runs(hook_runs);
        self.hooks_call_done();
        result
    }

    /// `open` and `recent.open` in the window: opened its own way, the
    /// status bar's sentence the answer. A file that failed to load at once
    /// is refused with that sentence, as the engine refuses it headless; a
    /// read started in the background (or the unsaved-work question)
    /// answers with what the status bar says now.
    fn open_in_window(&mut self, path: &std::path::Path) -> Result<Outcome, ApiError> {
        if self.open_any(path) {
            Ok(Outcome::say(self.status.clone()))
        } else {
            Err(ApiError::new(self.status.clone()))
        }
    }

    /// After a command ran (here or in the background): shown in the
    /// Command line, its sentence in the status bar, the views follow.
    pub(super) fn after_call(&mut self, call: &Call, result: &Result<Outcome, ApiError>) {
        self.console.record(call, result);
        match result {
            Ok(o) => {
                if o.reloaded {
                    self.reset_after_load();
                    self.cell_ui = super::cell::CellUi::default();
                }
                // The first run (REL-a5): a sample opened, the welcome
                // card's preference set.
                if call.name.eq_ignore_ascii_case("sample.open") {
                    self.after_sample_open(call);
                } else if call.name.eq_ignore_ascii_case("welcome") {
                    self.after_welcome_call(call);
                }
                if !o.message.is_empty() {
                    self.status.clone_from(&o.message);
                }
                // Where the controller is, in the Controller tab's words
                // (the Command line keeps the engine's exact sentence).
                if let Some(worded) = self.controller_worded(&call.name, &o.message) {
                    self.status = worded;
                }
                // Only a command that may change something reloads the
                // backup's typed fields: playback, selection and views keep
                // RAPID typed but not applied (unknown names, the window's
                // own, are taken as changes).
                if let Some(cell) = self.automation.state.cell.as_ref() {
                    if api::find(&call.name).is_none_or(|s| s.edits) {
                        self.cell_ui.after_edit(&cell.build);
                    } else {
                        self.cell_ui.after_command(&cell.build);
                    }
                }
                // An import of an assembly selects every part it added: the
                // window focuses them, as after File ▸ Import.
                let assembly_imported = call.name.eq_ignore_ascii_case("import")
                    && self.automation.state.selection.is_multi();
                if call.name.starts_with("select") || assembly_imported {
                    self.focus_from_selection();
                }
                // What was hidden is no longer selected.
                if call.name.eq_ignore_ascii_case("object.hide") {
                    self.after_hide();
                }
                // The local API switched or moved: it starts again on its
                // port, or stops. MCP switched on or off: it follows.
                if call.name.eq_ignore_ascii_case("api.serve") {
                    self.restart_api();
                } else if call.name.starts_with("mcp.") {
                    self.sync_api();
                }
                // The skills the window keeps are read again after a
                // command that changed them.
                if super::aiskills::forgets_skills(&call.name) {
                    self.forget_skills();
                }
                // The Memory editors read the memory again after a command
                // that changed it (M8-5a2).
                if super::aimemory::changes_memory(&call.name) {
                    self.forget_memory_editors();
                }
                // Preferences, Hooks keeps a test's answer and clears its
                // form after a hook is added.
                if call.name.to_ascii_lowercase().starts_with("hook.") {
                    self.hooks_after_call(call, o);
                }
                // A backup written: its change report in the Export tab.
                if call.name.eq_ignore_ascii_case("export.backup") {
                    self.after_backup_export();
                }
                // What a paste made is selected; a copy also goes to the
                // system clipboard (not in verification runs).
                if call.name.eq_ignore_ascii_case("paste") {
                    let rows = o.rows.clone();
                    self.select_named(&rows);
                }
                // What Teach made is selected.
                if call.name.eq_ignore_ascii_case("path.teach") {
                    let rows = o.rows.clone();
                    self.after_teach(&rows);
                }
                if call.name.eq_ignore_ascii_case("copy")
                    && self.smoke == super::SmokeMode::Off
                    && let Some(clip) = self.automation.clip.as_ref()
                {
                    self.egui.copy_text(clip.text.clone());
                }
                // The Developer section: its status is read again; switched
                // on without a Python, the install card is offered (M8-4a1).
                if call.name.eq_ignore_ascii_case("dev.enable")
                    || call.name.eq_ignore_ascii_case("ext.python")
                {
                    self.ext_after_call(call);
                }
            }
            Err(e) => {
                self.status.clone_from(&e.message);
                // The refusal of a call with a word that is no command, or
                // no argument of its command, quotes that word: whatever
                // was typed there (a key pasted by mistake, perhaps). The
                // status bar shows it; the run's log does not keep it
                // (`log_status`), as the engine's own lines do not
                // (`api::log_failure`).
                if !call.words_known() {
                    self.vc.typed_status = Some(e.message.clone());
                }
            }
        }
    }

    /// Run what was typed: one or more commands (`;` between them).
    pub(super) fn run_console_text(&mut self, text: &str) {
        let calls = match api::parse_script(text) {
            Ok(c) => c,
            Err(e) => {
                self.console
                    .push(Line::Command(api::masked_line(text.trim())));
                self.console.push(Line::Failed(e.message));
                return;
            }
        };
        self.console.queue.extend(calls.into_iter().map(|(_, c)| c));
        self.drain_console_queue();
    }

    /// Run commands one after another, as typed ones run (a backup's long
    /// ones in the background, the rest waiting for them).
    pub(super) fn run_calls(&mut self, calls: Vec<Call>) {
        self.console.queue.extend(calls);
        self.drain_console_queue();
    }

    /// Run queued commands in order until one goes to the background
    /// (the rest wait for it: [`OpenStationApp::poll_tasks`] comes back
    /// here) or one fails (the rest are dropped).
    pub(super) fn drain_console_queue(&mut self) {
        while self.tasks.queue_busy().is_none()
            && let Some(call) = self.console.queue.pop_front()
        {
            let name = call.name.to_ascii_lowercase();
            if name == "clear" {
                self.console.log.clear();
            } else if name == "run" {
                self.run_script_file(&call);
            } else if name == "help" && call.get("name").is_none() {
                let _ = self.run_call(&call);
                let ids: Vec<&str> = super::keys::ALL.iter().map(|c| c.id()).collect();
                self.console
                    .push(Line::Said(fill_ids(tw(W::ConsoleWindowCommands), &ids)));
            } else if api::find(&name).is_none()
                && let Some(cmd) = window_command(&name)
            {
                self.console.push(Line::Command(call.masked()));
                let ctx = self.egui.clone();
                self.run_command(&ctx, cmd);
                let said = self.status.clone();
                self.console.push(Line::Said(said));
            } else if let Some(Err(_)) = self.run_call_maybe_background(&call) {
                self.console.queue.clear();
                // An answered `sample.open` dropped with the rest (REL-a5).
                self.forget_stale_sample_answer();
            }
        }
    }

    /// Start the local API (Preferences ▸ Automation); the status bar says
    /// where it listens or why it could not.
    pub(super) fn start_api(&mut self) {
        let ctx = self.egui.clone();
        let wake: std::sync::Arc<dyn Fn() + Send + Sync> =
            std::sync::Arc::new(move || ctx.request_repaint());
        self.api = None;
        // For the network guard: the local API, or MCP alone when only
        // that is on (they share the listener).
        let why = if self.settings.api_server() {
            netguard::Purpose::LocalApi
        } else {
            netguard::Purpose::McpHttp
        };
        match crate::server::Server::start(
            self.settings.api_port(),
            crate::server::default_file(),
            wake,
            why,
        ) {
            Ok(s) => {
                self.status = fill(tw(W::ApiStarted), &[&s.port()]);
                s.set_mcp(self.settings.mcp_server() || self.mcp_forced);
                self.api = Some(s);
                self.api_error = None;
            }
            Err(e) => {
                let why = e.to_string();
                let port = self.settings.api_port();
                self.status = fill(tw(W::ApiFailed), &[&port, &why]);
                self.api_error = Some(why);
            }
        }
    }

    /// Commands other programs sent (the local API): each runs as a typed
    /// one does — shown in the Command line, one undo step — and the
    /// client gets the outcome of the last, or the first failure.
    pub(super) fn serve_api(&mut self) {
        let mut waiting = Vec::new();
        if let Some(server) = self.api.as_ref() {
            while let Some(r) = server.try_next() {
                waiting.push(r);
            }
        }
        for request in waiting {
            let text = request.text.clone();
            self.serve_api_text(&text, Box::new(move |json| request.answer(json)));
            self.api_served += 1;
            self.api_last_t = self.egui.input(|i| i.time);
        }
    }

    /// One request of the local API: its commands in order, as typed ones
    /// run. A collision check runs in the background (as typed); the
    /// commands after it wait for it, and `answer` gets the JSON line when
    /// the last has run (at once when nothing went to the background).
    pub(super) fn serve_api_text(&mut self, text: &str, answer: ApiAnswer) {
        match api::parse_script(text) {
            Err(e) => answer(crate::server::reply_json(false, &e.message, &[])),
            Ok(calls) => {
                let calls: std::collections::VecDeque<Call> =
                    calls.into_iter().map(|(_, call)| call).collect();
                let done = crate::server::reply_json(true, "", &[]);
                self.continue_api(calls, done, false, answer);
            }
        }
    }

    /// The local API's commands left to run, `last` the answer so far;
    /// `ran` some command other than a collision check has run (the window
    /// then catches up with what it changed, once, at the end).
    fn continue_api(
        &mut self,
        mut calls: std::collections::VecDeque<Call>,
        mut last: String,
        mut ran: bool,
        answer: ApiAnswer,
    ) {
        let failed = |call: &Call, e: &ApiError| {
            crate::server::reply_json(false, &format!("{}: {}", call.name, e.message), &[])
        };
        while let Some(call) = calls.pop_front() {
            if api::collision_check_in_background(&call) {
                let asked = call.clone();
                let _ = self.collision_check_then(
                    &call,
                    Box::new(move |app: &mut OpenStationApp, r| match r {
                        Ok(o) => {
                            let last = crate::server::reply_json(true, &o.message, &o.rows);
                            app.continue_api(calls, last, ran, answer);
                        }
                        Err(e) => {
                            if ran {
                                app.after_change();
                            }
                            answer(failed(&asked, &e));
                        }
                    }),
                );
                return;
            }
            // A station backup command runs in the background too; a
            // restore may open another station, so the window catches up.
            if api::backup_in_background(&call) {
                let asked = call.clone();
                let _ = self.start_backup_call(
                    &call,
                    Box::new(move |app: &mut OpenStationApp, r| match r {
                        Ok(o) => {
                            let last = crate::server::reply_json(true, &o.message, &o.rows);
                            app.continue_api(calls, last, true, answer);
                        }
                        Err(e) => {
                            app.after_change();
                            answer(failed(&asked, &e));
                        }
                    }),
                );
                return;
            }
            // A key kept or forgotten: in the background too (the key store
            // may wait for its unlock dialog); the client is answered, and
            // the commands after it run, when it has ended.
            if api::key_store_in_background(&call) {
                let asked = call.clone();
                let _ = self.start_key_store_call(
                    &call,
                    Box::new(move |app: &mut OpenStationApp, r| match r {
                        Ok(o) => {
                            let last = crate::server::reply_json(true, &o.message, &o.rows);
                            app.continue_api(calls, last, ran, answer);
                        }
                        Err(e) => {
                            if ran {
                                app.after_change();
                            }
                            answer(failed(&asked, &e));
                        }
                    }),
                );
                return;
            }
            // Only a command that may change something makes the window
            // catch up (`after_change` puts the station's last run and its
            // collision report aside): a read keeps them, as `after_call`
            // has it (unknown names count as changes).
            ran = ran || api::find(&call.name).is_none_or(|s| s.edits);
            // The local API's callers are programs: source mode keeps away
            // from them here as in a `--serve` run (decision 2 of M8-6a1),
            // with the same sentence (`source::NOT_HERE`).
            let keep = std::mem::replace(&mut self.automation.source, crate::source::Place::Off);
            let result = self.run_call(&call);
            self.automation.source = keep;
            match result {
                Ok(o) => last = crate::server::reply_json(true, &o.message, &o.rows),
                Err(e) => {
                    last = failed(&call, &e);
                    break;
                }
            }
        }
        if ran {
            self.after_change();
        }
        answer(last);
    }

    /// A command that went to the background failed: the queued ones
    /// after it are dropped.
    pub(super) fn console_failed(&mut self) {
        self.console.queue.clear();
        // An answered `sample.open` dropped with the rest (REL-a5).
        self.forget_stale_sample_answer();
    }

    /// What a window run found (the perf orbit): a sentence and its rows in
    /// the Command line, as a command's outcome shows.
    pub(super) fn console_report(&mut self, said: &str, rows: &[String]) {
        self.console.push(Line::Said(said.to_owned()));
        for row in rows {
            self.console.push(Line::Row(row.clone()));
        }
    }

    /// `run path=file.oscmd`: every command of a script, stopping at the
    /// first that fails.
    fn run_script_file(&mut self, call: &Call) {
        self.console.push(Line::Command(call.masked()));
        let Some(path) = call.get("path") else {
            self.console
                .push(Line::Failed("run needs path=…".to_owned()));
            return;
        };
        match std::fs::read_to_string(path) {
            Ok(text) => self.run_console_text(&text),
            Err(e) => self.console.push(Line::Failed(format!("{path}: {e}"))),
        }
    }

    /// Focus what a `select` command selected.
    fn focus_from_selection(&mut self) {
        // Exactly what a box selection does: several things selected are
        // the multi-selection (Properties edits them all), one is focused.
        self.apply_selection_sync();
    }

    /// The Command line panel (bottom of the window).
    pub(super) fn console_panel(&mut self, ui: &mut egui::Ui) {
        let weak = ui.visuals().weak_text_color();
        let error = ui.visuals().error_fg_color;
        let accent = ui.visuals().selection.bg_fill;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tw(W::ConsoleTitle)).strong());
            ui.label(egui::RichText::new(tw(W::ConsoleHint)).small().color(weak));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("×")
                    .on_hover_text(tw(W::ConsoleClose))
                    .clicked()
                {
                    self.console.open = false;
                }
                if ui.small_button(tw(W::ConsoleClear)).clicked() {
                    self.console.log.clear();
                }
            });
        });
        egui::ScrollArea::vertical()
            .id_salt("console_log")
            .max_height(150.0)
            .min_scrolled_height(90.0)
            .stick_to_bottom(true)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for line in &self.console.log {
                    match line {
                        Line::Command(t) => {
                            ui.label(
                                egui::RichText::new(format!("> {t}"))
                                    .monospace()
                                    .color(accent.gamma_multiply(1.6)),
                            );
                        }
                        Line::Said(t) => {
                            ui.label(egui::RichText::new(format!("  {t}")).monospace());
                        }
                        Line::Row(t) => {
                            ui.label(
                                egui::RichText::new(format!("    {t}"))
                                    .monospace()
                                    .color(weak),
                            );
                        }
                        Line::Failed(t) => {
                            ui.label(
                                egui::RichText::new(format!("  {t}"))
                                    .monospace()
                                    .color(error),
                            );
                        }
                    }
                }
            });
        let completions = api::complete(&self.console.input);
        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.console.input)
                .id_salt("console_input")
                .font(egui::TextStyle::Monospace)
                .hint_text(tw(W::ConsoleInputHint))
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.console.focus) {
            resp.request_focus();
        }
        if !completions.is_empty() && resp.has_focus() {
            ui.label(
                egui::RichText::new(completions.join("   "))
                    .small()
                    .monospace()
                    .color(weak),
            );
        }
        if resp.has_focus() {
            let (tab, up, down) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                )
            });
            if tab && let Some(first) = completions.first() {
                let input = &mut self.console.input;
                let cut = input.rfind(char::is_whitespace).map_or(0, |i| i + 1);
                input.truncate(cut);
                input.push_str(first);
                if !first.ends_with('=') {
                    input.push(' ');
                }
            }
            let h = &self.console.history;
            if up && !h.is_empty() {
                let k = self
                    .console
                    .back
                    .map_or(h.len() - 1, |k| k.saturating_sub(1));
                self.console.back = Some(k);
                self.console.input.clone_from(&h[k.min(h.len() - 1)]);
            }
            if down && let Some(k) = self.console.back {
                if k + 1 < h.len() {
                    self.console.back = Some(k + 1);
                    self.console.input.clone_from(&h[k + 1]);
                } else {
                    self.console.back = None;
                    self.console.input.clear();
                }
            }
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let text = std::mem::take(&mut self.console.input);
            if !text.trim().is_empty() {
                if self.console.history.last() != Some(&text) {
                    self.console.history.push(api::masked_line(&text));
                }
                self.console.back = None;
                self.run_console_text(&text);
            }
            self.console.focus = true;
        }
    }
}

/// The window's command ids after a sentence.
fn fill_ids(sentence: &str, ids: &[&str]) -> String {
    format!("{sentence} {}", ids.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_commands_are_found_by_their_ids() {
        assert_eq!(
            window_command("view.top").map(Command::id),
            Some("view.top")
        );
        assert_eq!(
            window_command("ui.path.new").map(Command::id),
            Some("path.new")
        );
        assert!(window_command("nothing.here").is_none());
    }
}
