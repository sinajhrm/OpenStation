//! The application's implementation of the test-automation facade
//! (`automation-api`), exposed from M0 onward per `docs/architecture.md`.
//!
//! The hook owns the real [`AppState`] — the same state the UI draws and
//! mutates — so whatever the E2E harness asserts holds for the actual
//! application, and the suite runs headless (no window, no GPU).
//!
//! Wired so far: entity selection and listing, world poses, jogging
//! (M2/M3), and — the M4/M5 slice — `build_program` (generate + parse +
//! check + lower the station's program) and `simulate` (run it on the
//! virtual controller, drive the robot to the end state, keep the report
//! for the log/signal probes). A folder or `.tar` passed to
//! `load_station` opens a controller backup as an imported cell
//! ([`crate::imported`]): its work objects and targets become entities,
//! `SetEntityPose` on a target patches its declaration, and `simulate`
//! runs any runnable procedure of the cell. Everything a later milestone delivers
//! answers with a precise `Unsupported` error naming that milestone;
//! nothing is faked.
//!
//! M4's simulated I/O: every run takes the station's I/O model
//! ([`crate::io::IoModel::setup_for_run`]); `SetSignal` sets the value a
//! signal starts with in the next run, as `io.signal.edit initial=` does,
//! and the `Signal` probe reads the last run's last value, or that start
//! value for a signal the run never drove.
//!
//! M2's vocabulary (ADR-002 addendum): `SetDisplay` and `SetGlobalDisplay`
//! end in the same [`AppState`] calls as the `display.set` and
//! `display.global` commands, `SetSnapMode` sets what `snap.mode` sets, and
//! `PlaceTargetOnRay` places a target as a click with the Place tool does
//! ([`AppState::place_target_on_ray`]). The `Display` probe reports what
//! the renderer is told to draw ([`crate::render::plan`]): the draw
//! decision, never pixels.

use crate::display::DisplayEdit;
use crate::program::{self, Simulation};
use crate::render::plan::{self, ObjectDraw};
use crate::state::AppState;
use automation_api::{
    AutomationError, AutomationHook, BuildReport, DisplayChange, DisplayReport, DisplayStyle,
    DrawnAs, EntityId, Pose, Probe, ProbeValue, Result, SignalValue, SimulationReport,
    SimulationRequest, SnapStyle, StationOp,
};
use glam::{DQuat, DVec3};
use station_model::scene::{DisplayMode, ObjectId, Rgba};
use std::path::Path;
use viewport::camera::Ray;
use viewport::snap::SnapMode;

/// Facade over the application state for scripted E2E driving.
#[derive(Default)]
pub struct AppAutomation {
    /// The domain state. The UI layer borrows it each frame; the E2E
    /// harness drives it through the trait.
    pub state: AppState,
    /// The last simulation (UI "Simulate" or the hook's `simulate`); the
    /// probes for logs and signals read it.
    pub last_sim: Option<Simulation>,
    /// What was copied last (`copy`, Ctrl+C): it outlives the station or
    /// backup it came from, so it pastes into the next one.
    pub clip: Option<crate::clipboard::Clip>,
    /// The process templates `plate.program` can name (the window's
    /// library; the built-in examples always).
    pub templates: Vec<crate::process::ProcessTemplate>,
    /// Changes tried on a copy (`preview`), waiting for `apply`.
    pub previews: Vec<crate::agent::Preview>,
    /// File ▸ Open recent: what `open`, `save` and `import` put on top and
    /// the `recent.*` commands read. In memory unless the window, run
    /// normally, loads the user's list into it.
    pub recent: crate::recent::RecentFiles,
    /// A run of the window `perf.orbit` asked for; the window takes it at
    /// the start of its next frame. Nothing takes it without a window.
    pub perf_request: Option<crate::perf::PerfRequest>,
    /// What this run of OpenStation measured (`perf.report`): the last
    /// import, station load, pick and orbit.
    pub perf: crate::perf::PerfResults,
    /// Where the 3D view shows the last run (`playback.*`, the Run panels'
    /// Play button and slider): the window's frame clock advances it while
    /// it plays; without a window only [`AppAutomation::seek`] moves it.
    pub playback: Playback,
    /// The last collision check of the last run. It belongs to that run:
    /// whatever replaces or drops `last_sim` clears it, and a check made
    /// in the background is kept only while its run is still the last
    /// ([`crate::collision::CollisionReport::run`]).
    pub collisions: Option<crate::collision::CollisionReport>,
    /// Where this run's log files and crash reports are
    /// ([`crate::diag::DiagDirs`]): the settings folder for the window run
    /// normally, `--serve` and `--mcp`; a scratch folder in tests; `None`
    /// (memory only) everywhere else. The `diagnostics` and `log.*`
    /// commands read only from here, never from the user's folder directly.
    pub diag: Option<crate::diag::DiagDirs>,
    /// The crash folder `crash.list`, `crash.show` and the bundle read in a
    /// run that keeps no diagnostics folder (`diag` is `None`): `--script`
    /// and `--exec` set it to the settings folder's `crashes`, so a support
    /// script can list the reports after the window stopped. Only read:
    /// such a run installs no crash hook and writes no report there.
    pub crash_reports: Option<std::path::PathBuf>,
    /// The controller the `controller.*` commands act on
    /// ([`crate::controller_host`]): made at the first of them, none on a
    /// trial copy (where every one of them is refused).
    pub controller: crate::controller_host::ControllerSlot,
    /// Where the source-mode commands (`dev.source.*`) look: nowhere by
    /// default (tests, verification runs), the user's folders for the
    /// window run normally and `--exec` / `--script`, a folder of a test's
    /// own ([`crate::source::Place`]).
    pub source: crate::source::Place,
    /// The user's hooks ([`crate::hooks`]): in memory and empty unless the
    /// run loads the user's (the window run normally, `--mcp`, `--serve`,
    /// `--script`, `--exec`). Every moment of [`crate::events`] reads them
    /// here.
    pub hooks: crate::hooks::HookSet,
    /// What the last `export.backup` wrote, with the backup's revision then
    /// (its change report among it): the window takes it after the call
    /// for its Export tab and status bar. Nothing takes it without a
    /// window.
    pub last_backup_export: Option<(u64, crate::imported::ExportOutcome)>,
    /// The Python extensions of this process ([`crate::ext::ExtHost`]):
    /// made when the Developer section is on and an extension command first
    /// needs it (or at the start of a run without a window). Shared by
    /// every copy of the station made from this one.
    pub ext: Option<std::sync::Arc<crate::ext::ExtHost>>,
}

/// The viewport's playback of the last run: the same for a station's run
/// and for an opened backup's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playback {
    /// The time shown, s of robot time from the run's start.
    pub t: f64,
    /// The window advances `t` every frame.
    pub playing: bool,
    /// Robot seconds per wall-clock second while playing.
    pub rate: f64,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            t: 0.0,
            playing: false,
            rate: 1.0,
        }
    }
}

/// The sentence every `playback.*` command and [`AppAutomation::seek`]
/// answers when there is no run to show.
pub const PLAYBACK_NO_RUN: &str =
    "there is no run to play back — simulate first (simulate, or Simulate in the window)";

