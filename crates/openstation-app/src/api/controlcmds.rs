//! The controller (`controller.*`): the execution services of the virtual
//! controller as engine commands, the same for a station's program and
//! for an opened backup's task.
//!
//! The controller is one thing that lives across commands
//! ([`crate::controller_host`]): `controller.load` builds the open source
//! and loads it, and from then on the program can be started, stopped,
//! stepped, its program pointer moved, its speed override changed, its
//! data watched and its execution log read. The window's Controller tab
//! and a script use the very same commands.
//!
//! - In the window the program runs against the clock, on the host's
//!   thread; `controller.state` says where it is.
//! - Without a window nothing runs between two commands:
//!   `controller.start` starts the program, and `controller.wait` lets it
//!   run, as fast as it can be computed, until it stops or reaches the
//!   virtual time it names, where it is stopped (a stop that can go on:
//!   `controller.start` continues). A step runs to its end at once. A
//!   script that acts at given virtual times therefore makes the same run
//!   every time.
//!
//! A run that ends is kept as the last run, like one `simulate` made:
//! playback, `io.trace`, the Run tabs and a backup's insights read it.
//!
//! These names are the virtual controller's and a real controller's alike
//! (docs/decisions.md, package M4-c5); `controller.log` and the commands
//! that connect to a real controller are not here.

use std::time::{Duration, Instant};

use controller_api::{
    ControllerError, ControllerState, ErrorKind, ExecState, OperatingMode, PointerPos,
    RobotController, RunMode, SourcePos, StartMode, StepMode, StopCause, StopMode, SymbolRef,
};
use virtual_controller::controller::{MAX_PACE_SLICE_US, Pace, VirtualController};

use super::{ApiError, Args, Ctx, Outcome};
use crate::controller_host::{ControllerHandle, ControllerSlot, HostCmd, LoadedSource};
use crate::hook::AppAutomation;

/// The answer of every `controller.*` command on a trial copy.
pub(crate) const ON_A_COPY: &str = "controller commands do not run on a trial copy: the \
     controller is one thing beside the station, not a part of it that can be tried out";

/// The answer of a command that needs a loaded program.
pub(crate) const NOT_LOADED: &str =
    "no program is loaded in the controller — run controller.load first";

/// The answer of `controller.wait` in a window.
pub(crate) const WAIT_IS_FOR_SCRIPTS: &str = "controller.wait is for scripts; the window shows \
     the run live (controller.state says where it is)";

/// The answer of `controller.pace` without a window.
pub(crate) const PACE_IS_FOR_THE_WINDOW: &str = "the pace is for the window, where the program \
     runs against the clock; here it runs inside controller.wait, as fast as it can be computed";

/// The answer of `controller.wait` (until the program stops) for a program
/// that runs in cycles with no stop asked for: it would never come back.
pub(crate) const WAIT_HAS_NO_END: &str = "the program runs in cycles and has no end to wait for: \
     give controller.wait a time (until=<seconds>), or ask for a stop at the end of the cycle \
     first (controller.stop mode=cycle)";

/// The fastest pace that follows the clock, in robot seconds per second.
/// Faster than this is `max`, which says what it is.
pub(crate) const MAX_PACE_RATE: f64 = 1000.0;

/// The words of `controller.start step=`.
pub(crate) const STEPS: [&str; 4] = ["into", "over", "out", "motion"];
/// The words of `controller.start cycle=`.
pub(crate) const CYCLES: [&str; 2] = ["once", "forever"];
/// The words of `controller.stop mode=` (the names a controller's web
/// services use).
pub(crate) const STOPS: [&str; 4] = ["stop", "instr", "cycle", "qstop"];
/// The words of `controller.opmode mode=`.
pub(crate) const OPMODES: [&str; 3] = ["auto", "manual", "manual-full"];

/// A controller's refusal as the engine's.
fn refusal(e: &ControllerError) -> ApiError {
    if e.kind == ErrorKind::NotLoaded {
        ApiError::new(NOT_LOADED)
    } else {
        ApiError::new(e.to_string())
    }
}

