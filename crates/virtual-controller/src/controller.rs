//! The virtual controller as a controller: [`VirtualController`], the
//! [`RobotController`] of `controller-api` over a [`Machine`].
//!
//! The trait is what the application drives every controller through, and
//! what a real controller's client implements too. Here its calls become
//! the machine's services: a loaded program is a machine that has not run,
//! the program pointer, start, stop and the steps are the machine's, the
//! speed override, the signals and the variable watch too. What the
//! machine does not know lives here: the motors, the operating mode, the
//! run mode (once or in cycles) and the pace at which virtual time follows
//! wall time.
//!
//! # Programs
//!
//! The interpreter takes IR only, so this crate never reads program text.
//! A [`ProgramBuilder`] the owner supplies turns a `ProgramSource` into a
//! [`BuiltProgram`] for [`RobotController::load`]; an owner that has built
//! the program already hands it over with
//! [`VirtualController::load_built`]. A built program carries the run
//! options its owner uses for the same source, so a run through the
//! controller starts from what a plain run starts from.
//!
//! # Time
//!
//! [`RobotController::update`] turns the wall time it is given into
//! virtual time by the [`Pace`]. Nothing a run does depends on that: the
//! machine's results are the same however its time is cut, and a user's
//! action is recorded with the observer's time in whole microseconds, so
//! a run given the same actions at the same microseconds
//! ([`VirtualController::advance_to_us`]) is the same run.
//!
//! # What is OpenStation's own choice
//!
//! Each is marked where it is coded (docs/decisions.md, package M4-c5):
//! the motors and the operating mode are states of the virtual controller
//! with no physics behind them; manual reduced speed holds the speed
//! override at 25 % at the most; a stop that the motors going off causes
//! is written into the log.

use std::sync::Arc;
use std::time::Duration;

use controller_api::{
    Capabilities, ControllerError, ControllerEvent, ControllerIdentity, ControllerKind,
    ControllerState, ErrorKind, ExecState, LoadReport, OperatingMode, PointerPos, ProgramSource,
    Result, RobotController, RunMode, SignalState, SourcePos, StartMode, StepMode, StopCause,
    StopMode, SymbolRef, WatchValue,
};
use kine::model::RobotModel;
use program_ir::ir::{ModuleIr, Span};
use station_model::scene::Pose;

use crate::exec::{ExecOptions, RunReport};
use crate::execlog::LogKind;
pub use crate::execlog::SourceMap;
use crate::io::SignalKind;
use crate::machine::{self, Machine, MachineEvent, MachineState, ServiceError, ServiceErrorKind};

/// Turns program text into what the virtual controller runs. The owner of
/// a [`VirtualController`] supplies one (the application: its RAPID
/// build), so that this crate never sees program text.
pub trait ProgramBuilder: Send {
    /// Build `program`.
    ///
    /// # Errors
    /// The diagnostics that keep the program from running, one sentence
    /// each.
    fn build(&self, program: &ProgramSource) -> std::result::Result<BuiltProgram, Vec<String>>;
}

/// A program ready to run on the virtual controller.
#[derive(Clone, Debug)]
pub struct BuiltProgram {
    /// The program.
    pub module: Arc<ModuleIr>,
    /// Its lines: where each stretch of each module's text lies in the
    /// image the program's source ranges point into.
    pub map: SourceMap,
    /// The controller software version the program was built for, when
    /// the builder knows it.
    pub robotware: Option<String>,
    /// The run options the owner uses for the same source: the entry
    /// routine, the limits, the simulated I/O, where the robot stands. The
    /// speed override in them is replaced by the controller's own.
    pub options: ExecOptions,
    /// A SHA-256 of the module texts the program was built from, for the
    /// owner to tell whether a text it shows is still the one loaded.
    pub source_hash: [u8; 32],
}

/// How virtual time follows the wall time given to
/// [`RobotController::update`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pace {
    /// This many virtual seconds for each second of wall time (1 is real
    /// time). One update goes on for [`MAX_PACE_SLICE_US`] at the most,
    /// whatever the rate and the wall time: beyond that the pace is
    /// [`Pace::Max`]'s.
    RealTime(f64),
    /// As fast as the program can be computed: each update goes on for up
    /// to [`MAX_PACE_SLICE_US`] of virtual time, whatever wall time it is
    /// given.
    Max,
    /// Only on request ([`VirtualController::advance_virtual_us`],
    /// [`VirtualController::advance_to_us`],
    /// [`VirtualController::run_to_end`]): an update moves no time.
    Manual,
}

