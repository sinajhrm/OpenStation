//! Hand-built IR programs and golden-file support for this crate's
//! integration tests and its timing example.
//!
//! The engine takes IR only, so these programs are IR, not RAPID text: a
//! change in the frontend cannot move what they pin. Every instruction
//! gets a span of its own ([`module`]), so marks and errors point at the
//! instruction they belong to.

#![allow(dead_code, reason = "each test or example uses its own part")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod golden;

use glam::{DQuat, DVec3};
use kine::model::RobotModel;
use kine::{fk, ik};
use program_ir::ir::{
    ArgIr, BinOpIr, Body, Callee, DataIr, ErrorHandlerIr, ExprIr, Instr, InstrKind, LitIr,
    ModuleIr, MotionIr, MotionKind, Name, Optionality, ParamIr, PassMode, Place, RoutineIr,
    RoutineKindIr, SlotIr, SlotOrigin, SlotRef, Span, Storage, TypeRef,
};
use virtual_controller::exec::ExecOptions;
// `golden.rs` names the report type as `super::RunReport`.
pub(crate) use virtual_controller::exec::RunReport;

/// The robot every program here runs on.
pub fn robot() -> RobotModel {
    RobotModel::irb4600_40_255()
}

// ---- IR builders -----------------------------------------------------------

/// A name with its lower-case identity.
pub fn nm(s: &str) -> Name {
    Name::new(s.to_lowercase(), s)
}

/// A number literal.
pub fn num(v: f64) -> ExprIr {
    ExprIr::Lit {
        value: LitIr::Num(v),
        span: Span::default(),
    }
}

/// A string literal.
pub fn text(v: &str) -> ExprIr {
    ExprIr::Lit {
        value: LitIr::Str(v.to_owned()),
        span: Span::default(),
    }
}

/// An aggregate.
pub fn agg(items: Vec<ExprIr>) -> ExprIr {
    ExprIr::Aggregate {
        items,
        span: Span::default(),
    }
}

/// A whole data object as a place.
pub fn place(base: SlotRef) -> Place {
    Place {
        base,
        projections: Vec::new(),
        span: Span::default(),
    }
}

/// The value of a data object.
pub fn load(base: SlotRef) -> ExprIr {
    ExprIr::Load { place: place(base) }
}

/// Module data `i`.
pub fn data(i: usize) -> SlotRef {
    SlotRef::ModuleData(i)
}

/// Predefined or system data by name (`v500`, `fine`, `ERRNO`, a signal).
pub fn ext(name: &str) -> SlotRef {
    SlotRef::External(nm(name))
}

/// A binary operation.
pub fn bin(op: BinOpIr, l: ExprIr, r: ExprIr) -> ExprIr {
    ExprIr::Binary {
        op,
        lhs: Box::new(l),
        rhs: Box::new(r),
        span: Span::default(),
    }
}

/// An instruction; [`module`] gives it its span.
pub fn instr(kind: InstrKind) -> Instr {
    Instr {
        kind,
        span: Span::default(),
    }
}

/// `base := value`.
pub fn assign(base: SlotRef, value: ExprIr) -> Instr {
    instr(InstrKind::Assign {
        place: place(base),
        value,
    })
}

/// `base := base + amount`.
pub fn add_to(base: SlotRef, amount: f64) -> Instr {
    assign(base.clone(), bin(BinOpIr::Add, load(base), num(amount)))
}

/// A call of a system procedure by name.
pub fn sys_call(name: &str, args: Vec<ArgIr>) -> Instr {
    instr(InstrKind::CallProcedure {
        callee: Callee::External(nm(name)),
        args,
    })
}

/// `TPWrite value`.
pub fn tpwrite(value: ExprIr) -> Instr {
    sys_call("TPWrite", vec![ArgIr::Positional(value)])
}

/// `TPWrite "label" \Num := value`.
pub fn tpwrite_num(label: &str, value: ExprIr) -> Instr {
    sys_call(
        "TPWrite",
        vec![
            ArgIr::Positional(text(label)),
            ArgIr::Named {
                name: nm("Num"),
                value: Some(value),
                span: Span::default(),
            },
        ],
    )
}

/// A call of routine `routine` of the module with positional arguments.
pub fn call(routine: usize, args: Vec<ExprIr>) -> Instr {
    instr(InstrKind::CallProcedure {
        callee: Callee::Routine(routine),
        args: args.into_iter().map(ArgIr::Positional).collect(),
    })
}

/// A call of function `routine` of the module inside an expression.
pub fn call_fn(routine: usize, args: Vec<ExprIr>) -> ExprIr {
    ExprIr::CallFunction {
        callee: Callee::Routine(routine),
        args: args.into_iter().map(ArgIr::Positional).collect(),
        span: Span::default(),
    }
}

/// Drive the digital output `signal` to `value`.
pub fn set_do(signal: &str, value: f64) -> Instr {
    instr(InstrKind::SetSignal {
        signal: load(ext(signal)),
        value: num(value),
    })
}

/// Invert the digital output `signal`.
pub fn invert_do(signal: &str) -> Instr {
    instr(InstrKind::InvertSignal {
        signal: load(ext(signal)),
    })
}

/// Wait until `signal` is `value`.
pub fn wait_signal(signal: &str, value: f64) -> Instr {
    instr(InstrKind::WaitSignal {
        signal: load(ext(signal)),
        expected: num(value),
        extras: Vec::new(),
    })
}

/// Wait `seconds`.
pub fn wait_time(seconds: f64) -> Instr {
    instr(InstrKind::WaitTime {
        seconds: num(seconds),
        extras: Vec::new(),
    })
}

/// Jump to `to`.
pub fn jump(to: usize) -> Instr {
    instr(InstrKind::Jump { to })
}

/// Jump to `to` when `cond` is false.
pub fn jump_if_not(cond: ExprIr, to: usize) -> Instr {
    instr(InstrKind::JumpIfNot { cond, to })
}

/// Leave the routine, with a value from a function.
pub fn ret(value: Option<ExprIr>) -> Instr {
    instr(InstrKind::Return { value })
}

/// Raise an error; without a code, pass the handled error on.
pub fn raise(code: Option<ExprIr>) -> Instr {
    instr(InstrKind::RaiseError { code })
}

/// A robtarget literal at `p` with orientation `q` and the configuration
/// `[0, 0, 0, 0]`.
pub fn robtarget(p: DVec3, q: DQuat) -> ExprIr {
    robtarget_with(p, q, [0.0; 4])
}

