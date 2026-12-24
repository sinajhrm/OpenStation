//! The resumable interpreter: routine activations on an explicit stack,
//! run one instruction at a time, and the observer's clock.
//!
//! [`exec`](crate::exec) knows what one instruction does. This module
//! knows what happens around it: entering and leaving routines, the error
//! handler rules, and how far a run may go for a given time.
//!
//! # Two clocks
//!
//! The interpreter's clock ([`Machine::clock_s`]) is the end of everything
//! planned so far: a move that is played advances it by the move's
//! duration at once. The observer's clock ([`Machine::now_us`], integer
//! microseconds) is the time a viewer has reached. An instruction runs
//! only when the interpreter's clock is not ahead of the observer's, so
//! logic waits until the robot has finished the moves planned before it,
//! and runs ahead of the robot only where moves wait in the look-ahead
//! queue. What a run does depends only on what was executed and planned,
//! never on how the observer's time was cut into steps: any sequence of
//! [`Machine::advance_to_us`] calls gives the report of
//! [`Machine::advance_to_end`].
//!
//! An instruction that plays the motion queue before it runs (a signal
//! after a chain of zoned moves) does so as a step of its own: the queue
//! is planned, the interpreter's clock moves to the end of the chain, and
//! the instruction itself runs when the observer gets there.
//!
//! # The stack
//!
//! A call into the module pushes an activation (one routine invocation:
//! its parameters, its own data and where it is in its body); a return
//! pops it and writes its by-reference parameters back. An error looks
//! for a handler activation by activation, the handler's filter evaluated
//! in that activation's frame. The rules are the kernel's (3HAC050946-001
//! rev L §7.1) as the module comment of `exec` states them.
//!
//! A function called inside an expression is the exception: it runs to
//! its return inside the instruction that holds the expression, on a
//! stack of its own, and nothing can look at the run in between. Each
//! such call nests the interpreter once more on the thread's own stack: a
//! function that calls itself down to the call depth limit of 128 needs
//! about 340 KiB of it in an optimized build and about 2.2 MiB in a debug
//! build (measured on Windows x86-64).
//!
//! # The end of a run
//!
//! A program ends when its entry routine returns, when it stops itself or
//! when it fails. The run is over ([`MachineState::Ended`]) when the
//! robot has also finished the moves that were planned before that: until
//! the observer's clock is there, the machine is still running.
//!
// ASSUMPTION: S10 (plan brief m4-services) - a function called inside an
// expression runs to completion on a stack of its own, without a point
// where the run can pause: motion inside it advances the interpreter's
// clock and is logged at its virtual time, but the instruction that holds
// the expression is one step. Pausing inside such a function would need
// the expression's partial evaluation as data.

use std::sync::Arc;

use kine::model::RobotModel;
use program_ir::ir::{
    ArgIr, Body, InstrKind, ModuleIr, Optionality, RoutineIr, RoutineKindIr, Span,
};

use crate::exec::{
    Engine, ExecMark, ExecOptions, Flow, Frame, IoEvent, RecordAt, RunError, RunReport, Step,
    TrajSample, WriteBack, fatal, flushes_first, is_compound_head, raise,
};
use crate::execlog::{ExecLog, LogKind};
use crate::faults::Fault;
use crate::rapid_sys;
use crate::value::Value;

/// How deep calls may nest before the run stops.
const MAX_CALL_DEPTH: usize = 128;

/// One routine invocation on a stack.
pub(crate) struct Activation {
    /// The routine and its storage: parameters and its own data.
    frame: Frame,
    /// Whether the routine's error handler runs (else its own body).
    in_handler: bool,
    /// The next instruction of that body.
    pc: usize,
    /// The instruction of the routine's own body that failed; valid while
    /// the handler runs.
    failed_pc: usize,
    /// The error the handler handles.
    errno: Option<f64>,
    /// The instruction a RETRY runs again: when it completes, the system
    /// retry counter resets.
    // ASSUMPTION: A-M4-U4 - the counter is one per run and resets when
    // execution moves past the failed instruction (it completes after a
    // RETRY, TRYNEXT, a RETURN from the handler) and at ResetRetryCount;
    // the manual's "reset before trying the next instruction" read that
    // way (docs/decisions.md).
    retried_pc: Option<usize>,
    /// An error the instruction at `pc` fails with without being executed
    /// (again): `ERR_EXCRTYMAX` after too many RETRYs, an error that came
    /// up from the routine this instruction called, or a by-reference
    /// parameter that could not be written back.
    carried: Option<Flow>,
    /// The instruction at `pc` has been counted and has played the motion
    /// queue; it runs at the next step.
    flushed: bool,
    /// Call depth: 0 for the program's entry routine.
    depth: usize,
    /// What its return completes.
    on_return: OnReturn,
}

