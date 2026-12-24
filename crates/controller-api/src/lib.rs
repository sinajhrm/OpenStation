//! The controller services trait - [`RobotController`] - and its vocabulary.
//!
//! # Contract
//!
//! M4 asks for the virtual controller's execution services "exposed via a
//! trait", and M6 implements the same trait a second time for a real
//! controller over Robot Web Services (RWS). This crate holds that trait and
//! the types it speaks in, nothing else:
//!
//! - `virtual-controller` implements it for the built-in virtual controller;
//! - `controller-comms` implements it for a real controller (RWS client);
//! - the application drives every controller only through it.
//!
//! Design rules:
//!
//! - **Zero dependencies.** This crate depends on nothing inside or outside
//!   the workspace (standard library only), so neither implementation drags
//!   the other's dependencies along: the RWS client never compiles the
//!   interpreter or the kinematics, and the offline engine never compiles the
//!   network code (ADR in `docs/decisions.md`, decision D1).
//! - **Controller-neutral where a neutral concept exists.** Program values are
//!   carried as the controller language's literal text with a type name
//!   ([`WatchValue`]); source positions as module / line / column
//!   ([`SourcePos`]), the form RWS reports program pointers in.
//! - **Poll-based.** No async runtime (the project uses std threads only). The
//!   owner calls [`RobotController::update`] regularly; a real controller
//!   drains its subscription stream there, the virtual one advances its clock.
//! - **Capabilities, not guesses.** What one kind of controller cannot do is
//!   declared in [`Capabilities`] and refused with [`ErrorKind::Unsupported`];
//!   the window greys out what a controller does not offer.
//! - **Fallible with actionable messages.** Every call that can fail returns a
//!   [`ControllerError`] whose message tells the user what to do next; text
//!   the controller itself sent is kept apart in
//!   [`ControllerError::controller_text`].
//!
//! The RWS wire values named in the documentation below are from the Robot
//! Web Services Application Manual 3HAC050973-001 revision M (the pages under
//! `developercenter.robotstudio.com/api/rwsApi/`), as quoted in
//! `docs/plan/m4-services.md` (facts 1-11). This crate does not speak RWS; the
//! names are there so both implementations map the same words the same way.
//!
//! Enums that are expected to grow are `#[non_exhaustive]`; structs are plain
//! so that each implementation can build them with struct literals.

use std::error::Error;
use std::fmt;
use std::time::Duration;

/// The result type of every fallible controller call.
pub type Result<T> = std::result::Result<T, ControllerError>;

// ---------------------------------------------------------------------------
// Identity and programs
// ---------------------------------------------------------------------------

/// Which kind of controller stands behind a [`RobotController`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControllerKind {
    /// OpenStation's built-in virtual controller (deterministic virtual time).
    Virtual,
    /// A physical controller (or a controller emulator) reached over a network.
    Real,
}

/// Who a controller is: shown in the window's title bars and status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerIdentity {
    /// The controller's display name (for a real controller, its own name).
    pub name: String,
    /// Virtual or real.
    pub kind: ControllerKind,
    /// The controller software version, when known (for example a RobotWare
    /// version string as the controller reports it).
    pub robotware: Option<String>,
    /// The motion task the services act on (for example `T_ROB1`).
    pub task: String,
}

/// One program module as source text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModuleSource {
    /// The module's name (as declared in its text).
    pub name: String,
    /// The module's full source text.
    pub text: String,
}

/// A program to load into one task: every module of it, as source text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProgramSource {
    /// The task the modules are loaded into (for example `T_ROB1`).
    pub task: String,
    /// The modules, in the order they should be loaded.
    pub modules: Vec<ModuleSource>,
}

/// What a successful [`RobotController::load`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LoadReport {
    /// The names of the modules now loaded in the task.
    pub modules: Vec<String>,
    /// Warnings the build or the controller reported; empty when clean. A load
    /// that cannot run fails with [`ErrorKind::Program`] instead.
    pub diagnostics: Vec<String>,
}