fn robtarget_with(p: DVec3, q: DQuat, conf: [f64; 4]) -> ExprIr {
    agg(vec![
        agg(vec![num(p.x), num(p.y), num(p.z)]),
        agg(vec![num(q.w), num(q.x), num(q.y), num(q.z)]),
        agg(conf.iter().map(|c| num(*c)).collect()),
        agg(vec![num(9e9); 6]),
    ])
}

/// The robtarget of the flange pose of `joints` (rad) with their own
/// configuration: a joint move to it ends in exactly these joints.
pub fn posture_target(robot: &RobotModel, joints: &[f64; 6]) -> ExprIr {
    let pose = fk::flange_pose(robot, joints);
    let conf = ik::conf_data(robot, joints).expect("the posture has a configuration");
    robtarget_with(
        pose.translation,
        pose.rotation,
        [
            f64::from(conf.cf1),
            f64::from(conf.cf4),
            f64::from(conf.cf6),
            f64::from(conf.cfx),
        ],
    )
}

/// A jointtarget literal (degrees).
pub fn jointtarget(deg: [f64; 6]) -> ExprIr {
    agg(vec![
        agg(deg.iter().map(|d| num(*d)).collect()),
        agg(vec![num(9e9); 6]),
    ])
}

/// A motion instruction with the default tool and work object.
pub fn move_to(kind: MotionKind, target: ExprIr, speed: &str, zone: &str) -> Instr {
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

/// A circular move through `via` to `target`.
pub fn move_c(via: ExprIr, target: ExprIr, speed: &str, zone: &str) -> Instr {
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

/// Module data `VAR <ty> name := init`.
pub fn var(name: &str, ty: TypeRef, init: Option<ExprIr>) -> DataIr {
    DataIr {
        name: nm(name),
        local: false,
        task: false,
        storage: Storage::Variable,
        ty,
        dims: Vec::new(),
        init,
        span: Span::default(),
    }
}

/// `VAR num name := init`.
pub fn var_num(name: &str, init: f64) -> DataIr {
    var(name, TypeRef::Num, Some(num(init)))
}

/// A named type (`robtarget`, `errnum`).
pub fn named(ty: &str) -> TypeRef {
    TypeRef::Named(ty.to_owned())
}

/// A procedure without parameters.
pub fn procedure(name: &str, instrs: Vec<Instr>) -> RoutineIr {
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
        span: Span::default(),
    }
}

/// A required `num` parameter.
pub fn num_param(name: &str, mode: PassMode) -> ParamIr {
    ParamIr {
        name: nm(name),
        ty: TypeRef::Num,
        mode,
        optionality: Optionality::Required,
        dims: None,
        span: Span::default(),
    }
}

/// A routine's own `num` data (`VAR num name := init` or a compiler slot).
pub fn num_slot(name: &str, init: Option<ExprIr>, origin: SlotOrigin) -> SlotIr {
    SlotIr {
        name: nm(name),
        storage: Storage::Variable,
        ty: TypeRef::Num,
        dims: Vec::new(),
        init,
        origin,
        span: Span::default(),
    }
}

/// `routine` with an error handler; an empty `filter` catches every error.
pub fn with_handler(routine: RoutineIr, filter: Vec<ExprIr>, instrs: Vec<Instr>) -> RoutineIr {
    RoutineIr {
        error_handler: Some(ErrorHandlerIr {
            filter,
            body: Body { instrs },
            span: Span::default(),
        }),
        ..routine
    }
}

/// A module of `data` and `routines`. Every instruction gets a span of its
/// own, in program order (20 apart, 12 long), and every routine the span
/// from its first instruction to its last.
pub fn module(data: Vec<DataIr>, mut routines: Vec<RoutineIr>) -> ModuleIr {
    fn number(instrs: &mut [Instr], next: &mut usize) {
        for i in instrs {
            i.span = Span::new(*next, *next + 12);
            *next += 20;
        }
    }
    let mut next = 100;
    for routine in &mut routines {
        let start = next;
        number(&mut routine.body.instrs, &mut next);
        if let Some(handler) = &mut routine.error_handler {
            let handler_start = next;
            number(&mut handler.body.instrs, &mut next);
            handler.span = Span::new(handler_start, next);
        }
        routine.span = Span::new(start, next);
        next += 20;
    }
    ModuleIr {
        name: nm("GoldenModule"),
        attributes: Vec::new(),
        aliases: Vec::new(),
        records: Vec::new(),
        data,
        routines,
        span: Span::new(0, next),
    }
}

// ---- The golden programs ---------------------------------------------------

/// One program with the options it runs with.
pub struct Program {
    /// The name of its golden file (`tests/golden/programs/<name>.txt`).
    pub name: &'static str,
    /// The program.
    pub module: ModuleIr,
    /// How it runs.
    pub opts: ExecOptions,
}

/// The tool orientation of the cartesian programs: the flange's Z along
/// the base frame's +X.
pub fn tool_q() -> DQuat {
    DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2)
}

/// A point of the plane `x = 1500 mm` in front of the robot.
pub fn at(y: f64, z: f64) -> DVec3 {
    DVec3::new(1500.0, y, z)
}

/// `VAR robtarget name := <point with the tool orientation>`.
pub fn target_data(name: &str, p: DVec3) -> DataIr {
    var(name, named("robtarget"), Some(robtarget(p, tool_q())))
}

/// The name of the digital output [`zoned_chain`] sets when the robot has
/// arrived at the end of its chain.
pub const CHAIN_DONE: &str = "do_chain_done";