/// How much virtual time one update takes at [`Pace::Max`], in
/// microseconds: long enough that a run is computed in few updates, short
/// enough that the owner gets a word in between two of them.
pub const MAX_PACE_SLICE_US: u64 = 10_000_000;

/// The most the speed override is in manual reduced speed, in percent.
// ASSUMPTION: A-M4-c5-2 - manual reduced speed holds the speed override at
// 25 % at the most. A controller limits the tool's speed to 250 mm/s in
// that mode (3HAC050917-001 rev AC p. 1389, OP_MAN_PROG); the override cap
// is OpenStation's stand-in, kept as the application had it, until the
// 250 mm/s limit is approved (docs/decisions.md, package M4-c5).
pub const MANUAL_REDUCED_MAX_PCT: u8 = 25;

/// What a state event is compared by: everything of a
/// [`ControllerState`] but the joints and the time, which change all the
/// time while the program runs.
type Shown = (
    ExecState,
    Option<StopCause>,
    RunMode,
    OperatingMode,
    bool,
    u8,
    bool,
    Option<PointerPos>,
    Option<PointerPos>,
);

/// OpenStation's built-in virtual controller behind the controller
/// services trait.
pub struct VirtualController {
    robot: Arc<RobotModel>,
    /// Where the robot stands and its joints before a program runs: what a
    /// program loaded as text ([`RobotController::load`]) starts from.
    base_pose: Pose,
    rest_joints: [f64; 6],
    builder: Option<Box<dyn ProgramBuilder>>,
    /// The loaded program (kept for its lines, and to load it again).
    program: Option<BuiltProgram>,
    machine: Option<Machine>,
    /// The speed override the user set, in percent.
    speed_pct: u8,
    motors_on: bool,
    op_mode: OperatingMode,
    run_mode: RunMode,
    pace: Pace,
    /// Wall time not yet turned into a whole microsecond of virtual time
    /// (ns): carried to the next update, so nothing is lost to rounding.
    carry_ns: f64,
    /// The task name programs are loaded into.
    task: String,
    /// The speed override in force when the loaded program first started.
    started_with_pct: Option<u8>,
    /// What the last state event said.
    shown: Option<Shown>,
    /// How many times a program was started.
    starts: u64,
}

impl VirtualController {
    /// A virtual controller for `robot`, which stands at `base_pose` with
    /// the joints `start_joints`. No program is loaded; the motors are on,
    /// the mode is automatic, the speed override 100 % and the pace real
    /// time.
    #[must_use]
    pub fn new(robot: RobotModel, base_pose: Pose, start_joints: [f64; 6]) -> Self {
        Self {
            robot: Arc::new(robot),
            base_pose,
            rest_joints: start_joints,
            builder: None,
            program: None,
            machine: None,
            speed_pct: 100,
            motors_on: true,
            op_mode: OperatingMode::Auto,
            run_mode: RunMode::Once,
            pace: Pace::RealTime(1.0),
            carry_ns: 0.0,
            task: "T_ROB1".to_owned(),
            started_with_pct: None,
            shown: None,
            starts: 0,
        }
    }

    /// Give the controller another robot, standing at `base_pose` with the
    /// joints `joints`: for an owner whose open source changed (another
    /// station, another backup). The loaded program was built for the
    /// robot before and is unloaded; the motors, the mode, the speed
    /// override and the pace stay.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidState`] while a program runs.
    pub fn set_robot(
        &mut self,
        robot: RobotModel,
        base_pose: Pose,
        joints: [f64; 6],
    ) -> Result<()> {
        if self.is_running() {
            return Err(ControllerError::new(
                ErrorKind::InvalidState,
                "a program is running; stop it before loading one",
            ));
        }
        self.robot = Arc::new(robot);
        self.base_pose = base_pose;
        self.rest_joints = joints;
        self.machine = None;
        self.program = None;
        self.started_with_pct = None;
        Ok(())
    }

