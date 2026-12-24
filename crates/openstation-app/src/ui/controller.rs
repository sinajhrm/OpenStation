//! The Controller tab: OpenStation's virtual controller — what is loaded
//! (RobotWare, robot, task, program), its state as the controller's host
//! shows it (execution, program and motion pointer, virtual time, operating
//! mode, motors, speed override, pace), the buttons that act on it, the
//! watch, the execution log, and the event log of everything the
//! application reported.
//!
//! Every button runs a `controller.*` engine command through the window's
//! command path ([`OpenStationApp::run_call`]): what a click did can be
//! typed again or put in a script. Nothing of the controller's state is
//! kept here: each frame reads it from the host
//! ([`crate::controller_host::ControllerHandle`]), the same for a station,
//! an opened backup and a station file that links one. While the program
//! runs, the robot in the 3D view stands where the controller has it, and
//! a run that ends becomes the last run, listed in the Simulations manager.
//!
//! These are the states of OpenStation's own virtual controller, not of a
//! real one (the connection to a real controller is milestone M6).

use super::OpenStationApp;
use super::kit;
use super::shell::fill;
use crate::api::Call;
use crate::i18n::{WorkText as W, tw};
use crate::workflow::RapidStatus;
use controller_api::{ControllerState, ExecState, OperatingMode, PointerPos, StopCause};
use eframe::egui;
use virtual_controller::controller::Pace;

/// A controller action from the ribbon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VcAct {
    Restart,
    Motors,
    Mode,
    Start,
    Stop,
    Step,
    PpToMain,
    ClearLog,
    Io,
}

/// One line of the event log.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct VcEvent {
    /// Seconds since the application started.
    pub at_s: f64,
    pub text: String,
    pub warn: bool,
}

/// The Controller tab's own state: what is typed and the event log. The
/// controller's state is its host's, read every frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct VcState {
    pub events: Vec<VcEvent>,
    /// The status line last logged.
    pub last_status: String,
    /// A status line that quotes a word typed where a command's or an
    /// argument's name belongs (the refusal of such a line): the status
    /// bar and the event log here show it, the run's log does not keep it
    /// (it is whatever was typed: a key pasted by mistake, perhaps).
    pub typed_status: Option<String>,
    /// The RobotWare field as typed (a station's; a backup's is read-only).
    pub rw_text: String,
    /// The station's RobotWare the field was last filled from: when the
    /// station's changes (undo, another station) the field follows it.
    pub rw_from: String,
    /// Why the last Apply was refused, until the next one.
    pub rw_error: Option<String>,
    /// The speed slider while it is dragged: the override is set once,
    /// when the slider is let go.
    speed_drag: Option<f64>,
    /// The name typed into the Watch card.
    pub watch_name: String,
    /// The SHA-256 of the execution log last asked for, with the
    /// controller's count of starts and the number of records the log had
    /// then: shown while both are still the same (a later run of the same
    /// length, after a load, a restart or another start, is another log).
    log_hash: Option<(u64, usize, String)>,
    /// The robot's joints the host showed at the last frame: when they
    /// change (a step done between two frames, a stop, a restart) the
    /// robot follows them, also when no frame saw the program run.
    host_joints: Option<[f64; 6]>,
}

/// What the ribbon's Controller buttons show: the controller's state, or
/// a fresh controller's when none is made yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ControllerShown {
    pub running: bool,
    pub motors_on: bool,
    pub mode: OperatingMode,
}

/// The speed override presets (fact 15 of the services brief has 25, 50
/// and 100 % on the FlexPendant; 75 % is OpenStation's).
const SPEED_PRESETS: [u8; 4] = [25, 50, 75, 100];

/// The paces offered, robot seconds per second (`None`: as fast as it can
/// be computed).
const PACES: [(Option<f64>, &str); 7] = [
    (Some(0.1), "0.1x"),
    (Some(0.25), "0.25x"),
    (Some(0.5), "0.5x"),
    (Some(1.0), "1x"),
    (Some(2.0), "2x"),
    (Some(4.0), "4x"),
    (None, ""),
];

/// Words in a status line that make its log entry a warning.
fn is_warning(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    [
        "fail",
        "refused",
        "error",
        "cannot",
        "not reached",
        "out of reach",
        "stopped",
    ]
    .iter()
    .any(|w| t.contains(w))
}

/// The id of the Controller card's RobotWare field: fixed, so the field
/// keeps its cursor wherever the card is docked (and tests can type into it).
pub(super) fn robotware_field() -> egui::Id {
    egui::Id::unique("vc_robotware")
}

/// The status line as the run's log keeps it when it holds `typed` (the
/// refusal of a line with a typed word where a name belongs): that text
/// replaced by a fixed sentence. `None` when it does not hold it.
fn logged_status(status: &str, typed: Option<&str>) -> Option<String> {
    let typed = typed.filter(|t| !t.is_empty() && status.contains(t))?;
    let fixed = format!("a typed line {}", crate::api::REFUSED_WORD);
    Some(status.replace(typed, &fixed))
}

/// The id of the Watch card's name field.
pub(super) fn watch_field() -> egui::Id {
    egui::Id::unique("vc_watch_name")
}

fn clock(at_s: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let s = at_s.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// The label of an operating mode (the ribbon's button).
pub(super) fn mode_label(mode: OperatingMode) -> &'static str {
    match mode {
        OperatingMode::ManualReduced => tw(W::BtnManual),
        OperatingMode::ManualFull => tw(W::BtnManualFull),
        _ => tw(W::BtnAuto),
    }
}

/// The word of an operating mode in `controller.opmode mode=`.
fn mode_word(mode: OperatingMode) -> &'static str {
    match mode {
        OperatingMode::ManualReduced => "manual",
        OperatingMode::ManualFull => "manual-full",
        _ => "auto",
    }
}