impl AppAutomation {
    /// Wrap existing state (the UI constructs the demo station first). The
    /// recent-files list is in memory: nothing here touches the user's.
    #[must_use]
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            last_sim: None,
            clip: None,
            templates: Vec::new(),
            previews: Vec::new(),
            recent: crate::recent::RecentFiles::in_memory(),
            perf_request: None,
            perf: crate::perf::PerfResults::default(),
            playback: Playback::default(),
            collisions: None,
            diag: None,
            crash_reports: None,
            controller: crate::controller_host::ControllerSlot::NotYet,
            source: crate::source::Place::Off,
            hooks: crate::hooks::HookSet::in_memory(),
            last_backup_export: None,
            ext: None,
        }
    }

    /// The crash folder the crash commands and the bundle read: the run's
    /// diagnostics folder's, else [`AppAutomation::crash_reports`]; `None`
    /// when the run has neither.
    #[must_use]
    pub fn crash_folder(&self) -> Option<std::path::PathBuf> {
        self.diag
            .as_ref()
            .map(crate::diag::DiagDirs::crashes)
            .or_else(|| self.crash_reports.clone())
    }

    /// A copy to try a command on: nothing done to it reaches the station,
    /// the window or a file (an AI client's change is run on one before the
    /// user decides; [`crate::agent::try_on_copy`]).
    ///
    /// The one place that says what a trial copy holds. Every field is
    /// written out, so a field added to [`AppAutomation`] later does not
    /// compile until it is decided here:
    ///
    /// - `state`: a copy of the station or backup ([`AppState::scratch`]);
    /// - `clip`, `templates`: copied, since a command may paste the clip or
    ///   name a template;
    /// - `previews`: copied, since `apply` is itself tried on a copy and
    ///   must find the change it applies;
    /// - `last_sim`: none: a trial is not a run of the program;
    /// - `recent`: an empty list in memory, so nothing tried on a copy
    ///   reads or writes the user's Open recent;
    /// - `perf_request`, `perf`: none and empty: a trial never turns the
    ///   window, and has measured nothing.
    /// - `playback`: stopped at the start: with no run there is nothing to
    ///   play back.
    /// - `collisions`: none: a collision check belongs to a run.
    /// - `diag`: none: nothing tried on a copy reads the user's logs or
    ///   crash reports or opens their folder.
    /// - `crash_reports`: none, for the same reason.
    /// - `controller`: marked as a trial copy's: the controller is one
    ///   thing, not part of the station, so no `controller.*` command runs
    ///   on a copy.
    /// - `source`: nowhere: nothing tried on a copy reads or changes the
    ///   user's sources.
    /// - `hooks`: none, in memory: nothing tried on a copy fires a hook
    ///   (subagents, try-on-copy, `hook.test` and extension runs alike).
    /// - `last_backup_export`: none: nothing tried on a copy writes a file.
    /// - `ext`: the same extensions (the `Arc` is shared), so a run tried on
    ///   a copy reaches the same extension processes; what an extension
    ///   changes there is the copy's.
    #[must_use]
    pub fn trial_copy(&self) -> Self {
        Self {
            state: self.state.scratch(),
            last_sim: None,
            clip: self.clip.clone(),
            templates: self.templates.clone(),
            previews: self.previews.clone(),
            recent: crate::recent::RecentFiles::in_memory(),
            perf_request: None,
            perf: crate::perf::PerfResults::default(),
            playback: Playback::default(),
            collisions: None,
            diag: None,
            crash_reports: None,
            controller: crate::controller_host::ControllerSlot::TrialCopy,
            source: crate::source::Place::Off,
            hooks: crate::hooks::HookSet::in_memory(),
            last_backup_export: None,
            ext: self.ext.clone(),
        }
    }

    /// The length of the last run, s of robot time.
    ///
    /// # Errors
    /// [`PLAYBACK_NO_RUN`] when nothing has run (or the run was dropped).
    pub fn playback_cycle_s(&self) -> std::result::Result<f64, String> {
        self.last_sim
            .as_ref()
            .map(|s| s.report.cycle_time_s.max(0.0))
            .ok_or_else(|| PLAYBACK_NO_RUN.to_owned())
    }

    /// Show the last run at `t` (s of robot time, clamped to the run): the
    /// robot takes the joints the run had then (interpolated between
    /// samples, [`program::joints_at`]). Playing or paused stays as it was;
    /// the `playback.*` commands, the Run panels' slider and every Go
    /// button of the window end here.
    ///
    /// # Errors
    /// [`PLAYBACK_NO_RUN`] without a run; a sentence when `t` is not a
    /// number or the run has no motion recorded.
    pub fn seek(&mut self, t: f64) -> std::result::Result<[f64; 6], String> {
        let cycle = self.playback_cycle_s()?;
        if t.is_nan() {
            return Err("the time to show is not a number".to_owned());
        }
        let t = t.clamp(0.0, cycle);
        let joints = self
            .last_sim
            .as_ref()
            .and_then(|s| program::joints_at(&s.report.trajectory, t))
            .ok_or_else(|| "the last run recorded no motion to show".to_owned())?;
        self.playback.t = t;
        if let Some(robot) = &mut self.state.robot {
            robot.set_joints(&mut self.state.station, joints);
        }
        Ok(joints)
    }

    /// Paused at the start, as when nothing has run yet (another station or
    /// backup was opened); the rate the user chose stays.
    pub(crate) fn rewind_playback_state(&mut self) {
        self.playback.t = 0.0;
        self.playback.playing = false;
    }

    /// A run just ended here (not in the window): the robot stands where it
    /// ended, so playback shows the run's end, paused.
    fn playback_at_end(&mut self) {
        self.playback.playing = false;
        self.playback.t = self
            .last_sim
            .as_ref()
            .map_or(0.0, |s| s.report.cycle_time_s.max(0.0));
    }
}

fn unsupported(feature: &str, milestone: &str) -> AutomationError {
    AutomationError::Unsupported {
        feature: format!("{feature} (lands in {milestone})"),
    }
}

fn unknown(id: &EntityId) -> AutomationError {
    AutomationError::UnknownEntity { id: id.clone() }
}

/// A virtual-controller signal value as the automation API speaks it:
/// exact 0/1 are digital, anything else analog.
fn signal_out(v: f64) -> SignalValue {
    if v == 0.0 {
        SignalValue::Digital(false)
    } else if v == 1.0 {
        SignalValue::Digital(true)
    } else {
        SignalValue::Analog(v)
    }
}

/// automation display style → the station's display mode.
fn style_in(style: DisplayStyle) -> Result<DisplayMode> {
    match style {
        DisplayStyle::Shaded => Ok(DisplayMode::Shaded),
        DisplayStyle::ShadedEdges => Ok(DisplayMode::ShadedEdges),
        DisplayStyle::Wireframe => Ok(DisplayMode::Wireframe),
        DisplayStyle::Points => Ok(DisplayMode::Points),
        DisplayStyle::BoundingBox => Ok(DisplayMode::BoundingBox),
        // The vocabulary is non-exhaustive: a style added later.
        _ => Err(unsupported("this display style", "a later milestone")),
    }
}

/// The station's display mode → automation display style.
fn style_out(mode: DisplayMode) -> DisplayStyle {
    match mode {
        DisplayMode::Shaded => DisplayStyle::Shaded,
        DisplayMode::ShadedEdges => DisplayStyle::ShadedEdges,
        DisplayMode::Wireframe => DisplayStyle::Wireframe,
        DisplayMode::Points => DisplayStyle::Points,
        DisplayMode::BoundingBox => DisplayStyle::BoundingBox,
    }
}

/// automation snap style → the viewport's snap mode.
fn snap_in(style: SnapStyle) -> Result<SnapMode> {
    match style {
        SnapStyle::Vertex => Ok(SnapMode::Vertex),
        SnapStyle::EdgeMidpoint => Ok(SnapMode::EdgeMidpoint),
        SnapStyle::FaceOrigin => Ok(SnapMode::FaceOrigin),
        SnapStyle::CircleCentre => Ok(SnapMode::CircleCentre),
        SnapStyle::Free => Ok(SnapMode::Free),
        // The vocabulary is non-exhaustive: a style added later.
        _ => Err(unsupported("this snap style", "a later milestone")),
    }
}

/// What the render plan draws for an object, as the automation API
/// reports it.
fn drawn_out(draw: ObjectDraw) -> DrawnAs {
    let nothing = DrawnAs {
        hidden: false,
        fill: false,
        edges: false,
        points: false,
        bounding_box: false,
        transparent: false,
    };
    match draw {
        ObjectDraw::Hidden => DrawnAs {
            hidden: true,
            ..nothing
        },
        // Shown, but there is no geometry to draw (a work object).
        ObjectDraw::NoGeometry => nothing,
        // The box is drawn as solid lines, whatever the opacity.
        ObjectDraw::BoundingBox { .. } => DrawnAs {
            bounding_box: true,
            ..nothing
        },
        ObjectDraw::Mesh {
            fill,
            points,
            edges,
            opacity,
            ..
        } => DrawnAs {
            fill,
            edges,
            points,
            transparent: plan::is_transparent(opacity),
            ..nothing
        },
    }
}

/// station-model pose → automation pose (mm + unit quaternion w,x,y,z).
fn pose_out(pose: station_model::scene::Pose) -> Pose {
    Pose {
        translation_mm: pose.translation.to_array(),
        rotation_wxyz: [
            pose.rotation.w,
            pose.rotation.x,
            pose.rotation.y,
            pose.rotation.z,
        ],
    }
}

/// automation pose → station-model pose. Fails on a non-finite or
/// zero-length quaternion instead of normalizing garbage silently.
fn pose_in(pose: &Pose) -> std::result::Result<station_model::scene::Pose, String> {
    let [w, x, y, z] = pose.rotation_wxyz;
    let t = pose.translation_mm;
    if !t.iter().all(|v| v.is_finite()) {
        return Err("the translation has a NaN or infinite component".to_owned());
    }
    let q = DQuat::from_xyzw(x, y, z, w);
    if !q.is_finite() || q.length_squared() < 1e-12 {
        return Err("the rotation quaternion is not normalizable".to_owned());
    }
    Ok(station_model::scene::Pose {
        translation: DVec3::from_array(t),
        rotation: q.normalize(),
    })
}