    /// How many times a program was started on this controller (a start,
    /// a step, a start after a stop): an owner tells by it whether a
    /// program that has ended is one it has seen end.
    #[must_use]
    pub fn starts(&self) -> u64 {
        self.starts
    }

    /// The same controller with `builder` to turn program text into
    /// programs ([`RobotController::load`]).
    #[must_use]
    pub fn with_builder(mut self, builder: Box<dyn ProgramBuilder>) -> Self {
        self.builder = Some(builder);
        self
    }

    /// Load a program that is built already, with its options as they are
    /// (but for the speed override, which is the controller's). The
    /// program pointer is on its entry routine; nothing runs.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidState`] while a program runs.
    pub fn load_built(&mut self, program: BuiltProgram) -> Result<()> {
        if self.is_running() {
            return Err(ControllerError::new(
                ErrorKind::InvalidState,
                "a program is running; stop it before loading one",
            ));
        }
        self.install(program);
        Ok(())
    }

    /// Load the loaded program again, from the start: its data and signals
    /// get their start values, the program pointer is on the entry routine
    /// and the motors are on. Also while the program runs (the run is
    /// dropped).
    ///
    /// # Errors
    /// [`ErrorKind::NotLoaded`] without a program.
    pub fn restart(&mut self) -> Result<()> {
        let Some(program) = self.program.clone() else {
            return Err(not_loaded());
        };
        self.install(program);
        self.motors_on = true;
        Ok(())
    }

    /// `program` is the loaded one: a machine that has not run.
    fn install(&mut self, program: BuiltProgram) {
        let mut opts = program.options.clone();
        opts.speed_override = f64::from(self.effective_pct()) / 100.0;
        let mut machine = Machine::new(Arc::clone(&program.module), Arc::clone(&self.robot), opts);
        machine.set_source_map(program.map.clone());
        // Somebody is there to start it again: the program's own
        // temporary stop instruction stops it.
        machine.set_program_stops(true);
        self.machine = Some(machine);
        self.program = Some(program);
        self.started_with_pct = None;
        self.carry_ns = 0.0;
    }

    /// How virtual time follows wall time from now on.
    pub fn set_pace(&mut self, pace: Pace) {
        self.pace = pace;
        self.carry_ns = 0.0;
    }

    /// The pace in force.
    #[must_use]
    pub fn pace(&self) -> Pace {
        self.pace
    }