/// What the return of an activation completes.
enum OnReturn {
    /// The first activation of its stack: the program's entry routine, or
    /// a function an expression called. Its value and final parameters go
    /// to whoever steps the stack.
    Entry,
    /// A procedure call instruction of the activation below: the
    /// by-reference parameters are written back into that activation's
    /// frame and the instruction (at `call_span`) is complete.
    Procedure {
        writebacks: Vec<WriteBack>,
        call_span: Span,
    },
}

/// What one step of a stack did.
pub(crate) enum Progress {
    /// An instruction ran, a routine was entered or left, or an error
    /// moved one activation up.
    Ran,
    /// The motion queue was played for the next instruction, which has
    /// not run yet.
    Flushed,
    /// The stack's first activation returned: its value and its final
    /// parameter values. The stack is empty.
    Finished {
        value: Option<Value>,
        params: Vec<Option<Value>>,
    },
}

/// The body an activation is in: the error handler's while it handles an
/// error, the routine's own otherwise.
fn body_of(routine: &RoutineIr, in_handler: bool) -> &Body {
    match (&routine.error_handler, in_handler) {
        (Some(handler), true) => &handler.body,
        _ => &routine.body,
    }
}

/// The top activation of `stack` ends with `flow`: it leaves the stack,
/// and the instruction that called it fails with `flow`. When it was the
/// stack's first activation, `flow` goes to whoever steps the stack.
fn pass_up(stack: &mut Vec<Activation>, flow: Flow) -> Result<Progress, Flow> {
    stack.pop();
    match stack.last_mut() {
        Some(caller) => {
            caller.carried = Some(flow);
            Ok(Progress::Ran)
        }
        None => Err(flow),
    }
}

impl Engine {
    /// Start the program: give the module's data its start values (a
    /// fresh load every run), find the entry routine and put its
    /// activation on `stack`. `module` is the engine's program.
    pub(crate) fn begin(
        &mut self,
        module: &ModuleIr,
        stack: &mut Vec<Activation>,
    ) -> Result<(), Flow> {
        // Initialize module data in declaration order.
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
        self.at = RecordAt {
            routine: u32::try_from(entry).ok(),
            span: routine.span,
            t: None,
        };
        self.record(
            LogKind::Start,
            format!("program started: {}", routine.name.display),
        );
        // The motion settings are at their defaults when "starting program
        // execution from the beginning" (3HAC050917-001 rev AC, AccSet
        // p. 28; the same list for SingArea, p. 734).
        self.settings.reset();
        let params = vec![None; routine.params.len()];
        let first = self.enter_routine(module, entry, params, 0, OnReturn::Entry)?;
        stack.push(first);
        Ok(())
    }