/// The mode after `mode`, as the ribbon's button goes round them.
fn next_mode(mode: OperatingMode) -> OperatingMode {
    match mode {
        OperatingMode::Auto => OperatingMode::ManualReduced,
        OperatingMode::ManualReduced => OperatingMode::ManualFull,
        _ => OperatingMode::Auto,
    }
}

/// Why the program is not running, in the tab's words.
fn standing(state: &ControllerState) -> String {
    if state.exec == ExecState::Running {
        return tw(W::VcRunning).to_owned();
    }
    match &state.cause {
        None => tw(W::VcNotStarted).to_owned(),
        Some(StopCause::StepDone) => tw(W::VcStepDone).to_owned(),
        Some(StopCause::ProgramEnd) => tw(W::VcEnded).to_owned(),
        Some(StopCause::Error(why)) => fill(tw(W::VcEndedError), &[why]),
        Some(StopCause::Instruction) => tw(W::VcStoppedInstr).to_owned(),
        Some(StopCause::Cycle) => tw(W::VcStoppedCycle).to_owned(),
        Some(_) => tw(W::VcStoppedUser).to_owned(),
    }
}

/// A pointer as `Module:line in Routine`.
fn pointer_text(p: Option<&PointerPos>) -> String {
    match p {
        Some(p) => format!("{}:{} in {}", p.module, p.begin.0, p.routine),
        None => tw(W::VcNone).to_owned(),
    }
}

/// Where the controller is, in the Controller tab's words: why it stands
/// (or that it runs), the virtual time to the millisecond and the program
/// pointer as `Module:line in Routine`.
fn window_sentence(state: &ControllerState) -> String {
    if !state.loaded {
        return tw(W::VcNoProgram).to_owned();
    }
    fill(
        tw(W::VcWhere),
        &[
            &standing(state),
            &format!("{:.3}", state.virtual_time_s.unwrap_or(0.0)),
            &pointer_text(state.program_pointer.as_ref()),
        ],
    )
}

/// The commands whose answer ends with where the controller is (the
/// engine's sentence: `<what> — <state> at <seconds, six decimals> s,
/// program pointer <Module:line:column in Routine>`).
const SAYS_WHERE: [&str; 10] = [
    "controller.load",
    "controller.restart",
    "controller.start",
    "controller.stop",
    "controller.pp",
    "controller.speed",
    "controller.motors",
    "controller.opmode",
    "controller.pace",
    "io.force",
];

/// The status line of a command that says where the controller is, in the
/// window's words: what it did as the engine says it, then where the
/// controller is now as the Controller tab shows it
/// ([`window_sentence`]). The engine's own sentence, with six decimals and
/// the column, stays what scripts and AI clients read (and what the
/// Command line shows). `None` for any other command.
pub(super) fn worded_status(name: &str, message: &str, state: &ControllerState) -> Option<String> {
    let name = name.to_ascii_lowercase();
    if name == "controller.state" {
        return Some(window_sentence(state));
    }
    if !SAYS_WHERE.contains(&name.as_str()) {
        return None;
    }
    let (what, _) = message.split_once(" — ")?;
    Some(format!("{what} — {}", window_sentence(state)))
}

/// The index in [`PACES`] of `pace` (`u8::MAX` for none of them).
fn pace_index(pace: Option<Pace>) -> u8 {
    let found = PACES.iter().position(|(rate, _)| match (pace, rate) {
        (Some(Pace::Max), None) => true,
        (Some(Pace::RealTime(r)), Some(want)) => (r - want).abs() < 1e-9,
        _ => false,
    });
    found.and_then(|i| u8::try_from(i).ok()).unwrap_or(u8::MAX)
}

impl OpenStationApp {
    /// The controller, when a `controller.*` command has made it.
    fn vc_handle(&self) -> Option<crate::controller_host::ControllerHandle> {
        self.automation.controller.handle().cloned()
    }

    /// The status line of a command that ran in the window, when it says
    /// where the controller is: in the tab's words ([`worded_status`]).
    pub(super) fn controller_worded(&self, name: &str, message: &str) -> Option<String> {
        let handle = self.vc_handle()?;
        worded_status(name, message, &handle.state())
    }

    /// What the ribbon's Controller buttons show.
    pub(super) fn controller_shown(&self) -> ControllerShown {
        match self.vc_handle().map(|h| h.state()) {
            Some(s) => ControllerShown {
                running: s.exec == ExecState::Running,
                motors_on: s.motors_on,
                mode: s.operating_mode,
            },
            // A controller is made with its motors on, in Auto.
            None => ControllerShown {
                running: false,
                motors_on: true,
                mode: OperatingMode::Auto,
            },
        }
    }

    /// Once per frame: a new status line goes into the event log.
    pub(super) fn log_status(&mut self, ctx: &egui::Context) {
        if self.status != self.vc.last_status {
            self.vc.last_status.clone_from(&self.status);
            // The refusal of a line with a typed word where a name belongs
            // (`after_call` marked it): shown, never written. It stays
            // marked while the status line still holds it (something added
            // to the line keeps it there), and the log gets the line with a
            // fixed sentence in its place.
            let typed = logged_status(&self.status, self.vc.typed_status.as_deref());
            if typed.is_none() {
                self.vc.typed_status = None;
            }
            if !self.status.trim().is_empty() {
                let at_s = ctx.input(|i| i.time);
                let warn = is_warning(&self.status);
                // The run's log keeps every status line too (redacted).
                if let Some(line) = typed {
                    log::warn!(target: "status", "{line}");
                } else if warn {
                    log::warn!(target: "status", "{}", self.status);
                } else {
                    log::info!(target: "status", "{}", self.status);
                }
                self.vc.events.push(VcEvent {
                    at_s,
                    warn,
                    text: self.status.clone(),
                });
                if self.vc.events.len() > 500 {
                    self.vc.events.remove(0);
                }
            }
        }
    }

