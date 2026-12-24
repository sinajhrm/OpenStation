//! Work done in the background with a progress bar: the window stays
//! responsive (the 3D view turns, panels scroll) while a long edit, an
//! opening or an import runs on another thread.
//!
//! A backup edit runs on a copy of the backup; when it is done the copy
//! takes the backup's place — unless the backup changed meanwhile, then
//! the result is dropped and the status bar says so (edits are refused
//! while it runs, so that only happens when something bypassed them).
//! The status bar shows each task with its phase, a progress bar and a
//! Cancel button.

use super::OpenStationApp;
use crate::api::{self, ApiError, Call, Ctx, Outcome};
use crate::hook::AppAutomation;
use crate::i18n::{WorkText as W, tw};
use crate::jobs::Progress;
use crate::paths::fill;
use eframe::egui;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

/// What a finished task does to the window (on the window's thread).
pub(super) type Finish = Box<dyn FnOnce(&mut OpenStationApp) + Send>;

/// One task running.
pub(super) struct Task {
    label: String,
    progress: Arc<Progress>,
    started: Instant,
    handle: JoinHandle<Finish>,
    /// It works on a copy of the opened backup, or is a station backup
    /// command: the commands queued after it wait for it.
    edits_backup: bool,
}

/// The tasks running.
#[derive(Default)]
pub(super) struct Tasks {
    list: Vec<Task>,
}

impl Tasks {
    /// Some task works on a copy of the backup: other edits wait.
    pub(super) fn backup_busy(&self) -> Option<&str> {
        self.list
            .iter()
            .find(|t| t.edits_backup)
            .map(|t| t.label.as_str())
    }

    /// Any task running.
    pub(super) fn any(&self) -> bool {
        !self.list.is_empty()
    }

    /// A task with this label is running (the collision check runs one at
    /// a time).
    pub(super) fn running(&self, label: &str) -> bool {
        self.list.iter().any(|t| t.label == label)
    }
}

/// Engine commands that change things but stay on the window's thread with
/// a backup open: they open or save files, change the station, the robot,
/// the history or settings, or play back. Every other command that changes
/// something runs in the background there (every backup edit rebuilds the
/// whole program). The station backup commands are not here: the window
/// runs them in the background with a station or a backup open
/// ([`OpenStationApp::start_backup_call`]).
const ON_THE_WINDOW: [&str; 18] = [
    "open",
    "station.new",
    // Never edits a backup (with one open it is refused at once).
    "station.robotware",
    // Never edits a backup (with one open it changes nothing or is
    // refused at once: a backup always runs its code).
    "program.runs",
    "save",
    "import",
    "undo",
    "redo",
    "export.backup",
    "export.program",
    "export.geometry",
    "settings.trace",
    "robot.to",
    "robot.joints",
    "robot.home",
    "simulate",
    "paste",
    "plate.program",
];

/// A command that runs in the background with a backup open.
///
/// The simulated I/O commands (`io.*`) stay on the window's thread: they
/// are quick and change the window's I/O model (`AppState::io`) or the
/// backup's automatic answer with their own undo step, none of which a
/// copy of the backup would carry back.
fn in_background(name: &str) -> bool {
    // Names ignore case (`api::find`): the prefixes are compared on the
    // name in lower case, so `Collision.Matrix` stays on the window too.
    let name = name.to_ascii_lowercase();
    api::find(&name).is_some_and(|s| s.edits)
        && !ON_THE_WINDOW.iter().any(|n| n.eq_ignore_ascii_case(&name))
        && !name.starts_with("object.")
        && !name.starts_with("select")
        // The collision settings belong to the station, not to the backup's
        // RAPID: a copy of the backup would not carry the change back.
        && !name.starts_with("collision.")
        && !name.starts_with("io.")
}
impl OpenStationApp {
    /// Start work on another thread. `work` gets the progress to report
    /// to and returns what to do with its result on the window's thread.
    pub(super) fn spawn_task(
        &mut self,
        label: String,
        edits_backup: bool,
        work: impl FnOnce(Arc<Progress>) -> Finish + Send + 'static,
    ) {
        let progress = Arc::new(Progress::new());
        let p = Arc::clone(&progress);
        let handle = std::thread::spawn(move || work(p));
        // The label can name things: between the name marks.
        log::info!(target: "task", "started: {}", crate::diag::named(&label));
        self.status = fill(tw(W::TaskStarted), &[&label]);
        self.tasks.list.push(Task {
            label,
            progress,
            started: Instant::now(),
            handle,
            edits_backup,
        });
    }