    /// A new activation of routine `idx` with its parameters bound. The
    /// routine's own data gets its values here, in declaration order.
    fn enter_routine(
        &mut self,
        module: &ModuleIr,
        idx: usize,
        params: Vec<Option<Value>>,
        depth: usize,
        on_return: OnReturn,
    ) -> Result<Activation, Flow> {
        let Some(routine) = module.routines.get(idx) else {
            return Err(fatal("call to a routine that does not exist", module.span));
        };
        if depth > MAX_CALL_DEPTH {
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
        Ok(Activation {
            frame,
            in_handler: false,
            pc: 0,
            failed_pc: 0,
            errno: None,
            retried_pc: None,
            carried: None,
            flushed: false,
            depth,
            on_return,
        })
    }

    /// Call routine `idx` from an expression: bind the arguments, run the
    /// routine to its return on a stack of its own (S10: nothing can pause
    /// in there), write the by-reference parameters back. Returns the
    /// function's value (`None` when it ended without one).
    pub(crate) fn call_function(
        &mut self,
        idx: usize,
        args: &[ArgIr],
        caller: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<Option<Value>, Flow> {
        // The routine's instructions are read while the engine runs them,
        // so the program is held on its own here.
        let module = Arc::clone(&self.module);
        let (params, writebacks) = self.bind_call(&module, idx, args, caller, depth, span)?;
        let first = self.enter_routine(&module, idx, params, depth + 1, OnReturn::Entry)?;
        // The stack comes from the engine's spares and goes back there,
        // so a function call does not allocate one each time.
        let mut stack = self.spare_stacks.pop().unwrap_or_default();
        stack.push(first);
        // The function's instructions name themselves in the log; what
        // the calling instruction writes after it returns is its own.
        let context = self.at;
        let ran = loop {
            match self.step_once(&module, &mut stack) {
                Ok(Progress::Finished { value, params }) => break Ok((value, params)),
                Ok(Progress::Ran | Progress::Flushed) => {}
                Err(flow) => break Err(flow),
            }
        };
        self.at = context;
        stack.clear();
        self.spare_stacks.push(stack);
        let (value, final_params) = ran?;
        self.write_back(&writebacks, &final_params, caller, span)?;
        Ok(value)
    }

    /// The top activation of `stack` returns `value`.
    fn return_from(
        &mut self,
        stack: &mut Vec<Activation>,
        value: Option<Value>,
    ) -> Result<Progress, Flow> {
        let Some(done) = stack.pop() else {
            return Ok(Progress::Finished {
                value,
                params: Vec::new(),
            });
        };
        match done.on_return {
            OnReturn::Entry => Ok(Progress::Finished {
                value,
                params: done.frame.params,
            }),
            OnReturn::Procedure {
                writebacks,
                call_span,
            } => {
                let Some(caller) = stack.last_mut() else {
                    return Err(fatal(
                        "internal: a procedure returned and no routine had called it",
                        call_span,
                    ));
                };
                match self.write_back(
                    &writebacks,
                    &done.frame.params,
                    &mut caller.frame,
                    call_span,
                ) {
                    Ok(()) => {
                        // The call instruction is complete. When it is the
                        // instruction a RETRY ran again, execution moves
                        // past it and the retry counter starts again
                        // (3HAC050917-001 rev AC p. 620: reset "before
                        // trying the next instruction").
                        if !caller.in_handler && caller.retried_pc == Some(caller.pc) {
                            self.retries = 0;
                            caller.retried_pc = None;
                        }
                        caller.pc += 1;
                    }
                    // The call fails in the caller, after the routine ran.
                    Err(flow) => caller.carried = Some(flow),
                }
                Ok(Progress::Ran)
            }
        }
    }

    /// Run at most one instruction of the top activation of `stack`.
    /// `module` is the engine's program (the caller holds it apart from
    /// the engine, so its instructions can be read while the engine
    /// changes).
    ///
    /// An error comes back as `Err` when no activation of this stack
    /// handles it: a failure that ends the run, a program stop, or an
    /// error that passed the stack's first activation.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn step_once(
        &mut self,
        module: &ModuleIr,
        stack: &mut Vec<Activation>,
    ) -> Result<Progress, Flow> {
        let Some(act) = stack.last_mut() else {
            return Ok(Progress::Finished {
                value: None,
                params: Vec::new(),
            });
        };
        let Some(routine) = module.routines.get(act.frame.routine) else {
            return Err(fatal("call to a routine that does not exist", module.span));
        };
        let body = body_of(routine, act.in_handler);
        // What this step writes into the log belongs to this instruction
        // (to the routine, past the end of its body).
        self.at = RecordAt {
            routine: u32::try_from(act.frame.routine).ok(),
            span: body.instrs.get(act.pc).map_or(routine.span, |i| i.span),
            t: None,
        };

        let result: Result<Step, Flow> = 'run: {
            if let Some(flow) = act.carried.take() {
                break 'run Err(flow);
            }
            let Some(instr) = body.instrs.get(act.pc) else {
                if act.in_handler {
                    // Kernel §7.1 (3HAC050946-001 rev L p. 98): reaching
                    // the end of an error handler calls the system error
                    // handler, which "just reports the error and stops
                    // the execution".
                    return Err(fatal(
                        rapid_sys::handler_reached_its_end(act.errno),
                        routine.span,
                    ));
                }
                // End of the routine's own body: a procedure returns.
                return self.return_from(stack, None);
            };
            if act.flushed {
                act.flushed = false;
            } else {
                self.budget(instr.span)?;
                // Flush before effect, as a step of its own: the queued
                // moves are planned and the clock moves to their end; the
                // instruction itself runs at the next step, which the
                // observer allows when the robot has arrived.
                if self.queued_moves() > 0 && flushes_first(&instr.kind) {
                    if let Err(flow) = self.flush_motion() {
                        break 'run Err(flow);
                    }
                    act.flushed = true;
                    return Ok(Progress::Flushed);
                }
            }
            // Every instruction that runs is a statement of the execution
            // log, at the clock it starts at, except the jumps the
            // compiler made of the control statements.
            if !matches!(instr.kind, InstrKind::Jump { .. }) {
                self.record_exec();
            }
            let result = self.exec_instr(module, instr, &mut act.frame, act.depth);
            // The retried instruction completed: execution moves past
            // it, and the counter starts again (3HAC050917-001 rev AC
            // p. 620: reset "before trying the next instruction"). A call
            // into the module completes when the routine returns
            // (`return_from`).
            if act.retried_pc == Some(act.pc)
                && !act.in_handler
                && matches!(&result, Ok(step) if !matches!(step, Step::Call { .. }))
            {
                self.retries = 0;
                act.retried_pc = None;
            }
            result
        };

        // The span of the instruction at `pc` of the body the activation
        // is in (the routine's, past the body's end).
        let span_at = |pc: usize| body.instrs.get(pc).map_or(routine.span, |i| i.span);
        match result {
            Ok(Step::Next) => {
                act.pc += 1;
                Ok(Progress::Ran)
            }
            Ok(Step::Jump(to)) => {
                act.pc = to;
                Ok(Progress::Ran)
            }
            Ok(Step::Call {
                routine: callee,
                params,
                writebacks,
            }) => {
                let on_return = OnReturn::Procedure {
                    writebacks,
                    call_span: span_at(act.pc),
                };
                match self.enter_routine(module, callee, params, act.depth + 1, on_return) {
                    Ok(entered) => stack.push(entered),
                    // The call fails before the routine ran (its own data
                    // could not be given its values, or the calls nest too
                    // deep).
                    Err(flow) => act.carried = Some(flow),
                }
                Ok(Progress::Ran)
            }
            Ok(Step::Return(value)) => {
                if act.in_handler {
                    // Leaving the handler for the caller: the caller's
                    // next instruction is tried, so the counter resets.
                    self.retries = 0;
                }
                self.return_from(stack, value)
            }
            Ok(Step::Retry) => {
                let here = span_at(act.pc);
                if !act.in_handler {
                    return Err(fatal(rapid_sys::RETRY_OUTSIDE_HANDLER, here));
                }
                // ASSUMPTION: A-M4-U16 - a RETRY after a RAISE in this
                // routine runs the RAISE again (the manual says only that
                // it "cannot" restart it), so it ends at the retry limit
                // (docs/decisions.md).
                let failed_span = routine
                    .body
                    .instrs
                    .get(act.failed_pc)
                    .map_or(here, |i| i.span);
                if self.retries >= self.opts.max_retries {
                    // RETRY p. 624: "If the maximum number of retries
                    // (4 retries) is exceeded then the program execution
                    // stops with an error message"; the errnum table
                    // (p. 1667): ERR_EXCRTYMAX "RAISE or TRYNEXT can be
                    // used to handle this error". The failed instruction
                    // raises ERR_EXCRTYMAX once; a RETRY while handling
                    // it stops the run (A-M4-U4).
                    if act.errno.is_some() && act.errno == rapid_sys::fault_errno(Fault::RetryLimit)
                    {
                        return Err(fatal(
                            rapid_sys::retry_limit_exceeded(self.opts.max_retries),
                            here,
                        ));
                    }
                    act.carried = Some(raise(Fault::RetryLimit, failed_span));
                } else {
                    self.retries += 1;
                    act.retried_pc = Some(act.failed_pc);
                }
                act.in_handler = false;
                act.pc = act.failed_pc;
                Ok(Progress::Ran)
            }
            Ok(Step::TryNext) => {
                let here = span_at(act.pc);
                if !act.in_handler {
                    return Err(fatal(rapid_sys::TRYNEXT_OUTSIDE_HANDLER, here));
                }
                // Lowering turns IF, ELSEIF, WHILE, FOR and TEST into a
                // conditional jump followed by the body (and FOR/TEST into
                // compiler slots set up first), so the instruction after a
                // failed condition is the first of a branch whose
                // condition was never true. Where a controller goes then
                // is not modelled: the run stops honestly instead of
                // taking that branch.
                if is_compound_head(&routine.body.instrs, act.failed_pc, &routine.slots) {
                    let failed_span = routine
                        .body
                        .instrs
                        .get(act.failed_pc)
                        .map_or(here, |i| i.span);
                    return Err(fatal(rapid_sys::TRYNEXT_IN_CONDITION, failed_span));
                }
                // "The internal system retry counter is reset before
                // trying the next instruction (even if this is done by
                // the system at TRYNEXT)" (p. 620).
                self.retries = 0;
                act.retried_pc = None;
                act.in_handler = false;
                act.pc = act.failed_pc + 1;
                Ok(Progress::Ran)
            }
            Err(Flow::Raised {
                errno: raised,
                span,
            }) => {
                if act.in_handler {
                    let Some(n) = raised else {
                        // A raise without a number passes the handled
                        // error on to the caller (kernel §7.1).
                        let handled = act.errno;
                        return pass_up(
                            stack,
                            Flow::Raised {
                                errno: handled,
                                span,
                            },
                        );
                    };
                    // Kernel p. 98: "It is not possible to recover from
                    // or respond to errors that occur within an error
                    // handler ... Such errors are always propagated to
                    // the system error handler." Kernel p. 74: "A raise
                    // statement including an error number must not
                    // appear in the error handler of a routine."
                    let coded_raise = matches!(
                        body.instrs.get(act.pc).map(|i| &i.kind),
                        Some(InstrKind::RaiseError { code: Some(_) })
                    );
                    let message = if coded_raise && self.raisable(n) {
                        rapid_sys::coded_raise_in_handler(n, &routine.name.display)
                    } else if coded_raise {
                        // The raise itself failed (its number is out of
                        // range, or computing it faulted): `n` is that
                        // error, not the number the program wrote.
                        rapid_sys::failed_coded_raise_in_handler(n, &routine.name.display)
                    } else {
                        format!(
                            "error {} inside the error handler of {} reached the system \
                             error handler (an error in an error handler cannot be \
                             recovered)",
                            rapid_sys::error_label_long(n),
                            routine.name.display
                        )
                    };
                    return Err(fatal(message, span));
                }
                let Some(handler) = &routine.error_handler else {
                    return pass_up(
                        stack,
                        Flow::Raised {
                            errno: raised,
                            span,
                        },
                    );
                };
                let mut matches = handler.filter.is_empty();
                for f in &handler.filter {
                    // An error in a filter expression leaves the routine
                    // like an error without a handler here does.
                    let fv = match self.eval(f, &mut act.frame, act.depth) {
                        Ok(v) => v.as_num().map_err(|e| fatal(e, f.span()))?,
                        Err(flow) => return pass_up(stack, flow),
                    };
                    if raised == Some(fv) {
                        matches = true;
                    }
                }
                if !matches {
                    return pass_up(
                        stack,
                        Flow::Raised {
                            errno: raised,
                            span,
                        },
                    );
                }
                act.errno = raised;
                // ERRNO holds the most recent error number (kernel §7.1).
                self.errno = raised;
                self.record(
                    LogKind::Error,
                    format!(
                        "error {} handled in {} (t={:.3} s)",
                        raised.map_or_else(|| "(no number)".to_owned(), rapid_sys::error_label),
                        routine.name.display,
                        self.clock
                    ),
                );
                act.failed_pc = act.pc;
                act.in_handler = true;
                act.pc = 0;
                Ok(Progress::Ran)
            }
            Err(other) => Err(other),
        }
    }
}