    /// Write one line into the event log (a warning when `warn`), as a
    /// status line goes there: what a collision check found, event by event.
    /// The run's log keeps it as it keeps a status line (the same target:
    /// redacted, and left out of a diagnostics bundle without names, since
    /// it names bodies).
    pub(super) fn log_line(&mut self, ctx: &egui::Context, text: &str, warn: bool) {
        if text.trim().is_empty() {
            return;
        }
        if warn {
            log::warn!(target: "status", "{text}");
        } else {
            log::info!(target: "status", "{text}");
        }
        let at_s = ctx.input(|i| i.time);
        self.vc.events.push(VcEvent {
            at_s,
            warn,
            text: text.to_owned(),
        });
        if self.vc.events.len() > 500 {
            self.vc.events.remove(0);
        }
    }

    /// Once per frame: the live run. While the controller's program runs
    /// the robot stands where the controller has it (its host's joints:
    /// to the bit what the finished run's playback shows at that time) and
    /// the window keeps drawing; when the host's joints changed since the
    /// last frame without a frame seeing the program run (a step that
    /// started and ended between two frames, a stop, a restart) the robot
    /// follows them too, while what is loaded is the open program. A run
    /// that ended becomes the last run.
    ///
    /// A frame reads the host's view (the state, the joints) and nothing
    /// that grows with the run: the report of a run is taken once, when
    /// it has ended, and the open program's hash is computed only at a
    /// frame whose joints changed while no program runs.
    pub(super) fn controller_tick(&mut self, ctx: &egui::Context) {
        let Some(handle) = self.vc_handle() else {
            self.vc.host_joints = None;
            return;
        };
        let running = handle.state().exec == ExecState::Running;
        let joints = handle.joints_rad();
        let moved = self.vc.host_joints != Some(joints);
        self.vc.host_joints = Some(joints);
        if running || (moved && self.vc_loaded_is_open(&handle)) {
            let state = &mut self.automation.state;
            if let Some(robot) = state.robot.as_mut()
                && robot.joints != joints
            {
                robot.set_joints(&mut state.station, joints);
            }
            // One robot: a run played back gives way to the live one.
            self.automation.playback.playing = false;
            if running {
                ctx.request_repaint();
            }
        }
        if let Some(ended) = crate::api::take_ended_run(&self.automation, &handle) {
            let end = ended.sim.report.cycle_time_s.max(0.0);
            let label = fill(tw(W::VcRunLabel), &[&ended.entry]);
            let rate = self.automation.playback.rate;
            self.install_run(label, ended.sim, ended.insights, rate, true);
            // The robot stands where the run ended: playback at its end.
            self.automation.playback.playing = false;
            self.automation.playback.t = end;
            self.apply_playback();
            self.status = fill(tw(W::VcLiveEnded), &[&ended.entry, &format!("{end:.2}")]);
        }
    }

    /// The open source was replaced (another station or backup opened): a
    /// program still running on the controller is the old source's, so it
    /// is stopped (`controller.stop`, shown in the Command line), and the
    /// robot of the new source no longer follows the controller (the frame
    /// checks that what is loaded is the open program). Its run is not
    /// kept as the new source's last run (the frame checks the source of
    /// an ended run).
    pub(super) fn controller_source_replaced(&mut self) {
        if self.controller_shown().running {
            self.vc_call(&Call::new("controller.stop"));
        }
    }

    /// Run a `controller.*` command as every window command runs; true
    /// when it was taken.
    fn vc_call(&mut self, call: &Call) -> bool {
        self.run_call(call).is_ok()
    }

    /// The open program has to be loaded before it can run: nothing is
    /// loaded, or what is loaded is no longer the open program (another
    /// source was opened, the program was edited). A running program is
    /// never loaded over.
    fn vc_needs_load(&self) -> bool {
        let Some(handle) = self.vc_handle() else {
            return true;
        };
        if handle.state().exec == ExecState::Running {
            return false;
        }
        !self.vc_loaded_is_open(&handle)
    }

    /// What the controller holds is the open program: loaded from the
    /// same kind of source (a backup or the station) with the same text.
    fn vc_loaded_is_open(&self, handle: &crate::controller_host::ControllerHandle) -> bool {
        handle.state().loaded
            && handle.source().is_some_and(|source| {
                source.backup == self.automation.state.cell.is_some()
                    && crate::vcbuild::open_source_hash(&self.automation.state) == Some(source.hash)
            })
    }

    /// `controller.load` first when the open program has to be loaded;
    /// false when that was refused.
    pub(super) fn vc_ensure_loaded(&mut self) -> bool {
        !self.vc_needs_load() || self.vc_call(&Call::new("controller.load"))
    }

    /// Start, or one step (`step`: the word of `controller.start step=`),
    /// loading the open program first when it has to be.
    pub(super) fn vc_start(&mut self, step: Option<&str>) {
        if !self.vc_ensure_loaded() {
            return;
        }
        let mut call = Call::new("controller.start");
        if let Some(step) = step {
            call = call.with("step", step);
        }
        self.vc_call(&call);
    }

    /// The program pointer to a routine (`None`: main).
    fn vc_pp(&mut self, routine: Option<&str>) {
        if !self.vc_ensure_loaded() {
            return;
        }
        let mut call = Call::new("controller.pp");
        if let Some(routine) = routine {
            call = call.with("to", routine);
        }
        self.vc_call(&call);
    }