/// The controller of this program, made at the first `controller.*`
/// command: on a thread that follows the clock when there is a window, in
/// place without one.
fn controller(ctx: &mut Ctx<'_>) -> Result<ControllerHandle, ApiError> {
    match &ctx.app.controller {
        ControllerSlot::TrialCopy => return Err(ApiError::new(ON_A_COPY)),
        ControllerSlot::Hosted(handle) => return Ok(handle.clone()),
        ControllerSlot::NotYet => {}
    }
    // The robot is given with the program at every load.
    let state = &ctx.app.state;
    let joints = state.robot.as_ref().map_or([0.0; 6], |r| r.joints);
    let vc = match (&state.cell, &state.robot) {
        (Some(cell), _) => VirtualController::new(cell.robot().clone(), cell.base, joints),
        (None, Some(robot)) => VirtualController::new(
            robot.model.clone(),
            state
                .station
                .world_pose(robot.base)
                .unwrap_or(station_model::scene::Pose::IDENTITY),
            joints,
        ),
        (None, None) => VirtualController::new(
            kine::model::RobotModel::irb4600_40_255(),
            station_model::scene::Pose::IDENTITY,
            joints,
        ),
    };
    let handle = if ctx.settings.is_some() {
        ControllerHandle::threaded(vc).map_err(|e| {
            ApiError::new(format!(
                "the controller could not be started: the system gave it no thread ({e})"
            ))
        })?
    } else {
        ControllerHandle::inline(vc)
    };
    ctx.app.controller = ControllerSlot::Hosted(handle.clone());
    Ok(handle)
}

/// A run that ended on the controller, made into what the application
/// keeps of a run ([`take_ended_run`]).
pub(crate) struct EndedRun {
    /// The routine the run started from.
    pub entry: String,
    /// The run, kept as one `simulate` made.
    pub sim: crate::program::Simulation,
    /// An opened backup's insights of it (while the backup is the one
    /// that was loaded, unchanged).
    pub insights: Option<crate::imported::RunInsights>,
}

/// The run that ended on the controller since this was last asked, made
/// into the last run it becomes, or `None`.
///
/// Only while the open source is still the one that was loaded: a run of
/// a program that has since been replaced (another station or backup was
/// opened, the text was edited) is logged and dropped, since the robot and
/// the text on screen are no longer its own. Without a window the command
/// that saw the run end keeps it ([`settle`]); in a window the frame does,
/// so that the Simulations manager lists it (docs/decisions.md, package
/// M4-c6).
pub(crate) fn take_ended_run(app: &AppAutomation, handle: &ControllerHandle) -> Option<EndedRun> {
    let report = handle.take_finished()?;
    let source = handle.source()?;
    if source.backup != app.state.cell.is_some()
        || crate::vcbuild::open_source_hash(&app.state) != Some(source.hash)
    {
        crate::diag::log_run(&source.entry, &report);
        return None;
    }
    let start_override = f64::from(handle.started_with_pct().unwrap_or(100)) / 100.0;
    let insights = match (&source.job, app.state.cell.as_ref()) {
        (Some(job), Some(cell)) if cell.revision() == job.revision() => {
            Some(job.insights_of(&report, 0.0, start_override))
        }
        _ => None,
    };
    let run = crate::imported::RunSettings {
        entry: source.entry.clone(),
        start_joints: source.start_joints,
        speed_override: start_override,
        warm_start: false,
    };
    Some(EndedRun {
        entry: source.entry.clone(),
        sim: crate::program::Simulation::new(source.text.clone(), Vec::new(), report).with_run(run),
        insights,
    })
}

/// A run that ended on the controller becomes the last run, as one
/// `simulate` made: the robot stands where it ended, playback shows its
/// end, and an opened backup keeps its insights ([`take_ended_run`]).
///
/// In a window this is the frame's to do (it also lists the run in the
/// Simulations manager), so a command run there leaves the run to it.
fn settle(ctx: &mut Ctx<'_>, handle: &ControllerHandle) {
    if ctx.settings.is_some() {
        return;
    }
    let app = &mut *ctx.app;
    let Some(ended) = take_ended_run(app, handle) else {
        return;
    };
    crate::diag::log_run(&ended.entry, &ended.sim.report);
    if let (Some(insights), Some(cell)) = (ended.insights, app.state.cell.as_mut()) {
        cell.record_run(insights);
    }
    let report = &ended.sim.report;
    if let Some(robot) = &mut app.state.robot {
        robot.set_joints(&mut app.state.station, report.final_joints);
    }
    app.playback.playing = false;
    app.playback.t = report.cycle_time_s.max(0.0);
    app.last_sim = Some(ended.sim);
    app.collisions = None;
}

