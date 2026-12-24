//! A static outline of a program: what it declares and what each routine
//! does, read from the IR without running anything.
//!
//! This is what a station view needs to draw a program before (and
//! without) simulating it: the declared targets, tools and work objects
//! with their start values, and per routine the motions, calls, signal
//! changes and waits in source order, each with the source range it came
//! from so that an editor can point at — and patch — the text.
//!
//! The outline is positional, not behavioral: steps are listed in the
//! order they are written. A routine with branches or loops is flagged
//! ([`RoutineOutline::has_branches`]); its real execution order is the
//! virtual controller's business.

use kine::model::RobotModel;
use program_ir::ir::{
    ArgIr, Callee, ExprIr, InstrKind, ModuleIr, MotionKind, Name, RoutineKindIr, SlotRef, Span,
    Storage, TypeRef,
};

use crate::exec;
use crate::io::{ArgAt, plain_external};
use crate::rapid_sys;
use crate::value::Value;

/// One module-level data declaration with its start value.
#[derive(Clone, Debug, PartialEq)]
pub struct DataOutline {
    /// Index into [`ModuleIr::data`].
    pub index: usize,
    /// The declared name.
    pub name: Name,
    /// The declared type, as a normalized name (`robtarget`, `num`, …).
    pub type_name: String,
    /// `VAR`, `PERS` or `CONST`.
    pub storage: Storage,
    /// True for an array declaration.
    pub is_array: bool,
    /// The start value; `None` when the initializer could not be evaluated
    /// statically or there is none and the type has no default.
    pub value: Option<Value>,
    /// Source range of the whole declaration.
    pub span: Span,
    /// Source range of the initializer expression, when there is one.
    pub init_span: Option<Span>,
}

/// An operand of an instruction: usually a named data object.
#[derive(Clone, Debug, PartialEq)]
pub struct Operand {
    /// The name as written, or `<expression>` for anything computed.
    pub name: String,
    /// The module data it loads, when it is a plain reference to one.
    pub data: Option<usize>,
    /// Source range of the operand.
    pub span: Span,
    /// What the operand denotes before the program runs — the start value
    /// of the data it names, a predefined value (`v500`, `fine`, `tool0`),
    /// or a computed expression such as `Offs(p10, 0, 0, 50)` — when that
    /// can be evaluated statically (not for routine parameters or locals).
    pub value: Option<Value>,
}

/// A motion instruction with its operands.
#[derive(Clone, Debug, PartialEq)]
pub struct MotionStep {
    /// Joint, linear, circular or absolute-joint.
    pub kind: MotionKind,
    /// The destination.
    pub target: Operand,
    /// The circle point of a circular move.
    pub via: Option<Operand>,
    /// Speed data.
    pub speed: Operand,
    /// Zone data.
    pub zone: Operand,
    /// The tool, when given.
    pub tool: Option<Operand>,
    /// The work object, when given.
    pub wobj: Option<Operand>,
    /// Source range of the instruction.
    pub span: Span,
}

/// One step of a routine, in source order.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// A motion instruction (boxed: it is far larger than the other steps).
    Motion(Box<MotionStep>),
    /// A procedure call.
    Call {
        /// The callee's name as written.
        name: String,
        /// The routine it resolves to inside the module, when it does.
        routine: Option<usize>,
        /// The signal it takes, for a system procedure whose first
        /// argument is a signal (`SetDO`, `PulseDO`, `SetAO`, `SetGO`,
        /// `ISignalDI`, `ISignalDO`), when that argument is a plain name.
        signal: Option<String>,
        /// Source range of the instruction.
        span: Span,
    },
    /// A signal driven to a value.
    SetSignal {
        /// The signal name.
        signal: String,
        /// The value, when it is a literal.
        value: Option<f64>,
        /// Source range of the instruction.
        span: Span,
    },
    /// A wait on a signal.
    WaitSignal {
        /// The signal name.
        signal: String,
        /// Source range of the instruction.
        span: Span,
    },
    /// A timed wait.
    WaitTime {
        /// The seconds, when they are a literal.
        seconds: Option<f64>,
        /// Source range of the instruction.
        span: Span,
    },
}

