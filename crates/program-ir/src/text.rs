//! Deterministic text rendering of IR, for golden tests and debugging.
//!
//! The format is stable output of this crate (changing it is a conscious act
//! that updates golden files), but it is **not** a parseable language — it
//! exists to be read by people and diffed by tests.

use crate::ir::BinOpIr;
use crate::ir::{
    ArgIr, Body, Callee, DataIr, ErrorHandlerIr, ExprIr, Instr, InstrKind, LitIr, ModuleIr,
    MotionIr, MotionKind, Optionality, ParamIr, PassMode, Place, Projection, RecordIr, RoutineIr,
    RoutineKindIr, SlotIr, SlotOrigin, SlotRef, Storage, TypeRef, UnOpIr,
};

/// Render a whole module.
#[must_use]
pub fn module_to_text(module: &ModuleIr) -> String {
    let mut out = String::new();
    out.push_str("module ");
    out.push_str(&module.name.display);
    if !module.attributes.is_empty() {
        out.push_str(" (");
        out.push_str(&module.attributes.join(", "));
        out.push(')');
    }
    out.push('\n');
    for alias in &module.aliases {
        let local = if alias.local { "local " } else { "" };
        out.push_str(&format!(
            "alias {}{} = {}\n",
            local,
            alias.name.display,
            type_text(&alias.target)
        ));
    }
    for record in &module.records {
        out.push_str(&record_line(record));
    }
    for (i, data) in module.data.iter().enumerate() {
        out.push_str(&data_line(i, data));
    }
    for (i, routine) in module.routines.iter().enumerate() {
        render_routine(&mut out, i, routine);
    }
    out
}

fn record_line(record: &RecordIr) -> String {
    let components: Vec<String> = record
        .components
        .iter()
        .map(|c| format!("{} {}", type_text(&c.ty), c.name.display))
        .collect();
    let local = if record.local { "local " } else { "" };
    format!(
        "record {}{}: {}\n",
        local,
        record.name.display,
        components.join(", ")
    )
}

fn data_line(index: usize, data: &DataIr) -> String {
    let mut line = format!("data d{index}: ");
    if data.local {
        line.push_str("local ");
    }
    if data.task {
        line.push_str("task ");
    }
    line.push_str(storage_text(data.storage));
    line.push(' ');
    line.push_str(&type_text(&data.ty));
    line.push(' ');
    line.push_str(&data.name.display);
    push_dims_and_init(&mut line, &data.dims, data.init.as_ref());
    line.push('\n');
    line
}

fn push_dims_and_init(line: &mut String, dims: &[ExprIr], init: Option<&ExprIr>) {
    if !dims.is_empty() {
        let rendered: Vec<String> = dims.iter().map(expr_text).collect();
        line.push('[');
        line.push_str(&rendered.join(", "));
        line.push(']');
    }
    if let Some(init) = init {
        line.push_str(" := ");
        line.push_str(&expr_text(init));
    }
}

fn render_routine(out: &mut String, index: usize, routine: &RoutineIr) {
    let kind = match &routine.kind {
        RoutineKindIr::Procedure => "proc".to_owned(),
        RoutineKindIr::Function(ret) => format!("func {}", type_text(ret)),
        RoutineKindIr::EventHandler => "event".to_owned(),
    };
    let local = if routine.local { "local " } else { "" };
    out.push_str(&format!(
        "routine r{index}: {local}{kind} {}\n",
        routine.name.display
    ));
    for (i, param) in routine.params.iter().enumerate() {
        out.push_str(&param_line(i, param));
    }
    for (i, slot) in routine.slots.iter().enumerate() {
        out.push_str(&slot_line(i, slot));
    }
    render_body(out, "body", &routine.body);
    if let Some(backward) = &routine.backward {
        render_body(out, "backward", backward);
    }
    if let Some(handler) = &routine.error_handler {
        render_error_handler(out, handler);
    }
    if let Some(undo) = &routine.undo {
        render_body(out, "undo", undo);
    }
}