/// Where a [`Machine`] is in its run.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MachineState {
    /// Nothing has run yet. The first advance starts the program at its
    /// entry routine with freshly loaded module data.
    Ready,
    /// The program runs, or it has ended and the robot still finishes the
    /// moves planned for it.
    Running,
    /// The run is over and the robot stands still. `error` is the failure
    /// that ended it, `None` after a clean end.
    Ended {
        /// The failure that ended the run, if any.
        error: Option<RunError>,
    },
}

/// A program being run: the resumable form of [`exec::execute`].
///
/// The machine owns what it runs (it shares the program and the robot
/// model), so it is `Send + 'static` and can live on a thread of its own.
/// It never reads a wall clock: time passes only through
/// [`advance_to_us`](Self::advance_to_us), and the results do not depend
/// on how the time is cut into steps.
///
/// [`exec::execute`]: crate::exec::execute
pub struct Machine {
    /// The program, held apart from the engine's own handle so that its
    /// instructions can be read while the engine changes.
    module: Arc<ModuleIr>,
    core: Engine,
    /// The routine activations, the running one last.
    stack: Vec<Activation>,
    state: MachineState,
    /// How the program ended, while the robot still finishes the moves
    /// planned before the end: `Some(None)` after a clean end, the failure
    /// otherwise. `None` while the program runs.
    ending: Option<Option<RunError>>,
    /// The observer's time (µs).
    now_us: u64,
}

