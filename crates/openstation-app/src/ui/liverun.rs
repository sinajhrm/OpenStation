//! A live run started by the developer flags of the window (`--run-live`,
//! `--speed <pct>`, `--run-log <file>`, `--pace-log <file>`,
//! `--exit-after-run`), for the launcher's window check of the north-star
//! demos: the opened station runs on the window's controller at the pace of
//! the clock, and its execution log can be compared byte for byte with the
//! headless run of the same station at the same speed override.
//!
//! The flags press what a user presses: the Controller tab's speed slider
//! (`controller.speed pct=`) and then its Start, which loads the open program
//! first (`controller.load`, `controller.start`). There is no second way to
//! start a run here; every step is an engine command and is shown in the
//! Command line. The run starts from the joints of the file that was opened,
//! since nothing moves the robot before it.
//!
//! Each frame costs the same however long the run is: one line of the pace
//! log (wall seconds and virtual seconds since the start) goes into a
//! buffered file, and the end is seen from the host's state, which a frame
//! reads anyway. When the run ends the execution log is written through the
//! engine (`controller.execlog.export`), and with `--exit-after-run` the
//! window closes; `main` then prints what happened and exits with 0, or 1
//! when the run or a file failed.

use super::OpenStationApp;
use super::ribbon::RibbonTab;
use crate::api::Call;
use controller_api::{ExecState, StopCause};
use eframe::egui;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

/// What the developer flags ask of a live run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveRunFlags {
    /// The speed override set before the start (`--speed`, 1 to 100).
    pub speed: Option<u8>,
    /// Where the execution log goes when the run ends (`--run-log`).
    pub run_log: Option<PathBuf>,
    /// Where one line per frame goes: wall seconds and virtual seconds
    /// since the start (`--pace-log`).
    pub pace_log: Option<PathBuf>,
    /// Close the window when the run has ended (`--exit-after-run`).
    pub exit_after_run: bool,
}

/// How a live run of the flags ended: the lines to print and whether
/// anything failed (the run's program, or a file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveRunEnd {
    /// The program stopped with an error, the run did not start, or a file
    /// could not be written.
    pub failed: bool,
    /// What happened, one line each.
    pub lines: Vec<String>,
}

/// The end of the run of `--exit-after-run`, for `main` once the window
/// has closed.
static ENDED: Mutex<Option<LiveRunEnd>> = Mutex::new(None);