fn param_line(index: usize, param: &ParamIr) -> String {
    let mut line = format!("  param p{index}: ");
    if let Optionality::Optional { group } = param.optionality {
        line.push_str(&format!("opt(g{group}) "));
    }
    if param.mode == PassMode::ByRef {
        line.push_str("ref ");
    }
    line.push_str(&type_text(&param.ty));
    line.push(' ');
    line.push_str(&param.name.display);
    if let Some(dims) = param.dims {
        line.push_str(&format!("[*; {dims}]"));
    }
    line.push('\n');
    line
}

fn slot_line(index: usize, slot: &SlotIr) -> String {
    let mut line = format!("  slot s{index}: ");
    line.push_str(storage_text(slot.storage));
    line.push(' ');
    line.push_str(&type_text(&slot.ty));
    line.push(' ');
    line.push_str(&slot.name.display);
    push_dims_and_init(&mut line, &slot.dims, slot.init.as_ref());
    match slot.origin {
        SlotOrigin::Declared => {}
        SlotOrigin::LoopCounter => line.push_str(" (loop-counter)"),
        SlotOrigin::Temp => line.push_str(" (temp)"),
    }
    line.push('\n');
    line
}

fn render_error_handler(out: &mut String, handler: &ErrorHandlerIr) {
    if handler.filter.is_empty() {
        render_body(out, "error", &handler.body);
    } else {
        let filters: Vec<String> = handler.filter.iter().map(expr_text).collect();
        let label = format!("error (filter: {})", filters.join(", "));
        render_body(out, &label, &handler.body);
    }
}

fn render_body(out: &mut String, label: &str, body: &Body) {
    out.push_str(&format!("  {label}:\n"));
    for (pc, instr) in body.instrs.iter().enumerate() {
        out.push_str(&format!("    {pc}: {}\n", instr_text(instr)));
    }
}

fn instr_text(instr: &Instr) -> String {
    match &instr.kind {
        InstrKind::Assign { place, value } => {
            format!("{} := {}", place_text(place), expr_text(value))
        }
        InstrKind::CallProcedure { callee, args } => {
            format!("call {}{}", callee_text(callee), args_text(args))
        }
        InstrKind::Motion(motion) => motion_text(motion),
        InstrKind::SetSignal { signal, value } => {
            format!("set-signal {} := {}", expr_text(signal), expr_text(value))
        }
        InstrKind::InvertSignal { signal } => {
            format!("invert-signal {}", expr_text(signal))
        }
        InstrKind::WaitSignal {
            signal,
            expected,
            extras,
        } => {
            let mut text = format!(
                "wait-signal {} = {}",
                expr_text(signal),
                expr_text(expected)
            );
            push_extras(&mut text, extras);
            text
        }
        InstrKind::WaitTime { seconds, extras } => {
            let mut text = format!("wait-time {}", expr_text(seconds));
            push_extras(&mut text, extras);
            text
        }
        InstrKind::Jump { to } => format!("jump -> {to}"),
        InstrKind::JumpIfNot { cond, to } => {
            format!("jump-if-not {} -> {to}", expr_text(cond))
        }
        InstrKind::Return { value } => match value {
            Some(value) => format!("return {}", expr_text(value)),
            None => "return".to_owned(),
        },
        InstrKind::RaiseError { code } => match code {
            Some(code) => format!("raise {}", expr_text(code)),
            None => "raise".to_owned(),
        },
        InstrKind::RetryFailed => "retry".to_owned(),
        InstrKind::SkipFailed => "skip-failed".to_owned(),
        InstrKind::ExitProgram => "exit-program".to_owned(),
        InstrKind::BindInterrupt { interrupt, handler } => {
            format!(
                "bind-interrupt {} -> {}",
                place_text(interrupt),
                callee_text(handler)
            )
        }
    }
}

fn motion_text(motion: &MotionIr) -> String {
    let kind = match motion.kind {
        MotionKind::Joint => "joint",
        MotionKind::Linear => "linear",
        MotionKind::Circular => "circular",
        MotionKind::JointAbsolute => "joint-absolute",
    };
    let mut text = format!("motion {kind}");
    if let Some(via) = &motion.via {
        text.push_str(&format!(" via={}", expr_text(via)));
    }
    text.push_str(&format!(" target={}", expr_text(&motion.target)));
    text.push_str(&format!(" speed={}", expr_text(&motion.speed)));
    text.push_str(&format!(" zone={}", expr_text(&motion.zone)));
    if let Some(tool) = &motion.tool {
        text.push_str(&format!(" tool={}", expr_text(tool)));
    }
    if let Some(wobj) = &motion.workobject {
        text.push_str(&format!(" wobj={}", expr_text(wobj)));
    }
    push_extras(&mut text, &motion.extras);
    text
}