/// A pointer as `Module:line:col in Routine`.
fn pointer(p: Option<&PointerPos>) -> String {
    match p {
        Some(p) => format!("{}:{}:{} in {}", p.module, p.begin.0, p.begin.1, p.routine),
        None => "none".to_owned(),
    }
}

/// Why the program is not running, in words.
fn standing(state: &ControllerState) -> String {
    if state.exec == ExecState::Running {
        return "running".to_owned();
    }
    if !state.loaded {
        return "no program loaded".to_owned();
    }
    match &state.cause {
        None => "stopped: not started".to_owned(),
        Some(StopCause::User) => "stopped".to_owned(),
        Some(StopCause::StepDone) => "stopped: the step is done".to_owned(),
        Some(StopCause::ProgramEnd) => "stopped: the program ended".to_owned(),
        Some(StopCause::Error(why)) => format!("stopped with an error: {why}"),
        Some(StopCause::Instruction) => "stopped by an instruction of the program".to_owned(),
        Some(StopCause::Cycle) => "stopped at the end of the cycle".to_owned(),
        Some(_) => "stopped".to_owned(),
    }
}

/// The virtual time of a state, as seconds with six decimals.
fn time(state: &ControllerState) -> String {
    format!("{:.6} s", state.virtual_time_s.unwrap_or(0.0))
}

/// The operating mode in the words of `controller.opmode`.
fn opmode_word(mode: OperatingMode) -> &'static str {
    match mode {
        OperatingMode::Auto => "auto",
        OperatingMode::ManualReduced => "manual",
        OperatingMode::ManualFull => "manual-full",
    }
}

/// One sentence of where the controller is.
fn sentence(state: &ControllerState) -> String {
    let mut s = format!("{} at {}", standing(state), time(state));
    if state.loaded {
        s.push_str(&format!(
            ", program pointer {}",
            pointer(state.program_pointer.as_ref())
        ));
    }
    s
}

/// What `controller.state` lists.
fn state_rows(state: &ControllerState, log_len: usize) -> Vec<String> {
    let mut rows = vec![
        format!("state: {}", standing(state)),
        format!("virtual time: {}", time(state)),
        format!(
            "program pointer: {}",
            pointer(state.program_pointer.as_ref())
        ),
        format!("motion pointer: {}", pointer(state.motion_pointer.as_ref())),
        format!("speed override: {} %", state.speed_override_pct),
        format!("motors: {}", if state.motors_on { "on" } else { "off" }),
        format!("mode: {}", opmode_word(state.operating_mode)),
        format!(
            "cycle: {}",
            match state.run_mode {
                RunMode::Once => "once",
                RunMode::Forever => "forever",
            }
        ),
        format!("execution log: {log_len} records"),
    ];
    if let Some(joints) = state.joints_deg {
        let deg: Vec<String> = joints.iter().map(|j| format!("{j:.3}")).collect();
        rows.push(format!("joints (deg): {}", deg.join(", ")));
    }
    rows
}

/// The outcome of a command that acted on the controller: where it is now.
fn done(ctx: &mut Ctx<'_>, handle: &ControllerHandle, what: &str) -> Outcome {
    settle(ctx, handle);
    let state = handle.state();
    Outcome::say(format!("{what} — {}", sentence(&state)))
}

/// Build the open source and load it, the program pointer on `entry`.
fn load_open(
    ctx: &mut Ctx<'_>,
    handle: &ControllerHandle,
    entry: &str,
    restart: bool,
) -> Result<String, ApiError> {
    let program = crate::vcbuild::open_program(&ctx.app.state, entry)?;
    let backup = ctx.app.state.cell.is_some();
    let routines = program.built.module.routines.len();
    let hash = program.built.source_hash;
    let loaded = LoadedSource {
        text: program.source,
        entry: program.entry.clone(),
        start_joints: program.start_joints,
        hash,
        backup,
        job: program.job,
    };
    let (built, robot, base, joints) = (
        program.built,
        program.robot,
        program.base,
        program.start_joints,
    );
    handle
        .call_virtual(move |vc| {
            if restart && vc.is_running() {
                vc.stop(StopMode::Stop)?;
            }
            vc.set_robot(robot, base, joints)?;
            vc.load_built(built)?;
            if restart {
                vc.set_motors(true)?;
            }
            Ok(String::new())
        })
        .map_err(|e| refusal(&e))?;
    handle.set_source(loaded);
    Ok(format!(
        "{} ({routines} routines), the program pointer on {}",
        if backup {
            "the backup's task"
        } else {
            "the station's program"
        },
        program.entry
    ))
}