/// A `MoveJ` to the start, then twenty zoned moves (eighteen `MoveL`, two
/// `MoveC`) that stay in the look-ahead queue, a digital output set after
/// them, a `MoveL` back to the start and the output reset.
///
/// The path is a meander in the plane `x = 1500 mm`; no corner turns by
/// more than 90 degrees and the tool keeps its orientation, so the path
/// planner's handling of sharp reversals has no part in it.
pub fn zoned_chain() -> ModuleIr {
    /// One move of the chain: its target (y, z), the circle point of a
    /// `MoveC`, its speed data and its zone data.
    type Leg = ((f64, f64), Option<(f64, f64)>, &'static str, &'static str);
    let r = 100.0 * std::f64::consts::FRAC_1_SQRT_2;
    let legs: [Leg; 20] = [
        ((-250.0, 1400.0), None, "v500", "z20"),
        ((-150.0, 1400.0), None, "v500", "z20"),
        ((-150.0, 1300.0), None, "v500", "z50"),
        ((-50.0, 1300.0), None, "v500", "z20"),
        ((-50.0, 1400.0), None, "v500", "z10"),
        // A quarter circle about (50, 1400), tangent to the moves on
        // both sides.
        ((50.0, 1500.0), Some((50.0 - r, 1400.0 + r)), "v200", "z10"),
        ((150.0, 1500.0), None, "v500", "z20"),
        ((150.0, 1400.0), None, "v500", "z20"),
        ((250.0, 1400.0), None, "v1000", "z20"),
        ((250.0, 1300.0), None, "v1000", "z20"),
        ((150.0, 1300.0), None, "v500", "z10"),
        // A quarter circle about (150, 1200).
        ((50.0, 1200.0), Some((150.0 - r, 1200.0 + r)), "v200", "z10"),
        ((50.0, 1150.0), None, "v500", "z20"),
        ((-50.0, 1150.0), None, "v500", "z20"),
        ((-50.0, 1250.0), None, "v200", "z20"),
        ((-150.0, 1250.0), None, "v500", "z50"),
        ((-150.0, 1150.0), None, "v500", "z20"),
        ((-250.0, 1150.0), None, "v500", "z20"),
        ((-250.0, 1250.0), None, "v500", "z20"),
        ((-200.0, 1300.0), None, "v500", "z20"),
    ];
    let mut decls = vec![target_data("pStart", at(-250.0, 1300.0))];
    let mut body = vec![move_to(MotionKind::Joint, load(data(0)), "v1000", "fine")];
    for (i, ((y, z), via, speed, zone)) in legs.iter().enumerate() {
        decls.push(target_data(&format!("p{}", i + 1), at(*y, *z)));
        let target = load(data(i + 1));
        body.push(match via {
            Some((vy, vz)) => move_c(robtarget(at(*vy, *vz), tool_q()), target, speed, zone),
            None => move_to(MotionKind::Linear, target, speed, zone),
        });
    }
    body.push(set_do(CHAIN_DONE, 1.0));
    body.push(move_to(MotionKind::Linear, load(data(0)), "v500", "fine"));
    body.push(set_do(CHAIN_DONE, 0.0));
    module(decls, vec![procedure("main", body)])
}

/// Nested calls with error handlers: an error passed up and retried in
/// the caller, the retry limit, a booked error number, a `RAISE` without
/// a number, a filter, by-reference parameters, functions in expressions
/// and `Stop` two calls deep. No motion: the clock stays at 0.
pub fn calls_and_handlers() -> ModuleIr {
    let divisor = || data(0);
    let result = || data(1);
    let attempts = || data(2);
    let err_mine = || data(3);
    let count = || data(4);
    let data_decls = vec![
        var_num("divisor", 0.0),
        var_num("result", 0.0),
        var_num("attempts", 0.0),
        var("ERR_MINE", named("errnum"), Some(num(-1.0))),
        var_num("count", 0.0),
    ];
    const OUTER: usize = 1;
    const INNER: usize = 2;
    const ALWAYS: usize = 3;
    const PASS_UP: usize = 4;
    const THROWER: usize = 5;
    const TWICE: usize = 6;
    const STOP_DEEP: usize = 7;
    const STOP_NOW: usize = 8;

    let main = procedure(
        "main",
        vec![
            sys_call("BookErrNo", vec![ArgIr::Positional(load(err_mine()))]),
            call(OUTER, vec![load(result())]),
            tpwrite_num("result=", load(result())),
            tpwrite_num("attempts=", load(attempts())),
            call(ALWAYS, Vec::new()),
            tpwrite_num("count=", load(count())),
            call(PASS_UP, Vec::new()),
            assign(
                result(),
                bin(
                    BinOpIr::Add,
                    call_fn(TWICE, vec![load(result())]),
                    call_fn(TWICE, vec![num(1.0)]),
                ),
            ),
            tpwrite_num("final=", load(result())),
            sys_call("ResetRetryCount", Vec::new()),
            call(STOP_DEEP, Vec::new()),
            tpwrite(text("not reached: the program stopped")),
        ],
    );
    // PROC Outer(VAR num x): Inner x. Its handler mends the divisor and
    // retries the call.
    let outer = with_handler(
        RoutineIr {
            params: vec![num_param("x", PassMode::ByRef)],
            ..procedure("Outer", vec![call(INNER, vec![load(SlotRef::Param(0))])])
        },
        Vec::new(),
        vec![
            assign(divisor(), num(4.0)),
            add_to(attempts(), 1.0),
            instr(InstrKind::RetryFailed),
        ],
    );
    // PROC Inner(VAR num y): y := 100 / divisor. No handler of its own.
    let inner = RoutineIr {
        params: vec![num_param("y", PassMode::ByRef)],
        ..procedure(
            "Inner",
            vec![assign(
                SlotRef::Param(0),
                bin(BinOpIr::Div, num(100.0), load(divisor())),
            )],
        )
    };
    // PROC Always: raises the booked error; its handler retries until the
    // retry limit raises ERR_EXCRTYMAX, then goes on after the RAISE.
    let always = with_handler(
        procedure(
            "Always",
            vec![
                add_to(count(), 1.0),
                raise(Some(load(err_mine()))),
                tpwrite(text("after the raise")),
            ],
        ),
        Vec::new(),
        vec![
            jump_if_not(
                bin(BinOpIr::Eq, load(ext("ERRNO")), load(ext("ERR_EXCRTYMAX"))),
                2,
            ),
            instr(InstrKind::SkipFailed),
            instr(InstrKind::RetryFailed),
        ],
    );
    // PROC PassUp: Thrower raises 7 and passes it on from its handler;
    // the handler here is for 7 only.
    let pass_up = with_handler(
        procedure(
            "PassUp",
            vec![call(THROWER, Vec::new()), tpwrite(text("PassUp goes on"))],
        ),
        vec![num(7.0)],
        vec![
            tpwrite_num("PassUp caught ", load(ext("ERRNO"))),
            instr(InstrKind::SkipFailed),
        ],
    );
    let thrower = with_handler(
        procedure("Thrower", vec![raise(Some(num(7.0)))]),
        Vec::new(),
        vec![tpwrite(text("Thrower passes it on")), raise(None)],
    );
    // FUNC num Twice(num k): VAR num doubled := k * 2; RETURN doubled.
    let twice = RoutineIr {
        kind: RoutineKindIr::Function(TypeRef::Num),
        params: vec![num_param("k", PassMode::ByValue)],
        slots: vec![num_slot(
            "doubled",
            Some(bin(BinOpIr::Mul, load(SlotRef::Param(0)), num(2.0))),
            SlotOrigin::Declared,
        )],
        ..procedure("Twice", vec![ret(Some(load(SlotRef::Slot(0))))])
    };
    let stop_deep = procedure(
        "StopDeep",
        vec![
            call(STOP_NOW, Vec::new()),
            tpwrite(text("not reached: StopNow stopped the program")),
        ],
    );
    let stop_now = procedure("StopNow", vec![sys_call("Stop", Vec::new())]);
    module(
        data_decls,
        vec![
            main, outer, inner, always, pass_up, thrower, twice, stop_deep, stop_now,
        ],
    )
}

