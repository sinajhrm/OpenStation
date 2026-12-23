//! The execution engine: a tree-walking interpreter over `program-ir`
//! bodies with motion via `kine`, simulated I/O, deterministic virtual
//! time, and an execution log.
//!
//! Evaluation follows the ADR-008 contract: operands left to right, `AND`
//! and `OR` short-circuit, `XOR` is strict. Operator algebra is the RAPID
//! kernel's §3.12 table (3HAC050946-001 rev L p. 63): `+` on strings
//! concatenates, `pos` has vector arithmetic, `orient * orient` links
//! rotations, `=`/`<>` compare any two values deeply, and DIV/MOD demand
//! integer operands.
//!
//! Error recovery follows the kernel's §7.1: `RAISE` transfers control to
//! the routine's error handler (or propagates), `ERRNO` reads the current
//! error number, `RETRY`/`TRYNEXT`/`RETURN` leave the handler, and falling
//! off the handler's end reaches the system error handler, which reports
//! the error and stops execution.
//!
//! Motion: `MoveL`/`MoveC` chains run through `kine::path` — trapezoidal
//! speed profiles, documented circular interpolation (3HAC050917-001
//! §1.145) and real fly-by corner zones (§3.102: the corner starts at the
//! `pzone_tcp` radius, and the tool turns from one move's orientation
//! into the next inside the reorientation zone, `pzone_ori` and
//! `zone_ori`; how it turns in there is OpenStation's model, A-M3-3).
//! Consecutive zoned cartesian moves are queued and planned as one
//! blended path; any instruction with an observable effect (I/O, waits,
//! logs, joint moves, program end) flushes the queue first.
//! Where an axis would exceed its speed limit, a corner is tight or the
//! tool turns sharply, the path slows down on that stretch only; a move
//! an axis limit held back says so in its log line ("held back by joint
//! speed +0.84 s"). A zone the planner could not blend (the path turns
//! straight back there, A-M3-13) is logged as "zone run as a stop point",
//! not as "fly-by".
//!
//! v1 boundaries, all reported honestly in the log or as errors (see
//! `docs/decisions.md` A15, A18–A28, A22, A23): zones on *joint* moves
//! still run as stop points (A18, narrowed); speeddata caps joint moves
//! via the TCP chord (A20); logic between zoned moves synchronizes with
//! the path instead of prefetching ahead of it (A28); `confdata` is not
//! enforced; by-reference parameters are copy-in / copy-out; runtime
//! faults end the run instead of raising a handler-recoverable `ERRNO`
//! error (A19); an unmet `WaitDI`/`WaitDO` is an error (scripted inputs
//! come later); interrupts never fire.

use std::collections::HashMap;

use glam::DVec3;
use kine::model::RobotModel;
use kine::motion::JointMove;
use kine::path::{self, ArcFlags, PathError, PathOptions, Segment};
use kine::{fk, ik};
use program_ir::ir::{
    ArgIr, BinOpIr, Body, Callee, DataIr, ExprIr, Instr, InstrKind, LitIr, ModuleIr, MotionIr,
    MotionKind, Name, Optionality, PassMode, Place, Projection, RoutineKindIr, SlotRef, Span,
    Storage, TypeRef, UnOpIr,
};
use station_model::scene::Pose;

use crate::sysdata;
use crate::value::{self, Value};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// How a run is configured.
#[derive(Clone, Debug)]
pub struct ExecOptions {
    /// Entry routine name (matched case-insensitively).
    pub entry: String,
    /// Hard cap on executed instructions (runaway-loop guard).
    pub max_instructions: u64,
    /// Hard cap on virtual time (seconds).
    pub max_virtual_s: f64,
    /// Trajectory sampling period (seconds).
    pub sample_dt: f64,
    /// Speed override in `(0, 1]`.
    pub speed_override: f64,
    /// The robot base pose in world coordinates.
    pub base_pose: Pose,
    /// Joints at program start (rad).
    pub start_joints: [f64; 6],
    /// Simulated cell inputs: when `Some(seconds)`, a `WaitDI`/`WaitDO`
    /// whose signal does not have the awaited value completes after this
    /// response time, and the simulator supplies the value (recorded in the
    /// I/O trace as a simulated input). `None` keeps the strict behavior:
    /// an unmet wait is an error.
    // ASSUMPTION: A30 — a simulation convention, not controller behavior:
    // the real cell's devices answer in their own time (docs/decisions.md).
    pub simulated_input_s: Option<f64>,
    /// Set from another thread to stop the run: it ends at its next
    /// instruction with the error `stopped` (what ran so far is in the
    /// report). `None`: the run cannot be stopped from outside.
    pub stop: Option<Arc<AtomicBool>>,
    /// Written as the run goes: the virtual time reached, in milliseconds
    /// (for a progress display on another thread).
    pub progress_ms: Option<Arc<AtomicU64>>,
}

/// The message of a run stopped through [`ExecOptions::stop`].
pub const STOPPED: &str = "stopped";

impl Default for ExecOptions {
    fn default() -> Self {
        Self {
            entry: "main".to_owned(),
            max_instructions: 2_000_000,
            max_virtual_s: 600.0,
            sample_dt: 0.02,
            speed_override: 1.0,
            base_pose: Pose::IDENTITY,
            start_joints: [0.0; 6],
            simulated_input_s: None,
            stop: None,
            progress_ms: None,
        }
    }
}

/// One trajectory sample (virtual time, joint vector in rad).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrajSample {
    /// Virtual time (s).
    pub t: f64,
    /// Joints (rad).
    pub joints: [f64; 6],
}

/// One TCP-trace sample (virtual time, TCP position in the robot base
/// frame, mm). For joint moves the traced point is the tool frame; before
/// the first motion it is the flange.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TcpSample {
    /// Virtual time (s).
    pub t: f64,
    /// TCP position (robot base frame, mm).
    pub pos: DVec3,
}

/// One I/O event.
#[derive(Clone, Debug, PartialEq)]
pub struct IoEvent {
    /// Virtual time (s).
    pub t: f64,
    /// Signal name as written in the program.
    pub name: String,
    /// Driven value (digital signals use 0/1).
    pub value: f64,
    /// True when the simulator supplied this value to satisfy a wait
    /// ([`ExecOptions::simulated_input_s`]); false for program outputs.
    pub simulated: bool,
}

/// When one instruction with a duration or an effect ran: motions, waits
/// and signal changes. Lets a viewer show which instruction is active at a
/// point of the played-back trajectory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExecMark {
    /// Virtual time the instruction started to take effect (s).
    pub t_start: f64,
    /// Virtual time it finished (s); equal to `t_start` for instant ones.
    pub t_end: f64,
    /// Source range of the instruction.
    pub span: Span,
}

/// A runtime failure, pointing back into the source.
#[derive(Clone, Debug, PartialEq)]
pub struct RunError {
    /// What went wrong, in terms of the program.
    pub message: String,
    /// Source range of the instruction or expression at fault.
    pub span: Span,
}

/// Everything a run produces. `error` is `None` for a clean run; the other
/// fields are valid (partial) either way.
#[derive(Clone, Debug, Default)]
pub struct RunReport {
    /// Deterministic execution log, one entry per line.
    pub log: Vec<String>,
    /// Ordered I/O trace.
    pub io_trace: Vec<IoEvent>,
    /// Total virtual time (s).
    pub cycle_time_s: f64,
    /// Joints when the run ended (rad).
    pub final_joints: [f64; 6],
    /// Sampled joint trajectory over the whole run (starts at t = 0).
    pub trajectory: Vec<TrajSample>,
    /// Sampled TCP path over the whole run (robot base frame).
    pub tcp_trace: Vec<TcpSample>,
    /// Instructions executed.
    pub instructions: u64,
    /// Start/end times of motions, waits and signal changes, in order.
    pub marks: Vec<ExecMark>,
    /// The failure that ended the run, if any.
    pub error: Option<RunError>,
}

/// Run `module` on `robot`. Never panics; every failure lands in
/// [`RunReport::error`].
#[must_use]
pub fn execute(module: &ModuleIr, robot: &RobotModel, opts: &ExecOptions) -> RunReport {
    let mut engine = Engine::new(module, robot, opts);
    let error = match engine.run() {
        Ok(()) | Err(Flow::Stop) => None,
        Err(Flow::Fatal(e)) => Some(e),
        Err(Flow::Raised { errno, span }) => Some(RunError {
            message: match errno {
                Some(n) => format!("unhandled error {}", fmt_num(n)),
                None => "unhandled error".to_owned(),
            },
            span,
        }),
    };
    if !engine.pending.is_empty() {
        engine.log.push(format!(
            "note: {} queued move(s) were not executed because the run ended first",
            engine.pending.len()
        ));
    }
    if let Some(e) = &error {
        engine.log.push(format!("error: {}", e.message));
    } else {
        engine
            .log
            .push(format!("program ended: cycle time {:.3} s", engine.clock));
    }
    RunReport {
        log: engine.log,
        io_trace: engine.io_trace,
        cycle_time_s: engine.clock,
        final_joints: engine.joints,
        trajectory: engine.trajectory,
        tcp_trace: engine.tcp_trace,
        instructions: engine.instructions,
        marks: engine.marks,
        error,
    }
}

/// Evaluate every module-level data initializer in declaration order,
/// without running any routine: the values a program starts with. A
/// declaration whose initializer cannot be evaluated yields `None`, as does
/// one that has neither an initializer nor a default.
#[must_use]
pub fn evaluate_module_data(module: &ModuleIr, robot: &RobotModel) -> Vec<Option<Value>> {
    evaluate_static(module, robot, &[]).0
}

/// [`evaluate_module_data`], then evaluate each of `exprs` against those
/// start values, outside any routine: what an operand such as
/// `Offs(p10, 0, 0, 50)` or `v500` denotes before the program runs. An
/// expression that needs a routine's parameters or locals, or fails,
/// yields `None`. Returns `(module data, expression values)`.
#[must_use]
pub fn evaluate_static(
    module: &ModuleIr,
    robot: &RobotModel,
    exprs: &[&ExprIr],
) -> (Vec<Option<Value>>, Vec<Option<Value>>) {
    let opts = ExecOptions::default();
    let mut engine = Engine::new(module, robot, &opts);
    engine.module_data = vec![None; module.data.len()];
    for i in 0..module.data.len() {
        let data = &module.data[i];
        let value = match &data.init {
            Some(expr) => engine.eval_outside_routine(expr).ok(),
            None => engine.default_for_data(data),
        };
        engine.module_data[i] = value;
    }
    let values = exprs
        .iter()
        .map(|e| engine.eval_outside_routine(e).ok())
        .collect();
    (engine.module_data, values)
}

/// Why execution left a routine early.
enum Flow {
    /// A runtime failure; ends the run.
    Fatal(RunError),
    /// A RAPID error looking for a handler up the call chain.
    Raised { errno: Option<f64>, span: Span },
    /// Graceful program stop (`EXIT`, `Stop`).
    Stop,
}

fn fatal(message: impl Into<String>, span: Span) -> Flow {
    Flow::Fatal(RunError {
        message: message.into(),
        span,
    })
}

/// Whether two poses agree to a tolerance far below motion precision.
fn pose_close(a: &Pose, b: &Pose) -> bool {
    (a.translation - b.translation).length() < 1e-6 && a.rotation.angle_between(b.rotation) < 1e-9
}

/// Format a number the way RAPID users expect (integers without `.0`).
fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{n:.0}")
    } else {
        format!("{n}")
    }
}

fn fmt_value(v: &Value) -> String {
    match v {
        Value::Num(n) => fmt_num(*n),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        Value::Str(s) => s.clone(),
        Value::Aggregate(items) => {
            let inner: Vec<String> = items.iter().map(fmt_value).collect();
            format!("[{}]", inner.join(", "))
        }
    }
}

/// One routine invocation's storage. `routine` indexes
/// [`ModuleIr::routines`] (`usize::MAX` for the module-init pseudo-frame).
struct Frame {
    routine: usize,
    params: Vec<Option<Value>>,
    slots: Vec<Option<Value>>,
}

/// Where a by-reference argument writes back to, resolved in the caller.
struct WriteBack {
    param: usize,
    target: PlaceTarget,
    path: Vec<usize>,
}

/// A storage cell, relative to one frame.
enum PlaceTarget {
    ModuleData(usize),
    Param(usize),
    Slot(usize),
}

/// What an executed instruction asks the routine loop to do next.
enum Step {
    Next,
    Jump(usize),
    Return(Option<Value>),
    Retry,
    TryNext,
}

/// A cartesian move waiting in the look-ahead queue (fly-by blending).
struct QueuedMove {
    seg: Segment,
    flags: Option<ArcFlags>,
    /// "MoveL" or "MoveC", for the log.
    label: &'static str,
    name: String,
    span: Span,
    /// The whole instruction, for the execution marks.
    instr_span: Span,
    /// Programmed end TCP pose — the next segment chains from it.
    end_tcp: Pose,
    /// The tool of this move; a chain must share one.
    tcp_to_flange: Pose,
}

struct Engine<'a> {
    module: &'a ModuleIr,
    robot: &'a RobotModel,
    opts: &'a ExecOptions,
    module_data: Vec<Option<Value>>,
    signals: HashMap<String, f64>,
    joints: [f64; 6],
    clock: f64,
    /// Most recent handled error number (RAPID `ERRNO`, kernel §7.1).
    errno: Option<f64>,
    log: Vec<String>,
    io_trace: Vec<IoEvent>,
    trajectory: Vec<TrajSample>,
    tcp_trace: Vec<TcpSample>,
    /// Queued zoned cartesian moves, blended into one path on flush.
    pending: Vec<QueuedMove>,
    instructions: u64,
    warned: Vec<String>,
    marks: Vec<ExecMark>,
}