/// A virtual-controller run as the automation API reports it.
fn report_out(
    robot_name: String,
    report: &virtual_controller::exec::RunReport,
) -> SimulationReport {
    SimulationReport {
        final_joints: vec![(
            EntityId(robot_name),
            automation_api::JointValues(
                report.final_joints.iter().map(|j| j.to_degrees()).collect(),
            ),
        )],
        io_trace: report
            .io_trace
            .iter()
            .map(|e| (e.t, e.name.clone(), signal_out(e.value)))
            .collect(),
        cycle_time_s: report.cycle_time_s,
        log: report.log.clone(),
    }
}

impl AppAutomation {
    /// Run a procedure of the imported cell (any runnable one, not only
    /// `main`), from the robot's current joints.
    fn simulate_cell(
        &mut self,
        request: &SimulationRequest,
        speed_pct: u8,
    ) -> Result<SimulationReport> {
        let Some(cell) = self.state.cell.as_mut() else {
            return Err(AutomationError::InvalidState {
                reason: "no controller backup is open".to_owned(),
            });
        };
        let (robot_name, start_joints) = match &self.state.robot {
            Some(robot) => (
                self.state
                    .station
                    .object(robot.base)
                    .map_or_else(|| "robot".to_owned(), |o| o.name.clone()),
                robot.joints,
            ),
            None => ("robot".to_owned(), [0.0; 6]),
        };
        let settings = crate::imported::RunSettings {
            entry: request.entry.clone(),
            start_joints,
            // 100 % is 1.0 to the bit.
            speed_override: f64::from(speed_pct.clamp(1, 100)) / 100.0,
            warm_start: false,
        };
        let io = self.state.io.setup_for_run(Some(&*cell));
        let job = cell
            .job_with_io(&settings, io)
            .map_err(|e| AutomationError::InvalidState {
                reason: format!("simulation could not start: {e}"),
            })?;
        let started = std::time::Instant::now();
        crate::diag::log_run_start(&request.entry);
        let (report, insights) = job.run();
        let run = insights.settings.clone();
        crate::diag::log_run(&request.entry, &report);
        cell.record_run(insights);
        let out = report_out(robot_name, &report);
        let outcome = report.error.clone();
        if let Some(robot) = &mut self.state.robot {
            robot.set_joints(&mut self.state.station, report.final_joints);
        }
        self.last_sim = Some(
            Simulation::new(cell.build.image.source.clone(), Vec::new(), report).with_run(run),
        );
        self.collisions = None;
        self.playback_at_end();
        if let Some(err) = outcome {
            return Err(AutomationError::InvalidState {
                reason: format!("the program failed: {}", err.message),
            });
        }
        if started.elapsed().as_secs_f64() > request.timeout_s {
            return Err(AutomationError::InvalidState {
                reason: format!(
                    "simulation exceeded the {:.1} s wall-clock budget",
                    request.timeout_s
                ),
            });
        }
        Ok(out)
    }

    /// World pose of an imported cell's target or work object by name.
    fn cell_pose(&self, id: &EntityId) -> Option<Result<station_model::scene::Pose>> {
        let cell = self.state.cell.as_ref()?;
        if let Some(t) = cell.build.target_by_name(&id.0) {
            let pose = cell.build.targets.get(t).and_then(|t| t.world);
            return Some(pose.ok_or_else(|| AutomationError::InvalidState {
                reason: format!("target '{id}' is in a work object that cannot be placed"),
            }));
        }
        let frame = cell
            .build
            .frames
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(&id.0))?;
        Some(Ok(frame.world))
    }

    fn resolve(&self, id: &EntityId) -> Result<station_model::scene::ObjectId> {
        match self.state.object_by_name(&id.0) {
            Ok(obj) => Ok(obj),
            Err(0) => Err(unknown(id)),
            Err(n) => Err(AutomationError::InvalidState {
                reason: format!(
                    "{n} objects are named '{id}' — rename them until names are unique \
                     before driving by name"
                ),
            }),
        }
    }

    /// The object whose display an operation or probe names. A target has
    /// no display of its own: naming one says so.
    fn display_object(&self, id: &EntityId) -> Result<ObjectId> {
        match self.resolve(id) {
            Err(AutomationError::UnknownEntity { .. })
                if self.state.target_by_name(&id.0).is_some()
                    || self
                        .state
                        .cell
                        .as_ref()
                        .is_some_and(|c| c.build.target_by_name(&id.0).is_some()) =>
            {
                Err(AutomationError::InvalidState {
                    reason: format!(
                        "'{id}' is a target, and targets have no display mode, opacity or \
                         colour — name a part, a fixture, a work object or the robot"
                    ),
                })
            }
            other => other,
        }
    }

    /// The display change an operation asks for, checked, as the
    /// application's own edit.
    fn display_edit(
        &self,
        obj: ObjectId,
        id: &EntityId,
        change: DisplayChange,
    ) -> Result<DisplayEdit> {
        let refused = |why: String| AutomationError::InvalidState {
            reason: format!("cannot change the display of '{id}': {why}"),
        };
        match change {
            DisplayChange::Mode(style) => Ok(DisplayEdit::Mode(style_in(style)?)),
            DisplayChange::Visible(visible) => Ok(DisplayEdit::Visible(visible)),
            DisplayChange::Opacity(opacity) => {
                // Checked as given: the narrowing to f32 below must not
                // round a value just outside the range into it.
                if !(0.0..=1.0).contains(&opacity) {
                    return Err(refused(format!(
                        "an opacity of {opacity} is not between 0 and 1 (0 is invisible, 1 is \
                         solid)"
                    )));
                }
                Ok(DisplayEdit::Opacity(opacity as f32))
            }
            DisplayChange::ColorRgbLinear(rgb) => {
                if let Some(bad) = rgb.iter().find(|c| !(0.0..=1.0).contains(*c)) {
                    return Err(refused(format!(
                        "a colour value of {bad} is not between 0 and 1"
                    )));
                }
                // The fourth channel is kept: what is drawn uses the opacity.
                let alpha = self
                    .state
                    .station
                    .object(obj)
                    .map_or(1.0, |o| o.display.color.0[3]);
                let [r, g, b] = rgb.map(|c| c as f32);
                Ok(DisplayEdit::Color(Rgba([r, g, b, alpha])))
            }
            // The vocabulary is non-exhaustive: a change added later.
            _ => Err(unsupported("this display change", "a later milestone")),
        }
    }

    /// How an object is displayed and what the render plan draws for it.
    fn display_report(&self, obj: ObjectId) -> Option<DisplayReport> {
        let station = &self.state.station;
        let object = station.object(obj)?;
        let display = object.display;
        // Selected and outlined as the window's draw loop decides them; the
        // pointer is over nothing here.
        let selected =
            self.state.selected == Some(obj) || self.state.selection.objects.contains(&obj);
        let outlined = object
            .mesh
            .and_then(|m| station.mesh(m))
            .is_some_and(plan::outlined);
        let drawn = drawn_out(plan::object_draw(station, obj, selected, false, outlined));
        let Rgba([r, g, b, _]) = display.color;
        Some(DisplayReport {
            own_mode: style_out(display.mode),
            effective_mode: style_out(station.effective_mode(obj)?),
            visible: display.visible,
            opacity: f64::from(display.opacity()),
            color_rgb_linear: [r, g, b].map(f64::from),
            drawn,
        })
    }
}

impl AutomationHook for AppAutomation {
    fn load_station(&mut self, path: &Path) -> Result<()> {
        // A folder or `.tar` is a controller backup: open it as a cell.
        if crate::state::is_backup_path(path) {
            self.state
                .import_backup(path)
                .map_err(|e| AutomationError::StationLoad {
                    path: path.to_path_buf(),
                    reason: e.to_string(),
                })?;
            self.last_sim = None;
            self.collisions = None;
            self.rewind_playback_state();
            return Ok(());
        }
        let (loaded, timing) = crate::archive::load_file_timed(path);
        let mut state = loaded.map_err(|e| AutomationError::StationLoad {
            path: path.to_path_buf(),
            reason: e.to_string(),
        })?;
        // Timed until built (`perf.report`); nothing draws it here.
        self.perf.last_station_load = Some(crate::perf::LoadResult::station(path, &timing, &state));
        state.station_path = Some(path.to_path_buf());
        self.state = state;
        self.last_sim = None;
        self.collisions = None;
        self.rewind_playback_state();
        Ok(())
    }