fn push_extras(text: &mut String, extras: &[ArgIr]) {
    if extras.is_empty() {
        return;
    }
    let rendered: Vec<String> = extras.iter().map(arg_text).collect();
    text.push_str(&format!(" extras=[{}]", rendered.join(", ")));
}

fn args_text(args: &[ArgIr]) -> String {
    if args.is_empty() {
        return String::new();
    }
    let rendered: Vec<String> = args.iter().map(arg_text).collect();
    format!("({})", rendered.join(", "))
}

fn arg_text(arg: &ArgIr) -> String {
    match arg {
        ArgIr::Positional(expr) => expr_text(expr),
        ArgIr::Named { name, value, .. } => match value {
            Some(value) => format!("\\{}:={}", name.display, expr_text(value)),
            None => format!("\\{}", name.display),
        },
        ArgIr::Conditional { name, param, .. } => format!("\\{}?p{param}", name.display),
    }
}

fn callee_text(callee: &Callee) -> String {
    match callee {
        Callee::Routine(index) => format!("r{index}"),
        Callee::External(name) => format!("ext:{}", name.display),
    }
}

fn place_text(place: &Place) -> String {
    let mut text = match &place.base {
        SlotRef::Param(index) => format!("p{index}"),
        SlotRef::Slot(index) => format!("s{index}"),
        SlotRef::ModuleData(index) => format!("d{index}"),
        SlotRef::External(name) => format!("ext:{}", name.display),
    };
    for projection in &place.projections {
        match projection {
            Projection::Index(indices) => {
                let rendered: Vec<String> = indices.iter().map(expr_text).collect();
                text.push_str(&format!("[{}]", rendered.join(", ")));
            }
            Projection::Component(name) => {
                text.push('.');
                text.push_str(&name.display);
            }
        }
    }
    text
}

fn expr_text(expr: &ExprIr) -> String {
    match expr {
        ExprIr::Lit { value, .. } => match value {
            LitIr::Num(n) => format!("{n}"),
            LitIr::Bool(b) => format!("{b}"),
            LitIr::Str(s) => format!("{s:?}"),
        },
        ExprIr::Load { place } => place_text(place),
        ExprIr::Unary { op, operand, .. } => match op {
            UnOpIr::Neg => format!("(-{})", expr_text(operand)),
            UnOpIr::Not => format!("(not {})", expr_text(operand)),
        },
        ExprIr::Binary { op, lhs, rhs, .. } => {
            format!(
                "({} {} {})",
                expr_text(lhs),
                binop_text(*op),
                expr_text(rhs)
            )
        }
        ExprIr::Aggregate { items, .. } => {
            let rendered: Vec<String> = items.iter().map(expr_text).collect();
            format!("[{}]", rendered.join(", "))
        }
        ExprIr::CallFunction { callee, args, .. } => {
            format!("{}{}", callee_text(callee), args_text(args))
        }
    }
}

fn binop_text(op: BinOpIr) -> &'static str {
    match op {
        BinOpIr::Mul => "*",
        BinOpIr::Div => "/",
        BinOpIr::IntDiv => "div",
        BinOpIr::Mod => "mod",
        BinOpIr::Add => "+",
        BinOpIr::Sub => "-",
        BinOpIr::Lt => "<",
        BinOpIr::Gt => ">",
        BinOpIr::Le => "<=",
        BinOpIr::Ge => ">=",
        BinOpIr::Eq => "=",
        BinOpIr::Ne => "<>",
        BinOpIr::And => "and",
        BinOpIr::Or => "or",
        BinOpIr::Xor => "xor",
    }
}

fn type_text(ty: &TypeRef) -> String {
    match ty {
        TypeRef::Num => "num".to_owned(),
        TypeRef::Bool => "bool".to_owned(),
        TypeRef::Str => "string".to_owned(),
        TypeRef::Flag => "flag".to_owned(),
        TypeRef::Unknown => "unknown".to_owned(),
        TypeRef::Named(name) => name.clone(),
    }
}