impl<'a> Engine<'a> {
    fn new(module: &'a ModuleIr, robot: &'a RobotModel, opts: &'a ExecOptions) -> Self {
        Self {
            module,
            robot,
            opts,
            module_data: Vec::new(),
            signals: HashMap::new(),
            joints: opts.start_joints,
            clock: 0.0,
            errno: None,
            log: Vec::new(),
            io_trace: Vec::new(),
            trajectory: vec![TrajSample {
                t: 0.0,
                joints: opts.start_joints,
            }],
            tcp_trace: vec![TcpSample {
                t: 0.0,
                pos: fk::flange_pose(robot, &opts.start_joints).translation,
            }],
            pending: Vec::new(),
            instructions: 0,
            warned: Vec::new(),
            marks: Vec::new(),
        }
    }
}
impl Engine<'_> {
    fn run(&mut self) -> Result<(), Flow> {
        // Initialize module data in declaration order.
        let module = self.module;
        self.module_data = vec![None; module.data.len()];
        for i in 0..module.data.len() {
            let data = &module.data[i];
            let v = match &data.init {
                Some(expr) => Some(self.eval_outside_routine(expr)?),
                None => self.default_for_data(data),
            };
            self.module_data[i] = v;
        }
        // Find the entry routine.
        let entry_identity = self.opts.entry.to_lowercase();
        let Some(entry) = module
            .routines
            .iter()
            .position(|r| r.name.identity == entry_identity)
        else {
            return Err(fatal(
                format!("no routine named '{}' in the module", self.opts.entry),
                module.span,
            ));
        };
        let routine = &module.routines[entry];
        if !matches!(routine.kind, RoutineKindIr::Procedure) {
            return Err(fatal(
                format!("'{}' is not a procedure", routine.name.display),
                routine.span,
            ));
        }
        if routine
            .params
            .iter()
            .any(|p| matches!(p.optionality, Optionality::Required))
        {
            return Err(fatal(
                format!(
                    "'{}' takes required parameters and cannot be an entry point",
                    routine.name.display
                ),
                routine.span,
            ));
        }
        self.log
            .push(format!("program started: {}", routine.name.display));
        let params = vec![None; routine.params.len()];
        match self.run_routine(entry, params, 0) {
            Ok(_) | Err(Flow::Stop) => {
                // The program ended: the robot finishes any queued path.
                self.flush_motion()?;
                Ok(())
            }
            Err(other) => Err(other),
        }
    }

    fn warn_once(&mut self, note: &str) {
        if !self.warned.iter().any(|w| w == note) {
            self.warned.push(note.to_owned());
            self.log.push(format!("note: {note}"));
        }
    }

    fn budget(&mut self, span: Span) -> Result<(), Flow> {
        self.instructions += 1;
        if let Some(stop) = &self.opts.stop
            && stop.load(Ordering::Relaxed)
        {
            return Err(fatal(STOPPED.to_owned(), span));
        }
        if let Some(p) = &self.opts.progress_ms {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a progress display; the clock is finite and non-negative"
            )]
            p.store((self.clock.max(0.0) * 1000.0) as u64, Ordering::Relaxed);
        }
        if self.instructions > self.opts.max_instructions {
            return Err(fatal(
                format!(
                    "instruction budget exceeded ({} instructions) — runaway loop?",
                    self.opts.max_instructions
                ),
                span,
            ));
        }
        if self.clock > self.opts.max_virtual_s {
            return Err(fatal(
                format!(
                    "virtual time limit exceeded ({} s)",
                    self.opts.max_virtual_s
                ),
                span,
            ));
        }
        Ok(())
    }

    // ---- Routine execution ---------------------------------------------

    /// Run routine `idx`. Returns the function value (None for procedures)
    /// and the final parameter values (for by-ref write-backs).
    #[allow(clippy::too_many_lines)]
    fn run_routine(
        &mut self,
        idx: usize,
        params: Vec<Option<Value>>,
        depth: usize,
    ) -> Result<(Option<Value>, Vec<Option<Value>>), Flow> {
        let module = self.module;
        let Some(routine) = module.routines.get(idx) else {
            return Err(fatal("call to a routine that does not exist", module.span));
        };
        if depth > 128 {
            return Err(fatal(
                "call depth exceeded 128 — unbounded recursion?",
                routine.span,
            ));
        }
        let mut frame = Frame {
            routine: idx,
            params,
            slots: vec![None; routine.slots.len()],
        };
        // Slot initializers run at routine entry, in declaration order;
        // slots without one get their type default (compiler temps stay
        // empty until the lowered code writes them).
        for i in 0..routine.slots.len() {
            let slot = &routine.slots[i];
            let v = match &slot.init {
                Some(expr) => Some(self.eval(expr, &mut frame, depth)?),
                None => {
                    let mut sizes = Vec::new();
                    let mut sized = true;
                    for dim in &slot.dims {
                        match self.dim_size(dim, &mut frame, depth) {
                            Some(n) => sizes.push(n),
                            None => {
                                sized = false;
                                break;
                            }
                        }
                    }
                    if sized {
                        self.default_for_ty(&slot.ty, &sizes)
                    } else {
                        None
                    }
                }
            };
            frame.slots[i] = v;
        }

        let mut in_handler = false;
        let mut body: &Body = &routine.body;
        let mut pc: usize = 0;
        let mut failed_pc: usize = 0;
        let mut errno: Option<f64> = None;
        let mut retries: u32 = 0;

        loop {
            if pc >= body.instrs.len() {
                if in_handler {
                    // Kernel §7.1 (3HAC050946-001 rev L p. 98): reaching the
                    // end of an error handler calls the system error handler,
                    // which "just reports the error and stops the execution".
                    return Err(fatal(
                        match errno {
                            Some(n) => format!(
                                "error {} not recovered: the error handler reached its \
                                 end (system error handler stops execution)",
                                fmt_num(n)
                            ),
                            None => "error not recovered: the error handler reached its \
                                     end (system error handler stops execution)"
                                .to_owned(),
                        },
                        routine.span,
                    ));
                }
                // End of the main body: procedure return.
                return Ok((None, frame.params));
            }
            let instr = &body.instrs[pc];
            self.budget(instr.span)?;
            match self.exec_instr(instr, &mut frame, depth) {
                Ok(Step::Next) => pc += 1,
                Ok(Step::Jump(to)) => pc = to,
                Ok(Step::Return(v)) => return Ok((v, frame.params)),
                Ok(Step::Retry) => {
                    if !in_handler {
                        return Err(fatal("RETRY outside an error handler", instr.span));
                    }
                    retries += 1;
                    if retries > 64 {
                        return Err(fatal("more than 64 RETRYs for one error", instr.span));
                    }
                    in_handler = false;
                    body = &routine.body;
                    pc = failed_pc;
                }
                Ok(Step::TryNext) => {
                    if !in_handler {
                        return Err(fatal("TRYNEXT outside an error handler", instr.span));
                    }
                    in_handler = false;
                    body = &routine.body;
                    pc = failed_pc + 1;
                }
                Err(Flow::Raised {
                    errno: raised,
                    span,
                }) => {
                    if in_handler {
                        return Err(Flow::Raised {
                            errno: raised.or(errno),
                            span,
                        });
                    }
                    let Some(handler) = &routine.error_handler else {
                        return Err(Flow::Raised {
                            errno: raised,
                            span,
                        });
                    };
                    let mut matches = handler.filter.is_empty();
                    for f in &handler.filter {
                        let fv = self
                            .eval(f, &mut frame, depth)?
                            .as_num()
                            .map_err(|e| fatal(e, f.span()))?;
                        if raised == Some(fv) {
                            matches = true;
                        }
                    }
                    if !matches {
                        return Err(Flow::Raised {
                            errno: raised,
                            span,
                        });
                    }
                    errno = raised;
                    // ERRNO holds the most recent error number (kernel §7.1).
                    self.errno = raised;
                    failed_pc = pc;
                    in_handler = true;
                    body = &handler.body;
                    pc = 0;
                }
                Err(other) => return Err(other),
            }
        }
    }

    fn dim_size(&mut self, dim: &ExprIr, frame: &mut Frame, depth: usize) -> Option<usize> {
        let n = self.eval(dim, frame, depth).ok()?.as_num().ok()?;
        if n.fract() != 0.0 || n < 1.0 || n > 1e6 {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some(n as usize)
    }

    // ---- Instruction dispatch ------------------------------------------

    fn exec_instr(&mut self, instr: &Instr, frame: &mut Frame, depth: usize) -> Result<Step, Flow> {
        let span = instr.span;
        // Anything with an observable effect synchronizes with the motion
        // queue first. Pure logic (assignments, jumps, calls into the
        // module) runs between zoned moves without breaking the blend —
        // the real controller even runs it ahead of the motion (A28).
        match &instr.kind {
            InstrKind::Assign { .. }
            | InstrKind::Jump { .. }
            | InstrKind::JumpIfNot { .. }
            | InstrKind::Return { .. }
            | InstrKind::Motion(_)
            | InstrKind::RetryFailed
            | InstrKind::SkipFailed
            | InstrKind::BindInterrupt { .. }
            | InstrKind::CallProcedure {
                callee: Callee::Routine(_),
                ..
            } => {}
            _ => self.flush_motion()?,
        }
        match &instr.kind {
            InstrKind::Assign { place, value } => {
                let v = self.eval(value, frame, depth)?;
                self.write_place(place, frame, v, depth)?;
                Ok(Step::Next)
            }
            InstrKind::Jump { to } => Ok(Step::Jump(*to)),
            InstrKind::JumpIfNot { cond, to } => {
                let c = self
                    .eval(cond, frame, depth)?
                    .as_bool()
                    .map_err(|e| fatal(e, cond.span()))?;
                Ok(if c { Step::Next } else { Step::Jump(*to) })
            }
            InstrKind::Return { value } => {
                let v = match value {
                    Some(e) => Some(self.eval(e, frame, depth)?),
                    None => None,
                };
                Ok(Step::Return(v))
            }
            InstrKind::CallProcedure { callee, args } => {
                match callee {
                    Callee::Routine(idx) => {
                        self.call_routine(*idx, args, frame, depth, span)?;
                    }
                    Callee::External(name) => {
                        self.call_external_proc(name, args, frame, depth, span)?;
                    }
                }
                Ok(Step::Next)
            }
            InstrKind::Motion(m) => {
                self.exec_motion(m, frame, depth, span)?;
                Ok(Step::Next)
            }
            InstrKind::SetSignal { signal, value } => {
                let name = signal_name(signal)?;
                let v = match self.eval(value, frame, depth)? {
                    Value::Bool(b) => f64::from(u8::from(b)),
                    other => other.as_num().map_err(|e| fatal(e, value.span()))?,
                };
                self.drive_signal(&name, v);
                self.marks.push(ExecMark {
                    t_start: self.clock,
                    t_end: self.clock,
                    span,
                });
                Ok(Step::Next)
            }
            InstrKind::InvertSignal { signal } => {
                let name = signal_name(signal)?;
                let cur = self
                    .signals
                    .get(&name.to_lowercase())
                    .copied()
                    .unwrap_or(0.0);
                let v = if cur == 0.0 { 1.0 } else { 0.0 };
                self.drive_signal(&name, v);
                Ok(Step::Next)
            }
            InstrKind::WaitSignal {
                signal,
                expected,
                extras,
            } => {
                let name = signal_name(signal)?;
                let want = match self.eval(expected, frame, depth)? {
                    Value::Bool(b) => f64::from(u8::from(b)),
                    other => other.as_num().map_err(|e| fatal(e, expected.span()))?,
                };
                for extra in extras {
                    if let ArgIr::Named { name, .. } = extra {
                        self.warn_once(&format!("wait option \\{} is ignored (v1)", name.display));
                    }
                }
                let cur = self
                    .signals
                    .get(&name.to_lowercase())
                    .copied()
                    .unwrap_or(0.0);
                if (cur - want).abs() < 1e-9 {
                    Ok(Step::Next)
                } else if let Some(delay) = self.opts.simulated_input_s {
                    // The simulated cell answers after its response time.
                    let delay = if delay.is_finite() {
                        delay.max(0.0)
                    } else {
                        0.0
                    };
                    let t_start = self.clock;
                    self.clock += delay;
                    self.trajectory.push(TrajSample {
                        t: self.clock,
                        joints: self.joints,
                    });
                    self.signals.insert(name.to_lowercase(), want);
                    self.io_trace.push(IoEvent {
                        t: self.clock,
                        name: name.clone(),
                        value: want,
                        simulated: true,
                    });
                    self.marks.push(ExecMark {
                        t_start,
                        t_end: self.clock,
                        span,
                    });
                    self.warn_once(
                        "waits on inputs are answered by the simulated cell after its \
                         response time (A30)",
                    );
                    self.log.push(format!(
                        "WaitSignal {name} = {}: simulated input after {} s (t={:.3} s)",
                        fmt_num(want),
                        fmt_num(delay),
                        self.clock
                    ));
                    Ok(Step::Next)
                } else {
                    Err(fatal(
                        format!(
                            "signal {name} is {} and nothing in this run can make it {} — \
                             the program would wait forever (scripted inputs land in a \
                             later M4 step)",
                            fmt_num(cur),
                            fmt_num(want)
                        ),
                        span,
                    ))
                }
            }
            InstrKind::WaitTime { seconds, extras } => {
                for extra in extras {
                    if let ArgIr::Named { name, .. } = extra {
                        self.warn_once(&format!("wait option \\{} is ignored (v1)", name.display));
                    }
                }
                let s = self
                    .eval(seconds, frame, depth)?
                    .as_num()
                    .map_err(|e| fatal(e, seconds.span()))?;
                if !s.is_finite() || s < 0.0 {
                    return Err(fatal("WaitTime needs a non-negative time", span));
                }
                self.marks.push(ExecMark {
                    t_start: self.clock,
                    t_end: self.clock + s,
                    span,
                });
                self.clock += s;
                let sample = TrajSample {
                    t: self.clock,
                    joints: self.joints,
                };
                self.trajectory.push(sample);
                self.log
                    .push(format!("WaitTime {} s (t={:.3} s)", fmt_num(s), self.clock));
                Ok(Step::Next)
            }
            InstrKind::RaiseError { code } => {
                let errno = match code {
                    Some(e) => Some(
                        self.eval(e, frame, depth)?
                            .as_num()
                            .map_err(|err| fatal(err, e.span()))?,
                    ),
                    None => None,
                };
                Err(Flow::Raised { errno, span })
            }
            InstrKind::RetryFailed => Ok(Step::Retry),
            InstrKind::SkipFailed => Ok(Step::TryNext),
            InstrKind::ExitProgram => {
                self.log.push("EXIT".to_owned());
                Err(Flow::Stop)
            }
            InstrKind::BindInterrupt { .. } => {
                self.warn_once(
                    "CONNECT noted, but interrupts never fire in this run (events land \
                     later in M4)",
                );
                Ok(Step::Next)
            }
        }
    }

    // ---- Calls -----------------------------------------------------------

    /// Bind arguments, run a module routine, apply by-ref write-backs.
    fn call_routine(
        &mut self,
        idx: usize,
        args: &[ArgIr],
        caller: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<Option<Value>, Flow> {
        let module = self.module;
        let Some(routine) = module.routines.get(idx) else {
            return Err(fatal("call to a routine that does not exist", span));
        };
        if matches!(routine.kind, RoutineKindIr::EventHandler) {
            return Err(fatal(
                format!("'{}' is a TRAP and cannot be called", routine.name.display),
                span,
            ));
        }
        let mut params: Vec<Option<Value>> = vec![None; routine.params.len()];
        let mut writebacks: Vec<WriteBack> = Vec::new();
        let mut positional = args.iter().filter_map(|a| match a {
            ArgIr::Positional(e) => Some(e),
            _ => None,
        });
        for (p_idx, param) in routine.params.iter().enumerate() {
            let arg_expr: Option<&ExprIr> = match param.optionality {
                Optionality::Required => {
                    let Some(e) = positional.next() else {
                        return Err(fatal(
                            format!(
                                "missing required argument '{}' for '{}'",
                                param.name.display, routine.name.display
                            ),
                            span,
                        ));
                    };
                    Some(e)
                }
                Optionality::Optional { .. } => {
                    let mut found: Option<Option<&ExprIr>> = None;
                    for a in args {
                        match a {
                            ArgIr::Named { name, value, .. }
                                if name.identity == param.name.identity =>
                            {
                                found = Some(value.as_ref());
                            }
                            ArgIr::Conditional {
                                name, param: src, ..
                            } if name.identity == param.name.identity => {
                                if caller.params.get(*src).is_some_and(Option::is_some) {
                                    params[p_idx] = caller.params[*src].clone();
                                }
                                found = Some(None);
                            }
                            _ => {}
                        }
                    }
                    match found {
                        None => None,
                        Some(None) => {
                            if params[p_idx].is_none() && matches!(param.ty, TypeRef::Flag) {
                                params[p_idx] = Some(Value::Bool(true));
                            }
                            None
                        }
                        Some(Some(e)) => Some(e),
                    }
                }
            };
            if let Some(expr) = arg_expr {
                let v = self.eval(expr, caller, depth)?;
                if param.mode == PassMode::ByRef {
                    // By-ref needs a data object; remember where to copy
                    // back. ASSUMPTION: A22 — copy-in/copy-out, not true
                    // aliasing (docs/decisions.md).
                    let ExprIr::Load { place } = expr else {
                        return Err(fatal(
                            format!(
                                "argument for by-reference parameter '{}' must be a data \
                                 object",
                                param.name.display
                            ),
                            expr.span(),
                        ));
                    };
                    if let SlotRef::ModuleData(di) = &place.base
                        && let Some(d) = module.data.get(*di)
                        && d.storage == Storage::Constant
                    {
                        return Err(fatal(
                            format!(
                                "CONST '{}' cannot be passed to by-reference parameter '{}'",
                                d.name.display, param.name.display
                            ),
                            expr.span(),
                        ));
                    }
                    let (target, path) = self.resolve_place(place, caller, depth)?;
                    writebacks.push(WriteBack {
                        param: p_idx,
                        target,
                        path,
                    });
                }
                params[p_idx] = Some(v);
            }
        }
        let (result, final_params) = self.run_routine(idx, params, depth + 1)?;
        for wb in writebacks {
            if let Some(Some(v)) = final_params.get(wb.param) {
                self.write_resolved(&wb.target, &wb.path, v.clone(), caller, span)?;
            }
        }
        Ok(result)
    }

    fn call_external_proc(
        &mut self,
        name: &Name,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        match name.identity.as_str() {
            "tpwrite" => {
                let mut line = String::new();
                for a in args {
                    match a {
                        ArgIr::Positional(e) => {
                            let v = self.eval(e, frame, depth)?;
                            match v {
                                Value::Str(s) => line.push_str(&s),
                                other => line.push_str(&fmt_value(&other)),
                            }
                        }
                        ArgIr::Named { value: Some(e), .. } => {
                            let v = self.eval(e, frame, depth)?;
                            line.push(' ');
                            line.push_str(&fmt_value(&v));
                        }
                        _ => {}
                    }
                }
                self.log.push(format!("TPWrite: {line}"));
                Ok(())
            }
            "stop" => {
                self.log.push("Stop".to_owned());
                Err(Flow::Stop)
            }
            other => Err(fatal(
                format!("procedure '{other}' is not available in the virtual controller yet"),
                span,
            )),
        }
    }

    // ---- Motion ----------------------------------------------------------
    /// How many cartesian moves may queue before a forced flush.
    const LOOKAHEAD: usize = 50;

    #[allow(clippy::too_many_lines)]
    fn exec_motion(
        &mut self,
        m: &MotionIr,
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        for extra in &m.extras {
            if let ArgIr::Named { name, .. } = extra {
                self.warn_once(&format!("motion option \\{} is ignored (v1)", name.display));
            }
        }
        // Tool: default tool0.
        let tool_value = match &m.tool {
            Some(e) => self.eval(e, frame, depth)?,
            None => sysdata::lookup("tool0").unwrap_or(Value::Aggregate(Vec::new())),
        };
        let tool =
            value::decode_tooldata(&tool_value).map_err(|e| fatal(format!("tool: {e}"), span))?;
        if !tool.robhold {
            return Err(fatal(
                "stationary tools are not supported yet (robhold FALSE)",
                span,
            ));
        }
        // Work object: default wobj0.
        let wobj_value = match &m.workobject {
            Some(e) => self.eval(e, frame, depth)?,
            None => sysdata::lookup("wobj0").unwrap_or(Value::Aggregate(Vec::new())),
        };
        let wobj = value::decode_wobjdata(&wobj_value)
            .map_err(|e| fatal(format!("work object: {e}"), span))?;
        if wobj.robhold {
            return Err(fatal(
                "robot-held work objects are not supported yet (robhold TRUE)",
                span,
            ));
        }
        if !wobj.ufprog {
            return Err(fatal(
                "coordinated (movable) user frames are not supported yet (ufprog FALSE)",
                span,
            ));
        }
        // Speed and zone.
        let speed_value = self.eval(&m.speed, frame, depth)?;
        let speed = value::decode_speeddata(&speed_value)
            .map_err(|e| fatal(format!("speed: {e}"), m.speed.span()))?;
        let ovr = self.opts.speed_override.clamp(1e-3, 1.0);
        let v_tcp = speed.v_tcp * ovr;
        let v_ori = speed.v_ori_deg.to_radians() * ovr;
        let zone_value = self.eval(&m.zone, frame, depth)?;
        let zone = value::decode_zonedata(&zone_value)
            .map_err(|e| fatal(format!("zone: {e}"), m.zone.span()))?;
        let target_name = expr_display_name(&m.target, self.module);

        match m.kind {
            MotionKind::JointAbsolute => {
                self.flush_motion()?;
                let tv = self.eval(&m.target, frame, depth)?;
                let deg = value::decode_jointtarget(&tv)
                    .map_err(|e| fatal(format!("target: {e}"), m.target.span()))?;
                let mut to = [0.0; 6];
                for (i, d) in deg.iter().enumerate() {
                    let rad = d.to_radians();
                    if !self.robot.limits[i].contains(rad) {
                        return Err(fatal(
                            format!(
                                "{target_name}: axis {} at {}° is outside its working range",
                                i + 1,
                                fmt_num(*d)
                            ),
                            m.target.span(),
                        ));
                    }
                    to[i] = rad;
                }
                if !zone.fine {
                    self.warn_once("fly-by zones on joint moves run as stop points (A18)");
                }
                let dur = self.play_joint_move(to, v_tcp, v_ori, ovr, &tool.tframe, span)?;
                self.marks.push(ExecMark {
                    t_start: self.clock - dur,
                    t_end: self.clock,
                    span,
                });
                self.log.push(format!(
                    "MoveAbsJ {target_name}: {dur:.3} s (t={:.3} s)",
                    self.clock
                ));
            }
            MotionKind::Joint => {
                self.flush_motion()?;
                let (tcp, robconf) = self.motion_target(&m.target, frame, depth, &wobj)?;
                let flange = tcp.compose(tool.tframe.inverse());
                // A joint move goes to the programmed configuration
                // (3HAC050917-001 §3.20); linear and circular moves keep
                // the arm's current one along the path.
                #[allow(clippy::cast_possible_truncation)]
                let want = ik::ConfData {
                    cf1: robconf[0].round() as i32,
                    cf4: robconf[1].round() as i32,
                    cf6: robconf[2].round() as i32,
                    cfx: robconf[3].round() as i32,
                };
                let sol = ik::solve_with_conf(self.robot, &flange, &self.joints, want)
                    .map_err(|e| fatal(format!("{target_name}: {e}"), m.target.span()))?;
                let Some((sol, matched)) = sol else {
                    return Err(self.reach_error(&flange, &target_name, m.target.span()));
                };
                match matched {
                    ik::ConfMatch::Exact => {}
                    ik::ConfMatch::Arm => self.warn_once(
                        "a MoveJ target's axis-4/axis-6 quadrant could not be matched; the \
                         arm configuration (cfx, cf1) is as programmed",
                    ),
                    ik::ConfMatch::Nearest => self.warn_once(
                        "a MoveJ target's programmed configuration has no in-limit solution \
                         in this model; the nearest configuration was used",
                    ),
                }
                if !zone.fine {
                    self.warn_once("fly-by zones on joint moves run as stop points (A18)");
                }
                let dur =
                    self.play_joint_move(sol.joints, v_tcp, v_ori, ovr, &tool.tframe, span)?;
                self.marks.push(ExecMark {
                    t_start: self.clock - dur,
                    t_end: self.clock,
                    span,
                });
                self.log.push(format!(
                    "MoveJ {target_name}: {dur:.3} s (t={:.3} s)",
                    self.clock
                ));
            }
            MotionKind::Linear | MotionKind::Circular => {
                let tcp_to_flange = tool.tframe.inverse();
                // A chain shares one tool; switching tools flushes first.
                if let Some(last) = self.pending.last()
                    && !pose_close(&last.tcp_to_flange, &tcp_to_flange)
                {
                    self.flush_motion()?;
                }
                let to_tcp = self.motion_tcp_target(&m.target, frame, depth, &wobj)?;
                let start_tcp = match self.pending.last() {
                    Some(q) => q.end_tcp,
                    None => path::tcp_pose(self.robot, &self.joints, &tcp_to_flange),
                };
                let zone_mm = if zone.fine { 0.0 } else { zone.pzone_tcp };
                // The tool turns in the reorientation zone of the point
                // (§3.102: `pzone_ori`, `zone_ori`); a stop point has
                // none (its sizes decode as 0).
                let ori_zone = (zone.pzone_ori, zone.zone_ori_deg.to_radians());
                let (seg, flags, label) = match m.kind {
                    MotionKind::Linear => (
                        Segment::line(&start_tcp, &to_tcp, v_tcp, v_ori, zone_mm)
                            .with_reorientation_zone(ori_zone.0, ori_zone.1),
                        None,
                        "MoveL",
                    ),
                    _ => {
                        let Some(via) = &m.via else {
                            return Err(fatal("MoveC without a circle point", span));
                        };
                        let cir_tcp = self.motion_tcp_target(via, frame, depth, &wobj)?;
                        let (seg, flags) =
                            Segment::arc(&start_tcp, &cir_tcp, &to_tcp, v_tcp, v_ori, zone_mm)
                                .map_err(|e| {
                                    fatal(format!("MoveC {target_name}: {e}"), m.target.span())
                                })?;
                        (
                            seg.with_reorientation_zone(ori_zone.0, ori_zone.1),
                            Some(flags),
                            "MoveC",
                        )
                    }
                };
                // A zero-length move (same point, new orientation) cannot
                // blend; it runs as its own path.
                let zero_len = seg.geometry.length() < 0.01;
                if zero_len {
                    self.flush_motion()?;
                }
                self.pending.push(QueuedMove {
                    seg,
                    flags,
                    label,
                    name: target_name,
                    span: m.target.span(),
                    instr_span: span,
                    end_tcp: to_tcp,
                    tcp_to_flange,
                });
                if zone.fine || zero_len || self.pending.len() >= Self::LOOKAHEAD {
                    self.flush_motion()?;
                }
            }
        }
        Ok(())
    }

    /// Plan and play every queued cartesian move as one blended path.
    fn flush_motion(&mut self) -> Result<(), Flow> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let moves = std::mem::take(&mut self.pending);
        let segments: Vec<Segment> = moves.iter().map(|q| q.seg).collect();
        let mut opts = PathOptions::new(self.robot, self.opts.sample_dt);
        opts.tcp_to_flange = moves[0].tcp_to_flange;
        let plan = path::plan_path(self.robot, self.joints, &segments, &opts).map_err(|e| {
            let seg_idx = match e {
                PathError::PointsTooClose { segment }
                | PathError::Unreachable { segment, .. }
                | PathError::NoInLimitSolution { segment, .. } => segment,
                PathError::Invalid => 0,
                _ => 0,
            };
            let q = &moves[seg_idx.min(moves.len() - 1)];
            fatal(format!("{} {}: {e}", q.label, q.name), q.span)
        })?;
        let start = self.clock;
        for s in plan.samples.iter().skip(1) {
            self.trajectory.push(TrajSample {
                t: start + s.t,
                joints: s.joints,
            });
        }
        for (s, p) in plan.samples.iter().zip(&plan.tcp).skip(1) {
            self.tcp_trace.push(TcpSample {
                t: start + s.t,
                pos: *p,
            });
        }
        if let Some(last) = plan.samples.last() {
            self.joints = last.joints;
        }
        self.clock += plan.duration;
        let mut prev_t = 0.0;
        for (i, q) in moves.iter().enumerate() {
            let end_t = plan.seg_end_times.get(i).copied().unwrap_or(plan.duration);
            self.marks.push(ExecMark {
                t_start: start + prev_t,
                t_end: start + end_t,
                span: q.instr_span,
            });
            // A zone into a following move is a fly-by point only when the
            // planner blended it; one it had to plan as a stop (the path
            // turns straight back there, A-M3-13) is logged as that.
            let zoned = q.seg.zone_mm > 0.0 && i + 1 < moves.len();
            let stopped = plan.stop_after.get(i).copied().unwrap_or(true);
            let mut line = format!(
                "{} {}: {:.3} s (t={:.3} s)",
                q.label,
                q.name,
                end_t - prev_t,
                start + end_t
            );
            if zoned && !stopped {
                line.push_str(", fly-by");
            } else if zoned {
                line.push_str(", zone run as a stop point");
            }
            // An axis at its speed limit slows the stretch where it binds,
            // so the note belongs to that move alone (to every move when
            // the whole path had to be slowed). Below 5 ms it would print
            // as "+0.00 s" and is left out.
            if let Some(delay) = plan.joint_speed_delay(i)
                && delay >= 0.005
            {
                line.push_str(&format!(", held back by joint speed +{delay:.2} s"));
            }
            self.log.push(line);
            if let Some(flags) = &q.flags {
                if flags.collinear {
                    self.log.push(format!(
                        "note: MoveC {}: collinear points — executed as a linear \
                         movement (3HAC050917-001 §1.145)",
                        q.name
                    ));
                } else {
                    if flags.sweep.to_degrees() > 240.0 {
                        self.warn_once(
                            "a MoveC sweeps more than 240° — a controller with 'Restrict \
                             placing of circle points' = Yes would refuse it",
                        );
                    }
                    if flags.cir_fraction < 0.25 || flags.cir_fraction > 0.75 {
                        self.warn_once(
                            "a MoveC circle point lies outside 25–75% of the arc — a \
                             controller with 'Restrict placing of circle points' = Yes \
                             would refuse it, and accuracy suffers near the limits",
                        );
                    }
                }
            }
            prev_t = end_t;
        }
        if plan.passed_wrist_singularity {
            self.warn_once("path passes the wrist singularity (axis 5 near 0°)");
        }
        Ok(())
    }

    /// The TCP pose (robot base frame) for a cartesian motion target.
    fn motion_tcp_target(
        &mut self,
        target: &ExprIr,
        frame: &mut Frame,
        depth: usize,
        wobj: &value::Wobj,
    ) -> Result<Pose, Flow> {
        self.motion_target(target, frame, depth, wobj)
            .map(|(pose, _)| pose)
    }

    /// The TCP pose (robot base frame) and the programmed `robconf` of a
    /// cartesian motion target.
    fn motion_target(
        &mut self,
        target: &ExprIr,
        frame: &mut Frame,
        depth: usize,
        wobj: &value::Wobj,
    ) -> Result<(Pose, [f64; 4]), Flow> {
        let tv = self.eval(target, frame, depth)?;
        let rt = value::decode_robtarget(&tv)
            .map_err(|e| fatal(format!("target: {e}"), target.span()))?;
        let target_world = wobj.object_frame.compose(rt.pose());
        Ok((
            self.opts.base_pose.inverse().compose(target_world),
            rt.robconf,
        ))
    }

    /// Plan, sample and play a synchronized joint move with its trapezoid
    /// profile, capped so the TCP chord respects the programmed speeds
    /// (A20). Returns the duration.
    fn play_joint_move(
        &mut self,
        to: [f64; 6],
        v_tcp: f64,
        v_ori: f64,
        ovr: f64,
        tframe: &Pose,
        span: Span,
    ) -> Result<f64, Flow> {
        let mv = JointMove::plan(self.robot, self.joints, to, ovr)
            .map_err(|e| fatal(format!("joint move: {e}"), span))?;
        let from_pose = fk::flange_pose(self.robot, &self.joints);
        let to_pose = fk::flange_pose(self.robot, &to);
        let dist = (to_pose.translation - from_pose.translation).length();
        let angle = from_pose.rotation.angle_between(to_pose.rotation);
        let mv = mv.stretched_to((dist / v_tcp).max(angle / v_ori));
        let duration = mv.duration;
        let start = self.clock;
        if duration > 0.0 {
            let steps = (duration / self.opts.sample_dt).ceil().max(1.0);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let steps_n = steps as usize;
            for k in 1..=steps_n {
                #[allow(clippy::cast_precision_loss)]
                let t_local = (k as f64 * self.opts.sample_dt).min(duration);
                let joints = mv.sample(t_local);
                self.trajectory.push(TrajSample {
                    t: start + t_local,
                    joints,
                });
                self.tcp_trace.push(TcpSample {
                    t: start + t_local,
                    pos: fk::flange_pose(self.robot, &joints)
                        .compose(*tframe)
                        .translation,
                });
            }
        }
        self.joints = to;
        self.clock += duration;
        Ok(duration)
    }

    fn reach_error(&self, flange: &Pose, target: &str, span: Span) -> Flow {
        let p = flange.translation;
        match ik::solve_flange(self.robot, flange) {
            Ok(report) if report.reachable => fatal(
                format!(
                    "{target}: no configuration within joint limits reaches \
                     ({:.1}, {:.1}, {:.1}) mm",
                    p.x, p.y, p.z
                ),
                span,
            ),
            Ok(_) => fatal(
                format!(
                    "{target}: out of reach at ({:.1}, {:.1}, {:.1}) mm",
                    p.x, p.y, p.z
                ),
                span,
            ),
            Err(e) => fatal(format!("{target}: {e}"), span),
        }
    }

    fn drive_signal(&mut self, name: &str, v: f64) {
        self.signals.insert(name.to_lowercase(), v);
        self.io_trace.push(IoEvent {
            t: self.clock,
            name: name.to_owned(),
            value: v,
            simulated: false,
        });
        self.log.push(format!(
            "Set {name} := {} (t={:.3} s)",
            fmt_num(v),
            self.clock
        ));
    }

    // ---- Places ----------------------------------------------------------

    /// Resolve a place to its storage cell and projection path (evaluated
    /// indices, component positions). Externals are rejected (they are
    /// read-only; reads go through [`Engine::read_place`]).
    fn resolve_place(
        &mut self,
        place: &Place,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<(PlaceTarget, Vec<usize>), Flow> {
        let module = self.module;
        let routine = module.routines.get(frame.routine);
        let (target, mut ty): (PlaceTarget, TypeRef) = match &place.base {
            SlotRef::ModuleData(i) => {
                let Some(d) = module.data.get(*i) else {
                    return Err(fatal("reference to missing module data", place.span));
                };
                (PlaceTarget::ModuleData(*i), d.ty.clone())
            }
            SlotRef::Param(i) => {
                let ty = routine
                    .and_then(|r| r.params.get(*i))
                    .map_or(TypeRef::Unknown, |p| p.ty.clone());
                (PlaceTarget::Param(*i), ty)
            }
            SlotRef::Slot(i) => {
                let ty = routine
                    .and_then(|r| r.slots.get(*i))
                    .map_or(TypeRef::Unknown, |s| s.ty.clone());
                (PlaceTarget::Slot(*i), ty)
            }
            SlotRef::External(name) => {
                return Err(fatal(
                    format!(
                        "'{}' cannot be written or passed by reference (predefined or \
                         unknown data)",
                        name.display
                    ),
                    place.span,
                ));
            }
        };
        let mut path = Vec::new();
        for proj in &place.projections {
            match proj {
                Projection::Index(exprs) => {
                    for e in exprs {
                        let idx = self
                            .eval(e, frame, depth)?
                            .as_num()
                            .map_err(|err| fatal(err, e.span()))?;
                        if idx.fract() != 0.0 || idx < 1.0 {
                            return Err(fatal(
                                format!("array index must be a positive integer, got {idx}"),
                                e.span(),
                            ));
                        }
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        path.push(idx as usize - 1);
                    }
                }
                Projection::Component(comp) => {
                    let (pos, next_ty) = self
                        .component_index(&ty, comp)
                        .map_err(|e| fatal(e, place.span))?;
                    path.push(pos);
                    ty = next_ty;
                }
            }
        }
        Ok((target, path))
    }

    /// Component position and type within a (possibly aliased) record type.
    fn component_index(&self, ty: &TypeRef, comp: &Name) -> Result<(usize, TypeRef), String> {
        let module = self.module;
        let mut name = match ty {
            TypeRef::Named(n) => n.clone(),
            TypeRef::Unknown => {
                return Err(format!(
                    "component '.{}' on a value whose type is not known here",
                    comp.display
                ));
            }
            other => {
                return Err(format!(
                    "component '.{}' on a non-record value ({other:?})",
                    comp.display
                ));
            }
        };
        for _ in 0..8 {
            if let Some(alias) = module.aliases.iter().find(|a| a.name.identity == name) {
                match &alias.target {
                    TypeRef::Named(n) => name = n.clone(),
                    other => {
                        return Err(format!(
                            "component '.{}' on alias to non-record {other:?}",
                            comp.display
                        ));
                    }
                }
            } else {
                break;
            }
        }
        if let Some(rec) = module.records.iter().find(|r| r.name.identity == name) {
            let Some(pos) = rec
                .components
                .iter()
                .position(|c| c.name.identity == comp.identity)
            else {
                return Err(format!(
                    "record '{}' has no component '{}'",
                    rec.name.display, comp.display
                ));
            };
            return Ok((pos, rec.components[pos].ty.clone()));
        }
        if let Some(shape) = value::builtin_record(&name) {
            let Some((pos, ty_name)) = shape.component(&comp.identity) else {
                return Err(format!("'{name}' has no component '{}'", comp.display));
            };
            return Ok((pos, TypeRef::Named(ty_name.to_owned())));
        }
        Err(format!("unknown record type '{name}'"))
    }

    fn read_place(
        &mut self,
        place: &Place,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<Value, Flow> {
        // Externals resolve against predefined system data.
        if let SlotRef::External(name) = &place.base {
            // ERRNO: the most recent error number (kernel §7.1). Predefined
            // ERR_* constants stay unknown until their ABB values are
            // verified — never guessed.
            if name.identity == "errno" {
                if !place.projections.is_empty() {
                    return Err(fatal("ERRNO has no components", place.span));
                }
                let Some(n) = self.errno else {
                    return Err(fatal(
                        "ERRNO is not set (no error has been handled in this run)",
                        place.span,
                    ));
                };
                return Ok(Value::Num(n));
            }
            let Some(v) = sysdata::lookup(&name.identity) else {
                return Err(fatal(
                    format!(
                        "unknown name '{}' — not module data and not predefined system data",
                        name.display
                    ),
                    place.span,
                ));
            };
            let mut ty =
                TypeRef::Named(sysdata::type_of(&name.identity).unwrap_or("num").to_owned());
            let mut cur = v;
            for proj in &place.projections {
                match proj {
                    Projection::Index(_) => {
                        return Err(fatal(
                            format!("'{}' is not an array", name.display),
                            place.span,
                        ));
                    }
                    Projection::Component(comp) => {
                        let (pos, next_ty) = self
                            .component_index(&ty, comp)
                            .map_err(|e| fatal(e, place.span))?;
                        let items = cur.as_aggregate().map_err(|e| fatal(e, place.span))?;
                        let Some(item) = items.get(pos) else {
                            return Err(fatal("component out of range", place.span));
                        };
                        cur = item.clone();
                        ty = next_ty;
                    }
                }
            }
            return Ok(cur);
        }
        let (target, path) = self.resolve_place(place, frame, depth)?;
        self.materialize(&target, frame, place.span)?;
        let root: &Value = match &target {
            PlaceTarget::ModuleData(i) => match self.module_data.get(*i).and_then(Option::as_ref) {
                Some(v) => v,
                None => return Err(fatal("missing module data", place.span)),
            },
            PlaceTarget::Param(i) => match frame.params.get(*i).and_then(Option::as_ref) {
                Some(v) => v,
                None => {
                    return Err(fatal(
                        "optional parameter is not present (check with Present before use)",
                        place.span,
                    ));
                }
            },
            PlaceTarget::Slot(i) => match frame.slots.get(*i).and_then(Option::as_ref) {
                Some(v) => v,
                None => {
                    return Err(fatal(
                        "value is used before it has been given one",
                        place.span,
                    ));
                }
            },
        };
        let mut cur = root;
        for step in &path {
            let items = cur.as_aggregate().map_err(|e| fatal(e, place.span))?;
            let Some(next) = items.get(*step) else {
                return Err(fatal("index or component out of range", place.span));
            };
            cur = next;
        }
        Ok(cur.clone())
    }

    /// Give module data its default when it has none yet (lazy, so that
    /// unresolvable types only fail if actually used).
    fn materialize(
        &mut self,
        target: &PlaceTarget,
        _frame: &Frame,
        span: Span,
    ) -> Result<(), Flow> {
        if let PlaceTarget::ModuleData(i) = target
            && self.module_data.get(*i).is_some_and(Option::is_none)
        {
            let module = self.module;
            let Some(d) = module.data.get(*i) else {
                return Err(fatal("missing module data", span));
            };
            if let Some(v) = self.default_for_data(d) {
                self.module_data[*i] = Some(v);
            } else {
                return Err(fatal(
                    format!(
                        "'{}' is used before it has a value and its type has no default \
                         here",
                        d.name.display
                    ),
                    span,
                ));
            }
        }
        Ok(())
    }

    fn write_place(
        &mut self,
        place: &Place,
        frame: &mut Frame,
        value: Value,
        depth: usize,
    ) -> Result<(), Flow> {
        let module = self.module;
        match &place.base {
            SlotRef::ModuleData(i) => {
                if let Some(d) = module.data.get(*i)
                    && d.storage == Storage::Constant
                {
                    return Err(fatal(
                        format!("cannot assign to CONST '{}'", d.name.display),
                        place.span,
                    ));
                }
            }
            SlotRef::Slot(i) => {
                if let Some(s) = module
                    .routines
                    .get(frame.routine)
                    .and_then(|r| r.slots.get(*i))
                    && s.storage == Storage::Constant
                {
                    return Err(fatal(
                        format!("cannot assign to CONST '{}'", s.name.display),
                        place.span,
                    ));
                }
            }
            _ => {}
        }
        let (target, path) = self.resolve_place(place, frame, depth)?;
        if path.is_empty() {
            // Whole-cell write: no need for an existing value.
            match &target {
                PlaceTarget::ModuleData(i) => {
                    if self.module_data.get(*i).is_none() {
                        return Err(fatal("missing module data", place.span));
                    }
                    self.module_data[*i] = Some(value);
                }
                PlaceTarget::Param(i) => {
                    let Some(slot) = frame.params.get_mut(*i) else {
                        return Err(fatal("missing parameter", place.span));
                    };
                    *slot = Some(value);
                }
                PlaceTarget::Slot(i) => {
                    let Some(slot) = frame.slots.get_mut(*i) else {
                        return Err(fatal("missing routine slot", place.span));
                    };
                    *slot = Some(value);
                }
            }
            return Ok(());
        }
        self.materialize(&target, frame, place.span)?;
        self.write_resolved(&target, &path, value, frame, place.span)
    }

    /// Write through a resolved (target, path), which must already exist.
    fn write_resolved(
        &mut self,
        target: &PlaceTarget,
        path: &[usize],
        value: Value,
        frame: &mut Frame,
        span: Span,
    ) -> Result<(), Flow> {
        let root: &mut Value = match target {
            PlaceTarget::ModuleData(i) => {
                match self.module_data.get_mut(*i).and_then(Option::as_mut) {
                    Some(v) => v,
                    None => return Err(fatal("missing module data", span)),
                }
            }
            PlaceTarget::Param(i) => match frame.params.get_mut(*i).and_then(Option::as_mut) {
                Some(v) => v,
                None => return Err(fatal("optional parameter is not present", span)),
            },
            PlaceTarget::Slot(i) => match frame.slots.get_mut(*i).and_then(Option::as_mut) {
                Some(v) => v,
                None => {
                    return Err(fatal(
                        "value is written through before it has been given one",
                        span,
                    ));
                }
            },
        };
        let mut cur = root;
        for step in path {
            let Value::Aggregate(items) = cur else {
                return Err(fatal("projection into a non-aggregate value", span));
            };
            let Some(next) = items.get_mut(*step) else {
                return Err(fatal("index or component out of range", span));
            };
            cur = next;
        }
        *cur = value;
        Ok(())
    }

    // ---- Defaults --------------------------------------------------------

    fn default_for_data(&mut self, data: &DataIr) -> Option<Value> {
        let mut sizes = Vec::new();
        for dim in &data.dims {
            let mut frame = Frame {
                routine: usize::MAX,
                params: Vec::new(),
                slots: Vec::new(),
            };
            let n = self.dim_size(dim, &mut frame, 0)?;
            sizes.push(n);
        }
        self.default_for_ty(&data.ty, &sizes)
    }

    fn default_for_ty(&self, ty: &TypeRef, dims: &[usize]) -> Option<Value> {
        if let Some((first, rest)) = dims.split_first() {
            let inner = self.default_for_ty(ty, rest)?;
            return Some(Value::Aggregate(vec![inner; *first]));
        }
        match ty {
            TypeRef::Num => Some(Value::Num(0.0)),
            TypeRef::Bool | TypeRef::Flag => Some(Value::Bool(false)),
            TypeRef::Str => Some(Value::Str(String::new())),
            TypeRef::Unknown => None,
            TypeRef::Named(name) => self.default_for_named(name, 0),
        }
    }

    fn default_for_named(&self, name: &str, depth: usize) -> Option<Value> {
        if depth > 8 {
            return None;
        }
        let module = self.module;
        let mut name = name.to_owned();
        for _ in 0..8 {
            if let Some(alias) = module.aliases.iter().find(|a| a.name.identity == name) {
                match &alias.target {
                    TypeRef::Named(n) => name = n.clone(),
                    other => return self.default_for_ty(other, &[]),
                }
            } else {
                break;
            }
        }
        if let Some(rec) = module.records.iter().find(|r| r.name.identity == name) {
            let mut items = Vec::with_capacity(rec.components.len());
            for c in &rec.components {
                items.push(match &c.ty {
                    TypeRef::Named(n) => self.default_for_named(n, depth + 1)?,
                    other => self.default_for_ty(other, &[])?,
                });
            }
            return Some(Value::Aggregate(items));
        }
        if let Some(shape) = value::builtin_record(&name) {
            let mut items = Vec::with_capacity(shape.components.len());
            for (_, ty_name) in shape.components {
                items.push(match *ty_name {
                    "num" => Value::Num(0.0),
                    "bool" => Value::Bool(false),
                    "string" => Value::Str(String::new()),
                    nested => self.default_for_named(nested, depth + 1)?,
                });
            }
            return Some(Value::Aggregate(items));
        }
        None
    }

    // ---- Expressions -----------------------------------------------------

    /// Evaluate an expression with no routine frame (module-data
    /// initializers, array dimensions).
    fn eval_outside_routine(&mut self, e: &ExprIr) -> Result<Value, Flow> {
        let mut frame = Frame {
            routine: usize::MAX,
            params: Vec::new(),
            slots: Vec::new(),
        };
        self.eval(e, &mut frame, 0)
    }

    fn eval(&mut self, e: &ExprIr, frame: &mut Frame, depth: usize) -> Result<Value, Flow> {
        match e {
            ExprIr::Lit { value, .. } => Ok(match value {
                LitIr::Num(n) => Value::Num(*n),
                LitIr::Bool(b) => Value::Bool(*b),
                LitIr::Str(s) => Value::Str(s.clone()),
            }),
            ExprIr::Load { place } => self.read_place(place, frame, depth),
            ExprIr::Aggregate { items, .. } => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.eval(item, frame, depth)?);
                }
                Ok(Value::Aggregate(out))
            }
            ExprIr::Unary { op, operand, span } => {
                let v = self.eval(operand, frame, depth)?;
                match op {
                    UnOpIr::Neg => match v {
                        Value::Num(n) => Ok(Value::Num(-n)),
                        Value::Aggregate(items) if items.len() == 3 => {
                            let p = value::decode_pos(&Value::Aggregate(items))
                                .map_err(|err| fatal(err, *span))?;
                            Ok(pos_value(-p))
                        }
                        other => Err(fatal(format!("cannot negate a {}", other.kind()), *span)),
                    },
                    UnOpIr::Not => {
                        let b = v.as_bool().map_err(|err| fatal(err, *span))?;
                        Ok(Value::Bool(!b))
                    }
                }
            }
            ExprIr::Binary { op, lhs, rhs, span } => {
                self.eval_binary(*op, lhs, rhs, *span, frame, depth)
            }
            ExprIr::CallFunction { callee, args, span } => match callee {
                Callee::Routine(idx) => {
                    let module = self.module;
                    let is_fn = module
                        .routines
                        .get(*idx)
                        .is_some_and(|r| matches!(r.kind, RoutineKindIr::Function(_)));
                    if !is_fn {
                        return Err(fatal("call target is not a function", *span));
                    }
                    let v = self.call_routine(*idx, args, frame, depth, *span)?;
                    v.ok_or_else(|| fatal("function ended without RETURN", *span))
                }
                Callee::External(name) => self.call_builtin_fn(name, args, frame, depth, *span),
            },
        }
    }

    #[allow(clippy::too_many_lines)]
    fn eval_binary(
        &mut self,
        op: BinOpIr,
        lhs: &ExprIr,
        rhs: &ExprIr,
        span: Span,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<Value, Flow> {
        // Short-circuit forms first (ADR-008 evaluation contract).
        if matches!(op, BinOpIr::And | BinOpIr::Or) {
            let l = self
                .eval(lhs, frame, depth)?
                .as_bool()
                .map_err(|e| fatal(e, lhs.span()))?;
            let decided = match op {
                BinOpIr::And => !l,
                _ => l,
            };
            if decided {
                return Ok(Value::Bool(l));
            }
            let r = self
                .eval(rhs, frame, depth)?
                .as_bool()
                .map_err(|e| fatal(e, rhs.span()))?;
            return Ok(Value::Bool(r));
        }
        let l = self.eval(lhs, frame, depth)?;
        let r = self.eval(rhs, frame, depth)?;
        let num_pair = |a: &Value, b: &Value| -> Option<(f64, f64)> {
            match (a, b) {
                (Value::Num(x), Value::Num(y)) => Some((*x, *y)),
                _ => None,
            }
        };
        match op {
            BinOpIr::And | BinOpIr::Or => Err(fatal("internal: short-circuit fell through", span)),
            BinOpIr::Xor => {
                let a = l.as_bool().map_err(|e| fatal(e, lhs.span()))?;
                let b = r.as_bool().map_err(|e| fatal(e, rhs.span()))?;
                Ok(Value::Bool(a ^ b))
            }
            BinOpIr::Add => match (&l, &r) {
                (Value::Num(a), Value::Num(b)) => Ok(Value::Num(a + b)),
                (Value::Str(a), Value::Str(b)) => Ok(Value::Str(format!("{a}{b}"))),
                (Value::Aggregate(_), Value::Aggregate(_)) => {
                    let a = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                    let b = value::decode_pos(&r).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(a + b))
                }
                _ => Err(fatal(
                    format!("cannot add {} and {}", l.kind(), r.kind()),
                    span,
                )),
            },
            BinOpIr::Sub => match (&l, &r) {
                (Value::Num(a), Value::Num(b)) => Ok(Value::Num(a - b)),
                (Value::Aggregate(_), Value::Aggregate(_)) => {
                    let a = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                    let b = value::decode_pos(&r).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(a - b))
                }
                _ => Err(fatal(
                    format!("cannot subtract {} from {}", r.kind(), l.kind()),
                    span,
                )),
            },
            BinOpIr::Mul => match (&l, &r) {
                (Value::Num(a), Value::Num(b)) => Ok(Value::Num(a * b)),
                (Value::Num(a), Value::Aggregate(_)) => {
                    let p = value::decode_pos(&r).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(*a * p))
                }
                (Value::Aggregate(_), Value::Num(b)) => {
                    let p = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(p * *b))
                }
                (Value::Aggregate(a), Value::Aggregate(b)) => {
                    // pos * pos is the vector (cross) product; orient *
                    // orient links rotations (kernel §3.12).
                    if a.len() == 3 && b.len() == 3 {
                        let x = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                        let y = value::decode_pos(&r).map_err(|e| fatal(e, span))?;
                        Ok(pos_value(x.cross(y)))
                    } else if a.len() == 4 && b.len() == 4 {
                        let x = value::decode_orient(&l).map_err(|e| fatal(e, span))?;
                        let y = value::decode_orient(&r).map_err(|e| fatal(e, span))?;
                        Ok(orient_value((x * y).normalize()))
                    } else {
                        Err(fatal("cannot multiply these aggregates", span))
                    }
                }
                _ => Err(fatal(
                    format!("cannot multiply {} and {}", l.kind(), r.kind()),
                    span,
                )),
            },
            BinOpIr::Div => match (&l, &r) {
                (Value::Num(a), Value::Num(b)) => {
                    if *b == 0.0 {
                        Err(fatal("division by zero", span))
                    } else {
                        Ok(Value::Num(a / b))
                    }
                }
                (Value::Aggregate(_), Value::Num(b)) => {
                    if *b == 0.0 {
                        return Err(fatal("division by zero", span));
                    }
                    let p = value::decode_pos(&l).map_err(|e| fatal(e, span))?;
                    Ok(pos_value(p / *b))
                }
                _ => Err(fatal(
                    format!("cannot divide {} by {}", l.kind(), r.kind()),
                    span,
                )),
            },
            BinOpIr::IntDiv | BinOpIr::Mod => {
                let Some((a, b)) = num_pair(&l, &r) else {
                    return Err(fatal("DIV and MOD work on num operands", span));
                };
                // Kernel §3.12 footnote: operands must represent integers.
                if a.fract() != 0.0 || b.fract() != 0.0 {
                    return Err(fatal("DIV and MOD need integer operands", span));
                }
                if b == 0.0 {
                    return Err(fatal("division by zero", span));
                }
                let q = (a / b).trunc();
                // ASSUMPTION: A23 — remainder carries the dividend's sign
                // (truncating division); the manual states "integer modulo;
                // remainder" without a negative-operand example
                // (docs/decisions.md).
                if op == BinOpIr::IntDiv {
                    Ok(Value::Num(q))
                } else {
                    Ok(Value::Num(a - b * q))
                }
            }
            BinOpIr::Lt | BinOpIr::Le | BinOpIr::Gt | BinOpIr::Ge => {
                let Some((a, b)) = num_pair(&l, &r) else {
                    return Err(fatal("ordering comparisons work on num operands", span));
                };
                Ok(Value::Bool(match op {
                    BinOpIr::Lt => a < b,
                    BinOpIr::Le => a <= b,
                    BinOpIr::Gt => a > b,
                    _ => a >= b,
                }))
            }
            BinOpIr::Eq | BinOpIr::Ne => {
                if std::mem::discriminant(&l) != std::mem::discriminant(&r) {
                    return Err(fatal(
                        format!("cannot compare {} with {}", l.kind(), r.kind()),
                        span,
                    ));
                }
                let eq = l == r;
                Ok(Value::Bool(if op == BinOpIr::Eq { eq } else { !eq }))
            }
        }
    }

    fn call_builtin_fn(
        &mut self,
        name: &Name,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<Value, Flow> {
        let positional: Vec<&ExprIr> = args
            .iter()
            .filter_map(|a| match a {
                ArgIr::Positional(e) => Some(e),
                _ => None,
            })
            .collect();
        match name.identity.as_str() {
            "abs" => {
                let [e] = positional.as_slice() else {
                    return Err(fatal("Abs takes one num", span));
                };
                let n = self
                    .eval(e, frame, depth)?
                    .as_num()
                    .map_err(|err| fatal(err, e.span()))?;
                Ok(Value::Num(n.abs()))
            }
            "offs" => {
                // Offs(robtarget, dx, dy, dz): displace trans in the
                // target's work-object frame (3HAC050917-001 §2.75).
                let [rt, dx, dy, dz] = positional.as_slice() else {
                    return Err(fatal("Offs takes a robtarget and three nums", span));
                };
                let base = self.eval(rt, frame, depth)?;
                let mut items = match base {
                    Value::Aggregate(items) if items.len() == 4 => items,
                    other => {
                        return Err(fatal(
                            format!("Offs: expected a robtarget, got a {}", other.kind()),
                            rt.span(),
                        ));
                    }
                };
                let d = [
                    self.eval(dx, frame, depth)?
                        .as_num()
                        .map_err(|e| fatal(e, dx.span()))?,
                    self.eval(dy, frame, depth)?
                        .as_num()
                        .map_err(|e| fatal(e, dy.span()))?,
                    self.eval(dz, frame, depth)?
                        .as_num()
                        .map_err(|e| fatal(e, dz.span()))?,
                ];
                let trans = value::decode_pos(&items[0]).map_err(|e| fatal(e, rt.span()))?;
                items[0] = pos_value(trans + DVec3::from_array(d));
                Ok(Value::Aggregate(items))
            }
            "present" => {
                let [e] = positional.as_slice() else {
                    return Err(fatal("Present takes one parameter name", span));
                };
                let ExprIr::Load { place } = e else {
                    return Err(fatal("Present needs an optional parameter", e.span()));
                };
                let SlotRef::Param(i) = &place.base else {
                    return Err(fatal("Present needs an optional parameter", e.span()));
                };
                Ok(Value::Bool(
                    frame.params.get(*i).is_some_and(Option::is_some),
                ))
            }
            other => Err(fatal(
                format!("function '{other}' is not available in the virtual controller yet"),
                span,
            )),
        }
    }
}