/// The name of the digital output [`function_with_motion`] sets after the
/// assignment whose expression moves the robot.
pub const SWEPT: &str = "do_swept";

/// A function that moves the robot, called inside expressions: twice in
/// one assignment and once in a condition.
///
/// The function runs the robot round a square (every corner turns by 90
/// degrees) and returns with its last two moves still in the look-ahead
/// queue; the next call's moves join them.
pub fn function_with_motion() -> ModuleIr {
    const SWEEP: usize = 1;
    let n = || data(6);
    let data_decls = vec![
        target_data("pA", at(-200.0, 1300.0)),
        target_data("pB", at(0.0, 1300.0)),
        target_data("pC", at(0.0, 1450.0)),
        target_data("pD", at(150.0, 1450.0)),
        target_data("pE", at(150.0, 1300.0)),
        target_data("pEnd", at(250.0, 1300.0)),
        var_num("n", 0.0),
    ];
    let main = procedure(
        "main",
        vec![
            move_to(MotionKind::Joint, load(data(0)), "v1000", "fine"),
            // n := Sweep(1) + Sweep(10);
            assign(
                n(),
                bin(
                    BinOpIr::Add,
                    call_fn(SWEEP, vec![num(1.0)]),
                    call_fn(SWEEP, vec![num(10.0)]),
                ),
            ),
            set_do(SWEPT, 1.0),
            // IF Sweep(n) > 5 THEN TPWrite ...; ENDIF
            jump_if_not(
                bin(BinOpIr::Gt, call_fn(SWEEP, vec![load(n())]), num(5.0)),
                5,
            ),
            tpwrite_num("n=", load(n())),
            move_to(MotionKind::Linear, load(data(5)), "v200", "fine"),
        ],
    );
    // FUNC num Sweep(num k): MoveL pB, v500, z20; MoveL pC, v500, fine;
    // MoveL pD, v500, z20; MoveL pE, v500, z20; RETURN k + 1.
    let sweep = RoutineIr {
        kind: RoutineKindIr::Function(TypeRef::Num),
        params: vec![num_param("k", PassMode::ByValue)],
        ..procedure(
            "Sweep",
            vec![
                move_to(MotionKind::Linear, load(data(1)), "v500", "z20"),
                move_to(MotionKind::Linear, load(data(2)), "v500", "fine"),
                move_to(MotionKind::Linear, load(data(3)), "v500", "z20"),
                move_to(MotionKind::Linear, load(data(4)), "v500", "z20"),
                ret(Some(bin(BinOpIr::Add, load(SlotRef::Param(0)), num(1.0)))),
            ],
        )
    };
    module(data_decls, vec![main, sweep])
}

/// Waits, a counted loop, signals and joint moves: `MoveAbsJ`, a `FOR`
/// loop with `WaitTime` and an inverted output, a chain of zoned joint
/// moves, `AccSet`, a zone between a joint move and a linear move, a wait
/// on an input the simulated cell answers, and `EXIT` in a called routine.
///
/// Run it with the automatic answer on
/// ([`virtual_controller::io::IoSetup::auto_answer_s`]).
pub fn waits_loop_and_joints() -> ModuleIr {
    const FINISH: usize = 1;
    let robot = robot();
    let p1 = [0.0, 0.3, -0.2, 0.0, 0.5, 0.0];
    let p2 = [0.3, 0.3, -0.2, 1.4, -0.6, -1.2];
    let p3 = [0.3, 0.6, -0.5, -0.2, 0.7, 0.9];
    // 80 mm above the flange pose of `p1`, same orientation and
    // configuration: a short linear move from it.
    let above_p1 = {
        let pose = fk::flange_pose(&robot, &p1);
        let conf = ik::conf_data(&robot, &p1).expect("the posture has a configuration");
        robtarget_with(
            pose.translation + DVec3::new(0.0, 0.0, 80.0),
            pose.rotation,
            [
                f64::from(conf.cf1),
                f64::from(conf.cf4),
                f64::from(conf.cf6),
                f64::from(conf.cfx),
            ],
        )
    };
    let total = || data(5);
    let data_decls = vec![
        var(
            "jHome",
            named("jointtarget"),
            Some(jointtarget([10.0, 15.0, -20.0, 0.0, 30.0, 0.0])),
        ),
        var("p1", named("robtarget"), Some(posture_target(&robot, &p1))),
        var("p2", named("robtarget"), Some(posture_target(&robot, &p2))),
        var("p3", named("robtarget"), Some(posture_target(&robot, &p3))),
        var("pAbove", named("robtarget"), Some(above_p1)),
        var_num("total", 0.0),
    ];
    let i = || SlotRef::Slot(0);
    let main = RoutineIr {
        slots: vec![num_slot("i", None, SlotOrigin::LoopCounter)],
        ..procedure(
            "main",
            vec![
                move_to(MotionKind::JointAbsolute, load(data(0)), "v1000", "fine"),
                // FOR i FROM 1 TO 3 DO total := total + i; WaitTime 0.25;
                // InvertDO do_blink; ENDFOR
                assign(i(), num(1.0)),
                jump_if_not(bin(BinOpIr::Le, load(i()), num(3.0)), 8),
                assign(total(), bin(BinOpIr::Add, load(total()), load(i()))),
                wait_time(0.25),
                invert_do("do_blink"),
                add_to(i(), 1.0),
                jump(2),
                tpwrite_num("total=", load(total())),
                // A chain of zoned joint moves, flown.
                move_to(MotionKind::Joint, load(data(1)), "v1000", "z50"),
                move_to(MotionKind::Joint, load(data(2)), "v1000", "z50"),
                move_to(MotionKind::Joint, load(data(3)), "v500", "fine"),
                sys_call(
                    "AccSet",
                    vec![ArgIr::Positional(num(50.0)), ArgIr::Positional(num(100.0))],
                ),
                // A zone between a joint move and a linear move: a stop
                // point, with a note.
                move_to(MotionKind::Joint, load(data(1)), "v1000", "z20"),
                move_to(MotionKind::Linear, load(data(4)), "v200", "fine"),
                wait_signal("di_part_ready", 1.0),
                set_do("do_clamp", 1.0),
                wait_time(0.5),
                call(FINISH, Vec::new()),
                tpwrite(text("not reached: Finish left the program")),
            ],
        )
    };
    let finish = procedure(
        "Finish",
        vec![
            set_do("do_clamp", 0.0),
            instr(InstrKind::ExitProgram),
            tpwrite(text("not reached: EXIT ended the program")),
        ],
    );
    module(data_decls, vec![main, finish])
}

