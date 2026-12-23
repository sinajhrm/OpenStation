//! Structural validation: every index in range, every jump target legal.
//!
//! [`validate`] returns human-readable violation descriptions; an empty vector
//! means the module is structurally sound and consumers may index into it
//! without bounds anxiety. Validation is purely structural — it knows nothing
//! about types, signatures or language rules.

use crate::ir::{
    ArgIr, Body, Callee, ExprIr, InstrKind, ModuleIr, Optionality, Place, Projection, RoutineIr,
    SlotRef,
};

/// Where an expression lives, deciding which references are legal.
#[derive(Clone, Copy)]
enum Scope {
    /// Module-level (data dims and initializers): no params or slots exist.
    Module,
    /// Inside a routine with this many params and slots.
    Routine { params: usize, slots: usize },
}

/// Check a module's structural invariants. Empty result = sound.
#[must_use]
pub fn validate(module: &ModuleIr) -> Vec<String> {
    let mut v = Validator {
        module,
        out: Vec::new(),
        optional_params: Vec::new(),
    };
    for data in &module.data {
        let ctx = format!("module data '{}'", data.name.display);
        for dim in &data.dims {
            v.expr(&ctx, Scope::Module, dim);
        }
        if let Some(init) = &data.init {
            v.expr(&ctx, Scope::Module, init);
        }
    }
    for routine in &module.routines {
        v.routine(routine);
    }
    v.out
}

struct Validator<'m> {
    module: &'m ModuleIr,
    out: Vec<String>,
    /// Per parameter of the routine being validated: is it optional?
    /// (Conditional arguments may only reference optional parameters.)
    optional_params: Vec<bool>,
}