impl Machine {
    /// A machine for `module` on `robot`, ready to start at the entry
    /// routine `opts` names. Nothing runs before the first advance.
    #[must_use]
    pub fn new(module: Arc<ModuleIr>, robot: Arc<RobotModel>, opts: ExecOptions) -> Self {
        Self {
            core: Engine::shared(Arc::clone(&module), robot, opts),
            module,
            stack: Vec::new(),
            state: MachineState::Ready,
            ending: None,
            now_us: 0,
        }
    }

    /// Where the run is.
    #[must_use]
    pub fn state(&self) -> &MachineState {
        &self.state
    }

    /// The observer's time in microseconds: how far
    /// [`advance_to_us`](Self::advance_to_us) has brought the run. After
    /// the run has ended it stays at the end: the first whole microsecond
    /// at or after the run's last instant, so that everything the run did
    /// lies at or before it. A run that ends later than this clock can
    /// count (`u64::MAX` microseconds, about 584 000 years) ends at
    /// `u64::MAX`.
    #[must_use]
    pub fn now_us(&self) -> u64 {
        self.now_us
    }

    /// The interpreter's time in seconds: the end of everything planned
    /// so far. It is ahead of the observer's time while the robot is
    /// still on moves that are already planned.
    #[must_use]
    pub fn clock_s(&self) -> f64 {
        self.core.clock
    }