// ---------------------------------------------------------------------------
// Positions, symbols, values
// ---------------------------------------------------------------------------

/// A position in a module's source text.
///
/// Lines and columns are 1-based.
// ASSUMPTION: RWS reports program-pointer positions as "line,column" (the
// `beginposition` sample "9,8" of the pcp resource, RWS manual 3HAC050973-001
// rev M); the manual does not state the base, and this trait reads both as
// 1-based (brief docs/plan/m4-services.md, S8). To be checked against
// fixtures from a real controller in M6-b.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourcePos {
    /// The module the position is in.
    pub module: String,
    /// Line number, 1-based.
    pub line: u32,
    /// Column number, 1-based.
    pub column: u32,
}

/// Where a pointer (program pointer or motion pointer) stands.
///
/// Mirrors the RWS `pcp-info` items `progpointer` and `motionpointer`
/// (module, routine, begin and end position). `begin` and `end` are
/// `(line, column)`, 1-based like [`SourcePos`] (same assumption).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PointerPos {
    /// The module the instruction is in.
    pub module: String,
    /// The routine the instruction is in.
    pub routine: String,
    /// Start of the instruction, `(line, column)`, 1-based.
    pub begin: (u32, u32),
    /// End of the instruction, `(line, column)`, 1-based.
    pub end: (u32, u32),
}

/// A reference to a program data symbol, for the variable watch.
///
/// `module` and `routine` narrow the lookup; `None` means "search the loaded
/// program" (module data) or, for routine data, the routine the program
/// pointer is in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SymbolRef {
    /// The module that declares the symbol, when known.
    pub module: Option<String>,
    /// The routine that declares the symbol (routine data), when it is local.
    pub routine: Option<String>,
    /// The symbol's name.
    pub name: String,
}

impl SymbolRef {
    /// A reference by name only (module and routine left to the lookup).
    #[must_use]
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            module: None,
            routine: None,
            name: name.into(),
        }
    }
}

/// One answer of [`RobotController::watch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchValue {
    /// The symbol this value is for, as it was asked for.
    pub symbol: SymbolRef,
    /// The declared data type name in the controller language (for example
    /// `num`, `bool`, `robtarget`); empty when the symbol was not found.
    pub type_name: String,
    /// `Ok`: the value as a literal of the controller language (for example
    /// `TRUE`, `1.5`, `"text"`, `[1,2,3]`). `Err`: why there is no value, as a
    /// sentence for the user (not found, not readable now, ...).
    pub value: std::result::Result<String, String>,
}

/// One I/O signal and its current value.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalState {
    /// The signal's name.
    pub name: String,
    /// The signal type as the controller names it: `"DI"`, `"DO"`, `"AI"`,
    /// `"AO"`, `"GI"` or `"GO"`.
    pub kind: String,
    /// The current value: 0 or 1 for digital signals, the integer for group
    /// signals, the level for analog signals.
    pub value: f64,
}

// ---------------------------------------------------------------------------
// Execution vocabulary
// ---------------------------------------------------------------------------

/// Whether the program is executing (RWS `ctrlexecstate`: `running` or
/// `stopped`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExecState {
    /// Not executing: never started, stopped, or ended.
    Stopped,
    /// Executing.
    Running,
}

/// How often the main routine runs (RWS `cycle`: `once` or `forever`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunMode {
    /// Run main once, then stop.
    Once,
    /// Start main again each time it ends, until a cycle stop.
    Forever,
}

/// A step kind (RWS start `execmode`: `stepin`, `stepover`, `stepout`,
/// `stepmotion`, `stepback`, `steplast`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepMode {
    /// Step into called routines and execute them step by step.
    Into,
    /// Execute a called routine in one single step.
    Over,
    /// Execute the rest of the current routine and stop at the caller's next
    /// instruction; not possible in the main routine.
    Out,
    /// Step to the next move instruction.
    Motion,
    /// Step backwards.
    Back,
    /// RWS `steplast`.
    Last,
}

