//! `backup.create`, `backup.verify` and `backup.restore`: station backups
//! ([`crate::station_backup`]) through the engine.
//!
//! Without a window (scripts, `--exec`, MCP headless) each command does its
//! file work where it is called, as before. The window runs them in the
//! background with progress and Cancel, wherever the call comes from in it
//! (a File menu entry, the Command line, the local API, an AI client):
//! [`plan`] on the window's thread reads the arguments and takes what the
//! work needs (a snapshot of the station for `backup.create`), [`Job::run`]
//! does the file work on a worker, and [`finish`] on the window's thread
//! opens the restored station (`backup.restore open=true`) as the restore
//! loaded it, so the station is built once. Every path runs the same
//! functions, so the window and a script say the same.
//!
//! Cancel acts between steps: before anything is written it stops with
//! nothing written; once a restore has written its folder, the folder stays
//! and the restored station is not opened. Neither is it when what is open
//! changed while the restore ran ([`OpenMark`]: an edit, an undo, another
//! file opened): the unsaved-work question was asked before the restore
//! started, so that work was never asked about; the sentence says where the
//! restored station is.
//!
//! For the full story: docs/decisions.md, packages M7-a5 and M7-a8.

use super::commands::reads_as_path_list;
use super::{ApiError, Args, Call, Ctx, Outcome};
use crate::hook::AppAutomation;
use crate::i18n::{WorkText, fill, tw};
use crate::jobs::Progress;
use crate::state::AppState;
use crate::station_backup::{self, Loaded, Restored, SimulationSettings};
use std::path::{Path, PathBuf};

/// The commands the window runs in the background.
const NAMES: [&str; 3] = ["backup.create", "backup.verify", "backup.restore"];

/// The call is one of the station backup commands, which the window runs
/// in the background (every byte of a backup is copied, hashed and
/// written: about a second per 100 MB in an optimized build, five in a
/// debug build).
#[must_use]
pub(crate) fn runs_in_background(call: &Call) -> bool {
    NAMES.iter().any(|n| call.name.eq_ignore_ascii_case(n))
}

/// A station backup command read and ready to run on any thread.
pub(crate) struct Job {
    work: Work,
}

enum Work {
    Create {
        /// The station as it was when the command was read.
        state: Box<AppState>,
        settings: SimulationSettings,
        dest: PathBuf,
        controller: bool,
    },
    Verify {
        path: PathBuf,
    },
    Restore {
        path: PathBuf,
        to: PathBuf,
        replace: bool,
        open: bool,
    },
}

/// What a [`Job`] did, for [`finish`].
pub(crate) struct Done(Step);

enum Step {
    /// `backup.create` and `backup.verify`: their whole answer.
    Said(Result<Outcome, ApiError>),
    /// `backup.restore`: the folder is written; opening is [`finish`]'s
    /// (boxed: it holds the loaded station).
    Restored(Result<Box<RestoreStep>, ApiError>),
}

/// A restore whose folder is written.
struct RestoreStep {
    to: PathBuf,
    open: bool,
    restored: Restored,
    loaded: Loaded,
}

/// The one file or folder a `backup.*` argument names: given twice, or a
/// value that reads as several paths joined with commas, is refused.
fn one_path<'a>(a: &'a Args<'_>, key: &str) -> Result<&'a str, ApiError> {
    let value = a.need(key)?;
    let given = a
        .call()
        .args
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(key))
        .count();
    if given > 1 || reads_as_path_list(value) {
        return Err(ApiError::new(fill(
            tw(WorkText::BackupOneValue),
            &[&a.call().name, key, value],
        )));
    }
    Ok(value)
}