    /// Watch `name` (program data), loading the open program first when it
    /// has to be.
    pub(super) fn vc_watch(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() || !self.vc_ensure_loaded() {
            return;
        }
        self.vc_call(&Call::new("controller.watch").with("add", name));
    }

    /// The routines the program pointer can be put on.
    fn pp_choices(&self) -> Vec<String> {
        let state = &self.automation.state;
        match state.cell.as_ref() {
            Some(cell) => cell
                .build
                .routines
                .iter()
                .filter(|r| r.runnable)
                .map(|r| r.name.clone())
                .collect(),
            None => std::iter::once("main".to_owned())
                .chain(state.program.paths.iter().map(|p| p.name.clone()))
                .collect(),
        }
    }

    /// Do what a Controller button asks.
    pub(super) fn controller_act(&mut self, _ctx: &egui::Context, act: VcAct) {
        match act {
            VcAct::Restart => {
                // Nothing loaded yet: loading is the restart.
                let loaded = self.vc_handle().is_some_and(|h| h.state().loaded);
                let name = if loaded {
                    "controller.restart"
                } else {
                    "controller.load"
                };
                self.vc_call(&Call::new(name));
            }
            VcAct::Motors => {
                let on = !self.controller_shown().motors_on;
                self.vc_call(&Call::new("controller.motors").with("on", on.to_string()));
            }
            VcAct::Mode => {
                let mode = next_mode(self.controller_shown().mode);
                self.vc_call(&Call::new("controller.opmode").with("mode", mode_word(mode)));
            }
            VcAct::Start => self.vc_start(None),
            VcAct::Step => self.vc_start(Some("into")),
            VcAct::Stop => {
                if self.controller_shown().running {
                    self.vc_call(&Call::new("controller.stop"));
                } else if self.automation.playback.playing {
                    // No program runs: Stop pauses the run played back.
                    self.vc_call(&Call::new("playback.pause"));
                }
            }
            VcAct::PpToMain => self.vc_pp(None),
            VcAct::ClearLog => {
                self.vc.events.clear();
                self.vc.last_status.clone_from(&self.status);
            }
            // The I/O tab, for a station and an opened backup alike.
            VcAct::Io => self.show_io_tab(),
        }
    }

    /// Apply the RobotWare field through the engine (`station.robotware`):
    /// a refusal stays under the field until the next Apply. Once taken the
    /// field shows the station's RobotWare as stored, also when the typed
    /// text was the same release spelled another way ("already …"), so the
    /// field and the Apply button never stay on a spelling the station
    /// does not hold.
    fn apply_robotware(&mut self) {
        let call =
            crate::api::Call::new("station.robotware").with("version", self.vc.rw_text.trim());
        match self.run_call(&call) {
            Ok(_) => {
                self.vc.rw_error = None;
                let now = &self.automation.state.program.robotware;
                self.vc.rw_text.clone_from(now);
                self.vc.rw_from.clone_from(now);
            }
            Err(e) => self.vc.rw_error = Some(e.message),
        }
    }