    /// Whether a program is running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.machine
            .as_ref()
            .is_some_and(|m| matches!(m.state(), MachineState::Running))
    }

    /// The observer's virtual time in microseconds (0 without a program).
    #[must_use]
    pub fn now_us(&self) -> u64 {
        self.machine.as_ref().map_or(0, Machine::now_us)
    }

    /// Let a running program go on for `dt_us` microseconds of virtual
    /// time, whatever the pace. Nothing happens while no program runs.
    pub fn advance_virtual_us(&mut self, dt_us: u64) {
        if let Some(machine) = self.machine.as_mut()
            && matches!(machine.state(), MachineState::Running)
        {
            let to = machine.now_us().saturating_add(dt_us);
            machine.advance_to_us(to);
        }
    }

    /// Let a running program go on until the observer's time is `t_us`
    /// microseconds: where a recorded action of a user is replayed. Nothing
    /// happens while no program runs.
    pub fn advance_to_us(&mut self, t_us: u64) {
        if let Some(machine) = self.machine.as_mut()
            && matches!(machine.state(), MachineState::Running)
        {
            machine.advance_to_us(t_us);
        }
    }

    /// Let a running program go on until it stops or ends, however long
    /// that takes in virtual time (the program's limits end one that does
    /// not end itself).
    ///
    /// # Errors
    /// [`ErrorKind::NotLoaded`] without a program.
    pub fn run_to_end(&mut self) -> Result<()> {
        let machine = self.machine.as_mut().ok_or_else(not_loaded)?;
        if matches!(machine.state(), MachineState::Running) {
            if machine.run_forever() {
                // A program that runs in cycles has no end to run to: it
                // goes on to the end of the cycle in progress.
                let _ = machine.stop(machine::StopMode::Cycle);
            }
            machine.advance_to_end();
        }
        Ok(())
    }

    /// What ran so far, as a report; `None` without a program.
    #[must_use]
    pub fn report(&self) -> Option<RunReport> {
        self.machine.as_ref().map(Machine::report)
    }

    /// The canonical text of the execution log so far
    /// ([`crate::execlog`]), with `Module:line:col` places; `None` without
    /// a program.
    #[must_use]
    pub fn exec_log_text(&self) -> Option<String> {
        let machine = self.machine.as_ref()?;
        let program = self.program.as_ref()?;
        Some(
            machine
                .exec_log()
                .canonical_text(&program.module, Some(&program.map)),
        )
    }

    /// The canonical lines of the execution log so far, one per record.
    #[must_use]
    pub fn exec_log_lines(&self) -> Option<Vec<String>> {
        let machine = self.machine.as_ref()?;
        let program = self.program.as_ref()?;
        Some(
            machine
                .exec_log()
                .canonical_lines(&program.module, Some(&program.map)),
        )
    }

    /// How many records the execution log has so far.
    #[must_use]
    pub fn exec_log_len(&self) -> usize {
        self.machine.as_ref().map_or(0, |m| m.exec_log().len())
    }

    /// The robot's joints now (rad): on its path while a program moves
    /// it, where it stands otherwise.
    #[must_use]
    pub fn joints_now(&self) -> [f64; 6] {
        self.machine
            .as_ref()
            .map_or(self.rest_joints, Machine::joints_now)
    }

    /// The loaded program.
    #[must_use]
    pub fn program(&self) -> Option<&BuiltProgram> {
        self.program.as_ref()
    }

    /// The machine that runs the loaded program.
    #[must_use]
    pub fn machine(&self) -> Option<&Machine> {
        self.machine.as_ref()
    }

    /// The speed override that was in force when the loaded program first
    /// started (it is not among the changes its report lists); `None`
    /// before that.
    #[must_use]
    pub fn started_with_pct(&self) -> Option<u8> {
        self.started_with_pct
    }

    /// The speed override in force: what the user set, held at
    /// [`MANUAL_REDUCED_MAX_PCT`] in manual reduced speed.
    fn effective_pct(&self) -> u8 {
        if self.op_mode == OperatingMode::ManualReduced {
            self.speed_pct.min(MANUAL_REDUCED_MAX_PCT)
        } else {
            self.speed_pct
        }
    }

    /// Give the machine the speed override in force.
    fn apply_override(&mut self) {
        let pct = self.effective_pct();
        if let Some(machine) = self.machine.as_mut() {
            // 1 to 100 by construction: never refused.
            let _ = machine.set_speed_override(pct);
        }
    }

    /// The module (by name), line and column of byte `offset` of the
    /// program image; line and column 0 when the lines do not tell.
    fn place(&self, offset: usize) -> (String, u32, u32) {
        let Some(program) = self.program.as_ref() else {
            return (String::new(), 0, 0);
        };
        match program.map.locate(offset) {
            Some((module, line, column)) => (
                program
                    .map
                    .modules
                    .get(module)
                    .map_or_else(String::new, |m| m.name.clone()),
                line,
                column,
            ),
            None => (program.module.name.display.clone(), 0, 0),
        }
    }

    /// A pointer of the machine as the trait reports it: on the
    /// instruction at `span` of routine `routine`, or, with `at_end`, on
    /// the last line of the routine.
    fn pointer(&self, routine: usize, span: Span, at_end: bool) -> Option<PointerPos> {
        let program = self.program.as_ref()?;
        let name = program.module.routines.get(routine)?.name.display.clone();
        let (module, begin, end) = if at_end {
            // The routine has run its last instruction: its last line.
            let (module, line, column) = self.place(span.end.saturating_sub(1));
            (module, (line, u32::from(line > 0)), (line, column + 1))
        } else {
            let (module, line, column) = self.place(span.start);
            let (_, end_line, end_column) = self.place(span.end);
            (module, (line, column), (end_line, end_column))
        };
        Some(PointerPos {
            module,
            routine: name,
            begin,
            end,
        })
    }

    /// The routine whose text holds byte `offset`.
    fn routine_at(&self, offset: usize) -> Option<usize> {
        self.program
            .as_ref()?
            .module
            .routines
            .iter()
            .position(|r| r.span.start <= offset && offset < r.span.end)
    }

    /// What happened since the last call, as the trait's events.
    fn collect_events(&mut self) -> Vec<ControllerEvent> {
        let mut out = Vec::new();
        if let Some(machine) = self.machine.as_mut() {
            for event in machine.take_events() {
                match event {
                    MachineEvent::Signal(change) => out.push(ControllerEvent::Signal {
                        name: change.name,
                        value: change.value,
                        virtual_time_s: Some(change.t),
                    }),
                    // What the program says and what happens to it: its
                    // start and end, what it writes for the operator,
                    // errors, and the actions of a user. The lines of
                    // moves, waits and signal changes are in the log.
                    MachineEvent::Record(record) => {
                        if matches!(
                            record.kind,
                            LogKind::Start
                                | LogKind::End
                                | LogKind::Print
                                | LogKind::Error
                                | LogKind::Control
                        ) {
                            out.push(ControllerEvent::Message {
                                error: record.kind == LogKind::Error,
                                text: record.text.into_string(),
                            });
                        }
                    }
                    // The controller's own state event below says it.
                    MachineEvent::State(_) => {}
                }
            }
        }
        let state = self.state();
        let shown: Shown = (
            state.exec,
            state.cause.clone(),
            state.run_mode,
            state.operating_mode,
            state.motors_on,
            state.speed_override_pct,
            state.loaded,
            state.program_pointer.clone(),
            state.motion_pointer.clone(),
        );
        if self.shown.as_ref() != Some(&shown) {
            self.shown = Some(shown);
            out.push(ControllerEvent::State(state));
        }
        out
    }

    /// The virtual microseconds `elapsed` of wall time are worth at `rate`
    /// virtual seconds per second; what is left of a microsecond is
    /// carried to the next call. One call gives [`MAX_PACE_SLICE_US`] at
    /// the most, and carries nothing then: a rate or a stall that asks
    /// for more is as fast as [`Pace::Max`], so that no update computes an
    /// unbounded stretch of the program (or, at a rate past what a number
    /// holds, never comes back).
    fn virtual_us(&mut self, elapsed: Duration, rate: f64) -> u64 {
        if !(rate.is_finite() && rate > 0.0) {
            self.carry_ns = 0.0;
            return 0;
        }
        #[allow(
            clippy::cast_precision_loss,
            reason = "wall time between two updates: far below 2^53 ns"
        )]
        let ns = elapsed.as_nanos() as f64 * rate + self.carry_ns;
        #[allow(
            clippy::cast_precision_loss,
            reason = "ten million microseconds: exact"
        )]
        let most_ns = MAX_PACE_SLICE_US as f64 * 1000.0;
        if ns.is_nan() || ns >= most_ns {
            self.carry_ns = 0.0;
            return MAX_PACE_SLICE_US;
        }
        let whole = (ns / 1000.0).floor();
        self.carry_ns = ns - whole * 1000.0;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "not negative; the cast saturates"
        )]
        let us = whole as u64;
        us
    }
}