impl Validator<'_> {
    fn routine(&mut self, routine: &RoutineIr) {
        let scope = Scope::Routine {
            params: routine.params.len(),
            slots: routine.slots.len(),
        };
        self.optional_params = routine
            .params
            .iter()
            .map(|p| matches!(p.optionality, Optionality::Optional { .. }))
            .collect();
        let name = &routine.name.display;
        for slot in &routine.slots {
            let ctx = format!("routine '{}', slot '{}'", name, slot.name.display);
            for dim in &slot.dims {
                self.expr(&ctx, scope, dim);
            }
            if let Some(init) = &slot.init {
                self.expr(&ctx, scope, init);
            }
        }
        self.body(name, "body", scope, &routine.body);
        if let Some(backward) = &routine.backward {
            self.body(name, "backward", scope, backward);
        }
        if let Some(handler) = &routine.error_handler {
            let ctx = format!("routine '{name}', error filter");
            for filter in &handler.filter {
                self.expr(&ctx, scope, filter);
            }
            self.body(name, "error", scope, &handler.body);
        }
        if let Some(undo) = &routine.undo {
            self.body(name, "undo", scope, undo);
        }
    }

    fn body(&mut self, routine: &str, section: &str, scope: Scope, body: &Body) {
        let len = body.instrs.len();
        for (pc, instr) in body.instrs.iter().enumerate() {
            let ctx = format!("routine '{routine}', {section} pc {pc}");
            match &instr.kind {
                InstrKind::Assign { place, value } => {
                    self.place(&ctx, scope, place);
                    self.expr(&ctx, scope, value);
                }
                InstrKind::CallProcedure { callee, args } => {
                    self.callee(&ctx, callee);
                    self.args(&ctx, scope, args);
                }
                InstrKind::Motion(motion) => {
                    if let Some(via) = &motion.via {
                        self.expr(&ctx, scope, via);
                    }
                    self.expr(&ctx, scope, &motion.target);
                    self.expr(&ctx, scope, &motion.speed);
                    self.expr(&ctx, scope, &motion.zone);
                    if let Some(tool) = &motion.tool {
                        self.expr(&ctx, scope, tool);
                    }
                    if let Some(wobj) = &motion.workobject {
                        self.expr(&ctx, scope, wobj);
                    }
                    self.args(&ctx, scope, &motion.extras);
                }
                InstrKind::SetSignal { signal, value } => {
                    self.expr(&ctx, scope, signal);
                    self.expr(&ctx, scope, value);
                }
                InstrKind::InvertSignal { signal } => self.expr(&ctx, scope, signal),
                InstrKind::WaitSignal {
                    signal,
                    expected,
                    extras,
                } => {
                    self.expr(&ctx, scope, signal);
                    self.expr(&ctx, scope, expected);
                    self.args(&ctx, scope, extras);
                }
                InstrKind::WaitTime { seconds, extras } => {
                    self.expr(&ctx, scope, seconds);
                    self.args(&ctx, scope, extras);
                }
                InstrKind::Jump { to } => self.jump(&ctx, *to, len),
                InstrKind::JumpIfNot { cond, to } => {
                    self.expr(&ctx, scope, cond);
                    self.jump(&ctx, *to, len);
                }
                InstrKind::Return { value } => {
                    if let Some(value) = value {
                        self.expr(&ctx, scope, value);
                    }
                }
                InstrKind::RaiseError { code } => {
                    if let Some(code) = code {
                        self.expr(&ctx, scope, code);
                    }
                }
                InstrKind::RetryFailed | InstrKind::SkipFailed | InstrKind::ExitProgram => {}
                InstrKind::BindInterrupt { interrupt, handler } => {
                    self.place(&ctx, scope, interrupt);
                    self.callee(&ctx, handler);
                }
            }
        }
    }

    fn jump(&mut self, ctx: &str, to: usize, len: usize) {
        // `to == len` is the legal "end of body" pc.
        if to > len {
            self.out.push(format!(
                "{ctx}: jump target {to} out of bounds (body length {len})"
            ));
        }
    }

    fn expr(&mut self, ctx: &str, scope: Scope, expr: &ExprIr) {
        match expr {
            ExprIr::Lit { .. } => {}
            ExprIr::Load { place } => self.place(ctx, scope, place),
            ExprIr::Unary { operand, .. } => self.expr(ctx, scope, operand),
            ExprIr::Binary { lhs, rhs, .. } => {
                self.expr(ctx, scope, lhs);
                self.expr(ctx, scope, rhs);
            }
            ExprIr::Aggregate { items, .. } => {
                for item in items {
                    self.expr(ctx, scope, item);
                }
            }
            ExprIr::CallFunction { callee, args, .. } => {
                self.callee(ctx, callee);
                self.args(ctx, scope, args);
            }
        }
    }

    fn args(&mut self, ctx: &str, scope: Scope, args: &[ArgIr]) {
        for arg in args {
            match arg {
                ArgIr::Positional(expr) => self.expr(ctx, scope, expr),
                ArgIr::Named { value, .. } => {
                    if let Some(value) = value {
                        self.expr(ctx, scope, value);
                    }
                }
                ArgIr::Conditional { param, .. } => match scope {
                    Scope::Module => self.out.push(format!(
                        "{ctx}: conditional argument references p{param} at module scope"
                    )),
                    Scope::Routine { params, .. } => {
                        if *param >= params {
                            self.out.push(format!(
                                "{ctx}: conditional argument param index {param} out of range \
                                 ({params})"
                            ));
                        } else if !self.optional_params.get(*param).copied().unwrap_or(false) {
                            self.out.push(format!(
                                "{ctx}: conditional argument references p{param}, which is \
                                 not an optional parameter"
                            ));
                        }
                    }
                },
            }
        }
    }

    fn place(&mut self, ctx: &str, scope: Scope, place: &Place) {
        match (&place.base, scope) {
            (SlotRef::Param(index), Scope::Routine { params, .. }) => {
                if *index >= params {
                    self.out.push(format!(
                        "{ctx}: param index {index} out of range ({params})"
                    ));
                }
            }
            (SlotRef::Slot(index), Scope::Routine { slots, .. }) => {
                if *index >= slots {
                    self.out
                        .push(format!("{ctx}: slot index {index} out of range ({slots})"));
                }
            }
            (SlotRef::Param(index), Scope::Module) => {
                self.out
                    .push(format!("{ctx}: param reference p{index} at module scope"));
            }
            (SlotRef::Slot(index), Scope::Module) => {
                self.out
                    .push(format!("{ctx}: slot reference s{index} at module scope"));
            }
            (SlotRef::ModuleData(index), _) => {
                let len = self.module.data.len();
                if *index >= len {
                    self.out.push(format!(
                        "{ctx}: module-data index {index} out of range ({len})"
                    ));
                }
            }
            (SlotRef::External(_), _) => {}
        }
        for projection in &place.projections {
            if let Projection::Index(indices) = projection {
                for index in indices {
                    self.expr(ctx, scope, index);
                }
            }
        }
    }

    fn callee(&mut self, ctx: &str, callee: &Callee) {
        if let Callee::Routine(index) = callee {
            let len = self.module.routines.len();
            if *index >= len {
                self.out
                    .push(format!("{ctx}: routine index {index} out of range ({len})"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::validate;
    use crate::ir::{
        Body, Callee, ExprIr, Instr, InstrKind, LitIr, ModuleIr, Name, Place, RoutineIr,
        RoutineKindIr, SlotRef, Span, TypeRef,
    };

    fn name(text: &str) -> Name {
        Name::new(text.to_lowercase(), text)
    }

    fn lit(n: f64) -> ExprIr {
        ExprIr::Lit {
            value: LitIr::Num(n),
            span: Span::default(),
        }
    }

    fn module_with_body(instrs: Vec<InstrKind>) -> ModuleIr {
        ModuleIr {
            name: name("m"),
            attributes: vec![],
            aliases: vec![],
            records: vec![],
            data: vec![],
            routines: vec![RoutineIr {
                name: name("main"),
                local: false,
                kind: RoutineKindIr::Procedure,
                params: vec![],
                slots: vec![],
                body: Body {
                    instrs: instrs
                        .into_iter()
                        .map(|kind| Instr {
                            kind,
                            span: Span::default(),
                        })
                        .collect(),
                },
                backward: None,
                error_handler: None,
                undo: None,
                span: Span::default(),
            }],
            span: Span::default(),
        }
    }

    #[test]
    fn sound_module_validates_clean() {
        let module = module_with_body(vec![
            InstrKind::JumpIfNot {
                cond: lit(1.0),
                to: 2,
            },
            InstrKind::CallProcedure {
                callee: Callee::Routine(0),
                args: vec![],
            },
            InstrKind::Return { value: None },
        ]);
        assert_eq!(validate(&module), Vec::<String>::new());
    }

    #[test]
    fn jump_to_end_is_legal_but_past_end_is_not() {
        let ok = module_with_body(vec![InstrKind::Jump { to: 1 }]);
        assert!(validate(&ok).is_empty());
        let bad = module_with_body(vec![InstrKind::Jump { to: 2 }]);
        let violations = validate(&bad);
        assert_eq!(violations.len(), 1);
        assert!(violations[0].contains("jump target 2 out of bounds"));
    }

    #[test]
    fn out_of_range_indices_are_reported() {
        let module = module_with_body(vec![
            InstrKind::Assign {
                place: Place {
                    base: SlotRef::Slot(5),
                    projections: vec![],
                    span: Span::default(),
                },
                value: ExprIr::Load {
                    place: Place {
                        base: SlotRef::ModuleData(3),
                        projections: vec![],
                        span: Span::default(),
                    },
                },
            },
            InstrKind::CallProcedure {
                callee: Callee::Routine(9),
                args: vec![],
            },
        ]);
        let violations = validate(&module);
        assert_eq!(violations.len(), 3);
        assert!(violations[0].contains("slot index 5"));
        assert!(violations[1].contains("module-data index 3"));
        assert!(violations[2].contains("routine index 9"));
    }

    #[test]
    fn module_scope_rejects_routine_references() {
        let mut module = module_with_body(vec![]);
        module.data.push(crate::ir::DataIr {
            name: name("x"),
            local: false,
            task: false,
            storage: crate::ir::Storage::Variable,
            ty: TypeRef::Num,
            dims: vec![],
            init: Some(ExprIr::Load {
                place: Place {
                    base: SlotRef::Param(0),
                    projections: vec![],
                    span: Span::default(),
                },
            }),
            span: Span::default(),
        });
        let violations = validate(&module);
        assert_eq!(violations.len(), 1);
        assert!(violations[0].contains("param reference p0 at module scope"));
    }

    fn param(text: &str, optionality: crate::ir::Optionality) -> crate::ir::ParamIr {
        crate::ir::ParamIr {
            name: name(text),
            ty: TypeRef::Num,
            mode: crate::ir::PassMode::ByValue,
            optionality,
            dims: None,
            span: Span::default(),
        }
    }

    #[test]
    fn conditional_arguments_must_reference_optional_params() {
        let call = |p: usize| InstrKind::CallProcedure {
            callee: Callee::External(name("callee")),
            args: vec![crate::ir::ArgIr::Conditional {
                name: name("opt"),
                param: p,
                span: Span::default(),
            }],
        };
        let mut module = module_with_body(vec![call(1), call(0), call(7)]);
        module.routines[0].params = vec![
            param("req", crate::ir::Optionality::Required),
            param("opt", crate::ir::Optionality::Optional { group: 0 }),
        ];
        let violations = validate(&module);
        assert_eq!(violations.len(), 2, "{violations:?}");
        assert!(violations[0].contains("p0, which is not an optional parameter"));
        assert!(violations[1].contains("param index 7 out of range"));
    }
}