    /// Export the execution log to a file the user picks.
    fn vc_export_log(&mut self) {
        // Verification runs open no dialog.
        if self.smoke != super::SmokeMode::Off {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .set_title(tw(W::VcExecLogDialog))
            .add_filter(tw(W::VcExecLogFilter), &["txt", "log"])
            .set_file_name("execution-log.txt")
            .save_file()
        else {
            return;
        };
        self.vc_call(
            &Call::new("controller.execlog.export").with("path", path.display().to_string()),
        );
    }

    /// Copy the execution log (`controller.execlog`) to the clipboard.
    ///
    /// The command runs through the engine as every window command does
    /// (its refusals and log lines are `api::run`'s), but the Command line
    /// shows the command and its sentence without the log's rows: a long
    /// run's log would fill its history (and cost a scrub per row on the
    /// window's thread) for text that goes to the clipboard.
    fn vc_copy_log(&mut self) {
        self.finish_display_drag();
        let call = Call::new("controller.execlog");
        let result = {
            let mut ctx = crate::api::Ctx {
                app: &mut self.automation,
                settings: Some(&mut self.settings),
            };
            crate::api::run(&mut ctx, &call)
        };
        let (rows, shown) = match result {
            Ok(mut out) => (std::mem::take(&mut out.rows), Ok(out)),
            Err(e) => (Vec::new(), Err(e)),
        };
        let copied = shown.is_ok();
        self.after_call(&call, &shown);
        if !copied {
            return;
        }
        let mut text = rows.join("\n");
        text.push('\n');
        // Verification runs leave the user's clipboard alone.
        if self.smoke == super::SmokeMode::Off {
            self.egui.copy_text(text);
        }
        self.status = fill(tw(W::VcExecLogCopied), &[&rows.len()]);
    }

    /// The SHA-256 of the execution log (`controller.execlog hash=true`),
    /// shown in the card while the log is still the one hashed.
    fn vc_hash_log(&mut self) {
        let (starts, log_len) = self
            .vc_handle()
            .map_or((0, 0), |h| (h.starts(), h.log_len()));
        if let Ok(out) = self.run_call(&Call::new("controller.execlog").with("hash", "true"))
            && let Some(digest) = out.rows.first()
        {
            self.vc.log_hash = Some((starts, log_len, digest.clone()));
        }
    }

    /// The Controller tab's panel.
    #[allow(clippy::too_many_lines)]
    pub(super) fn controller_panel(&mut self, ui: &mut egui::Ui) {
        let state = &self.automation.state;
        let (robotware, program, built) = match state.cell.as_ref() {
            Some(cell) => (
                cell.robotware.clone().unwrap_or_else(|| "?".to_owned()),
                fill(
                    tw(W::VcProgramBackup),
                    &[
                        &cell
                            .origin
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                        &cell.modules.len(),
                    ],
                ),
                cell.build.is_clean(),
            ),
            None => {
                let status = match state.rapid_status() {
                    RapidStatus::NotSynced => tw(W::RapidNotSynced),
                    RapidStatus::InSync => tw(W::RapidInSync),
                    RapidStatus::VisualChanged => tw(W::RapidVisualChanged),
                    RapidStatus::CodeEdited => tw(W::RapidCodeEdited),
                };
                (
                    state.program.robotware.clone(),
                    fill(
                        tw(W::VcProgramStation),
                        &[
                            &state.program.module_name,
                            &state.program.paths.len(),
                            &status,
                        ],
                    ),
                    true,
                )
            }
        };
        let tool = state
            .robot
            .as_ref()
            .map_or("tool0", |r| r.tool_name())
            .to_owned();
        // The robot the virtual controller runs: a backup's own (its robot
        // line when the catalog has no such robot), else the station's.
        let robot_name = match state.cell.as_ref() {
            Some(c) => c.robot_label(),
            None => state
                .robot
                .as_ref()
                .map_or_else(String::new, |r| crate::modeling::robot_name(r.description)),
        };
        // A backup's RobotWare is the one its index names: shown, not
        // edited. A station's is a field that runs `station.robotware`.
        let backup = state.cell.is_some();
        // What this build verifies for the version in force (ADR-009),
        // the backup's or the station's, one line per area.
        let notes = rapid_core::target::Target::parse(&robotware)
            .map(|t| t.notes())
            .unwrap_or_default();
        if backup {
            // A station opened after the backup fills the field afresh.
            self.vc.rw_from.clear();
            self.vc.rw_error = None;
        } else if self.vc.rw_from != robotware {
            self.vc.rw_text.clone_from(&robotware);
            self.vc.rw_from.clone_from(&robotware);
            self.vc.rw_error = None;
        }
        let mut apply = false;
        kit::card(ui, tw(W::VcTitle), |ui| {
            egui::Grid::new("vc_info")
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    ui.label(tw(W::VcRobotWare));
                    if backup {
                        ui.strong(&robotware);
                    } else {
                        ui.horizontal(|ui| {
                            let field = ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.vc.rw_text)
                                        .id(robotware_field())
                                        .desired_width(90.0),
                                )
                                .on_hover_text(tw(W::VcRobotWareTip));
                            let typed = self.vc.rw_text.trim() != robotware;
                            let enter =
                                field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let clicked = ui
                                .add_enabled(typed, egui::Button::new(tw(W::BtnApply)))
                                .on_hover_text(tw(W::VcRobotWareTip))
                                .clicked();
                            apply = typed && (enter || clicked);
                        });
                    }
                    ui.end_row();
                    ui.label(tw(W::VcRobot));
                    ui.strong(&robot_name);
                    ui.end_row();
                    ui.label(tw(W::VcTask));
                    ui.strong("T_ROB1");
                    ui.end_row();
                    ui.label(tw(W::VcTool));
                    ui.label(&tool);
                    ui.end_row();
                });
            if let Some(err) = &self.vc.rw_error {
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
            if backup {
                ui.label(egui::RichText::new(tw(W::VcRobotWareBackup)).small().weak());
            }
            for line in &notes {
                ui.add(egui::Label::new(egui::RichText::new(line).small().weak()).wrap());
            }
            // The program line can be long: it wraps under its caption.
            ui.label(tw(W::VcProgram));
            ui.add(egui::Label::new(&program).wrap());
            ui.label(egui::RichText::new(tw(W::VcHonest)).small().weak());
        });
        if apply {
            self.apply_robotware();
        }
        self.controller_state_card(ui, built);
        self.controller_watch_card(ui);
        self.controller_execlog_card(ui);
        kit::card(ui, tw(W::VcLogTitle), |ui| {
            if self.vc.events.is_empty() {
                ui.label(egui::RichText::new(tw(W::VcLogEmpty)).weak());
            }
            egui::ScrollArea::vertical()
                .id_salt("vc_log")
                .max_height(320.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for e in self.vc.events.iter().rev() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(clock(e.at_s)).monospace().weak());
                            if e.warn {
                                ui.colored_label(ui.visuals().warn_fg_color, &e.text);
                            } else {
                                ui.label(&e.text);
                            }
                        });
                    }
                });
        });
    }

    /// The State card: what the controller shows, and the buttons that act
    /// on it (each a `controller.*` command).
    #[allow(clippy::too_many_lines)]
    fn controller_state_card(&mut self, ui: &mut egui::Ui, built: bool) {
        /// What a click in this card asked for.
        enum Ask {
            Load,
            Start,
            Stop,
            Step(&'static str),
            Restart,
            Motors(bool),
            Mode(OperatingMode),
            Speed(u8),
            Pace(Option<f64>),
            Pp(Option<String>),
        }
        let handle = self.vc_handle();
        let state = handle
            .as_ref()
            .map(crate::controller_host::ControllerHandle::state);
        let pace = handle
            .as_ref()
            .and_then(crate::controller_host::ControllerHandle::pace);
        let shown = self.controller_shown();
        let running = shown.running;
        let choices = self.pp_choices();
        let mut ask: Option<Ask> = None;
        kit::card(ui, tw(W::VcStateTitle), |ui| {
            let chip = |ui: &mut egui::Ui, on: bool, text: &str| {
                let color = if on {
                    egui::Color32::from_rgb(56, 158, 92)
                } else {
                    ui.visuals().weak_text_color()
                };
                ui.horizontal(|ui| {
                    let (r, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 5.0, color);
                    ui.label(text);
                });
            };
            chip(
                ui,
                shown.mode == OperatingMode::Auto,
                match shown.mode {
                    OperatingMode::ManualReduced => tw(W::VcManualMode),
                    OperatingMode::ManualFull => tw(W::VcManualFullMode),
                    _ => tw(W::VcAutoMode),
                },
            );
            chip(
                ui,
                shown.motors_on,
                if shown.motors_on {
                    tw(W::VcMotorsOnState)
                } else {
                    tw(W::VcMotorsOffState)
                },
            );
            match state.as_ref().filter(|s| s.loaded) {
                Some(s) => chip(ui, running, &standing(s)),
                None => chip(ui, false, tw(W::VcNotLoaded)),
            }
            chip(
                ui,
                built,
                if built {
                    tw(W::VcBuilds)
                } else {
                    tw(W::VcDoesNotBuild)
                },
            );
            if let Some(s) = state.as_ref().filter(|s| s.loaded) {
                egui::Grid::new("vc_pointers")
                    .num_columns(2)
                    .spacing([12.0, 2.0])
                    .show(ui, |ui| {
                        ui.label(tw(W::VcPp));
                        ui.monospace(pointer_text(s.program_pointer.as_ref()));
                        ui.end_row();
                        ui.label(tw(W::VcMp));
                        ui.monospace(pointer_text(s.motion_pointer.as_ref()));
                        ui.end_row();
                        ui.label(tw(W::VcTime));
                        ui.monospace(format!("{:.3} s", s.virtual_time_s.unwrap_or(0.0)));
                        ui.end_row();
                    });
            }
            ui.add_space(4.0);
            // Load, Start, Stop; the steps.
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!running, egui::Button::new(tw(W::VcLoad)))
                    .on_hover_text(tw(W::VcLoadTip))
                    .clicked()
                {
                    ask = Some(Ask::Load);
                }
                if kit::primary(ui, tw(W::BtnStart), shown.motors_on && !running)
                    .on_hover_text(tw(W::BtnStartTip))
                    .clicked()
                {
                    ask = Some(Ask::Start);
                }
                if ui
                    .add_enabled(running, egui::Button::new(tw(W::BtnStop)))
                    .on_hover_text(tw(W::BtnStopTip))
                    .clicked()
                {
                    ask = Some(Ask::Stop);
                }
                if ui
                    .button(tw(W::BtnRestart))
                    .on_hover_text(tw(W::BtnRestartTip))
                    .clicked()
                {
                    ask = Some(Ask::Restart);
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (word, label, tip) in [
                    ("into", W::VcStepInto, W::VcStepIntoTip),
                    ("over", W::VcStepOver, W::VcStepOverTip),
                    ("out", W::VcStepOut, W::VcStepOutTip),
                    ("motion", W::VcNextMove, W::VcNextMoveTip),
                ] {
                    if ui
                        .add_enabled(shown.motors_on && !running, egui::Button::new(tw(label)))
                        .on_hover_text(tw(tip))
                        .clicked()
                    {
                        ask = Some(Ask::Step(word));
                    }
                }
            });
            // The program pointer: to main, or to a routine.
            ui.horizontal(|ui| {
                ui.label(tw(W::VcPp));
                let at = state
                    .as_ref()
                    .and_then(|s| s.program_pointer.as_ref())
                    .map_or_else(|| "main".to_owned(), |p| p.routine.clone());
                egui::ComboBox::from_id_salt("vc_pp")
                    .selected_text(at.clone())
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for c in &choices {
                            if ui
                                .selectable_label(c.eq_ignore_ascii_case(&at), c)
                                .clicked()
                            {
                                ask = Some(Ask::Pp(Some(c.clone())));
                            }
                        }
                    })
                    .response
                    .on_hover_text(tw(W::VcPpTip));
                if ui
                    .add_enabled(!running, egui::Button::new(tw(W::BtnPpMain)))
                    .on_hover_text(tw(W::BtnPpMainTip))
                    .clicked()
                {
                    ask = Some(Ask::Pp(None));
                }
            });
            ui.add_space(4.0);
            // The operating mode and the motors.
            ui.horizontal_wrapped(|ui| {
                ui.label(tw(W::VcMode));
                let mut mode = shown.mode;
                if kit::segmented(
                    ui,
                    &mut mode,
                    &[
                        (OperatingMode::Auto, tw(W::BtnAuto)),
                        (OperatingMode::ManualReduced, tw(W::BtnManual)),
                        (OperatingMode::ManualFull, tw(W::BtnManualFull)),
                    ],
                ) {
                    ask = Some(Ask::Mode(mode));
                }
                let motors = if shown.motors_on {
                    tw(W::VcMotorsTurnOff)
                } else {
                    tw(W::VcMotorsTurnOn)
                };
                if ui
                    .button(motors)
                    .on_hover_text(tw(W::BtnMotorsTip))
                    .clicked()
                {
                    ask = Some(Ask::Motors(!shown.motors_on));
                }
            });
            // The speed override: a slider set when it is let go, and the
            // presets.
            let in_force = f64::from(state.as_ref().map_or(100, |s| s.speed_override_pct));
            ui.horizontal_wrapped(|ui| {
                ui.label(tw(W::VcSpeed)).on_hover_text(tw(W::VcSpeedTip));
                let mut value = self.vc.speed_drag.unwrap_or(in_force);
                let slider = ui.add(
                    kit::slider(&mut value, 1.0..=100.0)
                        .suffix(" %")
                        .max_decimals(0),
                );
                if slider.dragged() {
                    self.vc.speed_drag = Some(value);
                }
                if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                    self.vc.speed_drag = None;
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let pct = value.round().clamp(1.0, 100.0) as u8;
                    ask = Some(Ask::Speed(pct));
                }
                for pct in SPEED_PRESETS {
                    if ui
                        .add(egui::Button::selectable(
                            (in_force - f64::from(pct)).abs() < 0.5,
                            format!("{pct} %"),
                        ))
                        .on_hover_text(tw(W::VcSpeedTip))
                        .clicked()
                    {
                        ask = Some(Ask::Speed(pct));
                    }
                }
            });
            if shown.mode == OperatingMode::ManualReduced {
                ui.label(egui::RichText::new(tw(W::VcManualCap)).small().weak());
            }
            // The pace: how fast the controller's time runs while watched.
            ui.horizontal_wrapped(|ui| {
                ui.label(tw(W::VcPace)).on_hover_text(tw(W::VcPaceTip));
                let mut index = pace_index(pace);
                let options: Vec<(u8, &str)> = PACES
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (rate, label))| {
                        let label = if rate.is_none() {
                            tw(W::VcPaceMax)
                        } else {
                            label
                        };
                        u8::try_from(i).ok().map(|i| (i, label))
                    })
                    .collect();
                if kit::segmented(ui, &mut index, &options)
                    && let Some((rate, _)) = PACES.get(usize::from(index))
                {
                    ask = Some(Ask::Pace(*rate));
                }
            });
        });
        match ask {
            None => {}
            Some(Ask::Load) => {
                self.vc_call(&Call::new("controller.load"));
            }
            Some(Ask::Start) => self.vc_start(None),
            Some(Ask::Stop) => {
                self.vc_call(&Call::new("controller.stop"));
            }
            Some(Ask::Step(word)) => self.vc_start(Some(word)),
            Some(Ask::Restart) => {
                let ctx = self.egui.clone();
                self.controller_act(&ctx, VcAct::Restart);
            }
            Some(Ask::Motors(on)) => {
                self.vc_call(&Call::new("controller.motors").with("on", on.to_string()));
            }
            Some(Ask::Mode(mode)) => {
                self.vc_call(&Call::new("controller.opmode").with("mode", mode_word(mode)));
            }
            Some(Ask::Speed(pct)) => {
                self.vc_call(&Call::new("controller.speed").with("pct", pct.to_string()));
            }
            Some(Ask::Pace(rate)) => {
                let rate = rate.map_or_else(|| "max".to_owned(), |r| r.to_string());
                self.vc_call(&Call::new("controller.pace").with("rate", rate));
            }
            Some(Ask::Pp(routine)) => self.vc_pp(routine.as_deref()),
        }
    }

    /// The Watch card: the watched data and their values as the host last
    /// read them (live while the program runs).
    fn controller_watch_card(&mut self, ui: &mut egui::Ui) {
        let values = self
            .vc_handle()
            .map(|h| h.watch_values())
            .unwrap_or_default();
        let mut add = false;
        let mut remove: Option<String> = None;
        kit::card(ui, tw(W::VcWatchTitle), |ui| {
            if values.is_empty() {
                ui.label(egui::RichText::new(tw(W::VcWatchHint)).small().weak());
            }
            // One row a name (with its Remove), its value under it: a
            // record's literal can be long, and wraps.
            for w in &values {
                ui.horizontal(|ui| {
                    if ui
                        .small_button(tw(W::VcWatchRemove))
                        .on_hover_text(tw(W::VcWatchRemoveTip))
                        .clicked()
                    {
                        remove = Some(w.symbol.name.clone());
                    }
                    ui.strong(egui::RichText::new(&w.symbol.name).monospace());
                });
                let value = match &w.value {
                    Ok(literal) if w.type_name.is_empty() => egui::RichText::new(literal),
                    Ok(literal) => egui::RichText::new(format!("{literal} ({})", w.type_name)),
                    Err(why) => egui::RichText::new(why).color(ui.visuals().warn_fg_color),
                };
                ui.indent(("vc_watch_value", &w.symbol.name), |ui| {
                    ui.add(egui::Label::new(value.monospace()).wrap());
                });
            }
            ui.horizontal(|ui| {
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.vc.watch_name)
                        .id(watch_field())
                        .desired_width(140.0),
                );
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let typed = !self.vc.watch_name.trim().is_empty();
                let clicked = ui
                    .add_enabled(typed, egui::Button::new(tw(W::VcWatchAdd)))
                    .on_hover_text(tw(W::VcWatchAddTip))
                    .clicked();
                add = typed && (enter || clicked);
            });
        });
        if add {
            let name = std::mem::take(&mut self.vc.watch_name);
            self.vc_watch(&name);
        }
        if let Some(name) = remove {
            self.vc_call(&Call::new("controller.watch").with("remove", name));
        }
    }

    /// The Execution log card: how long the log is, Copy, Export and its
    /// hash.
    fn controller_execlog_card(&mut self, ui: &mut egui::Ui) {
        let handle = self.vc_handle();
        let loaded = handle.as_ref().is_some_and(|h| h.state().loaded);
        let log_len = handle
            .as_ref()
            .map_or(0, crate::controller_host::ControllerHandle::log_len);
        let starts = handle
            .as_ref()
            .map_or(0, crate::controller_host::ControllerHandle::starts);
        let (mut copy, mut export, mut hash) = (false, false, false);
        kit::card(ui, tw(W::VcExecLogTitle), |ui| {
            ui.label(egui::RichText::new(tw(W::VcExecLogHint)).small().weak());
            if loaded {
                ui.label(fill(tw(W::VcExecLogCount), &[&log_len]));
            }
            ui.horizontal(|ui| {
                copy = ui
                    .add_enabled(loaded, egui::Button::new(tw(W::VcExecLogCopy)))
                    .on_hover_text(tw(W::VcExecLogCopyTip))
                    .clicked();
                export = ui
                    .add_enabled(loaded, egui::Button::new(tw(W::VcExecLogExport)))
                    .on_hover_text(tw(W::VcExecLogExportTip))
                    .clicked();
                hash = ui
                    .add_enabled(loaded, egui::Button::new(tw(W::VcExecLogHash)))
                    .on_hover_text(tw(W::VcExecLogHashTip))
                    .clicked();
            });
            if let Some((at_starts, len, digest)) = &self.vc.log_hash
                && *at_starts == starts
                && *len == log_len
                && loaded
            {
                ui.add(
                    egui::Label::new(egui::RichText::new(format!("SHA-256 {digest}")).monospace())
                        .wrap(),
                );
            }
        });
        if copy {
            self.vc_copy_log();
        }
        if export {
            self.vc_export_log();
        }
        if hash {
            self.vc_hash_log();
        }
    }

    /// Verification screenshots (`--demo-menu controller`): the Controller
    /// tab during a live run of what is open, the station's program or an
    /// opened backup's task. The program is loaded, a value watched where
    /// the program has one, and started at a tenth of real time, so that
    /// it is still running when the picture is taken.
    pub(super) fn demo_controller(&mut self) {
        self.set_ribbon(super::ribbon::RibbonTab::Controller);
        if !self.vc_call(&Call::new("controller.load")) {
            return;
        }
        // A variable of the loaded program (its value changes while it
        // runs), else its first piece of data.
        let watched = self
            .vc_handle()
            .and_then(|h| {
                h.call_virtual(|vc| {
                    let data = vc.program().map(|p| &p.module.data);
                    Ok(data
                        .and_then(|d| {
                            d.iter()
                                .find(|x| x.storage == program_ir::ir::Storage::Variable)
                                .or_else(|| d.first())
                        })
                        .map(|x| x.name.display.clone())
                        .unwrap_or_default())
                })
                .ok()
            })
            .filter(|n| !n.is_empty());
        if let Some(name) = watched {
            self.vc_call(&Call::new("controller.watch").with("add", name));
        }
        self.vc_call(&Call::new("controller.pace").with("rate", "0.1"));
        self.vc_call(&Call::new("controller.start"));
    }
}