fn storage_text(storage: Storage) -> &'static str {
    match storage {
        Storage::Variable => "var",
        Storage::Persistent => "pers",
        Storage::Constant => "const",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::module_to_text;
    use crate::ir::{
        ArgIr, BinOpIr, Body, Callee, DataIr, ExprIr, Instr, InstrKind, LitIr, ModuleIr, MotionIr,
        MotionKind, Name, Place, RoutineIr, RoutineKindIr, SlotIr, SlotOrigin, SlotRef, Span,
        Storage, TypeRef,
    };

    fn name(text: &str) -> Name {
        Name::new(text.to_lowercase(), text)
    }

    fn num(n: f64) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Num(n),
            span: Span::default(),
        }
    }

    fn load_slot(index: usize) -> ExprIr {
        ExprIr::Load {
            place: Place {
                base: SlotRef::Slot(index),
                projections: vec![],
                span: Span::default(),
            },
        }
    }

    #[test]
    fn dump_is_deterministic_and_readable() {
        let module = ModuleIr {
            name: name("Demo"),
            attributes: vec!["sysmodule".to_owned()],
            aliases: vec![],
            records: vec![],
            data: vec![DataIr {
                name: name("count"),
                local: false,
                task: false,
                storage: Storage::Constant,
                ty: TypeRef::Num,
                dims: vec![],
                init: Some(num(3.0)),
                span: Span::default(),
            }],
            routines: vec![RoutineIr {
                name: name("main"),
                local: false,
                kind: RoutineKindIr::Procedure,
                params: vec![],
                slots: vec![SlotIr {
                    name: name("i"),
                    storage: Storage::Variable,
                    ty: TypeRef::Num,
                    dims: vec![],
                    init: None,
                    origin: SlotOrigin::LoopCounter,
                    span: Span::default(),
                }],
                body: Body {
                    instrs: vec![
                        Instr {
                            kind: InstrKind::Assign {
                                place: Place {
                                    base: SlotRef::Slot(0),
                                    projections: vec![],
                                    span: Span::default(),
                                },
                                value: ExprIr::Binary {
                                    op: BinOpIr::Add,
                                    lhs: Box::new(load_slot(0)),
                                    rhs: Box::new(num(1.0)),
                                    span: Span::default(),
                                },
                            },
                            span: Span::default(),
                        },
                        Instr {
                            kind: InstrKind::Motion(Box::new(MotionIr {
                                kind: MotionKind::Linear,
                                via: None,
                                target: ExprIr::Load {
                                    place: Place {
                                        base: SlotRef::External(name("p10")),
                                        projections: vec![],
                                        span: Span::default(),
                                    },
                                },
                                speed: ExprIr::Load {
                                    place: Place {
                                        base: SlotRef::External(name("v100")),
                                        projections: vec![],
                                        span: Span::default(),
                                    },
                                },
                                zone: ExprIr::Load {
                                    place: Place {
                                        base: SlotRef::External(name("z10")),
                                        projections: vec![],
                                        span: Span::default(),
                                    },
                                },
                                tool: Some(ExprIr::Load {
                                    place: Place {
                                        base: SlotRef::External(name("tool0")),
                                        projections: vec![],
                                        span: Span::default(),
                                    },
                                }),
                                workobject: None,
                                extras: vec![ArgIr::Named {
                                    name: name("ID"),
                                    value: Some(num(20.0)),
                                    span: Span::default(),
                                }],
                            })),
                            span: Span::default(),
                        },
                        Instr {
                            kind: InstrKind::CallProcedure {
                                callee: Callee::Routine(0),
                                args: vec![],
                            },
                            span: Span::default(),
                        },
                    ],
                },
                backward: None,
                error_handler: None,
                undo: None,
                span: Span::default(),
            }],
            span: Span::default(),
        };
        let expected = "\
module Demo (sysmodule)
data d0: const num count := 3
routine r0: proc main
  slot s0: var num i (loop-counter)
  body:
    0: s0 := (s0 + 1)
    1: motion linear target=ext:p10 speed=ext:v100 zone=ext:z10 tool=ext:tool0 extras=[\\ID:=20]
    2: call r0
";
        assert_eq!(module_to_text(&module), expected);
    }
}