/// A path's last part, for a task's label.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// `backup.create` of `state`: the backup written, and what to say.
fn created(
    state: &AppState,
    settings: &SimulationSettings,
    dest: &Path,
    controller: bool,
    progress: Option<&Progress>,
) -> Result<Outcome, ApiError> {
    let out = station_backup::create_with(state, settings, dest, controller, progress)
        .map_err(|e| ApiError::new(fill(tw(WorkText::BackupCreateFailed), &[&e])))?;
    let message = fill(
        tw(WorkText::BackupWritten),
        &[
            &dest.display().to_string(),
            &out.files.to_string(),
            &out.geometry.to_string(),
            &out.rapid.to_string(),
            &out.controller_files.to_string(),
            &out.bytes.to_string(),
        ],
    );
    let mut rows: Vec<String> = settings.to_text().lines().map(str::to_owned).collect();
    if let Some(cell) = state.cell.as_ref().filter(|_| !controller) {
        rows.push(fill(
            tw(WorkText::BackupLinkKept),
            &[&cell.origin.display().to_string()],
        ));
    }
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

/// `backup.verify`: every check of the format; the rows are what the
/// backup says of itself and holds.
fn verified(path: &Path, progress: Option<&Progress>) -> Result<Outcome, ApiError> {
    if let Some(p) = progress {
        p.set_phase(tw(WorkText::BackupPhaseVerify));
    }
    let checked = station_backup::verify(path)
        .map_err(|e| ApiError::new(fill(tw(WorkText::BackupVerifyFailed), &[&e])))?;
    let h = &checked.header;
    let message = fill(
        tw(WorkText::BackupSound),
        &[
            &path.display().to_string(),
            &h.version.to_string(),
            &h.created_by,
            &checked.files.to_string(),
        ],
    );
    let mut rows = vec![
        format!("format version: {}", h.version),
        format!("created by: {}", h.created_by),
        format!("station: {}", h.station),
    ];
    if let Some(rw) = &h.robotware {
        rows.push(format!("robotware: {rw}"));
    }
    rows.push(format!("files: {}", checked.files));
    rows.push(format!("geometry files: {}", checked.geometry));
    rows.push(format!(
        "controller backup: {}",
        if checked.has_controller { "yes" } else { "no" }
    ));
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

/// The file work of `backup.restore`: the backup checked and the folder
/// written, the restored station loaded once.
fn restore_files(
    path: &Path,
    to: &Path,
    replace: bool,
    open: bool,
    progress: Option<&Progress>,
) -> Result<Box<RestoreStep>, ApiError> {
    let (restored, loaded) = station_backup::restore_loaded(path, to, replace, progress)
        .map_err(|e| ApiError::new(fill(tw(WorkText::BackupRestoreFailed), &[&e])))?;
    Ok(Box::new(RestoreStep {
        to: to.to_path_buf(),
        open,
        restored,
        loaded,
    }))
}

/// A restored station becomes what is open, as `open` opens a station file
/// (the hook's `load_station`), without reading it again.
fn install(app: &mut AppAutomation, mut state: AppState, path: &Path) {
    state.station_path = Some(path.to_path_buf());
    let _ = state.prewarm_all_in_background();
    app.state = state;
    app.last_sim = None;
    app.collisions = None;
    app.rewind_playback_state();
}

/// How a [`Job`] that ran in the background ended, as the window saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// It ran to its end; nothing happened meanwhile.
    Done,
    /// Cancel was pressed while it ran.
    Cancelled,
    /// What is open changed while it ran (an edit, an undo, another file
    /// opened): a restore does not put its station in the place of that
    /// work, which nobody was asked about.
    Changed,
}

/// The end of `backup.restore`: with `open`, the restored station is
/// opened (unless the restore was cancelled, or what is open changed,
/// meanwhile) and the robot put where the backed-up run started; what to
/// say either way.
fn finish_restore(
    app: &mut AppAutomation,
    step: Box<RestoreStep>,
    ending: Ending,
) -> Result<Outcome, ApiError> {
    let RestoreStep {
        to,
        open,
        restored,
        loaded,
    } = *step;
    let shown = to.display().to_string();
    let count = restored.files.to_string();
    let mut message = if restored.replaced {
        fill(tw(WorkText::BackupRestoredReplaced), &[&shown, &count])
    } else {
        fill(tw(WorkText::BackupRestored), &[&shown, &count])
    };
    let mut rows = vec![format!("station: {}", restored.station.display())];
    if let Some(c) = &restored.controller {
        rows.push(format!("controller backup: {}", c.display()));
    }
    rows.extend(restored.notes.iter().cloned());
    let opened = open && ending == Ending::Done;
    let not_opened = match ending {
        Ending::Done => None,
        Ending::Cancelled => Some(WorkText::BackupNotOpenedCancelled),
        Ending::Changed => Some(WorkText::BackupNotOpenedChanged),
    };
    if let Some(why) = not_opened.filter(|_| open) {
        message = format!(
            "{message} {}",
            fill(tw(why), &[&restored.station.display().to_string()])
        );
    }
    if opened {
        // The folder is written: an open that fails says so, with the
        // folder, as well as why it did not open.
        let mut state = loaded.map_err(|e| {
            ApiError::new(fill(
                tw(WorkText::BackupRestoredNotOpened),
                &[&shown, &count, &e],
            ))
        })?;
        let notes = std::mem::take(&mut state.load_notes);
        install(app, state, &restored.station);
        message = format!("{message} opened {}", restored.station.display());
        super::remember_recent(&mut app.recent, &restored.station, &mut message);
        let s = &mut app.state;
        let settings = &restored.settings;
        if let Some(robot) = &mut s.robot {
            robot.set_joints(&mut s.station, settings.run.start_joints);
        }
        if let (Some(cell), Some(response)) = (&mut s.cell, settings.input_response_s) {
            cell.response_s = response;
        }
        rows.extend(notes);
        rows.push(tw(WorkText::BackupStartPose).to_owned());
    }
    rows.extend(restored.settings.to_text().lines().map(str::to_owned));
    Ok(Outcome {
        message,
        rows,
        reloaded: opened,
    })
}

/// `path=` and `controller=` of `backup.create`.
fn create_args(a: &Args<'_>) -> Result<(PathBuf, bool), ApiError> {
    let dest = PathBuf::from(one_path(a, "path")?);
    Ok((dest, a.flag_or("controller", true)?))
}

/// `path=`, `to=`, `replace=` and `open=` of `backup.restore`.
fn restore_args(a: &Args<'_>) -> Result<(PathBuf, PathBuf, bool, bool), ApiError> {
    let path = PathBuf::from(one_path(a, "path")?);
    let to = PathBuf::from(one_path(a, "to")?);
    Ok((
        path,
        to,
        a.flag_or("replace", false)?,
        a.flag_or("open", true)?,
    ))
}

/// The work `call` asks for, read and gathered from the station now: the
/// same arguments and refusals as the command.
///
/// # Errors
/// [`ApiError`] for a call that is no station backup command or a bad
/// argument (nothing has started then).
pub(crate) fn plan(app: &AppAutomation, call: &Call) -> Result<Job, ApiError> {
    let spec = super::find(&call.name)
        .filter(|_| runs_in_background(call))
        .ok_or_else(|| ApiError::new(format!("{} is not a station backup command", call.name)))?;
    super::check_args(spec, call)?;
    let a = Args { call };
    let work = match spec.name {
        "backup.create" => {
            let (dest, controller) = create_args(&a)?;
            Work::Create {
                // Meshes are shared, not copied (as the autosave takes it).
                state: Box::new(app.state.scratch()),
                settings: SimulationSettings::of_app(app),
                dest,
                controller,
            }
        }
        "backup.verify" => Work::Verify {
            path: PathBuf::from(one_path(&a, "path")?),
        },
        _ => {
            let (path, to, replace, open) = restore_args(&a)?;
            Work::Restore {
                path,
                to,
                replace,
                open,
            }
        }
    };
    Ok(Job { work })
}

impl Job {
    /// What the status bar calls it while it runs.
    #[must_use]
    pub(crate) fn label(&self) -> String {
        match &self.work {
            Work::Create { dest, .. } => fill(tw(WorkText::BackupTaskCreate), &[&file_name(dest)]),
            Work::Verify { path } => fill(tw(WorkText::BackupTaskVerify), &[&file_name(path)]),
            Work::Restore { path, .. } => {
                fill(tw(WorkText::BackupTaskRestore), &[&file_name(path)])
            }
        }
    }

    /// Do the file work (on any thread), reporting the steps to
    /// `progress` and reading its Cancel before anything is written.
    #[must_use]
    pub(crate) fn run(self, progress: &Progress) -> Done {
        Done(match self.work {
            Work::Create {
                state,
                settings,
                dest,
                controller,
            } => Step::Said(created(
                &state,
                &settings,
                &dest,
                controller,
                Some(progress),
            )),
            Work::Verify { path } => Step::Said(verified(&path, Some(progress)).and_then(|o| {
                if progress.cancelled() {
                    Err(ApiError::new(tw(WorkText::BackupVerifyCancelled)))
                } else {
                    Ok(o)
                }
            })),
            Work::Restore {
                path,
                to,
                replace,
                open,
            } => Step::Restored(restore_files(&path, &to, replace, open, Some(progress))),
        })
    }
}

/// A finished [`Job`] on the window's thread: a restore with `open=true`
/// opens the restored station (only when it ended as [`Ending::Done`]).
/// The command's outcome.
///
/// # Errors
/// What the command refused or failed with.
pub(crate) fn finish(
    app: &mut AppAutomation,
    done: Done,
    ending: Ending,
) -> Result<Outcome, ApiError> {
    match done.0 {
        Step::Said(result) => result,
        Step::Restored(step) => finish_restore(app, step?, ending),
    }
}

/// What is open, as far as a background restore cares: the same mark
/// before and after means nothing was edited, undone or opened meanwhile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenMark {
    generation: u64,
    station: Option<PathBuf>,
    backup: Option<(PathBuf, u64)>,
}