#[cfg(test)]
mod tests {
    use super::{logged_status, worded_status};
    use crate::i18n::{WorkText as W, tw};
    use controller_api::{
        ControllerState, ExecState, OperatingMode, PointerPos, RunMode, StopCause,
    };

    /// A loaded program running in `Path_10` at about 2.47 s.
    fn running() -> ControllerState {
        ControllerState {
            exec: ExecState::Running,
            cause: None,
            run_mode: RunMode::Once,
            operating_mode: OperatingMode::Auto,
            motors_on: true,
            speed_override_pct: 100,
            loaded: true,
            program_pointer: Some(PointerPos {
                module: "MainModule".to_owned(),
                routine: "Path_10".to_owned(),
                begin: (15, 5),
                end: (15, 40),
            }),
            motion_pointer: None,
            joints_deg: None,
            virtual_time_s: Some(2.468_642_1),
        }
    }

    #[test]
    fn the_window_says_where_the_controller_is_in_the_tabs_words() {
        let state = running();
        // What the command did, as the engine says it; where the controller
        // is, as the Controller tab shows it: to the millisecond, the line
        // without its column.
        let engine = "started — running at 2.468642 s, program pointer MainModule:15:5 in Path_10";
        assert_eq!(
            worded_status("controller.start", engine, &state).as_deref(),
            Some(
                format!(
                    "started — {} at 2.469 s, program pointer MainModule:15 in Path_10",
                    tw(W::VcRunning)
                )
                .as_str()
            )
        );
        // `controller.state` answers with where it is alone.
        let stopped = ControllerState {
            exec: ExecState::Stopped,
            cause: Some(StopCause::User),
            ..running()
        };
        assert_eq!(
            worded_status("Controller.State", "stopped at 2.468642 s, …", &stopped),
            Some(format!(
                "{} at 2.469 s, program pointer MainModule:15 in Path_10",
                tw(W::VcStoppedUser)
            ))
        );
        // Without a program: the tab's words for that.
        let unloaded = ControllerState {
            loaded: false,
            program_pointer: None,
            ..stopped
        };
        assert_eq!(
            worded_status(
                "controller.speed",
                "speed override 50 % — no program loaded at 0.000000 s",
                &unloaded
            )
            .as_deref(),
            Some(format!("speed override 50 % — {}", tw(W::VcNoProgram)).as_str())
        );
        // Commands whose answer is no such sentence keep theirs.
        assert_eq!(
            worded_status("controller.execlog", "12 records", &state),
            None
        );
        assert_eq!(
            worded_status("controller.watch", "1 value watched", &state),
            None
        );
        assert_eq!(worded_status("simulate", "ran main — x", &state), None);
    }

    #[test]
    fn a_typed_refusal_stays_out_of_the_log_when_more_is_added_to_it() {
        let typed = "there is no command 'sk-made-up-4f3e2d1c' (help lists them)";
        let fixed = format!("a typed line {}", crate::api::REFUSED_WORD);
        // Alone, and with a sentence added after it (the reach card's
        // Recheck did that): the typed text is replaced, the rest kept.
        assert_eq!(logged_status(typed, Some(typed)), Some(fixed.clone()));
        let more = format!("{typed} · 1 target out of reach");
        let line = logged_status(&more, Some(typed)).unwrap_or_default();
        assert_eq!(line, format!("{fixed} · 1 target out of reach"));
        assert!(!line.contains("sk-made-up"), "{line}");
        // A status line that no longer holds it, or nothing marked.
        assert_eq!(logged_status("Ready.", Some(typed)), None);
        assert_eq!(logged_status(typed, None), None);
        assert_eq!(logged_status(typed, Some("")), None);
    }
}