/// A run that fails with moves still queued: two zoned moves wait in the
/// look-ahead queue when a division by zero, which nothing handles, ends
/// the program.
pub fn error_with_queued_moves() -> ModuleIr {
    let data_decls = vec![
        target_data("pA", at(-200.0, 1300.0)),
        target_data("pB", at(0.0, 1300.0)),
        target_data("pC", at(0.0, 1450.0)),
        var_num("zero", 0.0),
        var_num("x", 0.0),
    ];
    let main = procedure(
        "main",
        vec![
            move_to(MotionKind::Joint, load(data(0)), "v1000", "fine"),
            set_do("do_started", 1.0),
            move_to(MotionKind::Linear, load(data(1)), "v500", "z20"),
            move_to(MotionKind::Linear, load(data(2)), "v500", "z20"),
            assign(data(4), bin(BinOpIr::Div, num(1.0), load(data(3)))),
            tpwrite(text("not reached: the division failed")),
        ],
    );
    module(data_decls, vec![main])
}

/// A loop of `passes` passes without motion: assignments, a comparison, a
/// procedure call with a by-reference parameter and a function call in an
/// expression per pass. Eight instructions a pass.
pub fn logic_loop(passes: f64) -> ModuleIr {
    const BUMP: usize = 1;
    const HALF: usize = 2;
    let i = || data(0);
    let sum = || data(1);
    let acc = || data(2);
    let data_decls = vec![var_num("i", 0.0), var_num("sum", 0.0), var_num("acc", 1.0)];
    let main = procedure(
        "main",
        vec![
            // WHILE i < passes DO
            jump_if_not(bin(BinOpIr::Lt, load(i()), num(passes)), 6),
            add_to(i(), 1.0),
            call(BUMP, vec![load(sum())]),
            assign(
                acc(),
                bin(BinOpIr::Add, call_fn(HALF, vec![load(acc())]), num(1.0)),
            ),
            assign(sum(), bin(BinOpIr::Add, load(sum()), load(acc()))),
            jump(0),
            tpwrite_num("sum=", load(sum())),
        ],
    );
    // PROC Bump(VAR num x): x := x + 2.
    let bump = RoutineIr {
        params: vec![num_param("x", PassMode::ByRef)],
        ..procedure("Bump", vec![add_to(SlotRef::Param(0), 2.0)])
    };
    // FUNC num Half(num k): RETURN k / 2.
    let half = RoutineIr {
        kind: RoutineKindIr::Function(TypeRef::Num),
        params: vec![num_param("k", PassMode::ByValue)],
        ..procedure(
            "Half",
            vec![ret(Some(bin(
                BinOpIr::Div,
                load(SlotRef::Param(0)),
                num(2.0),
            )))],
        )
    };
    module(data_decls, vec![main, bump, half])
}

/// A function of `num` parameters `params` with the instructions `instrs`.
fn function(name: &str, params: &[&str], instrs: Vec<Instr>) -> RoutineIr {
    RoutineIr {
        kind: RoutineKindIr::Function(TypeRef::Num),
        params: params
            .iter()
            .map(|p| num_param(p, PassMode::ByValue))
            .collect(),
        ..procedure(name, instrs)
    }
}

/// `ERRNO`.
fn errno() -> ExprIr {
    load(ext("ERRNO"))
}