/// `controller.load`.
pub(super) fn load(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    let entry = a.text("entry").unwrap_or("main").to_owned();
    let what = load_open(ctx, &handle, &entry, false)?;
    Ok(done(ctx, &handle, &format!("loaded {what}")))
}

/// `controller.restart`.
pub(super) fn restart(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    let Some(source) = handle.source() else {
        return Err(ApiError::new(NOT_LOADED));
    };
    let what = load_open(ctx, &handle, &source.entry, true)?;
    Ok(done(
        ctx,
        &handle,
        &format!("loaded {what} again, its data and signals at their start values, motors on"),
    ))
}

/// `controller.start`.
pub(super) fn start(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    let step = match a.choice("step", &STEPS)?.as_deref() {
        None => None,
        Some("into") => Some(StepMode::Into),
        Some("over") => Some(StepMode::Over),
        Some("out") => Some(StepMode::Out),
        Some(_) => Some(StepMode::Motion),
    };
    let run_mode = match a.choice("cycle", &CYCLES)?.as_deref() {
        Some("forever") => RunMode::Forever,
        _ => RunMode::Once,
    };
    let mode = step.map_or(StartMode::Continue, StartMode::Step);
    let before = handle.state();
    // Without a window a step runs to its end here: it is finite, and
    // nothing else would run it.
    let run_the_step = step.is_some() && !handle.is_threaded();
    handle
        .call_virtual(move |vc| {
            vc.start(mode, run_mode)?;
            if run_the_step {
                vc.advance_to_us(u64::MAX);
            }
            Ok(String::new())
        })
        .map_err(|e| refusal(&e))?;
    handle.pump(Duration::ZERO);
    let from_the_beginning = matches!(
        before.cause,
        None | Some(StopCause::ProgramEnd | StopCause::Cycle)
    );
    if from_the_beginning && let Some(source) = handle.source() {
        crate::diag::log_run_start(&source.entry);
    }
    let what = match (step, handle.is_threaded()) {
        (Some(_), false) => "stepped",
        (Some(_), true) => "the step started",
        (None, true) => "started",
        (None, false) => "started (controller.wait lets it run)",
    };
    Ok(done(ctx, &handle, what))
}

/// `controller.stop`.
pub(super) fn stop(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    let (mode, what) = match a.choice("mode", &STOPS)?.as_deref() {
        Some("instr") => (
            StopMode::Instruction,
            "the program stops when its instruction is done",
        ),
        Some("cycle") => (StopMode::Cycle, "the program stops at the end of its cycle"),
        Some("qstop") => (StopMode::Quick, "stopped"),
        _ => (StopMode::Stop, "stopped"),
    };
    handle
        .call(move |c| c.stop(mode).map(|()| String::new()))
        .map_err(|e| refusal(&e))?;
    Ok(done(ctx, &handle, what))
}