/// The end of the live run of `--exit-after-run`, once (none when the
/// window closed before the run ended, or without the flag).
#[must_use]
pub fn take_live_run_end() -> Option<LiveRunEnd> {
    ENDED.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// A live run of the flags, from its start to its end.
pub(super) struct LiveRun {
    flags: LiveRunFlags,
    /// The wall clock when the program was started.
    started: Option<Instant>,
    /// The controller's count of starts before this run's start: a run that
    /// ended before it is not this one.
    starts_before: u64,
    /// The pace log, while it is written.
    pace: Option<std::io::BufWriter<std::fs::File>>,
    /// Lines written to the pace log.
    pace_lines: u64,
    /// Why the pace log could not be written.
    pace_error: Option<String>,
    /// How it ended, once it has.
    pub(super) end: Option<LiveRunEnd>,
}

impl LiveRun {
    fn new(flags: LiveRunFlags) -> Self {
        Self {
            flags,
            started: None,
            starts_before: 0,
            pace: None,
            pace_lines: 0,
            pace_error: None,
            end: None,
        }
    }
}

/// `path` for a message.
fn shown(path: &std::path::Path) -> String {
    path.display().to_string()
}

impl OpenStationApp {
    /// Start the live run the flags ask for: the Controller tab shown
    /// (unless `show_controller` is false: a `--tab` flag chose the panel,
    /// the I/O tab for one), the speed slider set, Start pressed. A run that
    /// cannot start ends here (its reason is the status line).
    pub(super) fn start_live_run(&mut self, flags: LiveRunFlags, show_controller: bool) {
        if show_controller {
            self.set_ribbon(RibbonTab::Controller);
        }
        let mut live = LiveRun::new(flags);
        if let Some(pct) = live.flags.speed {
            let call = Call::new("controller.speed").with("pct", pct.to_string());
            if self.run_call(&call).is_err() {
                let why = format!("run-live: the speed override was refused: {}", self.status);
                self.end_live_run(live, None, vec![why], true);
                return;
            }
        }
        live.starts_before = self
            .automation
            .controller
            .handle()
            .map_or(0, crate::controller_host::ControllerHandle::starts);
        // The tab's Start: the open program is loaded first.
        self.vc_start(None);
        let started = self
            .automation
            .controller
            .handle()
            .is_some_and(|h| h.starts() > live.starts_before);
        if !started {
            let why = format!("run-live: the run did not start: {}", self.status);
            self.end_live_run(live, None, vec![why], true);
            return;
        }
        live.started = Some(Instant::now());
        if let Some(path) = live.flags.pace_log.clone() {
            match std::fs::File::create(&path) {
                Ok(file) => {
                    let mut w = std::io::BufWriter::new(file);
                    match writeln!(w, "# wall_s virtual_s") {
                        Ok(()) => live.pace = Some(w),
                        Err(e) => live.pace_error = Some(e.to_string()),
                    }
                }
                Err(e) => live.pace_error = Some(e.to_string()),
            }
        }
        self.live = Some(live);
    }

    /// Once per frame, after the controller's frame: one line of the pace
    /// log, and the end of the run when it has come.
    pub(super) fn live_run_tick(&mut self, ctx: &egui::Context) {
        let Some(mut live) = self.live.take() else {
            return;
        };
        if live.end.is_some() {
            self.live = Some(live);
            return;
        }
        let Some(handle) = self.automation.controller.handle().cloned() else {
            self.live = Some(live);
            return;
        };
        let state = handle.state();
        let virtual_s = state.virtual_time_s.unwrap_or(0.0);
        let wall_s = live.started.map_or(0.0, |t| t.elapsed().as_secs_f64());
        if let Some(w) = live.pace.as_mut() {
            match writeln!(w, "{wall_s:.6} {virtual_s:.6}") {
                Ok(()) => live.pace_lines += 1,
                Err(e) => {
                    live.pace_error = Some(e.to_string());
                    live.pace = None;
                }
            }
        }
        let ended = state.exec == ExecState::Stopped
            && matches!(
                state.cause,
                Some(StopCause::ProgramEnd | StopCause::Error(_) | StopCause::Cycle)
            )
            && handle.starts() > live.starts_before;
        if !ended {
            ctx.request_repaint();
            self.live = Some(live);
            return;
        }
        let entry = handle
            .source()
            .map_or_else(|| "main".to_owned(), |s| s.entry.clone());
        let mut lines = vec![format!(
            "run-live: {entry} ended at {virtual_s:.3} s of virtual time after {wall_s:.3} s of \
             wall time, speed override {} %",
            state.speed_override_pct
        )];
        let mut failed = false;
        if let Some(StopCause::Error(why)) = &state.cause {
            lines.push(format!(
                "run-live: the program stopped with an error: {why}"
            ));
            failed = true;
        }
        if let Some(path) = live.flags.run_log.clone() {
            let call = Call::new("controller.execlog.export").with("path", shown(&path));
            if self.run_call(&call).is_ok() {
                lines.push(format!(
                    "run-live: execution log written to {}",
                    shown(&path)
                ));
            } else {
                lines.push(format!("run-live: {}", self.status));
                failed = true;
            }
        }
        if let Some(path) = live.flags.pace_log.clone() {
            let flushed = live.pace.take().map(|mut w| w.flush());
            let problem = match (flushed, live.pace_error.take()) {
                (_, Some(why)) => Some(why),
                (Some(Err(e)), None) => Some(e.to_string()),
                (Some(Ok(())), None) => None,
                (None, None) => Some("it was not opened".to_owned()),
            };
            match problem {
                None => lines.push(format!(
                    "run-live: pace log written to {} ({} frames)",
                    shown(&path),
                    live.pace_lines
                )),
                Some(why) => {
                    lines.push(format!(
                        "run-live: the pace log {} could not be written: {why}",
                        shown(&path)
                    ));
                    failed = true;
                }
            }
        }
        self.end_live_run(live, Some(ctx), lines, failed);
    }

    /// The live run has ended (or could not start): its end is kept, and
    /// with `--exit-after-run` handed to `main` and the window closed
    /// without asking about unsaved work (a verification run saves nothing).
    fn end_live_run(
        &mut self,
        mut live: LiveRun,
        ctx: Option<&egui::Context>,
        lines: Vec<String>,
        failed: bool,
    ) {
        let end = LiveRunEnd { failed, lines };
        for line in &end.lines {
            log::info!(target: "openstation", "{line}");
        }
        if live.flags.exit_after_run {
            *ENDED.lock().unwrap_or_else(PoisonError::into_inner) = Some(end.clone());
            self.leave_ok = true;
            let ctx = ctx.cloned().unwrap_or_else(|| self.egui.clone());
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        live.end = Some(end);
        self.live = Some(live);
    }

    /// How the live run of the flags ended, once it has (window tests).
    pub(super) fn live_run_end(&self) -> Option<&LiveRunEnd> {
        self.live.as_ref().and_then(|l| l.end.as_ref())
    }
}