/// Errors around calls that a handler recovers from, nine cases one after
/// the other, and calls that nest:
///
/// 1. the called procedure's own data cannot be given its value: the call
///    fails in the caller, whose handler mends the cause and retries;
/// 2. the same for a function called in an expression;
/// 3. an error handler's filter expression fails: that error leaves the
///    routine in place of the one being filtered;
/// 4. a function raises in an expression and the caller skips the
///    assignment;
/// 5. an assignment is retried until the function in it succeeds;
/// 6. a handler calls a procedure and returns;
/// 7. a by-reference parameter passed on by reference;
/// 8. a procedure that calls itself twenty deep;
/// 9. a function that calls itself in its own return expression.
pub fn calls_that_fail() -> ModuleIr {
    let zero1 = || data(0);
    let zero2 = || data(1);
    let zero3 = || data(2);
    let hits = || data(3);
    let x = || data(4);
    let tries = || data(5);
    let acc = || data(6);
    let data_decls = vec![
        var_num("zero1", 0.0),
        var_num("zero2", 0.0),
        var_num("zero3", 0.0),
        var_num("hits", 0.0),
        var_num("x", 0.0),
        var_num("tries", 0.0),
        var_num("acc", 0.0),
    ];
    const NEEDS_DIVISOR: usize = 2;
    const SLOT_FN: usize = 4;
    const FILTERED: usize = 6;
    const THROWER: usize = 8;
    const FLAKY: usize = 10;
    const RAISES_THEN_CALLS: usize = 12;
    const HELPER: usize = 13;
    const ADD_TWICE: usize = 15;
    const ADD_ONE: usize = 16;
    const REC: usize = 18;
    const FACT: usize = 20;
    let p0 = || SlotRef::Param(0);
    let p1 = || SlotRef::Param(1);
    let retry = || instr(InstrKind::RetryFailed);
    let trynext = || instr(InstrKind::SkipFailed);

    let main = procedure(
        "main",
        [1, 3, 5, 7, 9, 11, 14, 17, 19]
            .into_iter()
            .map(|case| call(case, Vec::new()))
            .chain([tpwrite(text("done"))])
            .collect(),
    );
    // 1: NeedsDivisor has `VAR num q := 10 / zero1`.
    let case1 = with_handler(
        procedure(
            "Case1",
            vec![
                call(NEEDS_DIVISOR, Vec::new()),
                tpwrite_num("case1 hits=", load(hits())),
            ],
        ),
        Vec::new(),
        vec![
            assign(zero1(), num(5.0)),
            tpwrite(text("case1 retries the call")),
            retry(),
        ],
    );
    let needs_divisor = RoutineIr {
        slots: vec![num_slot(
            "q",
            Some(bin(BinOpIr::Div, num(10.0), load(zero1()))),
            SlotOrigin::Declared,
        )],
        ..procedure(
            "NeedsDivisor",
            vec![assign(
                hits(),
                bin(BinOpIr::Add, load(hits()), load(SlotRef::Slot(0))),
            )],
        )
    };
    // 2: SlotFn has `VAR num r := k / zero2`.
    let case2 = with_handler(
        procedure(
            "Case2",
            vec![
                assign(
                    x(),
                    bin(BinOpIr::Add, call_fn(SLOT_FN, vec![num(3.0)]), num(1.0)),
                ),
                tpwrite_num("case2 x=", load(x())),
            ],
        ),
        Vec::new(),
        vec![
            assign(zero2(), num(1.0)),
            tpwrite(text("case2 retries the assignment")),
            retry(),
        ],
    );
    let slot_fn = RoutineIr {
        slots: vec![num_slot(
            "r",
            Some(bin(BinOpIr::Div, load(p0()), load(zero2()))),
            SlotOrigin::Declared,
        )],
        ..function("SlotFn", &["k"], vec![ret(Some(load(SlotRef::Slot(0))))])
    };
    // 3: the filter of Filtered's handler is `1 / zero3`.
    let case3 = with_handler(
        procedure(
            "Case3",
            vec![call(FILTERED, Vec::new()), tpwrite(text("case3 goes on"))],
        ),
        Vec::new(),
        vec![tpwrite_num("case3 caught ", errno()), trynext()],
    );
    let filtered = with_handler(
        procedure("Filtered", vec![raise(Some(num(7.0)))]),
        vec![bin(BinOpIr::Div, num(1.0), load(zero3()))],
        vec![tpwrite(text("not reached: the filter failed"))],
    );
    // 4: Thrower raises 8.
    let case4 = with_handler(
        procedure(
            "Case4",
            vec![
                assign(x(), call_fn(THROWER, Vec::new())),
                tpwrite_num("case4 x=", load(x())),
            ],
        ),
        Vec::new(),
        vec![
            tpwrite_num("case4 caught ", errno()),
            assign(x(), num(-1.0)),
            trynext(),
        ],
    );
    let thrower = function(
        "Thrower",
        &[],
        vec![raise(Some(num(8.0))), ret(Some(num(0.0)))],
    );
    // 5: Flaky raises 9 until its third call.
    let case5 = with_handler(
        procedure(
            "Case5",
            vec![
                assign(tries(), num(0.0)),
                assign(x(), call_fn(FLAKY, Vec::new())),
                tpwrite_num("case5 x=", load(x())),
            ],
        ),
        Vec::new(),
        vec![retry()],
    );
    let flaky = function(
        "Flaky",
        &[],
        vec![
            add_to(tries(), 1.0),
            jump_if_not(bin(BinOpIr::Lt, load(tries()), num(3.0)), 3),
            raise(Some(num(9.0))),
            ret(Some(load(tries()))),
        ],
    );
    // 6: the handler of RaisesThenCalls calls Helper and returns.
    let case6 = procedure(
        "Case6",
        vec![
            call(RAISES_THEN_CALLS, Vec::new()),
            tpwrite(text("case6 done")),
        ],
    );
    let raises_then_calls = with_handler(
        procedure(
            "RaisesThenCalls",
            vec![
                raise(Some(num(10.0))),
                tpwrite(text("not reached: the handler returned")),
            ],
        ),
        Vec::new(),
        vec![call(HELPER, Vec::new()), ret(None)],
    );
    let helper = procedure("Helper", vec![tpwrite(text("helper ran inside a handler"))]);
    // 7: AddTwice(VAR num a) passes `a` on to AddOne(VAR num b), twice.
    let case7 = procedure(
        "Case7",
        vec![
            assign(x(), num(40.0)),
            call(ADD_TWICE, vec![load(x())]),
            tpwrite_num("case7 x=", load(x())),
        ],
    );
    let add_twice = RoutineIr {
        params: vec![num_param("a", PassMode::ByRef)],
        ..procedure(
            "AddTwice",
            vec![
                call(ADD_ONE, vec![load(p0())]),
                call(ADD_ONE, vec![load(p0())]),
            ],
        )
    };
    let add_one = RoutineIr {
        params: vec![num_param("b", PassMode::ByRef)],
        ..procedure("AddOne", vec![add_to(p0(), 1.0)])
    };
    // 8: Rec(num n, VAR num total): IF n > 0 THEN total := total + n;
    // Rec n - 1, total; ENDIF
    let case8 = procedure(
        "Case8",
        vec![
            assign(acc(), num(0.0)),
            call(REC, vec![num(20.0), load(acc())]),
            tpwrite_num("case8 acc=", load(acc())),
        ],
    );
    let rec = RoutineIr {
        params: vec![
            num_param("n", PassMode::ByValue),
            num_param("total", PassMode::ByRef),
        ],
        ..procedure(
            "Rec",
            vec![
                jump_if_not(bin(BinOpIr::Gt, load(p0()), num(0.0)), 3),
                assign(p1(), bin(BinOpIr::Add, load(p1()), load(p0()))),
                call(
                    REC,
                    vec![bin(BinOpIr::Sub, load(p0()), num(1.0)), load(p1())],
                ),
            ],
        )
    };
    // 9: FUNC num Fact(num n): IF n <= 1 RETURN 1; RETURN n * Fact(n - 1).
    let case9 = procedure(
        "Case9",
        vec![
            assign(x(), call_fn(FACT, vec![num(10.0)])),
            tpwrite_num("case9 x=", load(x())),
        ],
    );
    let fact = function(
        "Fact",
        &["n"],
        vec![
            jump_if_not(bin(BinOpIr::Le, load(p0()), num(1.0)), 2),
            ret(Some(num(1.0))),
            ret(Some(bin(
                BinOpIr::Mul,
                load(p0()),
                call_fn(FACT, vec![bin(BinOpIr::Sub, load(p0()), num(1.0))]),
            ))),
        ],
    );
    module(
        data_decls,
        vec![
            main,
            case1,
            needs_divisor,
            case2,
            slot_fn,
            case3,
            filtered,
            case4,
            thrower,
            case5,
            flaky,
            case6,
            raises_then_calls,
            helper,
            case7,
            add_twice,
            add_one,
            case8,
            rec,
            case9,
            fact,
        ],
    )
}

/// `Stop` inside a function that an expression calls, with a zoned move
/// still in the look-ahead queue: the function's `TPWrite` plays the move
/// first, and the program ends cleanly inside the expression.
pub fn stop_inside_a_function() -> ModuleIr {
    const STOP_HERE: usize = 1;
    let data_decls = vec![
        target_data("pA", at(-200.0, 1300.0)),
        target_data("pB", at(0.0, 1300.0)),
        var_num("x", 0.0),
    ];
    let main = procedure(
        "main",
        vec![
            move_to(MotionKind::Joint, load(data(0)), "v1000", "fine"),
            move_to(MotionKind::Linear, load(data(1)), "v500", "z20"),
            assign(
                data(2),
                bin(BinOpIr::Add, call_fn(STOP_HERE, Vec::new()), num(1.0)),
            ),
            tpwrite(text("not reached: the function stopped the program")),
        ],
    );
    let stop_here = function(
        "StopHere",
        &[],
        vec![
            tpwrite(text("stopping inside a function")),
            sys_call("Stop", Vec::new()),
            ret(Some(num(1.0))),
        ],
    );
    module(data_decls, vec![main, stop_here])
}