    /// How many routine activations are on the stack (the entry routine
    /// is the first). A function called inside an expression never shows
    /// here: it has returned before its instruction's step ends.
    #[must_use]
    pub fn call_depth(&self) -> usize {
        self.stack.len()
    }

    /// How many instructions have been executed so far
    /// ([`RunReport::instructions`]).
    #[must_use]
    pub fn instructions(&self) -> u64 {
        self.core.instructions
    }

    /// Let the run go on until the observer's time is `t_us` microseconds:
    /// every instruction runs whose turn comes at or before that time.
    /// Time never goes back: a `t_us` before [`now_us`](Self::now_us)
    /// counts as now.
    ///
    /// The interpreter stops ahead of an instruction that has to wait for
    /// the robot (the interpreter's clock is past `t_us`), and the run
    /// ends only when the robot has finished its last planned move.
    ///
    /// `u64::MAX` is no time to wait for: it stands for "to the end"
    /// ([`advance_to_end`](Self::advance_to_end)), also of a run whose
    /// virtual time is past what this clock can count.
    pub fn advance_to_us(&mut self, t_us: u64) {
        let t_us = t_us.max(self.now_us);
        let t = horizon_s(t_us);
        if matches!(self.state, MachineState::Ready) {
            self.state = MachineState::Running;
            if let Err(flow) = self.core.begin(&self.module, &mut self.stack) {
                self.end_with(flow);
            }
        }
        while matches!(self.state, MachineState::Running) && may_run(self.core.clock, t) {
            self.step();
        }
        self.now_us = match self.state {
            // The end of the run, as the first microsecond at which all of
            // it has happened: never past where the observer was sent, and
            // never before where it was.
            MachineState::Ended { .. } => {
                first_micro_at_or_after(self.core.clock).clamp(self.now_us, t_us)
            }
            _ => t_us,
        };
    }

    /// Run to the end, however long the program takes in virtual time:
    /// what a headless run does. The run is over afterwards
    /// ([`MachineState::Ended`]): the limits on instructions and on
    /// virtual time end a program that does not end itself.
    pub fn advance_to_end(&mut self) {
        self.advance_to_us(u64::MAX);
    }

    /// One step of the run. The caller has checked that the interpreter's
    /// clock is not ahead of the observer.
    fn step(&mut self) {
        if self.ending.is_none() {
            match self.core.step_once(&self.module, &mut self.stack) {
                Ok(Progress::Finished { .. }) => self.ending = Some(None),
                Ok(Progress::Ran | Progress::Flushed) => {}
                Err(flow) => self.end_with(flow),
            }
        } else if matches!(self.ending, Some(None)) && self.core.queued_moves() > 0 {
            // The program ended: the robot finishes any queued path.
            if let Err(flow) = self.core.flush_motion() {
                self.end_with(flow);
            }
        } else if let Some(error) = self.ending.take() {
            // The robot has finished: the run is over.
            self.finish(error);
        }
    }

    /// The program ends with `flow`. The run is over when the robot has
    /// finished what was planned (the next steps see to that).
    fn end_with(&mut self, flow: Flow) {
        self.ending = Some(match flow {
            Flow::Stop => {
                self.stack.clear();
                None
            }
            Flow::Fatal(e) => Some(e),
            Flow::Raised { errno, span } => Some(RunError {
                message: match errno {
                    Some(n) => format!("unhandled error {}", rapid_sys::error_label_long(n)),
                    None => "unhandled error".to_owned(),
                },
                span,
            }),
        });
    }