/// The error of a call that needs a program.
fn not_loaded() -> ControllerError {
    ControllerError::new(
        ErrorKind::NotLoaded,
        "no program is loaded in the virtual controller; load one first",
    )
}

/// A refusal of the machine as the trait's error.
fn service_error(e: ServiceError) -> ControllerError {
    let kind = match e.kind {
        ServiceErrorKind::NotFound => ErrorKind::NotFound,
        ServiceErrorKind::Refused => ErrorKind::Refused,
        ServiceErrorKind::Program => ErrorKind::Program,
        _ => ErrorKind::InvalidState,
    };
    ControllerError::new(kind, e.message)
}

/// A signal kind as a controller names it.
fn kind_word(kind: Option<SignalKind>) -> &'static str {
    match kind {
        Some(SignalKind::Di) => "DI",
        Some(SignalKind::Do) => "DO",
        Some(SignalKind::Ai) => "AI",
        Some(SignalKind::Ao) => "AO",
        Some(SignalKind::Gi) => "GI",
        Some(SignalKind::Go) => "GO",
        None => "",
    }
}

impl RobotController for VirtualController {
    fn identity(&self) -> ControllerIdentity {
        ControllerIdentity {
            name: "OpenStation virtual controller".to_owned(),
            kind: ControllerKind::Virtual,
            robotware: self.program.as_ref().and_then(|p| p.robotware.clone()),
            task: self.task.clone(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            steps: vec![
                StepMode::Into,
                StepMode::Over,
                StepMode::Out,
                StepMode::Motion,
            ],
            pp_to_cursor: true,
            pp_to_routine: true,
            motion_pointer: true,
            override_in_manual: true,
            watch_locals: true,
            watch_subscribe: false,
            execution_log: true,
            virtual_time: true,
            motors: true,
            set_operating_mode: true,
            set_signals: true,
            read_signals: true,
            run_forever: true,
        }
    }

    /// Build `program` with the controller's [`ProgramBuilder`] and load
    /// it. The robot does not move: the program starts from where the
    /// robot stands now.
    fn load(&mut self, program: &ProgramSource) -> Result<LoadReport> {
        if self.is_running() {
            return Err(ControllerError::new(
                ErrorKind::InvalidState,
                "a program is running; stop it before loading one",
            ));
        }
        let Some(builder) = self.builder.as_ref() else {
            return Err(ControllerError::new(
                ErrorKind::Unsupported,
                "this virtual controller was given nothing to build program text with; load a \
                 built program instead",
            ));
        };
        let mut built = builder.build(program).map_err(|diagnostics| {
            let shown: Vec<&str> = diagnostics.iter().take(5).map(String::as_str).collect();
            let more = diagnostics.len().saturating_sub(shown.len());
            let mut message = format!("the program does not build: {}", shown.join("; "));
            if more > 0 {
                message.push_str(&format!(" (and {more} more)"));
            }
            ControllerError::new(ErrorKind::Program, message)
        })?;
        built.options.base_pose = self.base_pose;
        built.options.start_joints = self.joints_now();
        if !program.task.trim().is_empty() {
            self.task.clone_from(&program.task);
        }
        self.install(built);
        Ok(LoadReport {
            modules: program.modules.iter().map(|m| m.name.clone()).collect(),
            diagnostics: Vec::new(),
        })
    }

    fn pp_to_main(&mut self) -> Result<()> {
        let machine = self.machine.as_mut().ok_or_else(not_loaded)?;
        machine.pp_to_main().map_err(service_error)
    }

    fn pp_to_routine(&mut self, module: Option<&str>, routine: &str) -> Result<()> {
        if self.machine.is_none() {
            return Err(not_loaded());
        }
        if let (Some(wanted), Some(program)) = (module, self.program.as_ref()) {
            let identity = routine.to_lowercase();
            let declared_in = program
                .module
                .routines
                .iter()
                .find(|r| r.name.identity == identity)
                .map(|r| self.place(r.span.start).0);
            if let Some(found) = declared_in
                && !found.is_empty()
                && !found.eq_ignore_ascii_case(wanted)
            {
                return Err(ControllerError::new(
                    ErrorKind::NotFound,
                    format!("the routine {routine} is in module {found}, not in {wanted}"),
                ));
            }
        }
        let machine = self.machine.as_mut().ok_or_else(not_loaded)?;
        machine.pp_to_routine(routine).map_err(service_error)
    }

    fn pp_to_cursor(&mut self, routine: &str, at: &SourcePos) -> Result<()> {
        let Some(program) = self.program.as_ref() else {
            return Err(not_loaded());
        };
        let Some(offset) = program.map.offset_of(&at.module, at.line, at.column) else {
            return Err(ControllerError::new(
                ErrorKind::NotFound,
                format!(
                    "line {} column {} is not in the loaded text of module {}",
                    at.line, at.column, at.module
                ),
            ));
        };
        // "Line number and Column number should be in given routine range"
        // (RWS manual 3HAC050973-001 rev M, set-pp-cursor).
        if !routine.trim().is_empty() {
            let inside = self
                .routine_at(offset)
                .and_then(|i| program.module.routines.get(i));
            if !inside.is_some_and(|r| r.name.identity == routine.to_lowercase()) {
                return Err(ControllerError::new(
                    ErrorKind::NotFound,
                    format!(
                        "line {} of module {} is not in the routine {routine}{}",
                        at.line,
                        at.module,
                        inside.map_or_else(String::new, |r| format!(
                            " (it is in {})",
                            r.name.display
                        ))
                    ),
                ));
            }
        }
        let machine = self.machine.as_mut().ok_or_else(not_loaded)?;
        machine.pp_to_cursor(offset).map_err(service_error)
    }

    fn start(&mut self, mode: StartMode, run_mode: RunMode) -> Result<()> {
        let pct = self.effective_pct();
        let motors_on = self.motors_on;
        let machine = self.machine.as_mut().ok_or_else(not_loaded)?;
        let step = match mode {
            StartMode::Continue => None,
            StartMode::Step(StepMode::Into) => Some(machine::StepMode::Into),
            StartMode::Step(StepMode::Over) => Some(machine::StepMode::Over),
            StartMode::Step(StepMode::Out) => Some(machine::StepMode::Out),
            StartMode::Step(StepMode::Motion) => Some(machine::StepMode::Motion),
            StartMode::Step(StepMode::Back) => {
                return Err(ControllerError::new(
                    ErrorKind::Unsupported,
                    "the virtual controller does not step backwards; it steps into, over, out \
                     and to the next move",
                ));
            }
            StartMode::Step(StepMode::Last) => {
                return Err(ControllerError::new(
                    ErrorKind::Unsupported,
                    "the virtual controller has no step 'last'; it steps into, over, out and to \
                     the next move",
                ));
            }
        };
        if !motors_on {
            return Err(ControllerError::new(
                ErrorKind::InvalidState,
                "the motors are off; switch them on before starting the program",
            ));
        }
        // The run mode changes only with a start that is taken: a refused
        // one leaves the machine and the state it reports as they were.
        machine.start(step).map_err(service_error)?;
        machine.set_run_forever(run_mode == RunMode::Forever);
        self.run_mode = run_mode;
        self.starts += 1;
        if self.started_with_pct.is_none() {
            self.started_with_pct = Some(pct);
        }
        Ok(())
    }

    fn stop(&mut self, mode: StopMode) -> Result<()> {
        let machine = self.machine.as_mut().ok_or_else(not_loaded)?;
        let mode = match mode {
            StopMode::Stop => machine::StopMode::Stop,
            StopMode::Quick => machine::StopMode::Quick,
            StopMode::Instruction => machine::StopMode::Instruction,
            StopMode::Cycle => machine::StopMode::Cycle,
        };
        machine.stop(mode).map_err(service_error)
    }

    fn set_speed_override(&mut self, pct: u8) -> Result<()> {
        if pct == 0 || pct > 100 {
            return Err(ControllerError::new(
                ErrorKind::Refused,
                format!(
                    "a speed override of {pct} % cannot be used: give 1 to 100 (at 0 % the robot \
                     would never finish a move)"
                ),
            ));
        }
        self.speed_pct = pct;
        self.apply_override();
        Ok(())
    }

    // ASSUMPTION: A-M4-c5-3 - the motors of the virtual controller are a
    // state with no physics: off, a start is refused, and a running
    // program stops where it is, with a record in the log (a controller
    // stops its robot differently when the motors go off; the virtual
    // robot stands at once either way). OpenStation's own choice
    // (docs/decisions.md, package M4-c5).
    fn set_motors(&mut self, on: bool) -> Result<()> {
        if !on
            && let Some(machine) = self.machine.as_mut()
            && matches!(machine.state(), MachineState::Running)
        {
            machine
                .stop(machine::StopMode::Stop)
                .map_err(service_error)?;
            machine.note_action("motors off: the program stopped");
        }
        self.motors_on = on;
        Ok(())
    }

    fn set_operating_mode(&mut self, mode: OperatingMode) -> Result<()> {
        self.op_mode = mode;
        self.apply_override();
        Ok(())
    }

    fn set_signal(&mut self, name: &str, value: f64) -> Result<()> {
        let machine = self.machine.as_mut().ok_or_else(not_loaded)?;
        machine
            .set_signal(name, value)
            .map(|_| ())
            .map_err(service_error)
    }

    fn signals(&mut self) -> Result<Vec<SignalState>> {
        let machine = self.machine.as_ref().ok_or_else(not_loaded)?;
        Ok(machine
            .signals()
            .into_iter()
            .map(|s| SignalState {
                name: s.name,
                kind: kind_word(s.kind).to_owned(),
                value: s.value,
            })
            .collect())
    }

    fn watch(&mut self, symbols: &[SymbolRef]) -> Result<Vec<WatchValue>> {
        let machine = self.machine.as_ref().ok_or_else(not_loaded)?;
        let values = symbols
            .iter()
            .map(|symbol| {
                let (type_name, value) =
                    match machine.watch(&symbol.name, symbol.routine.as_deref()) {
                        Err(e) => (String::new(), Err(e.message)),
                        Ok(watched) => {
                            let declared_in = self.place(watched.declared.start).0;
                            let value = match (&symbol.module, watched.value) {
                                (Some(wanted), _)
                                    if !declared_in.is_empty()
                                        && !declared_in.eq_ignore_ascii_case(wanted) =>
                                {
                                    Err(format!(
                                        "{} is declared in module {declared_in}, not in {wanted}",
                                        symbol.name
                                    ))
                                }
                                (_, Some(literal)) => Ok(literal),
                                (_, None) => Err(format!(
                                    "{} has no value yet: it gets one when the program is started \
                                 (module data) or when its routine runs",
                                    symbol.name
                                )),
                            };
                            (watched.type_name, value)
                        }
                    };
                WatchValue {
                    symbol: symbol.clone(),
                    type_name,
                    value,
                }
            })
            .collect();
        Ok(values)
    }

    fn state(&self) -> ControllerState {
        let mut state = ControllerState {
            exec: ExecState::Stopped,
            cause: None,
            run_mode: self.run_mode,
            operating_mode: self.op_mode,
            motors_on: self.motors_on,
            speed_override_pct: self.effective_pct(),
            loaded: self.machine.is_some(),
            program_pointer: None,
            motion_pointer: None,
            joints_deg: Some(self.rest_joints.map(f64::to_degrees)),
            virtual_time_s: Some(0.0),
        };
        let Some(machine) = self.machine.as_ref() else {
            return state;
        };
        let snapshot = machine.snapshot();
        (state.exec, state.cause) = match &snapshot.state {
            MachineState::Running => (ExecState::Running, None),
            MachineState::Ended { error: None } => {
                (ExecState::Stopped, Some(StopCause::ProgramEnd))
            }
            MachineState::Ended { error: Some(e) } => (
                ExecState::Stopped,
                Some(StopCause::Error(e.message.clone())),
            ),
            MachineState::Stopped(reason) => (
                ExecState::Stopped,
                match reason {
                    machine::StopReason::StepDone => Some(StopCause::StepDone),
                    machine::StopReason::Program => Some(StopCause::Instruction),
                    machine::StopReason::Cycle => Some(StopCause::Cycle),
                    // The program pointer was moved and nothing has run
                    // since: not started, as the trait puts it.
                    machine::StopReason::PpMoved => None,
                    // A stop that was asked for, at once or after the
                    // instruction.
                    _ => Some(StopCause::User),
                },
            ),
            // Loaded, never started.
            _ => (ExecState::Stopped, None),
        };
        state.program_pointer = snapshot
            .program_pointer
            .and_then(|at| self.pointer(at.routine, at.span, at.at_end));
        state.motion_pointer = snapshot.motion_pointer.and_then(|mark| {
            let routine = self.routine_at(mark.span.start)?;
            self.pointer(routine, mark.span, false)
        });
        state.joints_deg = Some(snapshot.joints.map(f64::to_degrees));
        #[allow(
            clippy::cast_precision_loss,
            reason = "microsecond counts below 2^53 are exact"
        )]
        let seconds = snapshot.now_us as f64 * 1e-6;
        state.virtual_time_s = Some(seconds);
        state
    }

    fn update(&mut self, elapsed: Duration) -> Result<Vec<ControllerEvent>> {
        if self.is_running() {
            let dt_us = match self.pace {
                Pace::Manual => 0,
                Pace::Max => MAX_PACE_SLICE_US,
                Pace::RealTime(rate) => self.virtual_us(elapsed, rate),
            };
            if dt_us > 0 {
                self.advance_virtual_us(dt_us);
            }
        }
        Ok(self.collect_events())
    }
}