/// How [`RobotController::start`] starts (RWS start `execmode`: `continue` or
/// one of the step modes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StartMode {
    /// Run (or resume) until something stops the program.
    Continue,
    /// Execute one step of the given kind, then stop.
    Step(StepMode),
}

/// How [`RobotController::stop`] stops (RWS stop `stopmode`: `stop`, `qstop`,
/// `instr`, `cycle`).
///
/// The sources quoted for this crate give only the wire names and that `stop`
/// is the default; the descriptions of `Instruction` and `Cycle` below are
/// OpenStation's reading of those names (what the virtual controller does),
/// not a documented controller behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StopMode {
    /// A normal stop (RWS `stop`, the RWS default).
    Stop,
    /// A quick stop (RWS `qstop`).
    Quick,
    /// RWS `instr`. OpenStation's reading: stop when the current instruction
    /// has finished.
    Instruction,
    /// RWS `cycle`. OpenStation's reading: stop when the current cycle (the
    /// main routine) has ended.
    Cycle,
}

/// The operating mode (the RAPID function OpMode's values: automatic, manual
/// reduced speed, manual full speed; TRM 3HAC050917-001 rev AC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperatingMode {
    /// Automatic mode (OpMode `OP_AUTO`).
    Auto,
    /// Manual mode, reduced speed (OpMode `OP_MAN_PROG`).
    ManualReduced,
    /// Manual mode, full speed (OpMode `OP_MAN_TEST`).
    ManualFull,
}

/// Why execution is stopped; `None` in [`ControllerState::cause`] while
/// running or when the program has not been started.
///
/// Every implementation maps the same action to the same cause: a
/// [`RobotController::stop`] call gives `User` for [`StopMode::Stop`],
/// [`StopMode::Quick`] and [`StopMode::Instruction`], and `Cycle` for
/// [`StopMode::Cycle`]; `Instruction` comes only from the program itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StopCause {
    /// A [`RobotController::stop`] call with [`StopMode::Stop`],
    /// [`StopMode::Quick`] or [`StopMode::Instruction`] took effect (from the
    /// user or a script), or someone stopped a real controller at the
    /// controller itself.
    User,
    /// A step requested with [`StartMode::Step`] has been executed.
    StepDone,
    /// The main routine ended in [`RunMode::Once`].
    ProgramEnd,
    /// An error stopped execution; the text says what went wrong.
    Error(String),
    /// An instruction in the program stopped execution (for example the RAPID
    /// instructions `Stop` or `Break`); never the result of a
    /// [`RobotController::stop`] call.
    Instruction,
    /// A [`RobotController::stop`] call with [`StopMode::Cycle`] took effect
    /// at the end of the main routine.
    Cycle,
}

/// A snapshot of a controller's state, as [`RobotController::state`] returns
/// it and [`ControllerEvent::State`] carries it.
#[derive(Debug, Clone, PartialEq)]
pub struct ControllerState {
    /// Running or stopped.
    pub exec: ExecState,
    /// Why it is stopped, when it is.
    pub cause: Option<StopCause>,
    /// Once or forever.
    pub run_mode: RunMode,
    /// The operating mode.
    pub operating_mode: OperatingMode,
    /// Whether the motors are on.
    pub motors_on: bool,
    /// The speed override in percent of the programmed speed (0-100).
    pub speed_override_pct: u8,
    /// Whether a program is loaded.
    pub loaded: bool,
    /// The program pointer: the instruction execution starts from.
    pub program_pointer: Option<PointerPos>,
    /// The motion pointer: the move instruction the robot is executing.
    pub motion_pointer: Option<PointerPos>,
    /// The robot's joint values in degrees, when known.
    pub joints_deg: Option<[f64; 6]>,
    /// The controller's virtual time in seconds; `None` for a real controller.
    pub virtual_time_s: Option<f64>,
}