/// `controller.pp`.
pub(super) fn pp(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    let named = a.text("to").map(str::to_owned);
    let to = named.clone().unwrap_or_else(|| "main".to_owned());
    let module = a.text("module").map(str::to_owned);
    let line = match a.text("line") {
        None => None,
        Some(_) => Some(position(a, "line", 0)?),
    };
    let column = position(a, "column", 1)?;
    if line.is_none() && a.text("column").is_some() {
        return Err(ApiError::new(
            "controller.pp column= goes with line= (the line of the statement in the module's \
             text)",
        ));
    }
    if line.is_some() {
        // A line of the text on screen names the loaded program's line
        // only while the two are the same text.
        let Some(source) = handle.source() else {
            return Err(ApiError::new(NOT_LOADED));
        };
        if crate::vcbuild::open_source_hash(&ctx.app.state) != Some(source.hash) {
            return Err(ApiError::new(
                "the program changed since it was loaded into the controller, so its lines are \
                 no longer the loaded program's: load it again (controller.load), then move the \
                 program pointer",
            ));
        }
    }
    let what = match line {
        None if to.eq_ignore_ascii_case("main") && module.is_none() => {
            handle
                .call(|c| c.pp_to_main().map(|()| String::new()))
                .map_err(|e| refusal(&e))?;
            "the program pointer is on main".to_owned()
        }
        None => {
            let routine = to.clone();
            handle
                .call(move |c| {
                    c.pp_to_routine(module.as_deref(), &routine)
                        .map(|()| String::new())
                })
                .map_err(|e| refusal(&e))?;
            format!("the program pointer is on {to}")
        }
        Some(line) => {
            let routine = handle
                .call_virtual(move |vc| {
                    // Without to=, the routine is the one that holds the
                    // line (the Code tab's "Move the program pointer
                    // here" names only the line).
                    let (module, routine) = match named {
                        Some(routine) => match module {
                            Some(m) => (m, routine),
                            None => (module_of(vc, &routine)?, routine),
                        },
                        None => routine_at(vc, module.as_deref(), line)?,
                    };
                    vc.pp_to_cursor(
                        &routine,
                        &SourcePos {
                            module,
                            line,
                            column,
                        },
                    )
                    .map(|()| routine)
                })
                .map_err(|e| refusal(&e))?;
            format!("the program pointer is on line {line} of {routine}")
        }
    };
    Ok(done(ctx, &handle, &what))
}