impl Step {
    /// Source range of the step's instruction.
    #[must_use]
    pub fn span(&self) -> Span {
        match self {
            Self::Motion(m) => m.span,
            Self::Call { span, .. }
            | Self::SetSignal { span, .. }
            | Self::WaitSignal { span, .. }
            | Self::WaitTime { span, .. } => *span,
        }
    }
}

/// One routine's steps.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutineOutline {
    /// Index into [`ModuleIr::routines`].
    pub index: usize,
    /// The routine's name.
    pub name: Name,
    /// True for a procedure without required parameters: something that
    /// can be run as an entry point.
    pub runnable: bool,
    /// Source range of the whole routine.
    pub span: Span,
    /// Motions, calls, signal changes and waits, in source order.
    pub steps: Vec<Step>,
    /// True when the body jumps (IF, loops, GOTO): the steps are then not
    /// necessarily executed once each, in this order.
    pub has_branches: bool,
}

/// The outline of a whole module (or task image).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ProgramOutline {
    /// Every module-level data declaration, in source order.
    pub data: Vec<DataOutline>,
    /// Every routine, in source order.
    pub routines: Vec<RoutineOutline>,
}

fn type_name(ty: &TypeRef) -> String {
    match ty {
        TypeRef::Num => "num".to_owned(),
        TypeRef::Bool => "bool".to_owned(),
        TypeRef::Str => "string".to_owned(),
        TypeRef::Flag => "switch".to_owned(),
        TypeRef::Unknown => "?".to_owned(),
        TypeRef::Named(name) => name.clone(),
    }
}

/// Static values of operand expressions, keyed by the expression's address
/// (the outline is built from one borrowed module, so addresses are
/// stable for its whole construction).
struct Values {
    by_expr: std::collections::HashMap<*const ExprIr, Option<Value>>,
}

impl Values {
    fn of(&self, expr: &ExprIr) -> Option<Value> {
        self.by_expr
            .get(&std::ptr::from_ref(expr))
            .cloned()
            .flatten()
    }
}

fn operand(expr: &ExprIr, module: &ModuleIr, values: &Values) -> Operand {
    let span = expr.span();
    let value = values.of(expr);
    if let ExprIr::Load { place } = expr
        && place.projections.is_empty()
    {
        match &place.base {
            SlotRef::ModuleData(i) => {
                if let Some(d) = module.data.get(*i) {
                    return Operand {
                        name: d.name.display.clone(),
                        data: Some(*i),
                        span,
                        value,
                    };
                }
            }
            SlotRef::External(name) => {
                return Operand {
                    name: name.display.clone(),
                    data: None,
                    span,
                    value,
                };
            }
            _ => {}
        }
    }
    Operand {
        name: "<expression>".to_owned(),
        data: None,
        span,
        value,
    }
}

/// Every operand expression of every motion, for one batch evaluation.
fn motion_operands(module: &ModuleIr) -> Vec<&ExprIr> {
    let mut out = Vec::new();
    for r in &module.routines {
        for instr in &r.body.instrs {
            if let InstrKind::Motion(m) = &instr.kind {
                out.push(&m.target);
                out.extend(m.via.as_ref());
                out.push(&m.speed);
                out.push(&m.zone);
                out.extend(m.tool.as_ref());
                out.extend(m.workobject.as_ref());
            }
        }
    }
    out
}