/// A handler that calls a procedure which raises an error nobody below
/// handles: an error inside an error handler, which ends the run.
pub fn error_in_a_handler_call() -> ModuleIr {
    const A: usize = 1;
    const B: usize = 2;
    let main = procedure(
        "main",
        vec![
            call(A, Vec::new()),
            tpwrite(text("not reached: the run ended in A's handler")),
        ],
    );
    let a = with_handler(
        procedure("A", vec![raise(Some(num(11.0)))]),
        Vec::new(),
        vec![
            tpwrite(text("A handles 11")),
            call(B, Vec::new()),
            tpwrite(text("not reached: B raised")),
        ],
    );
    let b = procedure("B", vec![raise(Some(num(12.0)))]);
    module(Vec::new(), vec![main, a, b])
}

/// Two calls deep, a handler that reaches its end without recovering:
/// the system error handler ends the run.
pub fn handler_end_in_a_callee() -> ModuleIr {
    const OUTER: usize = 1;
    const INNER: usize = 2;
    let main = procedure(
        "main",
        vec![
            call(OUTER, Vec::new()),
            tpwrite(text("not reached: the run ended in Inner")),
        ],
    );
    let outer = procedure(
        "Outer",
        vec![
            call(INNER, Vec::new()),
            tpwrite(text("not reached: the run ended in Inner")),
        ],
    );
    let inner = with_handler(
        procedure("Inner", vec![raise(Some(num(5.0)))]),
        Vec::new(),
        vec![tpwrite(text("Inner handles 5 and does not recover"))],
    );
    module(Vec::new(), vec![main, outer, inner])
}

/// A procedure that calls itself without end: the call depth limit ends
/// the run.
pub fn recursion_in_a_procedure() -> ModuleIr {
    const DOWN: usize = 1;
    let main = procedure("main", vec![call(DOWN, Vec::new())]);
    let down = procedure("Down", vec![add_to(data(0), 1.0), call(DOWN, Vec::new())]);
    module(vec![var_num("depth", 0.0)], vec![main, down])
}

/// A function that calls itself in its return expression without end: the
/// call depth limit ends the run.
pub fn recursion_in_a_function() -> ModuleIr {
    const DEEPER: usize = 1;
    let main = procedure(
        "main",
        vec![assign(data(0), call_fn(DEEPER, vec![num(0.0)]))],
    );
    let deeper = function(
        "Deeper",
        &["k"],
        vec![ret(Some(call_fn(
            DEEPER,
            vec![bin(BinOpIr::Add, load(SlotRef::Param(0)), num(1.0))],
        )))],
    );
    module(vec![var_num("x", 0.0)], vec![main, deeper])
}

/// A function that calls itself `depth` times in its return expression and
/// then returns: `x := Down(depth)`, where `Down(k)` is `Down(k - 1) + 1`
/// above zero and `0` at zero, so `x` ends at `depth`; then
/// `TPWrite "x=" \Num:=x`. The deepest activation is at call depth
/// `depth + 1`.
pub fn recursion_that_returns(depth: f64) -> ModuleIr {
    const DOWN: usize = 1;
    let main = procedure(
        "main",
        vec![
            assign(data(0), call_fn(DOWN, vec![num(depth)])),
            tpwrite_num("x=", load(data(0))),
        ],
    );
    let k = || load(SlotRef::Param(0));
    let down = function(
        "Down",
        &["k"],
        vec![
            jump_if_not(bin(BinOpIr::Gt, k(), num(0.0)), 2),
            ret(Some(bin(
                BinOpIr::Add,
                call_fn(DOWN, vec![bin(BinOpIr::Sub, k(), num(1.0))]),
                num(1.0),
            ))),
            ret(Some(num(0.0))),
        ],
    );
    module(vec![var_num("x", -1.0)], vec![main, down])
}

/// Like [`recursion_in_a_function`], with the recursive call inside
/// `wraps` additions of its own return expression:
/// `RETURN 1 + (1 + (... + Deeper(k + 1)))`. Each operator around the call
/// makes the interpreter's frames of one level larger, so the stack per
/// level grows with `wraps`; the call depth limit ends the run.
pub fn recursion_inside_operators(wraps: usize) -> ModuleIr {
    const DEEPER: usize = 1;
    let main = procedure(
        "main",
        vec![assign(data(0), call_fn(DEEPER, vec![num(0.0)]))],
    );
    let mut value = call_fn(
        DEEPER,
        vec![bin(BinOpIr::Add, load(SlotRef::Param(0)), num(1.0))],
    );
    for _ in 0..wraps {
        value = bin(BinOpIr::Add, num(1.0), value);
    }
    let deeper = function("Deeper", &["k"], vec![ret(Some(value))]);
    module(vec![var_num("x", 0.0)], vec![main, deeper])
}

/// A function that calls itself twice in its return expression:
/// `x := Tree(depth)`, where `Tree(k)` is `Tree(k - 1) + Tree(k - 1) + 1`
/// above zero and `0` at zero, so `x` ends at `2^depth - 1` after
/// `2^(depth + 1) - 1` calls, at most `depth + 1` of them inside one
/// another; then `TPWrite "x=" \Num:=x`.
pub fn branching_recursion(depth: f64) -> ModuleIr {
    const TREE: usize = 1;
    let main = procedure(
        "main",
        vec![
            assign(data(0), call_fn(TREE, vec![num(depth)])),
            tpwrite_num("x=", load(data(0))),
        ],
    );
    let k = || load(SlotRef::Param(0));
    let child = || call_fn(TREE, vec![bin(BinOpIr::Sub, k(), num(1.0))]);
    let tree = function(
        "Tree",
        &["k"],
        vec![
            jump_if_not(bin(BinOpIr::Gt, k(), num(0.0)), 2),
            ret(Some(bin(
                BinOpIr::Add,
                bin(BinOpIr::Add, child(), child()),
                num(1.0),
            ))),
            ret(Some(num(0.0))),
        ],
    );
    module(vec![var_num("x", -1.0)], vec![main, tree])
}