    /// The run is over: the last lines of the log.
    fn finish(&mut self, error: Option<RunError>) {
        // These records belong to the instruction that ran last (where the
        // program ended), the error's to where it points.
        let queued = self.core.queued_moves();
        if queued > 0 {
            self.core.record(
                LogKind::Note,
                format!(
                    "note: {queued} queued move(s) were not executed because the run ended first"
                ),
            );
        }
        if let Some(e) = &error {
            self.core
                .record_at_span(LogKind::Error, e.span, format!("error: {}", e.message));
        } else {
            let text = format!("program ended: cycle time {:.3} s", self.core.clock);
            self.core.record(LogKind::End, text);
        }
        self.state = MachineState::Ended { error };
    }

    /// What ran so far, as a report. Before the run has ended, the report
    /// holds everything planned up to now (its cycle time and final
    /// joints are those of the last planned move) and no error.
    #[must_use]
    pub fn report(&self) -> RunReport {
        RunReport {
            log: self.core.log.clone(),
            exec_log: self.core.exec_log.clone(),
            io_trace: self.core.io_trace.clone(),
            cycle_time_s: self.core.clock,
            final_joints: self.core.joints,
            trajectory: self.core.trajectory.clone(),
            tcp_trace: self.core.tcp_trace.clone(),
            instructions: self.core.instructions,
            marks: self.core.marks.clone(),
            closest: self.core.closest.clone(),
            error: self.error().cloned(),
        }
    }

    /// [`report`](Self::report) without copying, for a machine that is no
    /// longer needed.
    #[must_use]
    pub fn into_report(self) -> RunReport {
        let error = self.error().cloned();
        RunReport {
            log: self.core.log,
            exec_log: self.core.exec_log,
            io_trace: self.core.io_trace,
            cycle_time_s: self.core.clock,
            final_joints: self.core.joints,
            trajectory: self.core.trajectory,
            tcp_trace: self.core.tcp_trace,
            instructions: self.core.instructions,
            marks: self.core.marks,
            closest: self.core.closest,
            error,
        }
    }

    /// The failure that ended the run, once it has ended with one.
    fn error(&self) -> Option<&RunError> {
        match &self.state {
            MachineState::Ended { error } => error.as_ref(),
            _ => None,
        }
    }

    /// The log so far, one entry per line.
    #[must_use]
    pub fn log(&self) -> &[String] {
        &self.core.log
    }

    /// The execution log so far: every executed statement and every event
    /// with its virtual time ([`crate::execlog`]).
    #[must_use]
    pub fn exec_log(&self) -> &ExecLog {
        &self.core.exec_log
    }

    /// The I/O events so far, in order.
    #[must_use]
    pub fn io_trace(&self) -> &[IoEvent] {
        &self.core.io_trace
    }

    /// The joint trajectory planned so far (it reaches up to
    /// [`clock_s`](Self::clock_s)).
    #[must_use]
    pub fn trajectory(&self) -> &[TrajSample] {
        &self.core.trajectory
    }

    /// Start and end times of the motions, waits and signal changes so
    /// far, in order ([`RunReport::marks`]).
    #[must_use]
    pub fn marks(&self) -> &[ExecMark] {
        &self.core.marks
    }

    /// Start and end times of the motion instructions alone, in the order
    /// the moves start: the list a motion pointer reads. The instruction
    /// the robot is executing at a time `t` is the last one that started
    /// at or before `t`; the program's instruction pointer is usually
    /// ahead of it.
    #[must_use]
    pub fn motion_marks(&self) -> &[ExecMark] {
        &self.core.motion_marks
    }
}

/// The instant an observer time of `us` microseconds stands for, in
/// seconds. Every comparison between the two clocks goes through this
/// one product, so a given `us` always means the same instant.
fn seconds_at(us: u64) -> f64 {
    #[allow(
        clippy::cast_precision_loss,
        reason = "microsecond counts below 2^53 (285 years) are exact"
    )]
    let seconds = us as f64 * 1e-6;
    seconds
}

/// How far the interpreter's clock may be for an instruction to run when
/// the observer is sent to `us` microseconds, in seconds. The last time
/// the observer's clock has, `u64::MAX`, is "to the end": no clock is
/// ahead of it. (As an instant it would be about 1.8e13 s, and a wait
/// longer than that would hold a run that was sent to its end for good.)
fn horizon_s(us: u64) -> f64 {
    if us == u64::MAX {
        f64::INFINITY
    } else {
        seconds_at(us)
    }
}