impl OpenMark {
    /// The mark of what `app` has open now.
    #[must_use]
    pub(crate) fn of(app: &AppAutomation) -> Self {
        let s = &app.state;
        Self {
            generation: s.journal.generation(),
            station: s.station_path.clone(),
            backup: s.cell.as_ref().map(|c| (c.origin.clone(), c.revision())),
        }
    }
}

/// `backup.create path=<file> [controller=true]`: a station backup of the
/// station or the opened backup, with the settings of the last run (its
/// start pose).
pub(super) fn create(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (dest, controller) = create_args(a)?;
    let settings = SimulationSettings::of_app(ctx.app);
    created(&ctx.app.state, &settings, &dest, controller, None)
}

/// `backup.verify path=<file>`.
pub(super) fn verify(_ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    verified(Path::new(one_path(a, "path")?), None)
}

/// `backup.restore path=<file> to=<folder> [replace=false] [open=true]`:
/// the station file and controller backup into a folder in one step; with
/// `open=true` the restored station is opened (loaded once, by the
/// restore) and the robot put where the backed-up run started.
pub(super) fn restore(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let (path, to, replace, open) = restore_args(a)?;
    let step = restore_files(&path, &to, replace, open, None)?;
    finish_restore(ctx.app, step, Ending::Done)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// A fresh folder of this test's own under the system temp folder.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-backupcmds-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run(app: &mut AppAutomation, line: &str) -> Result<Outcome, ApiError> {
        let call = Call::parse(line).unwrap();
        super::super::run(
            &mut Ctx {
                app,
                settings: None,
            },
            &call,
        )
    }

    /// The restored station's file, loaded by the restore, is what
    /// `open=true` opens: one load of the station (and of the controller
    /// backup it links), not two.
    #[test]
    fn restore_open_builds_the_station_once() {
        let dir = scratch("once");
        let file = dir.join("demo.osbackup");
        let mut app = AppAutomation::new(AppState::demo());
        run(
            &mut app,
            &format!("backup.create path=\"{}\"", file.display()),
        )
        .unwrap();
        let ws = dir.join("ws");
        let mut other = AppAutomation::default();
        let before = crate::archive::loads_on_this_thread();
        let out = run(
            &mut other,
            &format!(
                "backup.restore path=\"{}\" to=\"{}\"",
                file.display(),
                ws.display()
            ),
        )
        .unwrap();
        assert_eq!(crate::archive::loads_on_this_thread() - before, 1);
        assert!(out.reloaded);
        let station = std::path::absolute(ws.join("station.ostation")).unwrap();
        assert_eq!(other.state.station_path.as_deref(), Some(station.as_path()));
        assert_eq!(
            other.state.station.objects().len(),
            app.state.station.objects().len()
        );
        assert!(out.message.contains("opened"), "{}", out.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The window's way (plan on its thread, the work on a worker, finish
    /// on its thread) says what the command says, and opens the restored
    /// station as the command does.
    #[test]
    fn plan_run_finish_says_what_the_command_says() {
        let dir = scratch("plan");
        let a = dir.join("a.osbackup");
        let b = dir.join("b.osbackup");
        let mut app = AppAutomation::new(AppState::demo());
        let direct = run(&mut app, &format!("backup.create path=\"{}\"", a.display())).unwrap();
        let call = Call::parse(&format!("backup.create path=\"{}\"", b.display())).unwrap();
        let job = plan(&app, &call).unwrap();
        assert_eq!(job.label(), "Back up station to b.osbackup");
        let done = std::thread::spawn(move || job.run(&Progress::new()))
            .join()
            .unwrap();
        let planned = finish(&mut app, done, Ending::Done).unwrap();
        assert_eq!(planned.rows, direct.rows);
        assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
        // Verify.
        let line = format!("backup.verify path=\"{}\"", b.display());
        let direct = run(&mut app, &line).unwrap();
        let job = plan(&app, &Call::parse(&line).unwrap()).unwrap();
        let planned = finish(&mut app, job.run(&Progress::new()), Ending::Done).unwrap();
        assert_eq!(planned.message, direct.message);
        assert_eq!(planned.rows, direct.rows);
        // Restore: the job opens the station when it finishes, not before.
        let ws = dir.join("ws");
        let line = format!(
            "backup.restore path=\"{}\" to=\"{}\"",
            b.display(),
            ws.display()
        );
        let mut other = AppAutomation::default();
        let job = plan(&other, &Call::parse(&line).unwrap()).unwrap();
        let done = job.run(&Progress::new());
        assert!(ws.join("station.ostation").is_file());
        assert_eq!(other.state.station_path, None);
        let out = finish(&mut other, done, Ending::Done).unwrap();
        assert!(out.reloaded);
        assert!(other.state.station_path.is_some());
        // A bad argument is refused before anything starts.
        let e = plan(&app, &Call::parse("backup.verify").unwrap())
            .err()
            .unwrap();
        assert!(e.message.contains("needs path="), "{}", e.message);
        assert!(plan(&app, &Call::parse("save").unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cancel before writing leaves nothing written; Cancel after a restore
    /// wrote its folder keeps the folder and does not open the station.
    #[test]
    fn cancel_writes_nothing_or_does_not_open() {
        let dir = scratch("cancel");
        let file = dir.join("demo.osbackup");
        let mut app = AppAutomation::new(AppState::demo());
        let stopped = Progress::new();
        stopped.cancel();
        // backup.create, cancelled: no file.
        let call = Call::parse(&format!("backup.create path=\"{}\"", file.display())).unwrap();
        let done = plan(&app, &call).unwrap().run(&stopped);
        let e = finish(&mut app, done, Ending::Cancelled).err().unwrap();
        assert!(e.message.contains("nothing changed"), "{}", e.message);
        assert!(!file.exists());
        run(
            &mut app,
            &format!("backup.create path=\"{}\"", file.display()),
        )
        .unwrap();
        // backup.verify, cancelled: no verdict.
        let call = Call::parse(&format!("backup.verify path=\"{}\"", file.display())).unwrap();
        let done = plan(&app, &call).unwrap().run(&stopped);
        let e = finish(&mut app, done, Ending::Cancelled).err().unwrap();
        assert!(e.message.contains("cancelled"), "{}", e.message);
        // backup.restore, cancelled before writing: no folder.
        let ws = dir.join("ws");
        let line = format!(
            "backup.restore path=\"{}\" to=\"{}\"",
            file.display(),
            ws.display()
        );
        let mut other = AppAutomation::default();
        let job = plan(&other, &Call::parse(&line).unwrap()).unwrap();
        let e = finish(&mut other, job.run(&stopped), Ending::Cancelled)
            .err()
            .unwrap();
        assert!(e.message.contains("nothing changed"), "{}", e.message);
        assert!(!ws.exists());
        // Cancelled after the folder was written: the folder stays, the
        // station is not opened, and the sentence says where it is.
        let job = plan(&other, &Call::parse(&line).unwrap()).unwrap();
        let done = job.run(&Progress::new());
        let out = finish(&mut other, done, Ending::Cancelled).unwrap();
        assert!(!out.reloaded);
        assert!(ws.join("station.ostation").is_file());
        assert_eq!(other.state.station_path, None);
        assert!(out.message.contains("was not opened"), "{}", out.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What is open changed while the restore ran: the folder stays, the
    /// station is not opened, and the sentence says why and where it is.
    /// The mark sees an edit, and another station opened.
    #[test]
    fn changed_meanwhile_does_not_open() {
        let dir = scratch("changed");
        let file = dir.join("demo.osbackup");
        let mut app = AppAutomation::new(AppState::demo());
        run(
            &mut app,
            &format!("backup.create path=\"{}\"", file.display()),
        )
        .unwrap();
        let mark = OpenMark::of(&app);
        assert_eq!(OpenMark::of(&app), mark);
        run(&mut app, "display.set objects=Plate mode=wireframe").unwrap();
        assert_ne!(OpenMark::of(&app), mark, "an edit");
        let fresh = AppAutomation::default();
        assert_ne!(OpenMark::of(&fresh), OpenMark::of(&app), "another station");
        let ws = dir.join("ws");
        let line = format!(
            "backup.restore path=\"{}\" to=\"{}\"",
            file.display(),
            ws.display()
        );
        let job = plan(&app, &Call::parse(&line).unwrap()).unwrap();
        let before = app.state.station_path.clone();
        let out = finish(&mut app, job.run(&Progress::new()), Ending::Changed).unwrap();
        assert!(!out.reloaded);
        assert!(ws.join("station.ostation").is_file());
        assert_eq!(app.state.station_path, before);
        assert!(
            out.message.contains("changed while the restore ran"),
            "{}",
            out.message
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_three_commands_run_in_the_background() {
        for (line, background) in [
            ("backup.create path=x", true),
            ("BACKUP.VERIFY path=x", true),
            ("backup.restore path=x to=y", true),
            ("export.package path=x", false),
            ("open path=x", false),
        ] {
            let call = Call::parse(line).unwrap();
            assert_eq!(runs_in_background(&call), background, "{line}");
        }
    }
}