fn pos_value(p: DVec3) -> Value {
    Value::Aggregate(vec![Value::Num(p.x), Value::Num(p.y), Value::Num(p.z)])
}

fn orient_value(q: glam::DQuat) -> Value {
    Value::Aggregate(vec![
        Value::Num(q.w),
        Value::Num(q.x),
        Value::Num(q.y),
        Value::Num(q.z),
    ])
}

/// The signal name an I/O instruction refers to (a plain external load).
fn signal_name(expr: &ExprIr) -> Result<String, Flow> {
    if let ExprIr::Load { place } = expr
        && place.projections.is_empty()
        && let SlotRef::External(name) = &place.base
    {
        return Ok(name.display.clone());
    }
    Err(fatal(
        "the signal must be a configured signal name",
        expr.span(),
    ))
}

/// A display name for a motion target expression.
fn expr_display_name(expr: &ExprIr, module: &ModuleIr) -> String {
    if let ExprIr::Load { place } = expr
        && place.projections.is_empty()
    {
        match &place.base {
            SlotRef::ModuleData(i) => {
                if let Some(d) = module.data.get(*i) {
                    return d.name.display.clone();
                }
            }
            SlotRef::External(n) => return n.display.clone(),
            _ => {}
        }
    }
    "<computed target>".to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use program_ir::ir::{ErrorHandlerIr, ParamIr, RoutineIr, SlotIr, SlotOrigin};

    fn irb4600_40_255() -> RobotModel {
        RobotModel::irb4600_40_255()
    }

    fn sp() -> Span {
        Span::new(0, 0)
    }

    fn nm(s: &str) -> Name {
        Name::new(s.to_lowercase(), s)
    }

    fn lit(v: f64) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Num(v),
            span: sp(),
        }
    }

    fn lit_str(v: &str) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Str(v.to_owned()),
            span: sp(),
        }
    }

    fn lit_bool(v: bool) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Bool(v),
            span: sp(),
        }
    }

    fn agg(items: Vec<ExprIr>) -> ExprIr {
        ExprIr::Aggregate { items, span: sp() }
    }

    fn place_of(base: SlotRef) -> Place {
        Place {
            base,
            projections: Vec::new(),
            span: sp(),
        }
    }

    fn load(base: SlotRef) -> ExprIr {
        ExprIr::Load {
            place: place_of(base),
        }
    }

    fn data(i: usize) -> SlotRef {
        SlotRef::ModuleData(i)
    }

    fn ext(name: &str) -> SlotRef {
        SlotRef::External(nm(name))
    }

    fn bin(op: BinOpIr, l: ExprIr, r: ExprIr) -> ExprIr {
        ExprIr::Binary {
            op,
            lhs: Box::new(l),
            rhs: Box::new(r),
            span: sp(),
        }
    }

    fn instr(kind: InstrKind) -> Instr {
        Instr { kind, span: sp() }
    }

    fn assign(place: Place, value: ExprIr) -> Instr {
        instr(InstrKind::Assign { place, value })
    }

    fn tpwrite(e: ExprIr) -> Instr {
        instr(InstrKind::CallProcedure {
            callee: Callee::External(nm("TPWrite")),
            args: vec![ArgIr::Positional(e)],
        })
    }

    fn var_num(name: &str, init: Option<f64>) -> DataIr {
        DataIr {
            name: nm(name),
            local: false,
            task: false,
            storage: Storage::Variable,
            ty: TypeRef::Num,
            dims: Vec::new(),
            init: init.map(lit),
            span: sp(),
        }
    }

    fn procedure(name: &str, instrs: Vec<Instr>) -> RoutineIr {
        RoutineIr {
            name: nm(name),
            local: false,
            kind: RoutineKindIr::Procedure,
            params: Vec::new(),
            slots: Vec::new(),
            body: Body { instrs },
            backward: None,
            error_handler: None,
            undo: None,
            span: sp(),
        }
    }

    fn module(data: Vec<DataIr>, routines: Vec<RoutineIr>) -> ModuleIr {
        ModuleIr {
            name: nm("TestModule"),
            attributes: Vec::new(),
            aliases: Vec::new(),
            records: Vec::new(),
            data,
            routines,
            span: sp(),
        }
    }

    fn run(module: &ModuleIr) -> RunReport {
        let robot = irb4600_40_255();
        execute(module, &robot, &ExecOptions::default())
    }

    #[track_caller]
    fn assert_clean(report: &RunReport) {
        assert!(
            report.error.is_none(),
            "run failed: {:?}\nlog: {:#?}",
            report.error,
            report.log
        );
    }

    #[track_caller]
    fn assert_logged(report: &RunReport, line: &str) {
        assert!(
            report.log.iter().any(|l| l == line),
            "missing {line:?} in {:#?}",
            report.log
        );
    }

    fn tp_lines(report: &RunReport) -> Vec<&str> {
        report
            .log
            .iter()
            .filter(|l| l.starts_with("TPWrite"))
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn while_loop_computes_factorial() {
        // VAR num n := 5; f := 1; i := 1; WHILE i <= n: f := f*i; i := i+1.
        let body = vec![
            instr(InstrKind::JumpIfNot {
                cond: bin(BinOpIr::Le, load(data(2)), load(data(0))),
                to: 4,
            }),
            assign(
                place_of(data(1)),
                bin(BinOpIr::Mul, load(data(1)), load(data(2))),
            ),
            assign(
                place_of(data(2)),
                bin(BinOpIr::Add, load(data(2)), lit(1.0)),
            ),
            instr(InstrKind::Jump { to: 0 }),
            tpwrite(load(data(1))),
        ];
        let m = module(
            vec![
                var_num("n", Some(5.0)),
                var_num("f", Some(1.0)),
                var_num("i", Some(1.0)),
            ],
            vec![procedure("main", body)],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_logged(&report, "TPWrite: 120");
    }

    #[test]
    fn by_ref_parameters_write_back_to_the_caller() {
        // PROC bump(VAR num x) x := x + 2; called twice on v = 40 -> 44.
        let bump = RoutineIr {
            params: vec![ParamIr {
                name: nm("x"),
                ty: TypeRef::Num,
                mode: PassMode::ByRef,
                optionality: Optionality::Required,
                dims: None,
                span: sp(),
            }],
            body: Body {
                instrs: vec![assign(
                    place_of(SlotRef::Param(0)),
                    bin(BinOpIr::Add, load(SlotRef::Param(0)), lit(2.0)),
                )],
            },
            ..procedure("bump", Vec::new())
        };
        let call = instr(InstrKind::CallProcedure {
            callee: Callee::Routine(1),
            args: vec![ArgIr::Positional(load(data(0)))],
        });
        let main = procedure("main", vec![call.clone(), call, tpwrite(load(data(0)))]);
        let m = module(vec![var_num("v", Some(40.0))], vec![main, bump]);
        let report = run(&m);
        assert_clean(&report);
        assert_logged(&report, "TPWrite: 44");
    }

    #[test]
    fn functions_return_values_and_slot_inits_run_at_entry() {
        // FUNC num twice(num k): VAR num local := k * 2; RETURN local.
        let twice = RoutineIr {
            kind: RoutineKindIr::Function(TypeRef::Num),
            params: vec![ParamIr {
                name: nm("k"),
                ty: TypeRef::Num,
                mode: PassMode::ByValue,
                optionality: Optionality::Required,
                dims: None,
                span: sp(),
            }],
            slots: vec![SlotIr {
                name: nm("local"),
                storage: Storage::Variable,
                ty: TypeRef::Num,
                dims: Vec::new(),
                init: Some(bin(BinOpIr::Mul, load(SlotRef::Param(0)), lit(2.0))),
                origin: SlotOrigin::Declared,
                span: sp(),
            }],
            body: Body {
                instrs: vec![instr(InstrKind::Return {
                    value: Some(load(SlotRef::Slot(0))),
                })],
            },
            ..procedure("twice", Vec::new())
        };
        let call = ExprIr::CallFunction {
            callee: Callee::Routine(1),
            args: vec![ArgIr::Positional(lit(21.0))],
            span: sp(),
        };
        let m = module(
            Vec::new(),
            vec![procedure("main", vec![tpwrite(call)]), twice],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_logged(&report, "TPWrite: 42");
    }

    #[test]
    fn operator_semantics_follow_the_kernel_table() {
        // Kernel §3.12: string +, DIV/MOD on integers, deep equality.
        let checks = vec![
            tpwrite(bin(BinOpIr::Add, lit_str("ab"), lit_str("cd"))),
            tpwrite(bin(BinOpIr::IntDiv, lit(7.0), lit(2.0))),
            tpwrite(bin(BinOpIr::Mod, lit(7.0), lit(3.0))),
            tpwrite(bin(BinOpIr::Mod, lit(-7.0), lit(3.0))),
            tpwrite(bin(
                BinOpIr::Eq,
                agg(vec![lit(1.0), lit(2.0)]),
                agg(vec![lit(1.0), lit(2.0)]),
            )),
        ];
        let m = module(Vec::new(), vec![procedure("main", checks)]);
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec![
                "TPWrite: abcd",
                "TPWrite: 3",
                "TPWrite: 1",
                "TPWrite: -1",
                "TPWrite: TRUE",
            ]
        );
    }

    #[test]
    fn and_or_short_circuit() {
        // FALSE AND x / TRUE OR x never evaluate x (here: 1 DIV 0).
        let explosive = bin(
            BinOpIr::Eq,
            bin(BinOpIr::IntDiv, lit(1.0), lit(0.0)),
            lit(1.0),
        );
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    tpwrite(bin(BinOpIr::And, lit_bool(false), explosive.clone())),
                    tpwrite(bin(BinOpIr::Or, lit_bool(true), explosive)),
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: FALSE", "TPWrite: TRUE"]);
    }

    #[test]
    fn declarations_without_init_get_kernel_defaults() {
        // Kernel p. 47: num 0, composites element-wise.
        let mut p_decl = var_num("p", None);
        p_decl.ty = TypeRef::Named("pos".to_owned());
        let m = module(
            vec![var_num("a", None), p_decl],
            vec![procedure(
                "main",
                vec![tpwrite(load(data(0))), tpwrite(load(data(1)))],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: 0", "TPWrite: [0, 0, 0]"]);
    }

    #[test]
    fn component_and_index_projections_read_and_write() {
        // VAR pos p := [1,2,3]; p.z := 9. VAR num arr{3}; arr{2} := 7.
        let mut p_decl = var_num("p", None);
        p_decl.ty = TypeRef::Named("pos".to_owned());
        p_decl.init = Some(agg(vec![lit(1.0), lit(2.0), lit(3.0)]));
        let mut arr = var_num("arr", None);
        arr.dims = vec![lit(3.0)];
        let p_z = Place {
            base: data(0),
            projections: vec![Projection::Component(nm("z"))],
            span: sp(),
        };
        let arr_2 = Place {
            base: data(1),
            projections: vec![Projection::Index(vec![lit(2.0)])],
            span: sp(),
        };
        let m = module(
            vec![p_decl, arr],
            vec![procedure(
                "main",
                vec![
                    assign(p_z.clone(), lit(9.0)),
                    tpwrite(ExprIr::Load { place: p_z }),
                    assign(arr_2.clone(), lit(7.0)),
                    tpwrite(ExprIr::Load { place: arr_2 }),
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: 9", "TPWrite: 7"]);
    }

    #[test]
    fn io_trace_is_ordered_on_the_virtual_clock() {
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    instr(InstrKind::SetSignal {
                        signal: load(ext("do_weld")),
                        value: lit(1.0),
                    }),
                    instr(InstrKind::WaitTime {
                        seconds: lit(0.5),
                        extras: Vec::new(),
                    }),
                    instr(InstrKind::InvertSignal {
                        signal: load(ext("do_weld")),
                    }),
                    instr(InstrKind::WaitSignal {
                        signal: load(ext("do_weld")),
                        expected: lit(0.0),
                        extras: Vec::new(),
                    }),
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(report.io_trace.len(), 2);
        assert_eq!(report.io_trace[0].name, "do_weld");
        assert!((report.io_trace[0].value - 1.0).abs() < 1e-12);
        assert!(report.io_trace[0].t.abs() < 1e-9);
        assert!(report.io_trace[1].value.abs() < 1e-12);
        assert!((report.io_trace[1].t - 0.5).abs() < 1e-9);
        assert!((report.cycle_time_s - 0.5).abs() < 1e-9);
    }

    #[test]
    fn an_unmet_wait_is_an_honest_error() {
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![instr(InstrKind::WaitSignal {
                    signal: load(ext("di_part_ready")),
                    expected: lit(1.0),
                    extras: Vec::new(),
                })],
            )],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("wait forever"), "{}", err.message);
    }

    #[test]
    fn a_simulated_cell_answers_waits_after_its_response_time() {
        let wait = || {
            instr(InstrKind::WaitSignal {
                signal: load(ext("di_arc_ok")),
                expected: lit(1.0),
                extras: Vec::new(),
            })
        };
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    instr(InstrKind::SetSignal {
                        signal: load(ext("do_torch")),
                        value: lit(1.0),
                    }),
                    wait(),
                    // Already at the awaited value: no second delay.
                    wait(),
                ],
            )],
        );
        let opts = ExecOptions {
            simulated_input_s: Some(0.4),
            ..ExecOptions::default()
        };
        let report = execute(&m, &irb4600_40_255(), &opts);
        assert_clean(&report);
        assert!((report.cycle_time_s - 0.4).abs() < 1e-9);
        assert_eq!(report.io_trace.len(), 2);
        assert!(!report.io_trace[0].simulated);
        assert_eq!(report.io_trace[1].name, "di_arc_ok");
        assert!(report.io_trace[1].simulated);
        assert!((report.io_trace[1].t - 0.4).abs() < 1e-9);
        // Marks: the Set (instant) and the answered wait (0 s to 0.4 s).
        assert_eq!(report.marks.len(), 2);
        assert!((report.marks[0].t_end - report.marks[0].t_start).abs() < 1e-12);
        assert!((report.marks[1].t_end - report.marks[1].t_start - 0.4).abs() < 1e-9);
        assert!(report.log.iter().any(|l| l.contains("simulated input")));
    }

    fn robtarget_expr(p: DVec3, q: glam::DQuat) -> ExprIr {
        agg(vec![
            agg(vec![lit(p.x), lit(p.y), lit(p.z)]),
            agg(vec![lit(q.w), lit(q.x), lit(q.y), lit(q.z)]),
            agg(vec![lit(0.0); 4]),
            agg(vec![lit(9e9); 6]),
        ])
    }

    fn motion(kind: MotionKind, target: ExprIr, speed: &str, zone: &str) -> Instr {
        instr(InstrKind::Motion(Box::new(MotionIr {
            kind,
            via: None,
            target,
            speed: load(ext(speed)),
            zone: load(ext(zone)),
            tool: None,
            workobject: None,
            extras: Vec::new(),
        })))
    }

    #[test]
    fn a_motion_program_moves_the_robot_and_takes_time() {
        let robot = irb4600_40_255();
        let goal_joints = [0.0, 0.3, -0.2, 0.0, 0.5, 0.0];
        let goal = fk::flange_pose(&robot, &goal_joints);
        let jt = agg(vec![
            agg(vec![
                lit(10.0),
                lit(15.0),
                lit(-20.0),
                lit(0.0),
                lit(30.0),
                lit(0.0),
            ]),
            agg(vec![lit(9e9); 6]),
        ]);
        let down = goal.translation - DVec3::new(0.0, 0.0, 50.0);
        let body = vec![
            motion(MotionKind::JointAbsolute, jt, "v1000", "fine"),
            motion(
                MotionKind::Joint,
                robtarget_expr(goal.translation, goal.rotation),
                "v1000",
                "fine",
            ),
            motion(
                MotionKind::Linear,
                robtarget_expr(down, goal.rotation),
                "v100",
                "fine",
            ),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        assert!(report.cycle_time_s > 0.5, "cycle {}", report.cycle_time_s);
        for w in report.trajectory.windows(2) {
            assert!(w[1].t >= w[0].t - 1e-9, "time went backwards");
        }
        let last = report.trajectory.last().unwrap();
        assert!((last.t - report.cycle_time_s).abs() < 1e-6);
        assert_eq!(last.joints, report.final_joints);
        let fin = fk::flange_pose(&robot, &report.final_joints);
        assert!(
            (fin.translation - down).length() < 0.1,
            "flange at {:?}, wanted {down:?}",
            fin.translation
        );
        assert!(fin.rotation.angle_between(goal.rotation) < 1e-3);
        assert!(report.log.iter().any(|l| l.starts_with("MoveAbsJ")));
        assert!(report.log.iter().any(|l| l.starts_with("MoveJ")));
        assert!(report.log.iter().any(|l| l.starts_with("MoveL")));
    }

    #[test]
    fn movec_without_a_circle_point_is_an_error() {
        let target = robtarget_expr(DVec3::new(1500.0, 0.0, 1500.0), glam::DQuat::IDENTITY);
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![motion(MotionKind::Circular, target, "v1000", "fine")],
            )],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("circle point"), "{}", err.message);
    }

    fn motion_c(via: ExprIr, target: ExprIr, speed: &str, zone: &str) -> Instr {
        instr(InstrKind::Motion(Box::new(MotionIr {
            kind: MotionKind::Circular,
            via: Some(via),
            target,
            speed: load(ext(speed)),
            zone: load(ext(zone)),
            tool: None,
            workobject: None,
            extras: Vec::new(),
        })))
    }

    #[test]
    fn movec_runs_on_the_documented_circle() {
        let robot = irb4600_40_255();
        // Half circle of radius 200 around (1500, 0, 1300), flange Z
        // along world +X throughout.
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let center = DVec3::new(1500.0, 0.0, 1300.0);
        let start = DVec3::new(1500.0, -200.0, 1300.0);
        let via = DVec3::new(1700.0, 0.0, 1300.0);
        let to = DVec3::new(1500.0, 200.0, 1300.0);
        let body = vec![
            motion(MotionKind::Joint, robtarget_expr(start, q), "v1000", "fine"),
            motion_c(
                robtarget_expr(via, q),
                robtarget_expr(to, q),
                "v500",
                "fine",
            ),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        // Once the TCP reaches the arc's start, every later sample stays
        // on the circle (radius 200, plane z = 1300).
        let mut on_arc = false;
        let mut checked = 0;
        for s in &report.trajectory {
            let p = fk::flange_pose(&robot, &s.joints).translation;
            if !on_arc && (p - start).length() < 0.5 {
                on_arc = true;
            }
            if on_arc {
                let r = ((p - center) * DVec3::new(1.0, 1.0, 0.0)).length();
                assert!((r - 200.0).abs() < 1.0, "radius {r} at t={}", s.t);
                assert!((p.z - 1300.0).abs() < 1.0, "z {} at t={}", p.z, s.t);
                checked += 1;
            }
        }
        assert!(checked > 10, "only {checked} samples on the arc");
        let fin = fk::flange_pose(&robot, &report.final_joints).translation;
        assert!((fin - to).length() < 0.1, "ended at {fin:?}");
        assert!(report.log.iter().any(|l| l.starts_with("MoveC")));
        // The TCP trace covers the whole run and ends on the target too.
        let last = report.tcp_trace.last().unwrap();
        assert!((last.pos - to).length() < 0.1);
    }

    #[test]
    fn zoned_moves_blend_and_never_attain_the_via_point() {
        let robot = irb4600_40_255();
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let a = DVec3::new(1500.0, -250.0, 1300.0);
        let via = DVec3::new(1500.0, 0.0, 1300.0);
        let c = DVec3::new(1500.0, 0.0, 1550.0);
        let body = vec![
            motion(MotionKind::Joint, robtarget_expr(a, q), "v1000", "fine"),
            motion(MotionKind::Linear, robtarget_expr(via, q), "v500", "z50"),
            motion(MotionKind::Linear, robtarget_expr(c, q), "v500", "fine"),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        // The corner cuts inside the 50 mm zone: closest approach to the
        // via point is strictly between 0 and 50 mm (fly-by, §3.102).
        let mut min_d = f64::INFINITY;
        for s in &report.trajectory {
            let p = fk::flange_pose(&robot, &s.joints).translation;
            min_d = min_d.min((p - via).length());
        }
        assert!(min_d > 2.0, "via point was attained ({min_d} mm)");
        assert!(min_d < 50.0, "no corner cut ({min_d} mm)");
        let fin = fk::flange_pose(&robot, &report.final_joints).translation;
        assert!((fin - c).length() < 0.1);
        assert!(
            report.log.iter().any(|l| l.contains("fly-by")),
            "log: {:?}",
            report.log
        );
    }

    #[test]
    fn zoned_movel_reorients_inside_the_reorientation_zone() {
        // MoveL p2 with a zone, then MoveL p3, which turns the tool 30°
        // over its 400 mm; the move to p2 does not turn it. The tool
        // keeps its orientation until the TCP enters the reorientation
        // zone of p2, and is back on the second move's own interpolation
        // when it leaves it (§3.102, A-M3-3):
        //   z50 = [50 mm, 75 mm, 7.5°]: min(75, 7.5°/30° of 400) = 75 mm;
        //   z20 = [20 mm, 30 mm, 3°]:   min(30, 3°/30° of 400)   = 30 mm.
        let robot = irb4600_40_255();
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let turn = 30f64.to_radians();
        let q3 = q * glam::DQuat::from_rotation_z(turn);
        let p1 = DVec3::new(1500.0, -400.0, 1300.0);
        let p2 = DVec3::new(1500.0, 0.0, 1300.0);
        let p3 = DVec3::new(1500.0, 0.0, 1700.0);
        // Exact for small angles (unlike `angle_between`).
        let angle = |a: glam::DQuat, b: glam::DQuat| -> f64 {
            let d = (a.inverse() * b).normalize();
            2.0 * DVec3::new(d.x, d.y, d.z).length().atan2(d.w.abs())
        };
        for (zone, zone_ori) in [("z50", 75.0), ("z20", 30.0)] {
            let pzone_tcp = if zone == "z50" { 50.0 } else { 20.0 };
            let body = vec![
                motion(MotionKind::Joint, robtarget_expr(p1, q), "v1000", "fine"),
                motion(MotionKind::Linear, robtarget_expr(p2, q), "v200", zone),
                motion(MotionKind::Linear, robtarget_expr(p3, q3), "v200", "fine"),
            ];
            let m = module(Vec::new(), vec![procedure("main", body)]);
            let opts = ExecOptions {
                sample_dt: 0.004,
                ..ExecOptions::default()
            };
            let report = execute(&m, &robot, &opts);
            assert_clean(&report);
            let linear_from = report.marks[1].t_start;
            let (mut still, mut turning_in, mut turning_out, mut own) = (0, 0, 0, 0);
            for s in report.trajectory.iter().filter(|s| s.t >= linear_from) {
                let tcp = fk::flange_pose(&robot, &s.joints);
                let p = tcp.translation;
                let in_plane = (p.x - 1500.0).abs() < 1e-6;
                // Distance from p2 along the first line.
                if in_plane && (p.z - 1300.0).abs() < 1e-6 && p.y < 0.0 {
                    let d = -p.y;
                    let turned = angle(q, tcp.rotation);
                    if d >= zone_ori + 1e-6 {
                        assert!(
                            turned < 1e-9,
                            "{zone}: turned {turned} rad, {d} mm before p2"
                        );
                        still += 1;
                    } else if d > pzone_tcp && d <= zone_ori - 5.0 {
                        assert!(turned > 1e-4, "{zone}: only {turned} rad at {d} mm");
                        turning_in += 1;
                    }
                }
                // Distance from p2 along the second line, and where the
                // second move alone has the tool there.
                if in_plane && p.y.abs() < 1e-6 && p.z > 1300.0 {
                    let d = p.z - 1300.0;
                    let alone = q.slerp(q3, d / 400.0);
                    let off = angle(alone, tcp.rotation);
                    if d >= zone_ori + 1e-6 {
                        assert!(off < 1e-9, "{zone}: {off} rad off, {d} mm after p2");
                        own += 1;
                    } else if d > pzone_tcp && d <= zone_ori - 5.0 {
                        assert!(off > 1e-5, "{zone}: only {off} rad off at {d} mm");
                        turning_out += 1;
                    }
                }
            }
            assert!(still > 100 && own > 100, "{zone}: {still} and {own}");
            assert!(
                turning_in > 3 && turning_out > 3,
                "{zone}: {turning_in} and {turning_out}"
            );
            let fin = fk::flange_pose(&robot, &report.final_joints);
            assert!((fin.translation - p3).length() < 0.1);
            assert!(angle(q3, fin.rotation) < 1e-9);
            assert!(
                report.log.iter().any(|l| l.contains("fly-by")),
                "log: {:?}",
                report.log
            );
        }
    }

    /// A module-level robtarget named `name` (so the log names the move).
    fn named_target(name: &str, p: DVec3, q: glam::DQuat) -> DataIr {
        let mut data = var_num(name, None);
        data.ty = TypeRef::Named("robtarget".to_owned());
        data.init = Some(robtarget_expr(p, q));
        data
    }

    #[test]
    fn near_singular_move_in_a_chain_is_held_back_alone() {
        // Three zoned MoveLs at v1000 z10 with one tool orientation, as
        // in scenario SC-M3-10. B is the plan's near-singular move:
        // 200 mm along world x through the pose of a posture with axis 5
        // at 0.5°. A and C (600 mm along world y) lead in and out at
        // right angles. Only the stretch near the wrist singularity
        // slows down, so only B's log line says an axis held it back,
        // and A and C reach their programmed speed. (The whole chain
        // used to be stretched by one factor, reported on the last
        // move.)
        let robot = irb4600_40_255();
        let near = [-0.5, 0.0, -0.2, 2.6, 0.5f64.to_radians(), 0.2];
        let mid = fk::flange_pose(&robot, &near);
        let q = mid.rotation;
        let b0 = mid.translation - 100.0 * DVec3::X;
        let b1 = mid.translation + 100.0 * DVec3::X;
        let a0 = b0 - 600.0 * DVec3::Y;
        let c1 = b1 + 600.0 * DVec3::Y;
        // Walk the arm back from the near-singular posture to A's start,
        // so the run starts in the same configuration.
        let mut start = near;
        for (from, to, steps) in [(mid.translation, b0, 100), (b0, a0, 300)] {
            for k in 1..=steps {
                let flange = Pose {
                    translation: from.lerp(to, f64::from(k) / f64::from(steps)),
                    rotation: q,
                };
                start = ik::nearest_to_seed(&robot, &flange, &start)
                    .unwrap()
                    .expect("the lead-in must be reachable")
                    .joints;
            }
        }
        let jt = agg(vec![
            agg(start.iter().map(|j| lit(j.to_degrees())).collect()),
            agg(vec![lit(9e9); 6]),
        ]);
        let body = vec![
            motion(MotionKind::JointAbsolute, jt, "v1000", "fine"),
            motion(MotionKind::Linear, load(data(0)), "v1000", "z10"),
            motion(MotionKind::Linear, load(data(1)), "v1000", "z10"),
            motion(MotionKind::Linear, load(data(2)), "v1000", "fine"),
        ];
        let m = module(
            vec![
                named_target("pA", b0, q),
                named_target("pB", b1, q),
                named_target("pC", c1, q),
            ],
            vec![procedure("main", body)],
        );
        let report = run(&m);
        assert_clean(&report);
        let line = |name: &str| -> &str {
            report
                .log
                .iter()
                .find(|l| l.starts_with(&format!("MoveL {name}:")))
                .unwrap_or_else(|| panic!("no log line for {name}: {:#?}", report.log))
        };
        assert!(
            line("pB").contains(", held back by joint speed +"),
            "{}",
            line("pB")
        );
        for other in ["pA", "pC"] {
            assert!(!line(other).contains("held back"), "{}", line(other));
        }
        assert!(
            !report.log.iter().any(|l| l.contains("joint-speed limited")),
            "{:#?}",
            report.log
        );
        // Both corners are real fly-by points.
        for zoned in ["pA", "pB"] {
            assert!(line(zoned).contains(", fly-by"), "{}", line(zoned));
        }
        // The time in the note is what B takes over a free run: 200 mm
        // at 1000 mm/s is 0.2 s, and slowing for its two z10 corners
        // costs it less than 0.15 s more.
        let note = line("pB");
        let delay: f64 = note
            .split("held back by joint speed +")
            .nth(1)
            .and_then(|rest| rest.strip_suffix(" s"))
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("unreadable note: {note}"));
        let b_mark = &report.marks[2];
        let b_time = b_mark.t_end - b_mark.t_start;
        assert!(delay > 0.1, "{note}");
        let free = b_time - delay;
        assert!(free > 0.2 && free < 0.35, "{b_time} s; {note}");
        // B passes within 0.5° of the wrist singularity.
        let closest = report
            .trajectory
            .iter()
            .filter(|s| s.t > b_mark.t_start && s.t < b_mark.t_end)
            .map(|s| s.joints[4].abs())
            .fold(f64::INFINITY, f64::min);
        assert!(closest <= 0.5f64.to_radians() + 1e-6, "{closest} rad");
        // A and C take well under a second each (600 mm at 1000 mm/s,
        // a ramp and a slowed corner), and each reaches the programmed
        // 1000 mm/s within 1 %.
        for i in [1, 3] {
            let mark = &report.marks[i];
            let time = mark.t_end - mark.t_start;
            assert!(time > 0.6 && time < 0.75, "move {i} took {time} s");
            let mut peak = 0.0f64;
            for w in report.tcp_trace.windows(2) {
                let dt = w[1].t - w[0].t;
                if dt > 1e-9 && w[0].t >= mark.t_start && w[1].t <= mark.t_end {
                    peak = peak.max((w[1].pos - w[0].pos).length() / dt);
                }
            }
            assert!((peak / 1000.0 - 1.0).abs() < 0.01, "move {i}: {peak} mm/s");
        }
        // No axis runs over its speed limit.
        for w in report.trajectory.windows(2) {
            let dt = w[1].t - w[0].t;
            if dt <= 1e-9 {
                continue;
            }
            for ((new, old), lim) in w[1].joints.iter().zip(&w[0].joints).zip(&robot.limits) {
                assert!((new - old).abs() / dt <= lim.max_speed * (1.0 + 1e-6));
            }
        }
    }

    #[test]
    fn a_zone_on_a_straight_reversal_is_logged_as_a_stop() {
        // MoveL p1 with z20, then straight back to p0. The corner zone
        // has no length there, so the planner stops 20 mm before p1
        // (A-M3-13). The log must say so and not call p1 a fly-by point.
        let robot = irb4600_40_255();
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let p0 = DVec3::new(1500.0, -200.0, 1300.0);
        let p1 = DVec3::new(1500.0, 0.0, 1300.0);
        let body = vec![
            motion(MotionKind::Joint, load(data(0)), "v1000", "fine"),
            motion(MotionKind::Linear, load(data(1)), "v400", "z20"),
            motion(MotionKind::Linear, load(data(0)), "v400", "fine"),
        ];
        let m = module(
            vec![named_target("p0", p0, q), named_target("p1", p1, q)],
            vec![procedure("main", body)],
        );
        let report = run(&m);
        assert_clean(&report);
        let line = report
            .log
            .iter()
            .find(|l| l.starts_with("MoveL p1:"))
            .unwrap_or_else(|| panic!("no log line for p1: {:#?}", report.log));
        assert!(!line.contains("fly-by"), "{line}");
        assert!(line.ends_with(", zone run as a stop point"), "{line}");
        // The TCP turned 20 mm short of p1 and came back to p0. (The
        // sample next to the turn can be a fraction of a millimetre
        // before it.)
        let out = &report.marks[1];
        let furthest = report
            .tcp_trace
            .iter()
            .filter(|s| s.t >= out.t_start)
            .map(|s| s.pos.y)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            furthest <= -20.0 + 1e-6,
            "went past the zone: y = {furthest}"
        );
        assert!(furthest > -20.5, "turned at y = {furthest}");
        let fin = fk::flange_pose(&robot, &report.final_joints).translation;
        assert!((fin - p0).length() < 0.1, "ended at {fin:?}");
    }

    #[test]
    fn logic_between_zoned_moves_flushes_the_queue_in_order() {
        // A Set between two zoned MoveLs synchronizes with the path
        // (A28): the I/O fires after the first move's path time, and the
        // log keeps motion before the Set.
        let q = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let a = DVec3::new(1500.0, -200.0, 1300.0);
        let b = DVec3::new(1500.0, 0.0, 1300.0);
        let c = DVec3::new(1500.0, 200.0, 1300.0);
        let body = vec![
            motion(MotionKind::Joint, robtarget_expr(a, q), "v1000", "fine"),
            motion(MotionKind::Linear, robtarget_expr(b, q), "v500", "z50"),
            instr(InstrKind::SetSignal {
                signal: load(ext("do_cut")),
                value: lit(1.0),
            }),
            motion(MotionKind::Linear, robtarget_expr(c, q), "v500", "fine"),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        let set = report
            .io_trace
            .first()
            .expect("the Set must be in the trace");
        assert!(set.t > 0.2, "Set fired at t={}", set.t);
        assert!(set.t < report.cycle_time_s);
        // The flush kept the move's log line ahead of the Set's.
        let i_move = report
            .log
            .iter()
            .position(|l| l.starts_with("MoveL"))
            .unwrap();
        let i_set = report
            .log
            .iter()
            .position(|l| l.starts_with("Set do_cut"))
            .unwrap();
        assert!(i_move < i_set);
    }

    #[test]
    fn zero_length_move_reorients_in_place() {
        let robot = irb4600_40_255();
        let q0 = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let p = DVec3::new(1500.0, 0.0, 1300.0);
        let q1 = q0 * glam::DQuat::from_rotation_z(0.8);
        let body = vec![
            motion(MotionKind::Joint, robtarget_expr(p, q0), "v1000", "fine"),
            motion(MotionKind::Linear, robtarget_expr(p, q1), "v1000", "fine"),
        ];
        let m = module(Vec::new(), vec![procedure("main", body)]);
        let report = run(&m);
        assert_clean(&report);
        let fin = fk::flange_pose(&robot, &report.final_joints);
        assert!((fin.translation - p).length() < 0.05);
        assert!(fin.rotation.angle_between(q1) < 1e-3);
    }

    #[test]
    fn out_of_reach_motion_names_the_target() {
        let mut far = var_num("Target_far", None);
        far.ty = TypeRef::Named("robtarget".to_owned());
        far.init = Some(robtarget_expr(
            DVec3::new(9000.0, 0.0, 1000.0),
            glam::DQuat::IDENTITY,
        ));
        let m = module(
            vec![far],
            vec![procedure(
                "main",
                vec![motion(MotionKind::Joint, load(data(0)), "v1000", "fine")],
            )],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("Target_far"), "{}", err.message);
        assert!(err.message.contains("out of reach"), "{}", err.message);
    }

    #[test]
    fn const_data_cannot_be_assigned() {
        let mut c = var_num("c", Some(5.0));
        c.storage = Storage::Constant;
        let m = module(
            vec![c],
            vec![procedure("main", vec![assign(place_of(data(0)), lit(6.0))])],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("CONST"), "{}", err.message);
    }

    #[test]
    fn runaway_loops_hit_the_instruction_budget() {
        let m = module(
            Vec::new(),
            vec![procedure("main", vec![instr(InstrKind::Jump { to: 0 })])],
        );
        let robot = irb4600_40_255();
        let opts = ExecOptions {
            max_instructions: 10_000,
            ..ExecOptions::default()
        };
        let report = execute(&m, &robot, &opts);
        let err = report.error.expect("must fail");
        assert!(
            err.message.contains("instruction budget"),
            "{}",
            err.message
        );
        assert_eq!(report.instructions, 10_001);
    }

    #[test]
    fn a_run_stops_when_asked() {
        // A loop that never ends on its own.
        let m = module(
            Vec::new(),
            vec![procedure("main", vec![instr(InstrKind::Jump { to: 0 })])],
        );
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicU64::new(u64::MAX));
        let opts = ExecOptions {
            stop: Some(Arc::clone(&stop)),
            progress_ms: Some(Arc::clone(&progress)),
            max_instructions: u64::MAX,
            ..ExecOptions::default()
        };
        let robot = irb4600_40_255();
        let report = std::thread::scope(|s| {
            let run = s.spawn(|| execute(&m, &robot, &opts));
            std::thread::sleep(std::time::Duration::from_millis(50));
            stop.store(true, Ordering::Relaxed);
            run.join().expect("the run returns")
        });
        let err = report.error.expect("stopped");
        assert_eq!(err.message, STOPPED);
        assert!(report.instructions > 1);
        // The clock was reported (no time passes in this loop).
        assert_eq!(progress.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn error_handlers_catch_raise_and_trynext_continues() {
        // RAISE 42 -> handler (filter 42) logs, TRYNEXT resumes after.
        let risky = RoutineIr {
            body: Body {
                instrs: vec![
                    instr(InstrKind::RaiseError {
                        code: Some(lit(42.0)),
                    }),
                    tpwrite(lit_str("after")),
                ],
            },
            error_handler: Some(ErrorHandlerIr {
                filter: vec![lit(42.0)],
                body: Body {
                    instrs: vec![
                        tpwrite(lit_str("caught")),
                        tpwrite(load(ext("ERRNO"))),
                        instr(InstrKind::SkipFailed),
                    ],
                },
                span: sp(),
            }),
            ..procedure("risky", Vec::new())
        };
        let main = procedure(
            "main",
            vec![
                instr(InstrKind::CallProcedure {
                    callee: Callee::Routine(1),
                    args: Vec::new(),
                }),
                tpwrite(lit_str("done")),
            ],
        );
        let m = module(Vec::new(), vec![main, risky]);
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec![
                "TPWrite: caught",
                "TPWrite: 42",
                "TPWrite: after",
                "TPWrite: done"
            ]
        );
    }

    #[test]
    fn handler_fall_through_reaches_the_system_error_handler() {
        // Kernel §7.1 p. 98: the end of an error handler reports the error
        // and stops execution — it does not return normally.
        let risky = RoutineIr {
            body: Body {
                instrs: vec![
                    instr(InstrKind::RaiseError {
                        code: Some(lit(9.0)),
                    }),
                    tpwrite(lit_str("never")),
                ],
            },
            error_handler: Some(ErrorHandlerIr {
                filter: Vec::new(),
                body: Body {
                    instrs: vec![tpwrite(lit_str("handling"))],
                },
                span: sp(),
            }),
            ..procedure("risky", Vec::new())
        };
        let main = procedure(
            "main",
            vec![instr(InstrKind::CallProcedure {
                callee: Callee::Routine(1),
                args: Vec::new(),
            })],
        );
        let m = module(Vec::new(), vec![main, risky]);
        let report = run(&m);
        let err = report.error.as_ref().expect("must fail");
        assert!(err.message.contains("not recovered"), "{}", err.message);
        assert!(err.message.contains('9'), "{}", err.message);
        assert_eq!(tp_lines(&report), vec!["TPWrite: handling"]);
    }

    #[test]
    fn unhandled_raise_ends_the_run() {
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![instr(InstrKind::RaiseError {
                    code: Some(lit(7.0)),
                })],
            )],
        );
        let report = run(&m);
        let err = report.error.expect("must fail");
        assert!(err.message.contains("unhandled error 7"), "{}", err.message);
    }

    #[test]
    fn optional_parameters_and_present() {
        // PROC greet(\num bonus): Present(bonus) decides the branch.
        let present = ExprIr::CallFunction {
            callee: Callee::External(nm("Present")),
            args: vec![ArgIr::Positional(load(SlotRef::Param(0)))],
            span: sp(),
        };
        let greet = RoutineIr {
            params: vec![ParamIr {
                name: nm("bonus"),
                ty: TypeRef::Num,
                mode: PassMode::ByValue,
                optionality: Optionality::Optional { group: 0 },
                dims: None,
                span: sp(),
            }],
            body: Body {
                instrs: vec![
                    instr(InstrKind::JumpIfNot {
                        cond: present,
                        to: 3,
                    }),
                    tpwrite(lit_str("with bonus")),
                    instr(InstrKind::Jump { to: 4 }),
                    tpwrite(lit_str("no bonus")),
                ],
            },
            ..procedure("greet", Vec::new())
        };
        let main = procedure(
            "main",
            vec![
                instr(InstrKind::CallProcedure {
                    callee: Callee::Routine(1),
                    args: vec![ArgIr::Named {
                        name: nm("bonus"),
                        value: Some(lit(1.0)),
                        span: sp(),
                    }],
                }),
                instr(InstrKind::CallProcedure {
                    callee: Callee::Routine(1),
                    args: Vec::new(),
                }),
            ],
        );
        let m = module(Vec::new(), vec![main, greet]);
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(
            tp_lines(&report),
            vec!["TPWrite: with bonus", "TPWrite: no bonus"]
        );
    }

    #[test]
    fn unknown_names_are_honest_errors() {
        // Unknown function.
        let call = ExprIr::CallFunction {
            callee: Callee::External(nm("CosineOf")),
            args: vec![ArgIr::Positional(lit(1.0))],
            span: sp(),
        };
        let report = run(&module(
            Vec::new(),
            vec![procedure("main", vec![tpwrite(call)])],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("cosineof"), "{}", err.message);
        assert!(err.message.contains("not available"), "{}", err.message);

        // Unknown procedure.
        let report = run(&module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![instr(InstrKind::CallProcedure {
                    callee: Callee::External(nm("MyRoutine")),
                    args: Vec::new(),
                })],
            )],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("myroutine"), "{}", err.message);

        // Unknown data (vmax is deliberately not predefined).
        let report = run(&module(
            Vec::new(),
            vec![procedure("main", vec![tpwrite(load(ext("vmax")))])],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("vmax"), "{}", err.message);
    }

    #[test]
    fn div_and_mod_guard_their_operands() {
        let report = run(&module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![tpwrite(bin(BinOpIr::IntDiv, lit(1.0), lit(0.0)))],
            )],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("division by zero"), "{}", err.message);

        let report = run(&module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![tpwrite(bin(BinOpIr::IntDiv, lit(2.5), lit(1.0)))],
            )],
        ));
        let err = report.error.expect("must fail");
        assert!(err.message.contains("integer operands"), "{}", err.message);
    }

    #[test]
    fn offs_displaces_a_robtarget() {
        // Offs([..], 1, 2, 3) moves trans; the rest stays (§2.75).
        let base = robtarget_expr(DVec3::new(100.0, 200.0, 300.0), glam::DQuat::IDENTITY);
        let offs = ExprIr::CallFunction {
            callee: Callee::External(nm("Offs")),
            args: vec![
                ArgIr::Positional(base),
                ArgIr::Positional(lit(1.0)),
                ArgIr::Positional(lit(2.0)),
                ArgIr::Positional(lit(3.0)),
            ],
            span: sp(),
        };
        let trans = ExprIr::Load {
            place: Place {
                base: data(0),
                projections: vec![Projection::Component(nm("trans"))],
                span: sp(),
            },
        };
        let mut rt = var_num("rt", None);
        rt.ty = TypeRef::Named("robtarget".to_owned());
        let m = module(
            vec![rt],
            vec![procedure(
                "main",
                vec![assign(place_of(data(0)), offs), tpwrite(trans)],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_logged(&report, "TPWrite: [101, 202, 303]");
    }

    #[test]
    fn exit_stops_the_program_cleanly() {
        let m = module(
            Vec::new(),
            vec![procedure(
                "main",
                vec![
                    tpwrite(lit_str("before")),
                    instr(InstrKind::ExitProgram),
                    tpwrite(lit_str("never")),
                ],
            )],
        );
        let report = run(&m);
        assert_clean(&report);
        assert_eq!(tp_lines(&report), vec!["TPWrite: before"]);
        assert_logged(&report, "EXIT");
    }
}