/// Whether an instruction may run with the interpreter's clock at `clock`
/// and the observer sent as far as `horizon` (both in seconds): the clock
/// is not ahead. A clock that is not a number is ahead of nothing: it
/// cannot hold a run back, and the run goes on to its end as it did
/// before the interpreter waited for an observer.
fn may_run(clock: f64, horizon: f64) -> bool {
    clock <= horizon || clock.is_nan()
}

/// The first whole microsecond at or after `seconds`: the earliest
/// observer time at which everything up to `seconds` has happened. A time
/// past the last microsecond there is gives that last one, `u64::MAX`.
fn first_micro_at_or_after(seconds: f64) -> u64 {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the clock is finite and not negative; the cast saturates"
    )]
    let us = (seconds.max(0.0) * 1e6).ceil() as u64;
    // This product and the one of `seconds_at` round on their own, so
    // the result can be one microsecond off either way.
    if seconds_at(us) < seconds {
        us.saturating_add(1)
    } else if us > 0 && seconds_at(us - 1) >= seconds {
        us - 1
    } else {
        us
    }
}

#[cfg(test)]
mod tests {
    use super::{first_micro_at_or_after, horizon_s, may_run, seconds_at};

    #[test]
    fn no_clock_is_ahead_of_an_advance_to_the_end() {
        // An observer time is an instant; the last one there is stands
        // for "to the end".
        assert_eq!(horizon_s(0), 0.0);
        assert_eq!(horizon_s(1_500_000), 1.5);
        assert!(horizon_s(u64::MAX - 1).is_finite());
        assert_eq!(horizon_s(u64::MAX), f64::INFINITY);

        // The interpreter runs when its clock is not ahead.
        assert!(may_run(0.5, 0.5));
        assert!(may_run(0.25, 0.5));
        assert!(!may_run(0.75, 0.5));
        // A clock past the last instant the observer can count (a wait of
        // 1e14 s) waits for every such instant and runs to the end.
        let past_counting = 1e14;
        assert!(past_counting > seconds_at(u64::MAX));
        assert!(!may_run(past_counting, horizon_s(u64::MAX - 1)));
        assert!(may_run(past_counting, horizon_s(u64::MAX)));
        assert!(may_run(f64::INFINITY, horizon_s(u64::MAX)));
        assert!(!may_run(f64::INFINITY, horizon_s(u64::MAX - 1)));
        // A clock that is not a number holds nothing back.
        assert!(may_run(f64::NAN, 0.0));
        assert!(may_run(f64::NAN, horizon_s(u64::MAX)));

        // Where such runs end on the observer's clock.
        assert_eq!(first_micro_at_or_after(past_counting), u64::MAX);
        assert_eq!(first_micro_at_or_after(f64::INFINITY), u64::MAX);
        assert_eq!(first_micro_at_or_after(f64::NAN), 0);
    }

    #[test]
    fn the_end_of_a_run_is_the_first_microsecond_at_or_after_it() {
        let check = |seconds: f64| {
            let us = first_micro_at_or_after(seconds);
            assert!(seconds_at(us) >= seconds, "{us} µs is before {seconds:?} s");
            assert!(
                us == 0 || seconds_at(us - 1) < seconds,
                "{} µs is not before {seconds:?} s",
                us - 1
            );
        };
        // Whole microseconds, where the two products can disagree by a
        // last bit, and the numbers just below and above them.
        for us in (0..2_000_000_u64).step_by(7).chain([
            5_895_365,
            600_000_000,
            86_400_000_000,
            (1 << 53) - 1,
        ]) {
            let exact = seconds_at(us);
            check(exact);
            check(f64::from_bits(exact.to_bits() + 1));
            if exact > 0.0 {
                check(f64::from_bits(exact.to_bits() - 1));
            }
            #[allow(clippy::cast_precision_loss)]
            check(us as f64 / 1e6);
        }
        // Clocks as a run makes them: sums of durations.
        let mut clock = 0.0_f64;
        for k in 0..20_000 {
            clock += 0.001 + f64::from(k % 17) * 0.000_123_4;
            check(clock);
        }
        assert_eq!(first_micro_at_or_after(0.0), 0);
        assert_eq!(first_micro_at_or_after(0.5), 500_000);
        assert_eq!(first_micro_at_or_after(0.500_000_1), 500_001);
        assert_eq!(first_micro_at_or_after(5.895_365_375_403_06), 5_895_366);
        // A clock is never negative; one that were counts as zero.
        assert_eq!(first_micro_at_or_after(-1.0), 0);
    }
}