    fn perform(&mut self, op: StationOp) -> Result<()> {
        match op {
            StationOp::Select { id } => {
                let obj = self.resolve(&id)?;
                self.state.selected = Some(obj);
                Ok(())
            }
            StationOp::SetEntityPose { id, pose } => {
                // A target of an imported cell (no station object by that
                // name): the edit is a patch of its declaration.
                if self.state.object_by_name(&id.0) == Err(0)
                    && let Some(cell) = &mut self.state.cell
                    && let Some(target) = cell.build.target_by_name(&id.0)
                {
                    let world = pose_in(&pose).map_err(|reason| AutomationError::InvalidState {
                        reason: format!("cannot set the pose of '{id}': {reason}"),
                    })?;
                    return cell.set_target_world(target, world).map_err(|e| {
                        AutomationError::InvalidState {
                            reason: format!("cannot move target '{id}': {e}"),
                        }
                    });
                }
                // A station target (no object by that name): it stays in its
                // work object.
                if self.state.object_by_name(&id.0) == Err(0)
                    && let Some(target) = self.state.target_by_name(&id.0)
                {
                    let world = pose_in(&pose).map_err(|reason| AutomationError::InvalidState {
                        reason: format!("cannot set the pose of '{id}': {reason}"),
                    })?;
                    if self.state.set_station_target_world(target, world) {
                        return Ok(());
                    }
                    return Err(AutomationError::InvalidState {
                        reason: format!("target '{id}' references a missing frame"),
                    });
                }
                let obj = self.resolve(&id)?;
                if self.state.station.object(obj).map(|o| o.kind)
                    == Some(station_model::scene::ObjectKind::RobotLink)
                {
                    return Err(AutomationError::InvalidState {
                        reason: format!(
                            "'{id}' is a robot link; its pose is driven by the joint \
                             values — use SetJointValues on the robot instead"
                        ),
                    });
                }
                let world = pose_in(&pose).map_err(|reason| AutomationError::InvalidState {
                    reason: format!("cannot set the pose of '{id}': {reason}"),
                })?;
                // The op speaks world coordinates; re-express as a local pose
                // under the object's parent.
                let parent_world = self
                    .state
                    .station
                    .object(obj)
                    .and_then(|o| o.parent)
                    .and_then(|p| self.state.station.world_pose(p))
                    .unwrap_or(station_model::scene::Pose::IDENTITY);
                // As one undo step, like a drag in the view.
                self.state
                    .set_object_pose(obj, parent_world.inverse().compose(world));
                Ok(())
            }
            StationOp::SetJointValues { id, joints } => {
                let obj = self.resolve(&id)?;
                let Some(robot) = &mut self.state.robot else {
                    return Err(AutomationError::InvalidState {
                        reason: "the station has no robot".to_owned(),
                    });
                };
                if robot.base != obj {
                    return Err(AutomationError::InvalidState {
                        reason: format!("'{id}' is not a mechanism; jog the robot base object"),
                    });
                }
                if joints.0.len() != 6 {
                    return Err(AutomationError::InvalidState {
                        reason: format!("'{id}' has 6 joints, got {} values", joints.0.len()),
                    });
                }
                let mut values = [0.0; 6];
                for (i, deg) in joints.0.iter().enumerate() {
                    let rad = deg.to_radians();
                    if !rad.is_finite() || !robot.model.limits[i].contains(rad) {
                        return Err(AutomationError::InvalidState {
                            reason: format!(
                                "axis {} value {deg}° is outside its working range",
                                i + 1
                            ),
                        });
                    }
                    values[i] = rad;
                }
                robot.set_joints(&mut self.state.station, values);
                Ok(())
            }
            StationOp::SetSignal { name, value } => {
                // The value the signal starts with in the next run, as
                // `io.signal.edit names=<name> initial=<v>` sets it (one
                // undo step). Forcing a signal during a live run belongs
                // to the controller services (M4-c4, M4-c5).
                if name.contains([',', '*'])
                    || name.trim().is_empty()
                    || name.trim_start().starts_with('@')
                {
                    return Err(AutomationError::InvalidState {
                        reason: format!("'{name}' is not one signal name"),
                    });
                }
                let call = crate::api::Call::new("io.signal.edit")
                    .with("names", &name)
                    .with("initial", crate::api::facade_value(value));
                let mut ctx = crate::api::Ctx {
                    app: self,
                    settings: None,
                };
                crate::api::run(&mut ctx, &call).map(|_| ()).map_err(|e| {
                    AutomationError::InvalidState {
                        reason: format!("cannot set signal '{name}': {}", e.message),
                    }
                })
            }
            StationOp::SetDisplay { id, change } => {
                let obj = self.display_object(&id)?;
                let edit = self.display_edit(obj, &id, change)?;
                // What `display.set` calls: one undo step.
                self.state
                    .set_display(&[obj], edit, None)
                    .map(|_| ())
                    .map_err(|e| AutomationError::InvalidState {
                        reason: format!("cannot change the display of '{id}': {e}"),
                    })
            }
            StationOp::SetGlobalDisplay { mode } => {
                let mode = mode.map(style_in).transpose()?;
                // What `display.global` calls: a setting of the view.
                self.state.set_global_display(mode);
                Ok(())
            }
            StationOp::SetSnapMode { mode } => {
                self.state.snap_mode = snap_in(mode)?;
                Ok(())
            }
            StationOp::PlaceTargetOnRay {
                name,
                origin_mm,
                direction,
            } => {
                let ray = Ray {
                    origin: DVec3::from_array(origin_mm),
                    dir: DVec3::from_array(direction),
                };
                // What a click with the Place tool calls after the ray
                // through its pixel: one undo step.
                self.state
                    .place_target_on_ray(ray, name.as_deref())
                    .map(|_| ())
                    .map_err(|e| AutomationError::InvalidState {
                        reason: format!(
                            "no target was placed on the ray from {origin_mm:?} mm along \
                             {direction:?}: {e}"
                        ),
                    })
            }
            _ => Err(unsupported("this station operation", "a later milestone")),
        }
    }

    fn build_program(&mut self) -> Result<BuildReport> {
        if let Some(cell) = &self.state.cell {
            // The cell rebuilds on every edit; report its current build,
            // located in the cell's own files.
            return Ok(BuildReport {
                success: cell.build.is_clean(),
                diagnostics: cell
                    .build
                    .diagnostics
                    .iter()
                    .map(|d| format!("{}: {}: {}", d.severity, cell.describe_at(d.at), d.message))
                    .collect(),
            });
        }
        // What the station runs: its paths' text, or its code as written.
        let built =
            program::build_station(&self.state).map_err(|e| AutomationError::InvalidState {
                reason: e.to_string(),
            })?;
        Ok(BuildReport {
            success: built.is_clean(),
            diagnostics: built
                .diagnostics
                .iter()
                .map(|d| format!("{}: {}", d.severity, d.message))
                .collect(),
        })
    }

    fn simulate(&mut self, request: &SimulationRequest) -> Result<SimulationReport> {
        self.simulate_with(request, 100)
    }

    fn probe(&self, probe: &Probe) -> Result<ProbeValue> {
        self.probe_value(probe)
    }
}

impl AppAutomation {
    /// [`AutomationHook::simulate`] at a speed override of `speed_pct`
    /// percent (1 to 100; 100 is what `simulate` runs at): the engine's
    /// `simulate speed=`. The request type of the automation API stays as
    /// it is; the override is this application's own.
    ///
    /// # Errors
    /// As [`AutomationHook::simulate`].
    pub fn simulate_with(
        &mut self,
        request: &SimulationRequest,
        speed_pct: u8,
    ) -> Result<SimulationReport> {
        if self.state.cell.is_some() {
            return self.simulate_cell(request, speed_pct);
        }
        if !request.entry.eq_ignore_ascii_case("main") {
            return Err(AutomationError::InvalidState {
                reason: format!(
                    "unknown entry '{}' — the station program's entry is 'main'",
                    request.entry
                ),
            });
        }
        let Some(robot) = self.state.robot.as_ref() else {
            return Err(AutomationError::InvalidState {
                reason: "the station has no robot to simulate with".to_owned(),
            });
        };
        let started = std::time::Instant::now();
        crate::diag::log_run_start("main");
        // The one station run: the window's and a hosted controller's runs
        // take the same text and options.
        let sim = program::run_station(
            &self.state,
            &program::RunConfig::new("main", speed_pct),
            &program::RunControls::default(),
        )
        .map_err(|e| AutomationError::InvalidState {
            reason: format!("simulation could not start: {e}"),
        })?;
        let report = &sim.report;
        crate::diag::log_run("main", report);
        let outcome = report.error.clone();
        let robot_name = self
            .state
            .station
            .object(robot.base)
            .map_or_else(|| "robot".to_owned(), |o| o.name.clone());
        let out = report_out(robot_name, report);
        // Drive the station robot to the end state, as a real run would.
        if let Some(robot) = &mut self.state.robot {
            robot.set_joints(&mut self.state.station, report.final_joints);
        }
        self.last_sim = Some(sim);
        self.collisions = None;
        self.playback_at_end();
        if let Some(err) = outcome {
            return Err(AutomationError::InvalidState {
                reason: format!("the program failed: {}", err.message),
            });
        }
        if started.elapsed().as_secs_f64() > request.timeout_s {
            return Err(AutomationError::InvalidState {
                reason: format!(
                    "simulation exceeded the {:.1} s wall-clock budget",
                    request.timeout_s
                ),
            });
        }
        Ok(out)
    }