/// Something that happened on the controller since the last
/// [`RobotController::update`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ControllerEvent {
    /// The execution state, a pointer or the speed override changed.
    State(ControllerState),
    /// A signal changed value.
    Signal {
        /// The signal's name.
        name: String,
        /// The new value (as in [`SignalState::value`]).
        value: f64,
        /// When it changed, in virtual seconds; `None` when the controller
        /// has no virtual time.
        virtual_time_s: Option<f64>,
    },
    /// A message for the user: program output, an error, a controller message.
    Message {
        /// Whether it reports an error.
        error: bool,
        /// The message text.
        text: String,
    },
}

/// What a controller can do. [`Default`] is "nothing": an implementation
/// switches on exactly what it supports, and everything else is refused with
/// [`ErrorKind::Unsupported`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Capabilities {
    /// The step modes [`RobotController::start`] accepts; empty: no stepping.
    pub steps: Vec<StepMode>,
    /// [`RobotController::pp_to_cursor`] is available.
    pub pp_to_cursor: bool,
    /// [`RobotController::pp_to_routine`] is available.
    pub pp_to_routine: bool,
    /// [`ControllerState::motion_pointer`] is reported.
    pub motion_pointer: bool,
    /// The speed override can be changed in a manual mode (RWS documents its
    /// speed-ratio call as "Only supported in auto mode").
    pub override_in_manual: bool,
    /// [`RobotController::watch`] can read routine (local) data.
    pub watch_locals: bool,
    /// Watched values arrive as events without polling.
    pub watch_subscribe: bool,
    /// The controller keeps a deterministic execution log.
    pub execution_log: bool,
    /// The controller has a virtual time ([`ControllerState::virtual_time_s`]).
    pub virtual_time: bool,
    /// [`RobotController::set_motors`] is available.
    pub motors: bool,
    /// [`RobotController::set_operating_mode`] is available (a real controller
    /// changes mode with its key switch).
    pub set_operating_mode: bool,
    /// [`RobotController::set_signal`] is available.
    pub set_signals: bool,
    /// [`RobotController::signals`] is available.
    pub read_signals: bool,
    /// [`RunMode::Forever`] is accepted.
    pub run_forever: bool,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// The class of a [`ControllerError`]: lets the caller react (offer to load,
/// to reconnect, to sign in) without parsing the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The call needs a loaded program and none is loaded.
    NotLoaded,
    /// The call is not allowed in the current state (for example starting
    /// while the motors are off, or moving the program pointer while running).
    InvalidState,
    /// A routine, module, symbol or signal of that name does not exist.
    /// ([`RobotController::watch`] reports an unknown symbol in its
    /// [`WatchValue`] instead.)
    NotFound,
    /// This controller does not offer the operation (see [`Capabilities`]).
    Unsupported,
    /// The program cannot be built or loaded, or it stopped with an error.
    Program,
    /// The controller refused the request (for example: no write access).
    Refused,
    /// The controller cannot be reached, or the connection was lost.
    Connection,
    /// The controller did not accept the credentials.
    Auth,
    /// The controller did not answer in time.
    Timeout,
    /// The controller answered something this client does not understand.
    Protocol,
}

/// An error from a controller call.
///
/// `message` is OpenStation's own sentence for the user and says what to do
/// next; `controller_text` is what the controller itself said, when it said
/// anything. [`fmt::Display`] shows the message followed by
/// ` (controller: <text>)` when there is controller text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerError {
    /// The class of the error.
    pub kind: ErrorKind,
    /// What went wrong and what to do, for the user.
    pub message: String,
    /// The controller's own text, when it sent one.
    pub controller_text: Option<String>,
}

impl ControllerError {
    /// An error with OpenStation's message and no controller text.
    #[must_use]
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            controller_text: None,
        }
    }

    /// The same error carrying the controller's own text.
    #[must_use]
    pub fn with_controller_text(mut self, text: impl Into<String>) -> Self {
        self.controller_text = Some(text.into());
        self
    }
}