    /// Apply the tasks that finished (each frame).
    pub(super) fn poll_tasks(&mut self, ctx: &egui::Context) {
        if self.tasks.list.is_empty() {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        let (done, running): (Vec<Task>, Vec<Task>) = std::mem::take(&mut self.tasks.list)
            .into_iter()
            .partition(|t| t.handle.is_finished());
        self.tasks.list = running;
        for task in done {
            let secs = task.started.elapsed().as_secs_f64();
            match task.handle.join() {
                Ok(finish) => {
                    log::info!(
                        target: "task",
                        "finished after {secs:.1} s: {}",
                        crate::diag::named(&task.label)
                    );
                    finish(self);
                }
                Err(_) => {
                    log::error!(
                        target: "task",
                        "stopped on an internal error after {secs:.1} s: {}",
                        crate::diag::named(&task.label)
                    );
                    // The crash hook wrote a report when this run keeps
                    // them (the window run normally).
                    let text = if self.automation.diag.is_some() {
                        W::TaskPanickedReported
                    } else {
                        W::TaskPanicked
                    };
                    self.status = fill(tw(text), &[&task.label]);
                    self.console_failed();
                }
            }
        }
        // Commands typed after one that went to the background.
        self.drain_console_queue();
    }

    /// Run an engine command, in the background when it can take long on
    /// the opened backup (on a copy of it, swapped in when done). Returns
    /// `None` when it went to the background.
    ///
    /// A collision check of the last run (`collision.check`) always runs
    /// in the background, with a station or a backup: it changes nothing,
    /// so the commands after it go on at once (the card and the Command
    /// line get its result when it is done).
    pub(super) fn run_call_maybe_background(
        &mut self,
        call: &Call,
    ) -> Option<Result<Outcome, ApiError>> {
        if crate::api::collision_check_in_background(call) {
            return Some(self.collision_check_call(call));
        }
        if crate::api::backup_in_background(call) {
            // Started from the Command line or a menu: a failure at its end
            // drops the commands queued after it (an AI client's or the
            // local API's does not).
            return self
                .start_backup_call(
                    call,
                    Box::new(|app: &mut OpenStationApp, r| {
                        if r.is_err() {
                            app.console_failed();
                        }
                    }),
                )
                .err()
                .map(Err);
        }
        // A call the engine refuses before it runs (an unknown argument, a
        // missing value) is refused at once: no copy of the backup is made
        // for it, and no task is named after what was typed.
        let long = self.automation.state.cell.is_some()
            && in_background(&call.name)
            && api::check_call(call).is_ok();
        if !long {
            return Some(self.run_call(call));
        }
        if let Some(busy) = self.tasks.backup_busy() {
            let e = ApiError::new(fill(tw(W::TaskBusy), &[&busy]));
            // Refused here and not by the engine's `run`: its log lines
            // are written here, as `run` writes them.
            api::log_call(call);
            api::log_failure(call, &e);
            self.status.clone_from(&e.message);
            return Some(Err(e));
        }
        let Some(cell) = self.automation.state.cell.clone() else {
            return Some(self.run_call(call));
        };
        let revision = cell.revision();
        // What the command reads besides the backup: the selection and the
        // robot (a seed for configurations).
        let selection = self.automation.state.selection.clone();
        // The copy gets the same robot (a station file may keep another
        // robot than its linked backup's) in the same pose.
        let robot_now = self
            .automation
            .state
            .robot
            .as_ref()
            .map(|r| (r.description, r.joints));
        let call = call.clone();
        // What it is: the command as typed (shortened), a secret argument
        // masked as everywhere a call is shown.
        let text = call.masked();
        let label = if text.chars().count() > 56 {
            format!("{}…", text.chars().take(55).collect::<String>())
        } else {
            text
        };
        self.spawn_task(label, true, move |progress| {
            let mut state = crate::state::AppState::default();
            let mut cell = cell;
            // The copy reports into the task's progress bar.
            cell.set_progress(Some(progress));
            if let Some((desc, j)) = robot_now {
                state.robot = crate::robot::spawn_robot(&mut state.station, desc, cell.base).ok();
                if let Some(r) = state.robot.as_mut() {
                    r.set_joints(&mut state.station, j);
                }
            }
            state.cell = Some(cell);
            state.selection = selection;
            let mut app = AppAutomation::new(state);
            let result = {
                let mut ctx = Ctx {
                    app: &mut app,
                    settings: None,
                };
                api::run(&mut ctx, &call)
            };
            let mut edited = app.state.cell.take();
            if let Some(c) = edited.as_mut() {
                c.set_progress(None);
            }
            Box::new(move |app: &mut OpenStationApp| {
                app.finish_backup_call(&call, revision, edited, result);
            })
        });
        None
    }

    /// `backup.create`, `backup.verify` or `backup.restore` in the window,
    /// wherever the call comes from (a File menu entry, the Command line,
    /// the local API, an AI client): the arguments are read and a snapshot
    /// of the station taken here, the file work runs on a worker with
    /// progress and Cancel in the status bar, and the end comes back to the
    /// window's thread, where a restore with `open=true` opens the station
    /// the restore loaded. The commands queued after it wait for it (a
    /// script's next line may read the file it writes, or the station it
    /// opens). `then` gets the command's outcome exactly once: when it ends,
    /// or at once when it cannot start (returned too; the Command line has
    /// recorded it then).
    ///
    /// The command's parts run here and not through the engine's `run`, so
    /// its log lines are written here (`api::log_call`, `api::log_failure`:
    /// the call when it starts, a failure at its start or at its end), and
    /// the engine's refusals (an unknown argument, a missing value) come
    /// before the window's own (other work on the backup still running).
    pub(super) fn start_backup_call(
        &mut self,
        call: &Call,
        then: super::simview::CheckThen,
    ) -> Result<(), ApiError> {
        api::log_call(call);
        let job = api::check_call(call).and_then(|_| match self.tasks.backup_busy() {
            Some(busy) => Err(ApiError::new(fill(tw(W::TaskBusy), &[&busy]))),
            None => crate::api::backup_plan(&self.automation, call),
        });
        let job = match job {
            Ok(job) => job,
            Err(e) => {
                api::log_failure(call, &e);
                let result = Err(e.clone());
                self.after_call(call, &result);
                then(self, result);
                return Err(e);
            }
        };
        let call = call.clone();
        // A restore opens its station only over what was open when it
        // started (the unsaved-work question was asked then).
        let mark = crate::api::OpenMark::of(&self.automation);
        self.spawn_task(job.label(), true, move |progress| {
            let done = job.run(&progress);
            Box::new(move |app: &mut OpenStationApp| {
                let ending = if progress.cancelled() {
                    crate::api::BackupEnding::Cancelled
                } else if crate::api::OpenMark::of(&app.automation) != mark {
                    crate::api::BackupEnding::Changed
                } else {
                    crate::api::BackupEnding::Done
                };
                let result = crate::api::backup_finish(&mut app.automation, done, ending);
                if let Err(e) = &result {
                    api::log_failure(&call, e);
                }
                app.after_call(&call, &result);
                if result.as_ref().is_ok_and(|o| o.reloaded) {
                    app.after_restored_station();
                }
                then(app, result);
            })
        });
        Ok(())
    }

    /// A restored station was opened by the engine: the backup's panels
    /// follow the controller backup it links, as opening its station file
    /// does.
    fn after_restored_station(&mut self) {
        self.focus = super::Focus::None;
        if let Some(cell) = self.automation.state.cell.as_ref() {
            self.cell_ui = super::cell::CellUi::for_cell(cell, cell.origin.display().to_string());
            self.check_reach();
        }
    }

    /// A backup command done on a copy: the copy takes the backup's place
    /// when the backup did not change meanwhile.
    fn finish_backup_call(
        &mut self,
        call: &Call,
        revision: u64,
        edited: Option<crate::imported::ImportedCell>,
        result: Result<Outcome, ApiError>,
    ) {
        let unchanged = self
            .automation
            .state
            .cell
            .as_ref()
            .is_some_and(|c| c.revision() == revision);
        let result = match (result, edited) {
            (Ok(outcome), Some(mut cell)) if unchanged => {
                // The automatic answer to the program's waits is set on the
                // window's thread (`io.answer`, which does not move the
                // revision) and no command run on the copy changes it: the
                // window's value is the one that stays.
                if let Some(now) = self.automation.state.cell.as_ref() {
                    cell.response_s = now.response_s;
                }
                self.automation.state.cell = Some(cell);
                let state = &mut self.automation.state;
                state.journal.sync_cell(state.cell.as_ref());
                Ok(outcome)
            }
            (Ok(_), _) => {
                // The worker's `run` logged the call and its success; that
                // it was dropped is logged here, as `run` logs a failure.
                let e = ApiError::new(fill(tw(W::TaskStale), &[&call.name]));
                api::log_failure(call, &e);
                Err(e)
            }
            (Err(e), _) => Err(e),
        };
        if result.is_err() {
            self.console_failed();
        }
        self.after_call(call, &result);
    }

    /// The tasks in the status bar: phase, a progress bar, Cancel.
    pub(super) fn tasks_status(&mut self, ui: &mut egui::Ui) {
        for task in &self.tasks.list {
            let phase = task.progress.phase();
            let secs = task.started.elapsed().as_secs_f32();
            let text = if phase.is_empty() {
                format!("{} · {secs:.0} s", task.label)
            } else {
                format!("{} · {phase} · {secs:.0} s", task.label)
            };
            let bar = match task.progress.fraction() {
                Some(f) => egui::ProgressBar::new(f).show_percentage(),
                None => egui::ProgressBar::new(0.0).animate(true),
            };
            ui.add(bar.desired_width(140.0).desired_height(14.0))
                .on_hover_text(&text);
            ui.label(egui::RichText::new(text).small());
            if ui
                .small_button(tw(W::TaskCancel))
                .on_hover_text(tw(W::TaskCancelTip))
                .clicked()
            {
                task.progress.cancel();
            }
            ui.separator();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::in_background;

    #[test]
    fn io_commands_stay_on_the_window() {
        // Every io.* command, edits included: a copy of the backup would
        // not carry the I/O model or the undo step back.
        let io: Vec<&str> = crate::api::specs()
            .iter()
            .map(|s| s.name)
            .filter(|n| n.starts_with("io."))
            .collect();
        assert!(io.len() >= 11, "{io:?}");
        assert!(
            io.iter()
                .any(|n| crate::api::find(n).is_some_and(|s| s.edits)),
            "some io.* command edits: {io:?}"
        );
        for n in io {
            assert!(!in_background(n), "{n} must run on the window's thread");
        }
        // A backup's program edits still go to the background.
        assert!(in_background("path.reverse"));
    }

    #[test]
    fn a_name_in_other_letters_is_routed_as_in_lower_case() {
        assert!(!in_background("Collision.Matrix"));
        assert!(!in_background("IO.ANSWER"));
        assert!(!in_background("Object.Hide"));
        assert!(!in_background("SELECT"));
        assert!(in_background("Path.Reverse"));
    }
}