    /// [`AutomationHook::probe`].
    fn probe_value(&self, probe: &Probe) -> Result<ProbeValue> {
        match probe {
            Probe::EntityList => {
                let mut names: Vec<EntityId> = self
                    .state
                    .station
                    .objects()
                    .iter()
                    .map(|o| EntityId(o.name.clone()))
                    .collect();
                names.extend(
                    self.state
                        .station
                        .targets()
                        .iter()
                        .map(|t| EntityId(t.name.clone())),
                );
                // An imported cell's work objects, then its targets.
                if let Some(cell) = &self.state.cell {
                    names.extend(cell.build.frames.iter().map(|f| EntityId(f.name.clone())));
                    names.extend(cell.build.targets.iter().map(|t| EntityId(t.name.clone())));
                }
                Ok(ProbeValue::Entities(names))
            }
            Probe::EntityPose(id) => {
                // Objects first; a target with the name answers otherwise.
                if let Ok(obj) = self.resolve(id) {
                    let pose = self.state.station.world_pose(obj).ok_or_else(|| {
                        AutomationError::InvalidState {
                            reason: format!("'{id}' has no resolvable world pose"),
                        }
                    })?;
                    return Ok(ProbeValue::Pose(pose_out(pose)));
                }
                if let Some(t) = self.state.target_by_name(&id.0) {
                    let pose = self.state.station.target_world_pose(t).ok_or_else(|| {
                        AutomationError::InvalidState {
                            reason: format!("target '{id}' references a missing frame"),
                        }
                    })?;
                    return Ok(ProbeValue::Pose(pose_out(pose)));
                }
                match self.cell_pose(id) {
                    Some(pose) => Ok(ProbeValue::Pose(pose_out(pose?))),
                    None => Err(unknown(id)),
                }
            }
            Probe::JointState(id) => {
                let obj = self.resolve(id)?;
                let Some(robot) = &self.state.robot else {
                    return Err(AutomationError::InvalidState {
                        reason: "the station has no robot".to_owned(),
                    });
                };
                if robot.base != obj {
                    return Err(AutomationError::InvalidState {
                        reason: format!("'{id}' is not a mechanism"),
                    });
                }
                Ok(ProbeValue::Joints(automation_api::JointValues(
                    robot.joints.iter().map(|j| j.to_degrees()).collect(),
                )))
            }
            Probe::Signal(name) => {
                // The last run's last value; a signal it never drove reads
                // the value it starts with in the list (what `SetSignal`
                // sets), so set-then-probe needs no run.
                let last = self.last_sim.as_ref().and_then(|sim| {
                    sim.report
                        .io_trace
                        .iter()
                        .rev()
                        .find(|e| e.name.eq_ignore_ascii_case(name))
                });
                if let Some(e) = last {
                    return Ok(ProbeValue::Signal(signal_out(e.value)));
                }
                let listed = self
                    .state
                    .io
                    .rows(self.state.cell.as_ref())
                    .into_iter()
                    .find(|r| r.name.eq_ignore_ascii_case(name));
                match (listed, &self.last_sim) {
                    (Some(r), _) => Ok(ProbeValue::Signal(signal_out(r.initial))),
                    (None, None) => Err(AutomationError::InvalidState {
                        reason: format!(
                            "no simulation has run yet and no signal named '{name}' is listed \
                             — call simulate first, or io.signal.add it"
                        ),
                    }),
                    (None, Some(_)) => Err(AutomationError::InvalidState {
                        reason: format!(
                            "the last run never drove a signal named '{name}', and it is not \
                             in the signal list"
                        ),
                    }),
                }
            }
            Probe::ExecutionLog => {
                let Some(sim) = &self.last_sim else {
                    return Err(AutomationError::InvalidState {
                        reason: "no simulation has run yet — call simulate first".to_owned(),
                    });
                };
                Ok(ProbeValue::Log(sim.report.log.clone()))
            }
            Probe::Display(id) => {
                let obj = self.display_object(id)?;
                self.display_report(obj)
                    .map(ProbeValue::Display)
                    .ok_or_else(|| unknown(id))
            }
            Probe::GlobalDisplay => Ok(ProbeValue::GlobalDisplay(
                self.state.station.global_mode.map(style_out),
            )),
            _ => Err(unsupported("this probe", "a later milestone")),
        }
    }