impl fmt::Display for ControllerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        match self.controller_text.as_deref().map(str::trim) {
            Some(text) if !text.is_empty() => write!(f, " (controller: {text})"),
            _ => Ok(()),
        }
    }
}

impl Error for ControllerError {}

// ---------------------------------------------------------------------------
// The trait
// ---------------------------------------------------------------------------

/// A robot controller's execution services: load a program, move the program
/// pointer, start / stop / step, speed override, motors, operating mode,
/// signals, variable watch, state and events.
///
/// The trait is object safe: the application holds controllers as
/// `Box<dyn RobotController + Send>` or `&mut dyn RobotController`.
///
/// Every operation a controller does not offer returns an error of kind
/// [`ErrorKind::Unsupported`] and is switched off in [`Self::capabilities`].
pub trait RobotController {
    /// Who this controller is.
    fn identity(&self) -> ControllerIdentity;

    /// What this controller can do.
    fn capabilities(&self) -> Capabilities;

    /// Loads a program (replacing the loaded one) and puts the program
    /// pointer on the main routine.
    fn load(&mut self, program: &ProgramSource) -> Result<LoadReport>;

    /// Moves the program pointer to the start of the main routine (RWS
    /// `resetpp`).
    fn pp_to_main(&mut self) -> Result<()>;

    /// Moves the program pointer to the start of a routine ("select
    /// routine"; RWS `set-pp-routine`). `module` narrows the lookup when two
    /// modules could hold the name.
    fn pp_to_routine(&mut self, module: Option<&str>, routine: &str) -> Result<()>;

    /// Moves the program pointer to a position inside a routine ("PP to
    /// cursor"; RWS `set-pp-cursor`).
    fn pp_to_cursor(&mut self, routine: &str, at: &SourcePos) -> Result<()>;

    /// Starts, resumes or steps execution from the program pointer.
    fn start(&mut self, mode: StartMode, run_mode: RunMode) -> Result<()>;

    /// Stops execution; a later [`Self::start`] with
    /// [`StartMode::Continue`] resumes it.
    fn stop(&mut self, mode: StopMode) -> Result<()>;

    /// Sets the speed override in percent of the programmed speed.
    fn set_speed_override(&mut self, pct: u8) -> Result<()>;

    /// Switches the motors on or off.
    fn set_motors(&mut self, on: bool) -> Result<()>;

    /// Changes the operating mode.
    fn set_operating_mode(&mut self, mode: OperatingMode) -> Result<()>;

    /// Sets a signal's value (0 or 1 for digital signals).
    fn set_signal(&mut self, name: &str, value: f64) -> Result<()>;

    /// The current value of every signal, sorted by name.
    fn signals(&mut self) -> Result<Vec<SignalState>>;

    /// The current values of the given symbols, one answer per symbol in the
    /// order asked. A symbol that is unknown or cannot be read always gives an
    /// `Err` value in its [`WatchValue`], also when it is the only symbol
    /// asked. The call itself fails only when the controller cannot be asked
    /// at all: no program loaded ([`ErrorKind::NotLoaded`]), watching not
    /// supported ([`ErrorKind::Unsupported`]), or the controller could not be
    /// reached or understood ([`ErrorKind::Connection`], [`ErrorKind::Auth`],
    /// [`ErrorKind::Timeout`], [`ErrorKind::Protocol`]). It never fails with
    /// [`ErrorKind::NotFound`] for a symbol.
    fn watch(&mut self, symbols: &[SymbolRef]) -> Result<Vec<WatchValue>>;

    /// A snapshot of the current state.
    fn state(&self) -> ControllerState;

    /// Called regularly by the owner with the wall time since the last call;
    /// returns what happened since then, in order.
    ///
    /// A real controller reads its subscriptions or polls; the virtual one
    /// advances its clock by `elapsed` times its pace.
    fn update(&mut self, elapsed: Duration) -> Result<Vec<ControllerEvent>>;
}