/// The module and the routine of the loaded program whose text holds
/// `line` of `module` (of any module when `module` is not given and only
/// one routine holds such a line).
fn routine_at(
    vc: &VirtualController,
    module: Option<&str>,
    line: u32,
) -> Result<(String, String), ControllerError> {
    let Some(program) = vc.program() else {
        return Err(ControllerError::new(ErrorKind::NotLoaded, NOT_LOADED));
    };
    let map = &program.map;
    let mut found: Vec<(String, String)> = Vec::new();
    for r in &program.module.routines {
        let last = r.span.end.saturating_sub(1).max(r.span.start);
        let (Some((m, first, _)), Some((m_end, end, _))) =
            (map.locate(r.span.start), map.locate(last))
        else {
            continue;
        };
        let Some(name) = map.modules.get(m).map(|x| x.name.as_str()) else {
            continue;
        };
        if m != m_end || module.is_some_and(|want| !want.eq_ignore_ascii_case(name)) {
            continue;
        }
        if (first..=end).contains(&line) {
            found.push((name.to_owned(), r.name.display.clone()));
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(ControllerError::new(
            ErrorKind::NotFound,
            match module {
                Some(m) => format!("line {line} of {m} is in no routine of the loaded program"),
                None => format!("line {line} is in no routine of the loaded program"),
            },
        )),
        _ => Err(ControllerError::new(
            ErrorKind::NotFound,
            format!(
                "line {line} is in a routine of more than one module ({}): give module=",
                found
                    .iter()
                    .map(|(m, _)| m.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

/// A line or column number (from 1) of `key`, or `default` when not given.
fn position(a: &Args<'_>, key: &str, default: u32) -> Result<u32, ApiError> {
    let Some(text) = a.text(key) else {
        return Ok(default);
    };
    crate::calc::eval_int(text)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n >= 1)
        .ok_or_else(|| {
            ApiError::new(format!(
                "{key}={text} is not a {key} number: they count from 1"
            ))
        })
}

/// The module that declares `routine` in the loaded program.
fn module_of(vc: &VirtualController, routine: &str) -> Result<String, ControllerError> {
    let Some(program) = vc.program() else {
        return Err(ControllerError::new(ErrorKind::NotLoaded, NOT_LOADED));
    };
    let identity = routine.to_lowercase();
    program
        .module
        .routines
        .iter()
        .find(|r| r.name.identity == identity)
        .and_then(|r| program.map.locate(r.span.start))
        .and_then(|(module, _, _)| program.map.modules.get(module))
        .map(|m| m.name.clone())
        .ok_or_else(|| {
            ControllerError::new(
                ErrorKind::NotFound,
                format!("the loaded program has no routine named '{routine}'"),
            )
        })
}

/// `controller.speed`.
pub(super) fn speed(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    let pct = percent(a, "pct")?;
    handle
        .call(move |c| c.set_speed_override(pct).map(|()| String::new()))
        .map_err(|e| refusal(&e))?;
    let state = handle.state();
    let mut what = format!("speed override {pct} %");
    if state.speed_override_pct != pct {
        what.push_str(&format!(
            " (in manual mode the program runs at {} % at the most)",
            state.speed_override_pct
        ));
    }
    Ok(done(ctx, &handle, &what))
}

/// A whole number from 1 to 100 of `key`.
pub(super) fn percent(a: &Args<'_>, key: &str) -> Result<u8, ApiError> {
    let text = a.need(key)?;
    crate::calc::eval_int(text)
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| (1..=100).contains(n))
        .ok_or_else(|| {
            ApiError::new(format!(
                "{key}={text} is not a speed override: give a whole number of percent from 1 to \
                 100"
            ))
        })
}

/// The answer of `io.force` with nothing loaded in the controller.
pub(crate) const FORCE_NEEDS_A_PROGRAM: &str = "a signal is set by hand on the controller's \
     loaded program: load it first (controller.load), then set the signal while it runs or \
     stands; for the next run's start value use io.signal.edit initial=";

/// `io.force`: set a signal by hand on the loaded program, at the
/// controller's virtual time (a line of the execution log; the cell's
/// scripted inputs answer it, and while the program runs so do its
/// interrupts). It changes nothing of the station: the next run starts from
/// the signals' start values again.
pub(super) fn force(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let name = a.need("signal")?.trim().to_owned();
    if name.is_empty() || name.contains([',', '*']) {
        return Err(ApiError::new(format!(
            "signal= names one signal, not a list or a pattern ({name})"
        )));
    }
    let Some(value) = a.num("value")? else {
        return Err(ApiError::new(
            "io.force needs value=: the value to set (0 or 1 for a digital signal)",
        ));
    };
    let handle = controller(ctx)?;
    if !handle.state().loaded {
        return Err(ApiError::new(FORCE_NEEDS_A_PROGRAM));
    }
    let set = name.clone();
    handle
        .call(move |c| c.set_signal(&set, value).map(|()| String::new()))
        .map_err(|e| refusal(&e))?;
    // The change is an event of the controller: without a window the view
    // takes it here (a window's host takes it at its next pump).
    handle.pump(Duration::ZERO);
    Ok(done(
        ctx,
        &handle,
        &format!(
            "signal {name} set to {} by hand",
            crate::io::fmt_value(value)
        ),
    ))
}

/// `controller.motors`.
pub(super) fn motors(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    a.need("on")?;
    let on = a.flag_or("on", true)?;
    handle
        .call(move |c| c.set_motors(on).map(|()| String::new()))
        .map_err(|e| refusal(&e))?;
    Ok(done(
        ctx,
        &handle,
        if on { "motors on" } else { "motors off" },
    ))
}

/// `controller.opmode`.
pub(super) fn opmode(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    a.need("mode")?;
    let mode = match a.choice("mode", &OPMODES)?.as_deref() {
        Some("manual") => OperatingMode::ManualReduced,
        Some("manual-full") => OperatingMode::ManualFull,
        _ => OperatingMode::Auto,
    };
    handle
        .call(move |c| c.set_operating_mode(mode).map(|()| String::new()))
        .map_err(|e| refusal(&e))?;
    let state = handle.state();
    let what = format!(
        "operating mode {}, speed override {} %",
        opmode_word(mode),
        state.speed_override_pct
    );
    Ok(done(ctx, &handle, &what))
}

/// `controller.pace`.
pub(super) fn pace(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    let text = a.need("rate")?;
    let pace = match text.to_ascii_lowercase().as_str() {
        "realtime" => Pace::RealTime(1.0),
        "max" => Pace::Max,
        _ => match crate::calc::eval(text) {
            Some(rate) if rate.is_finite() && rate > MAX_PACE_RATE => {
                return Err(ApiError::new(format!(
                    "rate={text} is faster than a pace that follows the clock can be (at most \
                     {MAX_PACE_RATE} robot seconds per second): give max to run the program as \
                     fast as it can be computed"
                )));
            }
            Some(rate) if rate.is_finite() && rate > 0.0 => Pace::RealTime(rate),
            _ => {
                return Err(ApiError::new(format!(
                    "rate={text} is not a pace: give realtime, max, or robot seconds per second \
                     above 0 (2 is twice as fast as the clock)"
                )));
            }
        },
    };
    if !handle.is_threaded() {
        return Err(ApiError::new(PACE_IS_FOR_THE_WINDOW));
    }
    // Answered by the controller's thread once the pace is set and the view
    // shows it, as every other change to the controller is.
    handle
        .call_virtual(move |vc| {
            vc.set_pace(pace);
            Ok(String::new())
        })
        .map_err(|e| refusal(&e))?;
    let what = match pace {
        Pace::RealTime(rate) => format!("the program runs at {rate} robot seconds per second"),
        _ => "the program runs as fast as it can be computed".to_owned(),
    };
    Ok(done(ctx, &handle, &what))
}

/// `controller.state`.
pub(super) fn state(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    settle(ctx, &handle);
    let state = handle.state();
    Ok(Outcome {
        message: sentence(&state),
        rows: state_rows(&state, handle.log_len()),
        reloaded: false,
    })
}

/// Names separated by commas.
fn names(text: Option<&str>) -> Vec<String> {
    text.map(|t| {
        t.split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect()
    })
    .unwrap_or_default()
}

/// `controller.watch`.
pub(super) fn watch(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    if !handle.state().loaded {
        return Err(ApiError::new(NOT_LOADED));
    }
    let (add, remove) = (names(a.text("add")), names(a.text("remove")));
    let mut list: Vec<SymbolRef> = handle
        .watch_values()
        .into_iter()
        .map(|w| w.symbol)
        .collect();
    let changed = !(add.is_empty() && remove.is_empty());
    list.retain(|s| !remove.iter().any(|r| r.eq_ignore_ascii_case(&s.name)));
    for name in add {
        if !list.iter().any(|s| s.name.eq_ignore_ascii_case(&name)) {
            list.push(SymbolRef::named(name));
        }
    }
    if changed {
        handle.send(HostCmd::Watch(list)).map_err(|e| refusal(&e))?;
        // The list is in force, and the values read, when this answers.
        handle
            .call(|_| Ok(String::new()))
            .map_err(|e| refusal(&e))?;
    }
    let values = handle.watch_values();
    let rows: Vec<String> = values
        .iter()
        .map(|w| match &w.value {
            Ok(literal) if w.type_name.is_empty() => format!("{} = {literal}", w.symbol.name),
            Ok(literal) => format!("{} = {literal} ({})", w.symbol.name, w.type_name),
            Err(why) => format!("{}: {why}", w.symbol.name),
        })
        .collect();
    Ok(Outcome {
        message: if values.is_empty() {
            "nothing is watched (controller.watch add=<names> adds data of the program)".to_owned()
        } else {
            format!("{} watched", super::commands::names(values.len(), "value"))
        },
        rows,
        reloaded: false,
    })
}

/// The canonical execution log of the loaded program, as lines.
fn log_text(handle: &ControllerHandle) -> Result<String, ApiError> {
    handle
        .call_virtual(|vc| {
            vc.exec_log_text()
                .ok_or_else(|| ControllerError::new(ErrorKind::NotLoaded, NOT_LOADED))
        })
        .map_err(|e| refusal(&e))
}

/// `controller.execlog`.
pub(super) fn execlog(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    let hash = a.flag_or("hash", false)?;
    let from = a.count_or("from", 1)?;
    if from == 0 {
        return Err(ApiError::new(
            "from=0 is not a line of the log: lines count from 1",
        ));
    }
    let count = match a.text("count") {
        None => None,
        Some(_) => Some(a.count_or("count", 0)?),
    };
    let text = log_text(&handle)?;
    let total = text.lines().count();
    if hash {
        let digest = backup::sha256::hex_digest(text.as_bytes());
        return Ok(Outcome {
            message: format!(
                "sha256 {digest} ({})",
                super::commands::names(total, "record")
            ),
            rows: vec![digest],
            reloaded: false,
        });
    }
    let rows: Vec<String> = text
        .lines()
        .skip(from - 1)
        .take(count.unwrap_or(usize::MAX))
        .map(str::to_owned)
        .collect();
    Ok(Outcome {
        message: if rows.len() == total {
            super::commands::names(total, "record")
        } else {
            format!(
                "{} of {} from line {from}",
                rows.len(),
                super::commands::names(total, "record")
            )
        },
        rows,
        reloaded: false,
    })
}

/// `controller.execlog.export`.
pub(super) fn execlog_export(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let handle = controller(ctx)?;
    let path = std::path::PathBuf::from(a.need("path")?);
    let text = log_text(&handle)?;
    crate::fsutil::write_atomic(&path, text.as_bytes()).map_err(|e| {
        ApiError::new(format!(
            "the execution log could not be written to {}: {e}",
            path.display()
        ))
    })?;
    Ok(Outcome::say(format!(
        "wrote the execution log ({}) to {}",
        super::commands::names(text.lines().count(), "record"),
        path.display()
    )))
}

/// A virtual time in seconds with up to six decimals as whole
/// microseconds, read digit by digit: no rounding, so the time a script
/// names is the very microsecond a run is brought to.
fn micros(text: &str) -> Result<u64, ApiError> {
    let bad = || {
        ApiError::new(format!(
            "until={text} is not a virtual time: give seconds with up to 6 decimals (1.25), or \
             stopped"
        ))
    };
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || fraction.len() > 6
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(bad());
    }
    let seconds: u64 = whole.parse().map_err(|_| bad())?;
    let mut us: u64 = 0;
    for digit in fraction.bytes().chain(std::iter::repeat(b'0')).take(6) {
        us = us * 10 + u64::from(digit - b'0');
    }
    seconds
        .checked_mul(1_000_000)
        .and_then(|s| s.checked_add(us))
        .ok_or_else(bad)
}

/// `controller.wait`.
pub(super) fn wait(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    if ctx.settings.is_some() {
        return Err(ApiError::new(WAIT_IS_FOR_SCRIPTS));
    }
    let handle = controller(ctx)?;
    if handle.is_threaded() {
        return Err(ApiError::new(WAIT_IS_FOR_SCRIPTS));
    }
    let until = match a.text("until") {
        None => None,
        Some(word) if word.eq_ignore_ascii_case("stopped") => None,
        Some(time) => Some(micros(time)?),
    };
    let timeout = a.num_or("timeout", 3600.0)?;
    if !(timeout.is_finite() && timeout > 0.0) {
        return Err(ApiError::new(
            "timeout= is the wall time to give up after, in seconds above 0",
        ));
    }
    if !handle.state().loaded {
        return Err(ApiError::new(NOT_LOADED));
    }
    if until.is_none() {
        // A program that runs in cycles ends only by a stop: without one
        // asked for, the wait would compute cycle after cycle (and keep
        // every one of them) until its wall time limit.
        let endless = handle
            .call_virtual(|vc| {
                let endless = vc.is_running()
                    && vc
                        .machine()
                        .is_some_and(|m| m.run_forever() && !m.stops_at_cycle_end());
                Ok(if endless { "endless" } else { "" }.to_owned())
            })
            .map_err(|e| refusal(&e))?;
        if !endless.is_empty() {
            return Err(ApiError::new(WAIT_HAS_NO_END));
        }
    }
    let started = Instant::now();
    let mut gave_up = false;
    loop {
        // One stretch of virtual time at a call, so that the wall time
        // limit is looked at in between.
        let more = handle
            .call_virtual(move |vc| {
                if !vc.is_running() {
                    return Ok(String::new());
                }
                if until.is_some_and(|t| vc.now_us() >= t) {
                    vc.stop(StopMode::Stop)?;
                    return Ok(String::new());
                }
                let stretch = vc.now_us().saturating_add(MAX_PACE_SLICE_US);
                vc.advance_to_us(until.map_or(stretch, |t| t.min(stretch)));
                if !vc.is_running() {
                    return Ok(String::new());
                }
                if until.is_some_and(|t| vc.now_us() >= t) {
                    // The time the script named: the program stands there
                    // (nothing is written; a start goes on from here).
                    vc.stop(StopMode::Stop)?;
                    return Ok(String::new());
                }
                Ok("more".to_owned())
            })
            .map_err(|e| refusal(&e))?;
        if more.is_empty() {
            break;
        }
        if started.elapsed().as_secs_f64() > timeout {
            gave_up = true;
            break;
        }
    }
    handle.pump(Duration::ZERO);
    settle(ctx, &handle);
    let state = handle.state();
    if gave_up {
        return Err(ApiError::new(format!(
            "controller.wait gave up after {timeout} s of wall time: the program is still \
             running, at {} of virtual time (wait again, or stop it with controller.stop)",
            time(&state)
        )));
    }
    Ok(Outcome {
        message: sentence(&state),
        rows: state_rows(&state, handle.log_len()),
        reloaded: false,
    })
}