    /// The canonical text of the last run's execution log: every executed
    /// statement and every event with its virtual time in whole
    /// microseconds and its `Module:line:col`
    /// ([`virtual_controller::execlog`]). The same bytes for the same
    /// program, options and actions, whichever way the run was started
    /// (`simulate`, the window, a hosted controller). `None` without a
    /// run, or when the text the run was made from no longer builds.
    ///
    /// The `ExecutionLog` probe keeps giving the report log; this is the
    /// log that is hashed and compared between runs.
    #[must_use]
    pub fn last_exec_log_text(&self) -> Option<String> {
        let sim = self.last_sim.as_ref()?;
        crate::vcbuild::canonical_log(&self.state, &sim.source, &sim.report.exec_log)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_is_actionable() {
        let mut app = AppAutomation::default();
        let err = app
            .load_station(Path::new("does-not-exist.ostation"))
            .unwrap_err();
        assert!(err.to_string().contains("does-not-exist"), "got: {err}");
        // An empty default station: the program has no rows, no robot.
        let err = app.build_program().unwrap_err();
        assert!(err.to_string().contains("no moves"), "got: {err}");
        let err = app
            .simulate(&SimulationRequest {
                entry: "main".to_owned(),
                timeout_s: 1.0,
            })
            .unwrap_err();
        assert!(err.to_string().contains("no robot"), "got: {err}");
        // Probes that need a run say so.
        let err = app.probe(&Probe::ExecutionLog).unwrap_err();
        assert!(err.to_string().contains("simulate first"), "got: {err}");
    }

    #[test]
    fn hook_is_usable_as_trait_object() {
        let hook: Box<dyn AutomationHook> = Box::<AppAutomation>::default();
        drop(hook);
    }

    #[test]
    fn select_and_pose_probe_drive_the_real_state() {
        let mut app = AppAutomation::new(AppState::demo());
        app.perform(StationOp::Select {
            id: EntityId("Plate".to_owned()),
        })
        .unwrap();
        assert!(app.state.selected.is_some());

        let err = app
            .perform(StationOp::Select {
                id: EntityId("nope".to_owned()),
            })
            .unwrap_err();
        assert!(err.to_string().contains("nope"), "got: {err}");

        // Target poses resolve through their work object.
        let got = app
            .probe(&Probe::EntityPose(EntityId("Target_10".to_owned())))
            .unwrap();
        match got {
            ProbeValue::Pose(p) => {
                assert_eq!(p.translation_mm, [1500.0, -50.0, 730.0]);
                // The tool points straight down into the plate: the
                // robtarget orientation [0, 1, 0, 0].
                let [w, x, y, z] = p.rotation_wxyz;
                assert!(
                    w.abs() < 1e-12 && (x - 1.0).abs() < 1e-12,
                    "{:?}",
                    p.rotation_wxyz
                );
                assert!(y.abs() < 1e-12 && z.abs() < 1e-12);
            }
            other => panic!("expected a pose, got {other:?}"),
        }
    }

    #[test]
    fn set_entity_pose_round_trips_through_the_probe() {
        let mut app = AppAutomation::new(AppState::demo());
        let id = EntityId("Plate".to_owned());
        let want = Pose {
            translation_mm: [10.0, 20.0, 30.0],
            // 90° about Z: w = cos(45°), z = sin(45°).
            rotation_wxyz: [
                std::f64::consts::FRAC_1_SQRT_2,
                0.0,
                0.0,
                std::f64::consts::FRAC_1_SQRT_2,
            ],
        };
        app.perform(StationOp::SetEntityPose {
            id: id.clone(),
            pose: want,
        })
        .unwrap();
        let got = app.probe(&Probe::EntityPose(id.clone())).unwrap();
        match got {
            ProbeValue::Pose(p) => {
                for (a, b) in p.translation_mm.iter().zip(want.translation_mm) {
                    assert!((a - b).abs() < 1e-9);
                }
                for (a, b) in p.rotation_wxyz.iter().zip(want.rotation_wxyz) {
                    assert!((a - b).abs() < 1e-9);
                }
            }
            other => panic!("expected a pose, got {other:?}"),
        }

        // A garbage quaternion is refused with an actionable message.
        let err = app
            .perform(StationOp::SetEntityPose {
                id,
                pose: Pose {
                    translation_mm: [0.0; 3],
                    rotation_wxyz: [0.0; 4],
                },
            })
            .unwrap_err();
        assert!(err.to_string().contains("quaternion"), "got: {err}");
    }

    #[test]
    fn a_station_target_moves_through_the_hook_and_keeps_its_work_object() {
        let mut app = AppAutomation::new(AppState::demo());
        let id = EntityId("Target_20".to_owned());
        let ProbeValue::Pose(mut pose) = app.probe(&Probe::EntityPose(id.clone())).unwrap() else {
            panic!("EntityPose answered with the wrong variant");
        };
        let t = app.state.target_by_name("Target_20").unwrap();
        let frame = app
            .state
            .station
            .targets()
            .iter()
            .find(|x| x.id == t)
            .unwrap()
            .frame;
        pose.translation_mm[2] += 7.5;
        app.perform(StationOp::SetEntityPose {
            id: id.clone(),
            pose,
        })
        .unwrap();
        let ProbeValue::Pose(back) = app.probe(&Probe::EntityPose(id)).unwrap() else {
            panic!("EntityPose answered with the wrong variant");
        };
        for (a, b) in back.translation_mm.iter().zip(pose.translation_mm) {
            assert!((a - b).abs() < 1e-9);
        }
        let after = app.state.station.targets().iter().find(|x| x.id == t);
        assert_eq!(after.unwrap().frame, frame, "still in its work object");
        // The generated program follows the target.
        assert!(app.build_program().unwrap().success);
    }

    #[test]
    fn entity_list_covers_objects_and_targets() {
        let app = AppAutomation::new(AppState::demo());
        let ProbeValue::Entities(list) = app.probe(&Probe::EntityList).unwrap() else {
            panic!("expected an entity list");
        };
        let names: Vec<&str> = list.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "Table",
                "Plate",
                "wobj_plate",
                "IRB4600",
                "IRB4600_link1",
                "IRB4600_link2",
                "IRB4600_link3",
                "IRB4600_link4",
                "IRB4600_link5",
                "IRB4600_link6",
                "Target_10",
                "Target_20",
                "Target_30",
                "Target_40",
            ]
        );
    }

    #[test]
    fn build_and_simulate_run_the_demo_program_through_the_hook() {
        let mut app = AppAutomation::new(AppState::demo());
        let built = app.build_program().unwrap();
        assert!(built.success, "diagnostics: {:?}", built.diagnostics);
        assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);

        let report = app
            .simulate(&SimulationRequest {
                entry: "main".to_owned(),
                timeout_s: 30.0,
            })
            .unwrap();
        assert!(report.cycle_time_s > 0.0);
        assert_eq!(report.final_joints.len(), 1);
        assert_eq!(report.final_joints[0].0, EntityId("IRB4600".to_owned()));
        assert_eq!(report.final_joints[0].1.0.len(), 6);
        assert!(report.io_trace.is_empty());
        assert!(report.log.iter().any(|l| l.contains("MoveL Target_20")));
        assert!(report.log.iter().any(|l| l.contains("MoveC Target_40")));

        // The station robot was driven to the end state.
        match app
            .probe(&Probe::JointState(EntityId("IRB4600".to_owned())))
            .unwrap()
        {
            ProbeValue::Joints(j) => {
                for (got, want) in j.0.iter().zip(&report.final_joints[0].1.0) {
                    assert!((got - want).abs() < 1e-9);
                }
            }
            other => panic!("expected joints, got {other:?}"),
        }

        // The log probe replays the run's log; the signal probe is honest
        // about a signal the program never drove.
        match app.probe(&Probe::ExecutionLog).unwrap() {
            ProbeValue::Log(log) => assert_eq!(log, report.log),
            other => panic!("expected a log, got {other:?}"),
        }
        let err = app.probe(&Probe::Signal("do_weld".to_owned())).unwrap_err();
        assert!(err.to_string().contains("never drove"), "got: {err}");

        // A wrong entry name is refused with the real entry named.
        let err = app
            .simulate(&SimulationRequest {
                entry: "startup".to_owned(),
                timeout_s: 30.0,
            })
            .unwrap_err();
        assert!(err.to_string().contains("'main'"), "got: {err}");
    }

    #[test]
    fn load_station_through_the_hook_restores_the_simulation() {
        let dir =
            std::env::temp_dir().join(format!("openstation-hook-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("demo.ostation");
        crate::archive::save_file(&AppState::demo(), &path).unwrap();

        let mut app = AppAutomation::default();
        app.load_station(&path).unwrap();
        assert_eq!(app.state.station.targets().len(), 4);
        let report = app
            .simulate(&SimulationRequest {
                entry: "main".to_owned(),
                timeout_s: 30.0,
            })
            .unwrap();

        // Deterministic: the loaded station runs the identical program.
        let direct = AppState::demo();
        let robot = direct.robot.as_ref().unwrap();
        let sim = crate::program::simulate(&direct.station, robot, &direct.program).unwrap();
        assert_eq!(report.log, sim.report.log);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn id(name: &str) -> EntityId {
        EntityId(name.to_owned())
    }

    fn display(app: &AppAutomation, name: &str) -> DisplayReport {
        match app.probe(&Probe::Display(id(name))).unwrap() {
            ProbeValue::Display(report) => report,
            other => panic!("expected a display report, got {other:?}"),
        }
    }

    fn global(app: &AppAutomation) -> Option<DisplayStyle> {
        match app.probe(&Probe::GlobalDisplay).unwrap() {
            ProbeValue::GlobalDisplay(mode) => mode,
            other => panic!("expected the global display mode, got {other:?}"),
        }
    }

    fn set_display(app: &mut AppAutomation, name: &str, change: DisplayChange) {
        app.perform(StationOp::SetDisplay {
            id: id(name),
            change,
        })
        .unwrap();
    }

    /// What is drawn, with only the named parts set.
    fn drawn(fill: bool, edges: bool, points: bool, bounding_box: bool) -> DrawnAs {
        DrawnAs {
            hidden: false,
            fill,
            edges,
            points,
            bounding_box,
            transparent: false,
        }
    }

    #[test]
    fn display_ops_round_trip_through_probes() {
        let mut app = AppAutomation::new(AppState::demo());
        let before = display(&app, "Plate");
        assert_eq!(before.own_mode, DisplayStyle::Shaded);
        assert_eq!(before.effective_mode, DisplayStyle::Shaded);
        assert!(before.visible);
        assert_eq!(before.opacity, 1.0);
        assert_eq!(before.drawn, drawn(true, false, false, false));
        assert_eq!(global(&app), None);

        // Each mode: the probe reports it, and what the render plan draws.
        let rows = [
            (DisplayStyle::Shaded, drawn(true, false, false, false)),
            (DisplayStyle::ShadedEdges, drawn(true, true, false, false)),
            (DisplayStyle::Wireframe, drawn(false, true, false, false)),
            (DisplayStyle::Points, drawn(false, false, true, false)),
            (DisplayStyle::BoundingBox, drawn(false, false, false, true)),
        ];
        for (style, want) in rows {
            set_display(&mut app, "Plate", DisplayChange::Mode(style));
            let got = display(&app, "Plate");
            assert_eq!(got.own_mode, style);
            assert_eq!(got.effective_mode, style);
            assert_eq!(got.drawn, want, "{style:?}");
            // Only the plate changed.
            assert_eq!(display(&app, "Table").own_mode, DisplayStyle::Shaded);
        }

        // A global mode decides what is drawn; the own mode stays.
        app.perform(StationOp::SetGlobalDisplay {
            mode: Some(DisplayStyle::Wireframe),
        })
        .unwrap();
        assert_eq!(global(&app), Some(DisplayStyle::Wireframe));
        let plate = display(&app, "Plate");
        assert_eq!(plate.own_mode, DisplayStyle::BoundingBox);
        assert_eq!(plate.effective_mode, DisplayStyle::Wireframe);
        assert_eq!(plate.drawn, drawn(false, true, false, false));
        let table = display(&app, "Table");
        assert_eq!(table.own_mode, DisplayStyle::Shaded);
        assert_eq!(table.effective_mode, DisplayStyle::Wireframe);
        app.perform(StationOp::SetGlobalDisplay { mode: None })
            .unwrap();
        assert_eq!(global(&app), None);
        assert_eq!(
            display(&app, "Plate").effective_mode,
            DisplayStyle::BoundingBox
        );

        // Hidden, see-through, coloured: read back exactly.
        set_display(&mut app, "Plate", DisplayChange::Mode(DisplayStyle::Shaded));
        set_display(&mut app, "Plate", DisplayChange::Visible(false));
        let hidden = display(&app, "Plate");
        assert!(!hidden.visible);
        assert_eq!(
            hidden.drawn,
            DrawnAs {
                hidden: true,
                ..drawn(false, false, false, false)
            }
        );
        set_display(&mut app, "Plate", DisplayChange::Visible(true));
        set_display(&mut app, "Plate", DisplayChange::Opacity(0.5));
        let glassy = display(&app, "Plate");
        assert_eq!(glassy.opacity, 0.5);
        assert_eq!(
            glassy.drawn,
            DrawnAs {
                transparent: true,
                ..drawn(true, false, false, false)
            }
        );
        set_display(
            &mut app,
            "Plate",
            DisplayChange::ColorRgbLinear([0.25, 0.5, 0.75]),
        );
        assert_eq!(display(&app, "Plate").color_rgb_linear, [0.25, 0.5, 0.75]);

        // The ops are the application's own display edits: each change of
        // the plate above is one undo step, and undo takes the last back.
        // (Four modes of the loop changed something, Shaded did not; then
        // back to Shaded, hidden, shown, the opacity and the colour.)
        let steps = app.state.journal.undo_len();
        assert_eq!(steps, 4 + 5);
        assert!(app.state.undo().is_ok());
        assert_eq!(
            display(&app, "Plate").color_rgb_linear,
            before.color_rgb_linear
        );
        // The global mode was never an undo step.
        assert_eq!(app.state.journal.undo_len(), steps - 1);

        // Refusals say what is wrong and change nothing.
        let shown = display(&app, "Plate");
        for (change, word) in [
            (DisplayChange::Opacity(1.5), "between 0 and 1"),
            (DisplayChange::Opacity(f64::NAN), "between 0 and 1"),
            (
                DisplayChange::ColorRgbLinear([0.1, -0.2, 0.3]),
                "between 0 and 1",
            ),
        ] {
            let err = app
                .perform(StationOp::SetDisplay {
                    id: id("Plate"),
                    change,
                })
                .unwrap_err();
            assert!(err.to_string().contains(word), "{change:?}: {err}");
            assert!(err.to_string().contains("Plate"), "{change:?}: {err}");
        }
        assert_eq!(display(&app, "Plate"), shown);
        // A target has no display; an unknown name is unknown.
        let err = app.probe(&Probe::Display(id("Target_10"))).unwrap_err();
        assert!(err.to_string().contains("is a target"), "got: {err}");
        let err = app
            .perform(StationOp::SetDisplay {
                id: id("Target_10"),
                change: DisplayChange::Visible(false),
            })
            .unwrap_err();
        assert!(err.to_string().contains("is a target"), "got: {err}");
        let err = app.probe(&Probe::Display(id("nope"))).unwrap_err();
        assert!(
            matches!(err, AutomationError::UnknownEntity { .. }),
            "got: {err}"
        );
        // The robot's links and a work object answer too (no geometry: the
        // work object draws nothing here, and is not hidden).
        assert_eq!(
            display(&app, "IRB4600_link3").drawn,
            drawn(true, false, false, false)
        );
        assert_eq!(
            display(&app, "wobj_plate").drawn,
            drawn(false, false, false, false)
        );
    }

    #[test]
    fn a_selected_object_reports_its_outline() {
        // The probe answers what the window draws: the selection is
        // outlined, so edges are drawn for a shaded part once selected.
        let mut app = AppAutomation::new(AppState::demo());
        assert!(!display(&app, "Plate").drawn.edges);
        app.perform(StationOp::Select { id: id("Plate") }).unwrap();
        assert!(display(&app, "Plate").drawn.edges);
        assert!(!display(&app, "Table").drawn.edges);
    }

    #[test]
    fn every_new_op_and_probe_is_wired() {
        // `perform` and `probe` end in a catch-all that answers
        // Unsupported, which would hide a variant nobody wired: each of
        // M2's must answer something else.
        let mut app = AppAutomation::new(AppState::demo());
        // The arm aside, so nothing is between a ray from above and the
        // plate.
        app.state.set_robot_joint(0, f64::to_radians(-90.0));
        let ops = [
            StationOp::SetDisplay {
                id: id("Plate"),
                change: DisplayChange::Mode(DisplayStyle::Wireframe),
            },
            StationOp::SetDisplay {
                id: id("Plate"),
                change: DisplayChange::Visible(true),
            },
            StationOp::SetDisplay {
                id: id("Plate"),
                change: DisplayChange::Opacity(0.25),
            },
            StationOp::SetDisplay {
                id: id("Plate"),
                change: DisplayChange::ColorRgbLinear([0.1, 0.2, 0.3]),
            },
            StationOp::SetGlobalDisplay {
                mode: Some(DisplayStyle::Points),
            },
            StationOp::SetGlobalDisplay { mode: None },
            StationOp::SetSnapMode {
                mode: SnapStyle::FaceOrigin,
            },
            StationOp::PlaceTargetOnRay {
                name: None,
                origin_mm: [1600.0, 0.0, 5000.0],
                direction: [0.0, 0.0, -1.0],
            },
        ];
        for op in ops {
            let what = format!("{op:?}");
            let result = app.perform(op);
            assert!(result.is_ok(), "{what}: {result:?}");
        }
        for probe in [Probe::Display(id("Plate")), Probe::GlobalDisplay] {
            let result = app.probe(&probe);
            assert!(result.is_ok(), "{probe:?}: {result:?}");
        }
        // Every display and snap style is wired, each to its own mode.
        let modes = [
            (DisplayStyle::Shaded, DisplayMode::Shaded),
            (DisplayStyle::ShadedEdges, DisplayMode::ShadedEdges),
            (DisplayStyle::Wireframe, DisplayMode::Wireframe),
            (DisplayStyle::Points, DisplayMode::Points),
            (DisplayStyle::BoundingBox, DisplayMode::BoundingBox),
        ];
        assert_eq!(modes.map(|m| m.1), DisplayMode::ALL);
        for (style, mode) in modes {
            app.perform(StationOp::SetGlobalDisplay { mode: Some(style) })
                .unwrap();
            assert_eq!(app.state.station.global_mode, Some(mode));
            assert_eq!(global(&app), Some(style));
        }
        let snaps = [
            (SnapStyle::Vertex, SnapMode::Vertex),
            (SnapStyle::EdgeMidpoint, SnapMode::EdgeMidpoint),
            (SnapStyle::FaceOrigin, SnapMode::FaceOrigin),
            (SnapStyle::CircleCentre, SnapMode::CircleCentre),
            (SnapStyle::Free, SnapMode::Free),
        ];
        assert_eq!(snaps.map(|s| s.1), SnapMode::ALL);
        for (style, mode) in snaps {
            app.perform(StationOp::SetSnapMode { mode: style }).unwrap();
            assert_eq!(app.state.snap_mode, mode);
        }
    }

    #[test]
    fn a_target_is_placed_on_a_ray_through_the_hook() {
        let mut app = AppAutomation::new(AppState::demo());
        app.state.set_robot_joint(0, f64::to_radians(-90.0));
        app.perform(StationOp::SetSnapMode {
            mode: SnapStyle::EdgeMidpoint,
        })
        .unwrap();
        // The direction need not be unit length.
        app.perform(StationOp::PlaceTargetOnRay {
            name: Some("pEdge".to_owned()),
            origin_mm: [1550.0, -40.0, 5000.0],
            direction: [0.0, 0.0, -250.0],
        })
        .unwrap();
        let ProbeValue::Pose(pose) = app.probe(&Probe::EntityPose(id("pEdge"))).unwrap() else {
            panic!("EntityPose answered with the wrong variant");
        };
        assert_eq!(pose.translation_mm, [1600.0, -100.0, 730.0]);
        assert_eq!(app.state.journal.undo_len(), 1, "one undo step");

        // Refusals name the ray and say why; nothing is added.
        let targets = app.state.station.targets().len();
        let cases = [
            (
                Some("pEdge"),
                [1550.0, -40.0, 5000.0],
                [0.0, 0.0, -1.0],
                "already used",
            ),
            (None, [1550.0, -40.0, 5000.0], [0.0, 0.0, 0.0], "no length"),
            (
                None,
                [1550.0, -40.0, 5000.0],
                [0.0, f64::NAN, -1.0],
                "not a number",
            ),
            (
                None,
                [f64::INFINITY, -40.0, 5000.0],
                [0.0, 0.0, -1.0],
                "not a number",
            ),
            // Up and away from everything.
            (None, [1550.0, -40.0, 5000.0], [0.0, 0.0, 1.0], "No surface"),
        ];
        for (name, origin_mm, direction, word) in cases {
            let err = app
                .perform(StationOp::PlaceTargetOnRay {
                    name: name.map(str::to_owned),
                    origin_mm,
                    direction,
                })
                .unwrap_err();
            assert!(
                matches!(err, AutomationError::InvalidState { .. }),
                "{err:?}"
            );
            let text = err.to_string();
            assert!(text.contains(word), "{word}: {text}");
            assert!(text.contains("no target was placed on the ray"), "{text}");
        }
        assert_eq!(app.state.station.targets().len(), targets);
        assert_eq!(app.state.journal.undo_len(), 1);
    }

    #[test]
    fn trial_copy_carries_templates_clip_and_kept_previews_only() {
        use crate::api::{Call, Ctx, run};
        let mut app = AppAutomation::new(AppState::demo());
        let engine = |app: &mut AppAutomation, line: &str| {
            let mut ctx = Ctx {
                app,
                settings: None,
            };
            run(&mut ctx, &Call::parse(line).unwrap()).unwrap()
        };
        // Something in every field: a simulation, a clip, a template, a
        // kept preview (made last: it is for the station as it then is).
        app.simulate(&SimulationRequest {
            entry: "main".to_owned(),
            timeout_s: 30.0,
        })
        .unwrap();
        engine(&mut app, "copy targets=Target_10");
        app.templates
            .push(crate::process::ProcessTemplate::plasma_example());
        engine(
            &mut app,
            "preview command=\"move targets=Target_10 d=0,0,5\"",
        );
        assert!(app.clip.is_some() && app.last_sim.is_some());
        assert_eq!((app.templates.len(), app.previews.len()), (1, 1));

        let mut copy = app.trial_copy();
        // The clip and the templates come along: a command tried on the
        // copy may paste or name one.
        assert_eq!(
            copy.clip.as_ref().map(|c| c.text.as_str()),
            app.clip.as_ref().map(|c| c.text.as_str())
        );
        assert_eq!(copy.templates, app.templates);
        // The kept previews too: `apply` is itself tried on a copy.
        assert_eq!(copy.previews, app.previews);
        // The last simulation does not: a trial is not a run.
        assert!(copy.last_sim.is_none());
        // The state is a copy of the station as it is.
        assert_eq!(
            crate::agent::Snapshot::take(&copy.state),
            crate::agent::Snapshot::take(&app.state)
        );

        // Nothing done to the copy reaches the original.
        let before = crate::agent::Snapshot::take(&app.state);
        let undo_before = app.state.journal.undo_len();
        engine(&mut copy, "apply id=p1");
        engine(&mut copy, "paste");
        copy.templates.clear();
        copy.clip = None;
        assert_ne!(crate::agent::Snapshot::take(&copy.state), before);
        assert_eq!(crate::agent::Snapshot::take(&app.state), before);
        assert_eq!(app.state.journal.undo_len(), undo_before);
        assert_eq!((app.templates.len(), app.previews.len()), (1, 1));
        assert!(app.clip.is_some() && app.last_sim.is_some());
    }

    #[test]
    fn trial_copy_never_turns_the_window_and_has_measured_nothing() {
        let mut app = AppAutomation::new(AppState::demo());
        app.perf_request = Some(crate::perf::PerfRequest::Orbit {
            seconds: 3.0,
            modes: vec!["shaded".to_owned()],
            out: None,
        });
        app.perf.last_pick = Some(crate::perf::PickTime {
            ms: 1.0,
            what: "hover",
        });
        let copy = app.trial_copy();
        assert!(copy.perf_request.is_none());
        assert_eq!(copy.perf, crate::perf::PerfResults::default());
        assert!(app.perf_request.is_some() && app.perf.last_pick.is_some());
    }

    #[test]
    fn trial_copy_has_playback_stopped_and_a_run_shows_its_end() {
        let mut app = AppAutomation::new(AppState::demo());
        // A run through the hook leaves the robot at its end: playback
        // shows the end, paused.
        let report = app
            .simulate(&SimulationRequest {
                entry: "main".to_owned(),
                timeout_s: 30.0,
            })
            .unwrap();
        assert_eq!(app.playback.t, report.cycle_time_s);
        assert!(!app.playback.playing);
        app.playback = Playback {
            t: 1.5,
            playing: true,
            rate: 4.0,
        };
        // The copy has no run, so nothing to play.
        let mut copy = app.trial_copy();
        assert_eq!(copy.playback, Playback::default());
        assert_eq!(copy.seek(0.0).unwrap_err(), PLAYBACK_NO_RUN);
        assert_eq!(app.playback.rate, 4.0);
        // Another station loaded: paused at the start, the rate kept.
        let dir =
            std::env::temp_dir().join(format!("openstation-hook-playback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("demo.ostation");
        crate::archive::save_file(&AppState::demo(), &file).unwrap();
        app.load_station(&file).unwrap();
        assert_eq!(
            app.playback,
            Playback {
                t: 0.0,
                playing: false,
                rate: 4.0
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trial_copy_has_an_in_memory_recent_list() {
        use crate::api::{Call, Ctx, run};
        let dir =
            std::env::temp_dir().join(format!("openstation-hook-recent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dir.join("recent.txt");
        let mut app = AppAutomation::new(AppState::demo());
        // A fresh facade's list is in memory.
        assert_eq!(app.recent.store(), None);
        // One kept in a file, with a station on it.
        app.recent = crate::recent::RecentFiles::load(store.clone());
        let station = dir.join("cell.ostation");
        app.recent.add(&station).unwrap();
        let stored = std::fs::read_to_string(&store).unwrap();

        let mut copy = app.trial_copy();
        // The copy's list is empty and in memory: nothing tried on it sees
        // the user's paths or writes their file.
        assert!(copy.recent.paths().is_empty());
        assert_eq!(copy.recent.store(), None);
        let mut ctx = Ctx {
            app: &mut copy,
            settings: None,
        };
        run(&mut ctx, &Call::parse("recent.clear").unwrap()).unwrap();
        let out = run(&mut ctx, &Call::parse("recent.list").unwrap()).unwrap();
        assert!(out.rows.is_empty(), "{:?}", out.rows);
        assert_eq!(app.recent.paths(), [std::path::absolute(&station).unwrap()]);
        assert_eq!(std::fs::read_to_string(&store).unwrap(), stored);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jog_round_trips_through_the_hook() {
        let mut app = AppAutomation::new(AppState::demo());
        let robot = EntityId("IRB4600".to_owned());
        let want = vec![10.0, 20.0, -30.0, 40.0, 50.0, 60.0];
        app.perform(StationOp::SetJointValues {
            id: robot.clone(),
            joints: automation_api::JointValues(want.clone()),
        })
        .unwrap();
        match app.probe(&Probe::JointState(robot.clone())).unwrap() {
            ProbeValue::Joints(j) => {
                assert_eq!(j.0.len(), 6);
                for (a, b) in j.0.iter().zip(want.iter()) {
                    assert!((a - b).abs() < 1e-9, "{:?}", j.0);
                }
            }
            other => panic!("expected joints, got {other:?}"),
        }

        // Out-of-range and wrong-arity jogs are refused with the axis named.
        let err = app
            .perform(StationOp::SetJointValues {
                id: robot.clone(),
                joints: automation_api::JointValues(vec![0.0, 0.0, 80.0, 0.0, 0.0, 0.0]),
            })
            .unwrap_err();
        assert!(err.to_string().contains("axis 3"), "got: {err}");
        let err = app
            .perform(StationOp::SetJointValues {
                id: robot.clone(),
                joints: automation_api::JointValues(vec![0.0; 4]),
            })
            .unwrap_err();
        assert!(err.to_string().contains("6 joints"), "got: {err}");

        // A link's pose is FK-driven: direct posing is refused.
        let err = app
            .perform(StationOp::SetEntityPose {
                id: EntityId("IRB4600_link2".to_owned()),
                pose: Pose {
                    translation_mm: [0.0; 3],
                    rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
                },
            })
            .unwrap_err();
        assert!(err.to_string().contains("robot link"), "got: {err}");

        // A non-mechanism cannot be jogged.
        let err = app
            .perform(StationOp::SetJointValues {
                id: EntityId("Table".to_owned()),
                joints: automation_api::JointValues(vec![0.0; 6]),
            })
            .unwrap_err();
        assert!(err.to_string().contains("not a mechanism"), "got: {err}");
    }
}