fn literal_num(expr: &ExprIr) -> Option<f64> {
    match expr {
        ExprIr::Lit {
            value: program_ir::ir::LitIr::Num(n),
            ..
        } => Some(*n),
        ExprIr::Lit {
            value: program_ir::ir::LitIr::Bool(b),
            ..
        } => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

/// The signal a call to the system procedure `identity` takes as its first
/// positional argument, when it takes one there and it is a plain name.
fn call_signal(identity: &str, args: &[ArgIr]) -> Option<String> {
    if !rapid_sys::is_signal_arg(identity, ArgAt::Positional(0)) {
        return None;
    }
    let first = args.iter().find_map(|a| match a {
        ArgIr::Positional(e) => Some(e),
        _ => None,
    })?;
    plain_external(first).map(|n| n.display.clone())
}

/// Outline `module`. `robot` is only needed to evaluate initializers that
/// call kinematic functions; plain literal data never touches it.
#[must_use]
pub fn outline(module: &ModuleIr, robot: &RobotModel) -> ProgramOutline {
    let exprs = motion_operands(module);
    let (values, expr_values) = exec::evaluate_static(module, robot, &exprs);
    let operand_values = Values {
        by_expr: exprs
            .iter()
            .map(|e| std::ptr::from_ref::<ExprIr>(e))
            .zip(expr_values)
            .collect(),
    };
    let data = module
        .data
        .iter()
        .enumerate()
        .map(|(index, d)| DataOutline {
            index,
            name: d.name.clone(),
            type_name: type_name(&d.ty),
            storage: d.storage,
            is_array: !d.dims.is_empty(),
            value: values.get(index).cloned().flatten(),
            span: d.span,
            init_span: d.init.as_ref().map(ExprIr::span),
        })
        .collect();
    let routines = module
        .routines
        .iter()
        .enumerate()
        .map(|(index, r)| {
            let mut steps = Vec::new();
            let mut has_branches = false;
            for instr in &r.body.instrs {
                let span = instr.span;
                match &instr.kind {
                    InstrKind::Motion(m) => {
                        let op = |e: &ExprIr| operand(e, module, &operand_values);
                        steps.push(Step::Motion(Box::new(MotionStep {
                            kind: m.kind,
                            target: op(&m.target),
                            via: m.via.as_ref().map(op),
                            speed: op(&m.speed),
                            zone: op(&m.zone),
                            tool: m.tool.as_ref().map(op),
                            wobj: m.workobject.as_ref().map(op),
                            span,
                        })));
                    }
                    InstrKind::CallProcedure { callee, args } => {
                        let (name, routine, signal) = match callee {
                            Callee::Routine(i) => (
                                module
                                    .routines
                                    .get(*i)
                                    .map_or_else(String::new, |r| r.name.display.clone()),
                                Some(*i),
                                None,
                            ),
                            Callee::External(name) => (
                                name.display.clone(),
                                None,
                                call_signal(&name.identity, args),
                            ),
                        };
                        steps.push(Step::Call {
                            name,
                            routine,
                            signal,
                            span,
                        });
                    }
                    InstrKind::SetSignal { signal, value } => steps.push(Step::SetSignal {
                        signal: operand(signal, module, &operand_values).name,
                        value: literal_num(value),
                        span,
                    }),
                    InstrKind::WaitSignal { signal, .. } => steps.push(Step::WaitSignal {
                        signal: operand(signal, module, &operand_values).name,
                        span,
                    }),
                    InstrKind::WaitTime { seconds, .. } => steps.push(Step::WaitTime {
                        seconds: literal_num(seconds),
                        span,
                    }),
                    InstrKind::Jump { .. } | InstrKind::JumpIfNot { .. } => has_branches = true,
                    _ => {}
                }
            }
            let runnable = matches!(r.kind, RoutineKindIr::Procedure)
                && !r
                    .params
                    .iter()
                    .any(|p| matches!(p.optionality, program_ir::ir::Optionality::Required));
            RoutineOutline {
                index,
                name: r.name.clone(),
                runnable,
                span: r.span,
                steps,
                has_branches,
            }
        })
        .collect();
    ProgramOutline { data, routines }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::value;
    use program_ir::ir::{
        Body, DataIr, Instr, LitIr, MotionIr, Optionality, ParamIr, PassMode, Place, RoutineIr,
    };

    fn nm(s: &str) -> Name {
        Name::new(s.to_lowercase(), s)
    }

    fn lit(v: f64) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Num(v),
            span: Span::new(0, 0),
        }
    }

    fn agg(items: Vec<ExprIr>) -> ExprIr {
        ExprIr::Aggregate {
            items,
            span: Span::new(0, 0),
        }
    }

    fn load(base: SlotRef, span: Span) -> ExprIr {
        ExprIr::Load {
            place: Place {
                base,
                projections: Vec::new(),
                span,
            },
        }
    }

    fn ext(name: &str) -> ExprIr {
        load(SlotRef::External(nm(name)), Span::new(0, 0))
    }

    fn instr(kind: InstrKind, span: Span) -> Instr {
        Instr { kind, span }
    }

    fn routine(
        name: &str,
        kind: RoutineKindIr,
        params: Vec<ParamIr>,
        instrs: Vec<Instr>,
    ) -> RoutineIr {
        RoutineIr {
            name: nm(name),
            local: false,
            kind,
            params,
            slots: Vec::new(),
            body: Body { instrs },
            backward: None,
            error_handler: None,
            undo: None,
            span: Span::new(0, 0),
        }
    }

    fn sample() -> ModuleIr {
        let target = agg(vec![
            agg(vec![lit(10.0), lit(20.0), lit(30.0)]),
            agg(vec![lit(1.0), lit(0.0), lit(0.0), lit(0.0)]),
            agg(vec![lit(0.0), lit(-1.0), lit(0.0), lit(1.0)]),
            agg(vec![lit(9e9); 6]),
        ]);
        let data = vec![
            DataIr {
                name: nm("pA"),
                local: false,
                task: false,
                storage: Storage::Constant,
                ty: TypeRef::Named("robtarget".to_owned()),
                dims: Vec::new(),
                init: Some(target),
                span: Span::new(10, 90),
            },
            DataIr {
                name: nm("count"),
                local: false,
                task: false,
                storage: Storage::Variable,
                ty: TypeRef::Num,
                dims: Vec::new(),
                init: None,
                span: Span::new(100, 115),
            },
        ];
        let main = routine(
            "main",
            RoutineKindIr::Procedure,
            Vec::new(),
            vec![
                instr(
                    InstrKind::Motion(Box::new(MotionIr {
                        kind: MotionKind::Linear,
                        via: None,
                        target: load(SlotRef::ModuleData(0), Span::new(206, 208)),
                        speed: ext("v100"),
                        zone: ext("fine"),
                        tool: Some(ext("tool0")),
                        workobject: None,
                        extras: Vec::new(),
                    })),
                    Span::new(200, 230),
                ),
                instr(
                    InstrKind::SetSignal {
                        signal: ext("doArc"),
                        value: lit(1.0),
                    },
                    Span::new(240, 250),
                ),
                instr(
                    InstrKind::WaitSignal {
                        signal: ext("diArcOk"),
                        expected: lit(1.0),
                        extras: Vec::new(),
                    },
                    Span::new(260, 276),
                ),
                instr(
                    InstrKind::WaitTime {
                        seconds: lit(0.5),
                        extras: Vec::new(),
                    },
                    Span::new(280, 293),
                ),
                instr(
                    InstrKind::CallProcedure {
                        callee: Callee::Routine(1),
                        args: Vec::new(),
                    },
                    Span::new(300, 307),
                ),
                instr(
                    InstrKind::CallProcedure {
                        callee: Callee::External(nm("TPErase")),
                        args: Vec::new(),
                    },
                    Span::new(310, 318),
                ),
                // Motion to a computed target: still a step, with no data.
                instr(
                    InstrKind::Motion(Box::new(MotionIr {
                        kind: MotionKind::Joint,
                        via: None,
                        target: ExprIr::Aggregate {
                            items: Vec::new(),
                            span: Span::new(326, 340),
                        },
                        speed: ext("v100"),
                        zone: ext("z10"),
                        tool: None,
                        workobject: Some(ext("wobjFixture")),
                        extras: Vec::new(),
                    })),
                    Span::new(320, 360),
                ),
            ],
        );
        let helper = routine(
            "Helper",
            RoutineKindIr::Procedure,
            Vec::new(),
            vec![
                instr(
                    InstrKind::JumpIfNot {
                        cond: lit(1.0),
                        to: 2,
                    },
                    Span::new(400, 410),
                ),
                instr(
                    InstrKind::SetSignal {
                        signal: ext("doArc"),
                        value: ext("level"),
                    },
                    Span::new(411, 420),
                ),
            ],
        );
        let with_param = routine(
            "Shift",
            RoutineKindIr::Procedure,
            vec![ParamIr {
                name: nm("dx"),
                ty: TypeRef::Num,
                mode: PassMode::ByValue,
                optionality: Optionality::Required,
                dims: None,
                span: Span::new(0, 0),
            }],
            Vec::new(),
        );
        let optional_only = routine(
            "Park",
            RoutineKindIr::Procedure,
            vec![ParamIr {
                name: nm("fast"),
                ty: TypeRef::Flag,
                mode: PassMode::ByValue,
                optionality: Optionality::Optional { group: 0 },
                dims: None,
                span: Span::new(0, 0),
            }],
            Vec::new(),
        );
        let func = routine(
            "Twice",
            RoutineKindIr::Function(TypeRef::Num),
            Vec::new(),
            Vec::new(),
        );
        ModuleIr {
            name: nm("Sample"),
            attributes: Vec::new(),
            aliases: Vec::new(),
            records: Vec::new(),
            data,
            routines: vec![main, helper, with_param, optional_only, func],
            span: Span::new(0, 500),
        }
    }

    #[test]
    fn data_is_listed_with_start_values_and_source_ranges() {
        let robot = RobotModel::irb4600_40_255();
        let out = outline(&sample(), &robot);
        assert_eq!(out.data.len(), 2);
        let target = &out.data[0];
        assert_eq!(target.name.display, "pA");
        assert_eq!(target.type_name, "robtarget");
        assert_eq!(target.storage, Storage::Constant);
        assert!(!target.is_array);
        assert_eq!(target.span, Span::new(10, 90));
        assert_eq!(target.init_span, Some(Span::new(0, 0)));
        let decoded = value::decode_robtarget(target.value.as_ref().unwrap()).unwrap();
        assert!((decoded.trans.x - 10.0).abs() < 1e-12);
        assert!((decoded.trans.z - 30.0).abs() < 1e-12);
        assert_eq!(decoded.robconf, [0.0, -1.0, 0.0, 1.0]);
        // A variable without an initializer still has its type's start value.
        let count = &out.data[1];
        assert_eq!(count.type_name, "num");
        assert_eq!(count.init_span, None);
        assert_eq!(count.value, Some(Value::Num(0.0)));
    }

    #[test]
    fn steps_are_listed_in_source_order_with_their_operands() {
        let robot = RobotModel::irb4600_40_255();
        let out = outline(&sample(), &robot);
        let main = &out.routines[0];
        assert_eq!(main.name.display, "main");
        assert!(main.runnable && !main.has_branches);
        assert_eq!(main.steps.len(), 7);
        let Step::Motion(first) = &main.steps[0] else {
            panic!("expected a motion first: {:?}", main.steps[0]);
        };
        assert_eq!(first.kind, MotionKind::Linear);
        assert_eq!(
            (first.target.name.as_str(), first.target.data),
            ("pA", Some(0))
        );
        assert_eq!(first.target.span, Span::new(206, 208));
        assert!(first.via.is_none() && first.wobj.is_none());
        assert_eq!(
            (first.speed.name.as_str(), first.zone.name.as_str()),
            ("v100", "fine")
        );
        assert_eq!(first.tool.as_ref().map(|t| t.name.as_str()), Some("tool0"));
        assert_eq!(first.span, Span::new(200, 230));
        assert_eq!(
            main.steps[1],
            Step::SetSignal {
                signal: "doArc".to_owned(),
                value: Some(1.0),
                span: Span::new(240, 250),
            }
        );
        assert_eq!(
            main.steps[2],
            Step::WaitSignal {
                signal: "diArcOk".to_owned(),
                span: Span::new(260, 276),
            }
        );
        assert_eq!(
            main.steps[3],
            Step::WaitTime {
                seconds: Some(0.5),
                span: Span::new(280, 293),
            }
        );
        assert_eq!(
            main.steps[4],
            Step::Call {
                name: "Helper".to_owned(),
                routine: Some(1),
                signal: None,
                span: Span::new(300, 307),
            }
        );
        assert_eq!(
            main.steps[5],
            Step::Call {
                name: "TPErase".to_owned(),
                routine: None,
                signal: None,
                span: Span::new(310, 318),
            }
        );
        let Step::Motion(last) = &main.steps[6] else {
            panic!("expected a motion last");
        };
        assert_eq!(
            (last.target.name.as_str(), last.target.data),
            ("<expression>", None)
        );
        assert_eq!(last.target.span, Span::new(326, 340));
        assert_eq!(
            last.wobj.as_ref().map(|w| w.name.as_str()),
            Some("wobjFixture")
        );
        assert_eq!(main.steps[6].span(), Span::new(320, 360));
    }

    #[test]
    fn branches_and_entry_points_are_flagged() {
        let robot = RobotModel::irb4600_40_255();
        let out = outline(&sample(), &robot);
        let by_name = |n: &str| out.routines.iter().find(|r| r.name.display == n).unwrap();
        let helper = by_name("Helper");
        assert!(helper.has_branches && helper.runnable);
        // A signal driven to a computed value: listed, value unknown.
        assert_eq!(
            helper.steps,
            vec![Step::SetSignal {
                signal: "doArc".to_owned(),
                value: None,
                span: Span::new(411, 420),
            }]
        );
        assert!(!by_name("Shift").runnable, "a required parameter");
        assert!(by_name("Park").runnable, "only an optional parameter");
        assert!(!by_name("Twice").runnable, "a function");
    }

    #[test]
    fn calls_of_signal_procedures_name_their_signal() {
        let call = |name: &str, args: Vec<ArgIr>, at: usize| {
            instr(
                InstrKind::CallProcedure {
                    callee: Callee::External(nm(name)),
                    args,
                },
                Span::new(at, at + 5),
            )
        };
        let main = routine(
            "main",
            RoutineKindIr::Procedure,
            Vec::new(),
            vec![
                // SetDO \SDelay:=0.5, doLamp, 1;
                call(
                    "SetDO",
                    vec![
                        ArgIr::Named {
                            name: nm("SDelay"),
                            value: Some(lit(0.5)),
                            span: Span::new(0, 0),
                        },
                        ArgIr::Positional(ext("doLamp")),
                        ArgIr::Positional(lit(1.0)),
                    ],
                    10,
                ),
                // PulseDO \High, doHorn;
                call(
                    "PulseDO",
                    vec![
                        ArgIr::Named {
                            name: nm("High"),
                            value: None,
                            span: Span::new(0, 0),
                        },
                        ArgIr::Positional(ext("doHorn")),
                    ],
                    20,
                ),
                // TPWrite takes text, not a signal.
                call("TPWrite", vec![ArgIr::Positional(ext("msg"))], 30),
            ],
        );
        let module = ModuleIr {
            routines: vec![main],
            ..sample()
        };
        let out = outline(&module, &RobotModel::irb4600_40_255());
        let signals: Vec<Option<&str>> = out.routines[0]
            .steps
            .iter()
            .map(|s| match s {
                Step::Call { signal, .. } => signal.as_deref(),
                _ => panic!("only calls here: {s:?}"),
            })
            .collect();
        assert_eq!(signals, [Some("doLamp"), Some("doHorn"), None]);
    }
}