/// A function whose body raises error 5 and whose error handler returns
/// the function of the next number: the recursion runs inside the error
/// handlers, one deeper each time, until the call depth limit ends the
/// run.
pub fn recursion_in_a_handler() -> ModuleIr {
    const DEEPER: usize = 1;
    let main = procedure(
        "main",
        vec![assign(data(0), call_fn(DEEPER, vec![num(0.0)]))],
    );
    let deeper = with_handler(
        function("Deeper", &["k"], vec![raise(Some(num(5.0)))]),
        Vec::new(),
        vec![ret(Some(call_fn(
            DEEPER,
            vec![bin(BinOpIr::Add, load(SlotRef::Param(0)), num(1.0))],
        )))],
    );
    module(vec![var_num("x", 0.0)], vec![main, deeper])
}

/// Waits in a loop that never ends: the run's time limit ends it. Run it
/// with a small [`ExecOptions::max_virtual_s`].
pub fn waits_without_end() -> ModuleIr {
    let main = procedure("main", vec![wait_time(0.75), add_to(data(0), 1.0), jump(0)]);
    module(vec![var_num("n", 0.0)], vec![main])
}

/// A function that never returns, called in an expression: the run's
/// instruction budget ends it inside the function. Run it with a small
/// [`ExecOptions::max_instructions`].
pub fn spin_in_a_function() -> ModuleIr {
    const SPIN: usize = 1;
    let main = procedure("main", vec![assign(data(0), call_fn(SPIN, Vec::new()))]);
    let spin = function("Spin", &[], vec![add_to(data(1), 1.0), jump(0)]);
    module(
        vec![var_num("x", 0.0), var_num("count", 0.0)],
        vec![main, spin],
    )
}

/// Calls that are run again by the caller's handler: one that fails twice
/// and then succeeds, and one that fails every time.
///
/// The retry counter starts again when a call that was run again has
/// returned, not when its routine is entered: the second call gets its
/// four retries although the first used two, and it does not get more than
/// four. Then the call fails with the retry limit's own error, and the
/// retry of that ends the run. Run it with a small
/// [`ExecOptions::max_instructions`]: an engine that started the counter
/// again at every entry would retry without end.
pub fn retry_of_a_call_that_fails() -> ModuleIr {
    const FLAKY: usize = 1;
    const THROWER: usize = 2;
    let tries = || data(0);
    let handled = || data(1);
    let main = with_handler(
        procedure(
            "main",
            vec![
                call(FLAKY, Vec::new()),
                tpwrite_num("flaky returned after tries=", load(tries())),
                call(THROWER, Vec::new()),
                tpwrite(text("not reached: Thrower never returns")),
            ],
        ),
        Vec::new(),
        vec![
            add_to(handled(), 1.0),
            tpwrite_num("handled=", load(handled())),
            instr(InstrKind::RetryFailed),
        ],
    );
    // Raises 7 until its third call.
    let flaky = procedure(
        "Flaky",
        vec![
            add_to(tries(), 1.0),
            jump_if_not(bin(BinOpIr::Lt, load(tries()), num(3.0)), 3),
            raise(Some(num(7.0))),
            ret(None),
        ],
    );
    let thrower = procedure("Thrower", vec![raise(Some(num(8.0)))]);
    module(
        vec![var_num("tries", 0.0), var_num("handled", 0.0)],
        vec![main, flaky, thrower],
    )
}

/// The golden programs about calls, errors and limits, in the order of
/// their names. No motion except in `stop-inside-a-function`.
pub fn edge_programs() -> Vec<Program> {
    vec![
        Program {
            name: "budget-in-a-function",
            module: spin_in_a_function(),
            opts: ExecOptions {
                max_instructions: 200,
                ..ExecOptions::default()
            },
        },
        Program {
            name: "calls-that-fail",
            module: calls_that_fail(),
            opts: ExecOptions::default(),
        },
        Program {
            name: "error-in-a-handler-call",
            module: error_in_a_handler_call(),
            opts: ExecOptions::default(),
        },
        Program {
            name: "handler-end-in-a-callee",
            module: handler_end_in_a_callee(),
            opts: ExecOptions::default(),
        },
        Program {
            name: "recursion-in-a-procedure",
            module: recursion_in_a_procedure(),
            opts: ExecOptions::default(),
        },
        Program {
            name: "retry-of-a-call-that-fails",
            module: retry_of_a_call_that_fails(),
            opts: ExecOptions {
                max_instructions: 400,
                ..ExecOptions::default()
            },
        },
        Program {
            name: "stop-inside-a-function",
            module: stop_inside_a_function(),
            opts: ExecOptions::default(),
        },
        Program {
            name: "time-limit",
            module: waits_without_end(),
            opts: ExecOptions {
                max_virtual_s: 2.0,
                ..ExecOptions::default()
            },
        },
        // Last: of all the programs it nests the interpreter deepest.
        Program {
            name: "recursion-in-a-function",
            module: recursion_in_a_function(),
            opts: ExecOptions::default(),
        },
    ]
}

/// Every program with a golden file: [`main_programs`], then
/// [`edge_programs`].
pub fn programs() -> Vec<Program> {
    let mut all = main_programs();
    all.extend(edge_programs());
    all
}

/// The seven golden programs of motion, waits, signals, calls and a long
/// loop, in the order of their names. The timing example measures these.
pub fn main_programs() -> Vec<Program> {
    let fine_sampling = ExecOptions {
        sample_dt: 0.01,
        ..ExecOptions::default()
    };
    vec![
        Program {
            name: "calls-and-handlers",
            module: calls_and_handlers(),
            opts: ExecOptions::default(),
        },
        Program {
            name: "error-with-queued-moves",
            module: error_with_queued_moves(),
            opts: ExecOptions::default(),
        },
        Program {
            name: "function-with-motion",
            module: function_with_motion(),
            opts: fine_sampling.clone(),
        },
        Program {
            name: "logic-loop",
            module: logic_loop(500.0),
            opts: ExecOptions::default(),
        },
        Program {
            name: "waits-loop-and-joints",
            module: waits_loop_and_joints(),
            opts: ExecOptions {
                io: virtual_controller::io::IoSetup {
                    auto_answer_s: Some(0.3),
                    ..virtual_controller::io::IoSetup::default()
                },
                ..fine_sampling.clone()
            },
        },
        Program {
            name: "zoned-chain",
            module: zoned_chain(),
            opts: fine_sampling.clone(),
        },
        Program {
            name: "zoned-chain-half-speed",
            module: zoned_chain(),
            opts: ExecOptions {
                speed_override: 0.5,
                ..fine_sampling
            },
        },
    ]
}
