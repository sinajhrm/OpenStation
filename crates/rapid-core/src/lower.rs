//! AST → `program-ir` lowering (ADR-006 in `docs/decisions.md`).
//!
//! Structured statements become flat, pc-indexed instruction arrays
//! (`Jump` / `JumpIfNot` + fallthrough); names resolve to indices where the
//! module declares them and stay symbolic (`External`) where it does not,
//! mirroring the single-module scope policy (A9). Recognized instructions
//! lower to the neutral first-class nodes (motion, signal I/O, waits) with
//! their verified signatures; everything else becomes `CallProcedure`.
//!
//! Lowering is **total** — it never panics — and it refuses to produce IR for
//! a module whose AST contains recovery (`Error`) nodes or whose recognized
//! instructions have the wrong shape: every refusal is a [`Diagnostic`].
//! Run the parser and checker first; lowering re-checks only what it cannot
//! proceed without (label existence, assignable targets, instruction shapes).

use crate::ast::{
    AliasDecl, Arg, BinOp, DataDecl, DataKind, Decl, Expr, Ident, Module, Param, ParamGroup,
    ParamMode, RecordDecl, RoutineDecl, RoutineKind, Stmt, TestCase, UnOp,
};
use crate::diag::{Diagnostic, Severity};
use crate::lexer::{Span, fold_ident};
use program_ir::ir;
use std::collections::{HashMap, HashSet};

/// What lowering produced.
#[derive(Debug)]
pub struct LowerOutcome {
    /// The lowered module; `None` when any error diagnostic was produced.
    pub module: Option<ir::ModuleIr>,
    /// Problems found while lowering (all errors in v1).
    pub diagnostics: Vec<Diagnostic>,
}

/// Lower a parsed module to IR. Total: never panics on any AST, including
/// recovered ones (those are refused with diagnostics, not silently dropped).
///
/// Runs on a thread with a large stack (`crate::stack`): lowering recurses
/// once per level of nesting, and the parser lets through more levels than
/// a default thread stack holds in an unoptimised build.
#[must_use]
pub fn lower_module(module: &Module) -> LowerOutcome {
    crate::stack::on_big_stack("rapid-lower", || lower_here(module)).unwrap_or_else(|| {
        LowerOutcome {
            module: None,
            diagnostics: vec![Diagnostic::error(
                Span { start: 0, end: 0 },
                "internal lowering error: lowering stopped on this file — please report it as \
                 an OpenStation bug",
            )],
        }
    })
}

fn lower_here(module: &Module) -> LowerOutcome {
    let mut lowerer = Lowerer::new(module);
    let lowered = lowerer.module();
    let ok = lowerer.diags.iter().all(|d| d.severity != Severity::Error);
    LowerOutcome {
        module: if ok { Some(lowered) } else { None },
        diagnostics: lowerer.diags,
    }
}

/// Jump-target placeholder, patched before a body is returned. The validator
/// would flag any survivor as out of bounds, so none can slip through tests.
const PATCH: ir::Pc = usize::MAX;

/// Verified required-parameter names of the recognized instructions, in
/// order (`docs/decisions.md`, "Instruction signatures", 3HAC16581-1 rev J).
/// A named required argument must use the name at its position (§3.11).
const MOVE_PARAMS: &[&str] = &["ToPoint", "Speed", "Zone", "Tool"];
const MOVEC_PARAMS: &[&str] = &["CirPoint", "ToPoint", "Speed", "Zone", "Tool"];
const MOVEABSJ_PARAMS: &[&str] = &["ToJointPos", "Speed", "Zone", "Tool"];
const SIGNAL_PARAMS: &[&str] = &["Signal"];
const WAIT_SIGNAL_PARAMS: &[&str] = &["Signal", "Value"];
const WAIT_TIME_PARAMS: &[&str] = &["Time"];

/// Identity key: RAPID identifiers are case-insensitive (kernel §2.3).
fn key(ident: &Ident) -> String {
    fold_ident(&ident.text)
}

fn name_of(ident: &Ident) -> ir::Name {
    ir::Name::new(key(ident), ident.text.clone())
}

fn sp(span: Span) -> ir::Span {
    ir::Span::new(span.start, span.end)
}

fn type_ref(ty: &Ident) -> ir::TypeRef {
    match key(ty).as_str() {
        "num" => ir::TypeRef::Num,
        "bool" => ir::TypeRef::Bool,
        "string" => ir::TypeRef::Str,
        "switch" => ir::TypeRef::Flag,
        other => ir::TypeRef::Named(other.to_owned()),
    }
}

fn storage_of(kind: DataKind) -> ir::Storage {
    match kind {
        DataKind::Var => ir::Storage::Variable,
        DataKind::Pers => ir::Storage::Persistent,
        DataKind::Const => ir::Storage::Constant,
    }
}

struct Lowerer<'m> {
    ast: &'m Module,
    /// Module-data name → index into the lowered `data` vector.
    data_index: HashMap<String, usize>,
    /// Routine name → index into the lowered `routines` vector.
    routine_index: HashMap<String, usize>,
    diags: Vec<Diagnostic>,
}

impl<'m> Lowerer<'m> {
    fn new(ast: &'m Module) -> Self {
        // Index data and routines up front: calls and references may point
        // forward. First declaration wins on duplicates (the checker flags
        // them; lowering just needs determinism).
        let mut data_index = HashMap::new();
        let mut routine_index = HashMap::new();
        let mut data_n = 0;
        let mut routine_n = 0;
        for decl in &ast.decls {
            match decl {
                Decl::Data(d) => {
                    data_index.entry(key(&d.name)).or_insert(data_n);
                    data_n += 1;
                }
                Decl::Routine(r) => {
                    routine_index.entry(key(&r.name)).or_insert(routine_n);
                    routine_n += 1;
                }
                Decl::Record(_) | Decl::Alias(_) | Decl::Error(_) => {}
            }
        }
        Self {
            ast,
            data_index,
            routine_index,
            diags: Vec::new(),
        }
    }

    fn module(&mut self) -> ir::ModuleIr {
        let mut aliases = Vec::new();
        let mut records = Vec::new();
        let mut data = Vec::new();
        let mut routines = Vec::new();
        for decl in &self.ast.decls {
            match decl {
                Decl::Data(d) => {
                    let lowered = self.data_decl(d);
                    data.push(lowered);
                }
                Decl::Alias(a) => aliases.push(alias_decl(a)),
                Decl::Record(r) => records.push(record_decl(r)),
                Decl::Routine(r) => {
                    let lowered = self.routine(r);
                    routines.push(lowered);
                }
                Decl::Error(span) => self.diags.push(Diagnostic::error(
                    *span,
                    "cannot lower: a declaration did not parse (fix the syntax errors first)",
                )),
            }
        }
        ir::ModuleIr {
            name: name_of(&self.ast.name),
            attributes: self.ast.attributes.iter().map(key).collect(),
            aliases,
            records,
            data,
            routines,
            span: sp(self.ast.span),
        }
    }

    fn data_decl(&mut self, d: &DataDecl) -> ir::DataIr {
        // Module-level expressions lower with no routine bindings in scope.
        let mut cx = Cx::module_scope(self);
        let dims = d.dims.iter().map(|e| cx.expr(e)).collect();
        let init = d.init.as_ref().map(|e| cx.expr(e));
        ir::DataIr {
            name: name_of(&d.name),
            local: d.local,
            task: d.task,
            storage: storage_of(d.kind),
            ty: type_ref(&d.ty),
            dims,
            init,
            span: sp(d.span),
        }
    }

    fn routine(&mut self, r: &RoutineDecl) -> ir::RoutineIr {
        let kind = match &r.kind {
            RoutineKind::Proc => ir::RoutineKindIr::Procedure,
            RoutineKind::Func { ret } => ir::RoutineKindIr::Function(type_ref(ret)),
            RoutineKind::Trap => ir::RoutineKindIr::EventHandler,
        };
        // Parameters: required stay positional; each `\a | b` group shares an
        // exclusivity id. IN parameters pass by value (copy; A11), VAR / PERS /
        // INOUT by reference.
        let mut params = Vec::new();
        let mut group_n = 0u32;
        for group in &r.params {
            match group {
                ParamGroup::Required(p) => {
                    params.push(lower_param(p, ir::Optionality::Required));
                }
                ParamGroup::Optional(alternatives) => {
                    group_n += 1;
                    for p in alternatives {
                        params.push(lower_param(p, ir::Optionality::Optional { group: group_n }));
                    }
                }
            }
        }

        let mut cx = Cx::routine_scope(self, &params, r);

        // Labels are section-scoped pc spaces (A12); collect each section's
        // names up front so a cross-section GOTO gets the honest message.
        let body_labels = collect_labels(&r.body);
        let backward_labels = r
            .backward
            .as_deref()
            .map(collect_labels)
            .unwrap_or_default();
        let error_labels = r
            .error
            .as_ref()
            .map(|(_, stmts)| collect_labels(stmts))
            .unwrap_or_default();
        let undo_labels = r.undo.as_deref().map(collect_labels).unwrap_or_default();
        let all_labels: HashSet<String> = body_labels
            .iter()
            .chain(&backward_labels)
            .chain(&error_labels)
            .chain(&undo_labels)
            .cloned()
            .collect();

        let body = cx.section(&r.body, &all_labels);
        let backward = r
            .backward
            .as_ref()
            .map(|stmts| cx.section(stmts, &all_labels));
        let error_handler = r.error.as_ref().map(|(filter, stmts)| {
            let filter = filter.iter().map(|e| cx.expr(e)).collect();
            let body = cx.section(stmts, &all_labels);
            ir::ErrorHandlerIr {
                filter,
                body,
                span: sp(r.span),
            }
        });
        let undo = r.undo.as_ref().map(|stmts| cx.section(stmts, &all_labels));
        let slots = cx.slots;

        ir::RoutineIr {
            name: name_of(&r.name),
            local: r.local,
            kind,
            params,
            slots,
            body,
            backward,
            error_handler,
            undo,
            span: sp(r.span),
        }
    }
}

fn lower_param(p: &Param, optionality: ir::Optionality) -> ir::ParamIr {
    let mode = match p.mode {
        // VERIFIED (A11; kernel 3HAC098388-001 rev C §5.2, §2.21): "An in
        // parameter is initialized with the value of the argument … may be
        // used (for example assigned a new value) as an ordinary routine
        // variable" — a by-value copy the caller never sees. "A var, pers,
        // inout, or ref parameter is used as an alias for the argument".
        None => ir::PassMode::ByValue,
        Some(ParamMode::Var | ParamMode::Pers | ParamMode::Inout) => ir::PassMode::ByRef,
    };
    ir::ParamIr {
        name: name_of(&p.name),
        ty: type_ref(&p.ty),
        mode,
        optionality,
        dims: p.dims,
        span: sp(p.span),
    }
}

fn alias_decl(a: &AliasDecl) -> ir::AliasIr {
    ir::AliasIr {
        name: name_of(&a.name),
        local: a.local,
        target: type_ref(&a.base),
        span: sp(a.span),
    }
}

fn record_decl(r: &RecordDecl) -> ir::RecordIr {
    ir::RecordIr {
        name: name_of(&r.name),
        local: r.local,
        components: r
            .components
            .iter()
            .map(|(ty, name, span)| ir::ComponentIr {
                ty: type_ref(ty),
                name: name_of(name),
                span: sp(*span),
            })
            .collect(),
        span: sp(r.span),
    }
}

/// Collect every label name in a statement list, recursing into nested blocks
/// (they share the section's flat pc space).
fn collect_labels(stmts: &[Stmt]) -> HashSet<String> {
    fn walk(stmts: &[Stmt], out: &mut HashSet<String>) {
        for stmt in stmts {
            match stmt {
                Stmt::Label { name, .. } => {
                    out.insert(key(name));
                }
                Stmt::If {
                    arms, else_body, ..
                } => {
                    for (_, body) in arms {
                        walk(body, out);
                    }
                    if let Some(body) = else_body {
                        walk(body, out);
                    }
                }
                Stmt::While { body, .. } | Stmt::For { body, .. } => walk(body, out),
                Stmt::Test { cases, default, .. } => {
                    for case in cases {
                        walk(&case.body, out);
                    }
                    if let Some(body) = default {
                        walk(body, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = HashSet::new();
    walk(stmts, &mut out);
    out
}

/// Expression/statement lowering context: module indices, the routine's
/// bindings (params + locals + active FOR counters) and its growing slot
/// table. Module-level expressions use an empty binding set.
struct Cx<'l> {
    data_index: &'l HashMap<String, usize>,
    routine_index: &'l HashMap<String, usize>,
    diags: &'l mut Vec<Diagnostic>,
    slots: Vec<ir::SlotIr>,
    bindings: HashMap<String, ir::SlotRef>,
    temp_n: usize,
    /// Per parameter of the routine being lowered: is it optional? Empty at
    /// module scope. (Conditional arguments reference optional ones only.)
    optional_params: Vec<bool>,
    /// Enclosing WHILE/FOR loops, innermost last: the BREAK / CONTINUE
    /// jumps waiting for their targets.
    loops: Vec<LoopPatches>,
}

/// Pending jumps of one enclosing loop: BREAK → the loop's end (§4.8),
/// CONTINUE → its next-iteration point (§4.9).
#[derive(Default)]
struct LoopPatches {
    breaks: Vec<ir::Pc>,
    continues: Vec<ir::Pc>,
}

/// One section (body / BACKWARD / ERROR / UNDO) being emitted: its flat
/// instruction array plus the label/GOTO bookkeeping for backpatching.
struct Section {
    instrs: Vec<ir::Instr>,
    labels: HashMap<String, ir::Pc>,
    gotos: Vec<(String, ir::Pc, Span, String)>,
}

impl<'l> Cx<'l> {
    fn module_scope(lowerer: &'l mut Lowerer<'_>) -> Self {
        Self {
            data_index: &lowerer.data_index,
            routine_index: &lowerer.routine_index,
            diags: &mut lowerer.diags,
            slots: Vec::new(),
            bindings: HashMap::new(),
            temp_n: 0,
            optional_params: Vec::new(),
            loops: Vec::new(),
        }
    }

    fn routine_scope(
        lowerer: &'l mut Lowerer<'_>,
        params: &[ir::ParamIr],
        r: &RoutineDecl,
    ) -> Self {
        let mut bindings = HashMap::new();
        for (i, param) in params.iter().enumerate() {
            bindings
                .entry(param.name.identity.clone())
                .or_insert(ir::SlotRef::Param(i));
        }
        let mut cx = Self {
            data_index: &lowerer.data_index,
            routine_index: &lowerer.routine_index,
            diags: &mut lowerer.diags,
            slots: Vec::new(),
            bindings,
            temp_n: 0,
            optional_params: params
                .iter()
                .map(|p| matches!(p.optionality, ir::Optionality::Optional { .. }))
                .collect(),
            loops: Vec::new(),
        };
        for local in &r.locals {
            let dims = local.dims.iter().map(|e| cx.expr(e)).collect();
            let init = local.init.as_ref().map(|e| cx.expr(e));
            let index = cx.slots.len();
            cx.slots.push(ir::SlotIr {
                name: name_of(&local.name),
                storage: storage_of(local.kind),
                ty: type_ref(&local.ty),
                dims,
                init,
                origin: ir::SlotOrigin::Declared,
                span: sp(local.span),
            });
            // Params and locals share the routine scope (A9); locals shadow
            // same-named params deterministically.
            cx.bindings
                .insert(key(&local.name), ir::SlotRef::Slot(index));
        }
        cx
    }

    // ------------------------------------------------------------------
    // Sections and statements
    // ------------------------------------------------------------------

    fn section(&mut self, stmts: &[Stmt], routine_labels: &HashSet<String>) -> ir::Body {
        let mut sec = Section {
            instrs: Vec::new(),
            labels: HashMap::new(),
            gotos: Vec::new(),
        };
        for stmt in stmts {
            self.stmt(&mut sec, stmt);
        }
        // Backpatch GOTOs. VERIFIED (A12, as a corollary of kernel §4.7: "A
        // goto statement may not transfer control into a statement list"):
        // a GOTO and its label lie in the same routine section — each
        // section is its own pc space, so a cross-section target does not
        // exist here.
        for (label, pc, span, display) in &sec.gotos {
            let target = sec.labels.get(label).copied();
            let Some(instr) = sec.instrs.get_mut(*pc) else {
                self.diags.push(Diagnostic::error(
                    *span,
                    "internal lowering error: GOTO instruction index out of range",
                ));
                continue;
            };
            match target {
                Some(target) => {
                    if let ir::InstrKind::Jump { to } = &mut instr.kind {
                        *to = target;
                    }
                }
                None if routine_labels.contains(label) => self.diags.push(Diagnostic::error(
                    *span,
                    format!(
                        "GOTO '{display}' targets a label in a different routine section \
                         (body, BACKWARD, ERROR and UNDO are separate statement lists; \
                         kernel §4.7)"
                    ),
                )),
                None => self.diags.push(Diagnostic::error(
                    *span,
                    format!("GOTO '{display}' targets a label this routine does not declare"),
                )),
            }
        }
        ir::Body { instrs: sec.instrs }
    }

    fn emit(&mut self, sec: &mut Section, kind: ir::InstrKind, span: Span) -> ir::Pc {
        sec.instrs.push(ir::Instr {
            kind,
            span: sp(span),
        });
        sec.instrs.len() - 1
    }

    fn patch_jump(&mut self, sec: &mut Section, pc: ir::Pc, to: ir::Pc) {
        let Some(instr) = sec.instrs.get_mut(pc) else {
            self.diags.push(Diagnostic::error(
                Span { start: 0, end: 0 },
                "internal lowering error: jump patch index out of range",
            ));
            return;
        };
        match &mut instr.kind {
            ir::InstrKind::Jump { to: slot } | ir::InstrKind::JumpIfNot { to: slot, .. } => {
                *slot = to;
            }
            _ => self.diags.push(Diagnostic::error(
                Span { start: 0, end: 0 },
                "internal lowering error: patch target is not a jump",
            )),
        }
    }

    fn stmt(&mut self, sec: &mut Section, stmt: &Stmt) {
        match stmt {
            Stmt::Assign {
                target,
                value,
                span,
            } => {
                let value = self.expr(value);
                match self.place(target) {
                    Some(place) => {
                        self.emit(sec, ir::InstrKind::Assign { place, value }, *span);
                    }
                    None => self.diags.push(Diagnostic::error(
                        target.span(),
                        "assignment target is not a variable, element or component",
                    )),
                }
            }
            Stmt::Call { name, args, span } => self.call_stmt(sec, name, args, *span),
            Stmt::If {
                arms,
                else_body,
                span,
                ..
            } => self.lower_if(sec, arms, else_body.as_deref(), *span),
            Stmt::While { cond, body, span } => self.lower_while(sec, cond, body, *span),
            Stmt::For {
                var,
                from,
                to,
                step,
                body,
                span,
            } => self.lower_for(sec, var, from, to, step.as_ref(), body, *span),
            Stmt::Test {
                subject,
                cases,
                default,
                span,
            } => self.lower_test(sec, subject, cases, default.as_deref(), *span),
            Stmt::Goto { label, span } => {
                let pc = self.emit(sec, ir::InstrKind::Jump { to: PATCH }, *span);
                sec.gotos.push((key(label), pc, *span, label.text.clone()));
            }
            Stmt::Label { name, span: _ } => {
                // First declaration wins; the checker owns duplicate-label
                // diagnostics. A label emits no instruction.
                sec.labels.entry(key(name)).or_insert(sec.instrs.len());
            }
            Stmt::Return { value, span } => {
                let value = value.as_ref().map(|e| self.expr(e));
                self.emit(sec, ir::InstrKind::Return { value }, *span);
            }
            Stmt::Raise { error, span } => {
                let code = error.as_ref().map(|e| self.expr(e));
                self.emit(sec, ir::InstrKind::RaiseError { code }, *span);
            }
            Stmt::Retry { span } => {
                self.emit(sec, ir::InstrKind::RetryFailed, *span);
            }
            Stmt::TryNext { span } => {
                self.emit(sec, ir::InstrKind::SkipFailed, *span);
            }
            Stmt::Exit { span } => {
                self.emit(sec, ir::InstrKind::ExitProgram, *span);
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                let is_break = matches!(stmt, Stmt::Break { .. });
                if self.loops.is_empty() {
                    // No target exists; the checker reports this too (§4.8/§4.9).
                    let word = if is_break { "BREAK" } else { "CONTINUE" };
                    self.diags.push(Diagnostic::error(
                        *span,
                        format!("{word} is only allowed inside a WHILE or FOR loop"),
                    ));
                } else {
                    let pc = self.emit(sec, ir::InstrKind::Jump { to: PATCH }, *span);
                    if let Some(patches) = self.loops.last_mut() {
                        if is_break {
                            patches.breaks.push(pc);
                        } else {
                            patches.continues.push(pc);
                        }
                    }
                }
            }
            Stmt::Connect {
                interrupt,
                trap,
                span,
            } => match self.place(interrupt) {
                Some(place) => {
                    let handler = self.callee(trap);
                    self.emit(
                        sec,
                        ir::InstrKind::BindInterrupt {
                            interrupt: place,
                            handler,
                        },
                        *span,
                    );
                }
                None => self.diags.push(Diagnostic::error(
                    interrupt.span(),
                    "CONNECT target is not a variable, element or component",
                )),
            },
            Stmt::Error { span } => self.diags.push(Diagnostic::error(
                *span,
                "cannot lower: a statement did not parse (fix the syntax errors first)",
            )),
        }
    }

    fn lower_if(
        &mut self,
        sec: &mut Section,
        arms: &[(Expr, Vec<Stmt>)],
        else_body: Option<&[Stmt]>,
        span: Span,
    ) {
        let mut exits = Vec::new();
        let last = arms.len().saturating_sub(1);
        for (i, (cond, body)) in arms.iter().enumerate() {
            let cond = self.expr(cond);
            let skip = self.emit(sec, ir::InstrKind::JumpIfNot { cond, to: PATCH }, span);
            for stmt in body {
                self.stmt(sec, stmt);
            }
            if i != last || else_body.is_some() {
                exits.push(self.emit(sec, ir::InstrKind::Jump { to: PATCH }, span));
            }
            let next = sec.instrs.len();
            self.patch_jump(sec, skip, next);
        }
        if let Some(body) = else_body {
            for stmt in body {
                self.stmt(sec, stmt);
            }
        }
        let end = sec.instrs.len();
        for exit in exits {
            self.patch_jump(sec, exit, end);
        }
    }

    fn lower_while(&mut self, sec: &mut Section, cond: &Expr, body: &[Stmt], span: Span) {
        let head = sec.instrs.len();
        let cond = self.expr(cond);
        let exit = self.emit(sec, ir::InstrKind::JumpIfNot { cond, to: PATCH }, span);
        let patches = self.loop_body(sec, body);
        self.emit(sec, ir::InstrKind::Jump { to: head }, span);
        let end = sec.instrs.len();
        self.patch_jump(sec, exit, end);
        // CONTINUE re-evaluates the condition: the next iteration (§4.9).
        self.patch_loop(sec, patches, end, head);
    }

    /// Lower a loop body with a fresh BREAK / CONTINUE frame; returns the
    /// frame's pending jumps.
    fn loop_body(&mut self, sec: &mut Section, body: &[Stmt]) -> LoopPatches {
        self.loops.push(LoopPatches::default());
        for stmt in body {
            self.stmt(sec, stmt);
        }
        self.loops.pop().unwrap_or_default()
    }

    /// BREAK jumps leave the loop (§4.8); CONTINUE jumps go to `next`, the
    /// start of the next iteration (§4.9).
    fn patch_loop(&mut self, sec: &mut Section, patches: LoopPatches, end: ir::Pc, next: ir::Pc) {
        for pc in patches.breaks {
            self.patch_jump(sec, pc, end);
        }
        for pc in patches.continues {
            self.patch_jump(sec, pc, next);
        }
    }

    /// FOR lowering follows the verified execution steps (3HAC16581-1 rev J,
    /// p. 108–109; kernel §4.18): start/end/step evaluate once; an absent
    /// STEP defaults to 1, or −1 when the range is descending; the loop
    /// continues while the counter lies between start and end inclusive
    /// (either order); the counter then steps. The counter is a named slot
    /// that hides outer names inside the body.
    #[allow(clippy::too_many_arguments)]
    fn lower_for(
        &mut self,
        sec: &mut Section,
        var: &Ident,
        from: &Expr,
        to: &Expr,
        step: Option<&Expr>,
        body: &[Stmt],
        span: Span,
    ) {
        self.temp_n += 1;
        let n = self.temp_n;
        let counter = self.push_slot(
            name_of(var),
            ir::TypeRef::Num,
            ir::SlotOrigin::LoopCounter,
            var.span,
        );
        let s_start = self.push_temp(format!("$start{n}"), ir::TypeRef::Num, span);
        let s_end = self.push_temp(format!("$end{n}"), ir::TypeRef::Num, span);
        let s_step = self.push_temp(format!("$step{n}"), ir::TypeRef::Num, span);

        // Evaluate bounds once, before the counter binding shadows anything
        // the bound expressions might reference.
        let from_ir = self.expr(from);
        let to_ir = self.expr(to);
        let step_ir = step.map(|e| self.expr(e));

        self.emit(sec, assign_slot(counter, from_ir, var.span), span);
        self.emit(
            sec,
            assign_slot(s_start, load_slot(counter, var.span), span),
            span,
        );
        self.emit(sec, assign_slot(s_end, to_ir, to.span()), span);
        match step_ir {
            Some(step_ir) => {
                self.emit(sec, assign_slot(s_step, step_ir, span), span);
            }
            None => {
                self.emit(sec, assign_slot(s_step, num_lit(1.0, span), span), span);
                // Keep step = 1 unless start > end; then step = −1.
                let descending = bin(
                    ir::BinOpIr::Gt,
                    load_slot(s_start, span),
                    load_slot(s_end, span),
                    span,
                );
                let skip_to = sec.instrs.len() + 2;
                self.emit(
                    sec,
                    ir::InstrKind::JumpIfNot {
                        cond: descending,
                        to: skip_to,
                    },
                    span,
                );
                self.emit(sec, assign_slot(s_step, num_lit(-1.0, span), span), span);
            }
        }

        let head = sec.instrs.len();
        // (start <= i AND i <= end) OR (end <= i AND i <= start)
        let ascending = bin(
            ir::BinOpIr::And,
            bin(
                ir::BinOpIr::Le,
                load_slot(s_start, span),
                load_slot(counter, var.span),
                span,
            ),
            bin(
                ir::BinOpIr::Le,
                load_slot(counter, var.span),
                load_slot(s_end, span),
                span,
            ),
            span,
        );
        let descending = bin(
            ir::BinOpIr::And,
            bin(
                ir::BinOpIr::Le,
                load_slot(s_end, span),
                load_slot(counter, var.span),
                span,
            ),
            bin(
                ir::BinOpIr::Le,
                load_slot(counter, var.span),
                load_slot(s_start, span),
                span,
            ),
            span,
        );
        let in_range = bin(ir::BinOpIr::Or, ascending, descending, span);
        let exit = self.emit(
            sec,
            ir::InstrKind::JumpIfNot {
                cond: in_range,
                to: PATCH,
            },
            span,
        );

        // The counter hides outer names for the body only (VERIFIED §4.18:
        // "has the scope of the statement list", "hides any other object
        // with the same name").
        let shadow_key = key(var);
        let previous = self
            .bindings
            .insert(shadow_key.clone(), ir::SlotRef::Slot(counter));
        let patches = self.loop_body(sec, body);
        match previous {
            Some(previous) => {
                self.bindings.insert(shadow_key, previous);
            }
            None => {
                self.bindings.remove(&shadow_key);
            }
        }

        // CONTINUE lands on the counter update: the next iteration steps the
        // loop variable first (§4.9's own example runs `i = 4, 5` after
        // CONTINUE at `i > 3`).
        let next = sec.instrs.len();
        let increment = bin(
            ir::BinOpIr::Add,
            load_slot(counter, var.span),
            load_slot(s_step, span),
            span,
        );
        self.emit(sec, assign_slot(counter, increment, var.span), span);
        self.emit(sec, ir::InstrKind::Jump { to: head }, span);
        let end = sec.instrs.len();
        self.patch_jump(sec, exit, end);
        self.patch_loop(sec, patches, end, next);
    }

    /// TEST lowering. ASSUMPTION (A10, docs/decisions.md): the subject is
    /// evaluated exactly once — neither rev J (p. 549) nor the kernel manual
    /// (§4.20) states the evaluation count. VERIFIED (§4.20): "In case more
    /// than one test value fits the test expression only the first is
    /// recognized"; the default clause runs when no case fits.
    fn lower_test(
        &mut self,
        sec: &mut Section,
        subject: &Expr,
        cases: &[TestCase],
        default: Option<&[Stmt]>,
        span: Span,
    ) {
        self.temp_n += 1;
        let s_subject = self.push_temp(
            format!("$test{}", self.temp_n),
            ir::TypeRef::Unknown,
            subject.span(),
        );
        let subject_ir = self.expr(subject);
        self.emit(
            sec,
            assign_slot(s_subject, subject_ir, subject.span()),
            span,
        );

        let mut exits = Vec::new();
        let last = cases.len().saturating_sub(1);
        for (i, case) in cases.iter().enumerate() {
            let mut cond: Option<ir::ExprIr> = None;
            for value in &case.values {
                let value_span = value.span();
                let value_ir = self.expr(value);
                let eq = bin(
                    ir::BinOpIr::Eq,
                    load_slot(s_subject, subject.span()),
                    value_ir,
                    value_span,
                );
                cond = Some(match cond {
                    None => eq,
                    Some(prior) => bin(ir::BinOpIr::Or, prior, eq, value_span),
                });
            }
            // An empty CASE value list cannot parse; guard anyway (total).
            let cond = cond.unwrap_or_else(|| bool_lit(false, case.span));
            let skip = self.emit(sec, ir::InstrKind::JumpIfNot { cond, to: PATCH }, case.span);
            for stmt in &case.body {
                self.stmt(sec, stmt);
            }
            if i != last || default.is_some() {
                exits.push(self.emit(sec, ir::InstrKind::Jump { to: PATCH }, case.span));
            }
            let next = sec.instrs.len();
            self.patch_jump(sec, skip, next);
        }
        if let Some(body) = default {
            for stmt in body {
                self.stmt(sec, stmt);
            }
        }
        let end = sec.instrs.len();
        for exit in exits {
            self.patch_jump(sec, exit, end);
        }
    }

    // ------------------------------------------------------------------
    // Recognized instructions (verified signatures; docs/decisions.md)
    // ------------------------------------------------------------------

    fn call_stmt(&mut self, sec: &mut Section, name: &Ident, args: &[Arg], span: Span) {
        use ir::MotionKind as M;
        match key(name).as_str() {
            "movej" => self.lower_motion(sec, M::Joint, MOVE_PARAMS, name, args, span),
            "movel" => self.lower_motion(sec, M::Linear, MOVE_PARAMS, name, args, span),
            "movec" => self.lower_motion(sec, M::Circular, MOVEC_PARAMS, name, args, span),
            "moveabsj" => {
                self.lower_motion(sec, M::JointAbsolute, MOVEABSJ_PARAMS, name, args, span);
            }
            "set" => self.lower_set_signal(sec, name, args, Some(1.0), span),
            "reset" => self.lower_set_signal(sec, name, args, Some(0.0), span),
            "invertdo" => self.lower_set_signal(sec, name, args, None, span),
            "waitdi" | "waitdo" => self.lower_wait_signal(sec, name, args, span),
            "waittime" => self.lower_wait_time(sec, name, args, span),
            _ => {
                let callee = self.callee(name);
                let args = self.args(args);
                self.emit(sec, ir::InstrKind::CallProcedure { callee, args }, span);
            }
        }
    }

    /// Check a recognized instruction's required arguments against its
    /// verified parameter list: the count must match, and a named required
    /// argument (`Signal := do1`, kernel §4.6) must carry the name of the
    /// parameter at its position (§3.11: arguments bind in parameter
    /// order). On a mismatch it reports, lowers the call generically (so the
    /// arguments' own problems surface too) and returns `false`.
    fn required_shape(
        &mut self,
        sec: &mut Section,
        name: &Ident,
        args: &[Arg],
        params: &[&str],
        span: Span,
    ) -> bool {
        let required: Vec<&Arg> = args.iter().filter(|a| a.is_required()).collect();
        let mut ok = true;
        if required.len() != params.len() {
            self.diags.push(Diagnostic::error(
                span,
                format!(
                    "{} expects {} required argument{} ({}; 3HAC16581-1 rev J), found {}",
                    name.text,
                    params.len(),
                    if params.len() == 1 { "" } else { "s" },
                    params.join(", "),
                    required.len()
                ),
            ));
            ok = false;
        }
        for (arg, param) in required.iter().zip(params) {
            if let Arg::Named { name: arg_name, .. } = arg
                && !arg_name.eq_ignore_case(param)
            {
                self.diags.push(Diagnostic::error(
                    arg_name.span,
                    format!(
                        "{} expects its parameter {param} here, but this argument is named \
                         '{}' — required arguments bind in parameter order (kernel §3.11)",
                        name.text, arg_name.text
                    ),
                ));
                ok = false;
            }
        }
        if !ok {
            let callee = self.callee(name);
            let args = self.args(args);
            self.emit(sec, ir::InstrKind::CallProcedure { callee, args }, span);
        }
        ok
    }

    /// `MoveJ/MoveL/MoveAbsJ`: required `target speed zone tool`; `MoveC`:
    /// required `via target speed zone tool` — positional or named. `\WObj`
    /// fills the neutral work-object field; every other optional argument
    /// passes through as an extra in source order. Signatures verified:
    /// `docs/decisions.md`, "Instruction signatures".
    fn lower_motion(
        &mut self,
        sec: &mut Section,
        kind: ir::MotionKind,
        params: &[&str],
        name: &Ident,
        args: &[Arg],
        span: Span,
    ) {
        if !self.required_shape(sec, name, args, params, span) {
            return;
        }
        let has_via = matches!(kind, ir::MotionKind::Circular);
        let mut positionals = Vec::new();
        let mut workobject = None;
        let mut extras = Vec::new();
        for arg in args {
            match arg {
                Arg::Positional(expr) | Arg::Named { value: expr, .. } => {
                    positionals.push(self.expr(expr));
                }
                Arg::Conditional {
                    name: switch,
                    param,
                    span: arg_span,
                } => {
                    if key(switch) == "wobj" {
                        // The motion node's work object is unconditional;
                        // dropping it would move in the wrong frame.
                        self.diags.push(Diagnostic::error(
                            *arg_span,
                            "a conditional \\WObj ? … cannot be lowered yet — the motion \
                             node has no conditional work object; pass \\WObj:=… explicitly \
                             (for example under IF Present(…))",
                        ));
                    } else {
                        extras.push(self.conditional_arg(switch, param, *arg_span));
                    }
                }
                Arg::Switch {
                    name: switch,
                    value,
                    span: arg_span,
                } => {
                    if key(switch) == "wobj" {
                        match value {
                            Some(value) if workobject.is_none() => {
                                workobject = Some(self.expr(value));
                            }
                            Some(_) => self
                                .diags
                                .push(Diagnostic::error(*arg_span, "\\WObj given more than once")),
                            None => self.diags.push(Diagnostic::error(
                                *arg_span,
                                "\\WObj requires a value (\\WObj:=<work object>)",
                            )),
                        }
                    } else {
                        extras.push(self.switch_arg(switch, value.as_ref(), *arg_span));
                    }
                }
            }
        }
        let mut it = positionals.into_iter();
        let via = if has_via { it.next() } else { None };
        let (Some(target), Some(speed), Some(zone), Some(tool)) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            self.diags.push(Diagnostic::error(
                span,
                "internal lowering error: motion argument extraction",
            ));
            return;
        };
        if has_via && via.is_none() {
            self.diags.push(Diagnostic::error(
                span,
                "internal lowering error: motion via-point extraction",
            ));
            return;
        }
        self.emit(
            sec,
            ir::InstrKind::Motion(Box::new(ir::MotionIr {
                kind,
                via,
                target,
                speed,
                zone,
                tool: Some(tool),
                workobject,
                extras,
            })),
            span,
        );
    }

    /// `Set Signal` → drive to 1; `Reset Signal` → drive to 0;
    /// `InvertDO Signal` (`value: None`) → invert. Exactly one required
    /// argument and no optional ones (verified signatures).
    fn lower_set_signal(
        &mut self,
        sec: &mut Section,
        name: &Ident,
        args: &[Arg],
        value: Option<f64>,
        span: Span,
    ) {
        if let Some(extra) = args.iter().find(|a| !a.is_required()) {
            self.diags.push(Diagnostic::error(
                extra.span(),
                format!(
                    "{0} takes no optional arguments (verified signature: {0} Signal; \
                     3HAC16581-1 rev J)",
                    name.text
                ),
            ));
            let callee = self.callee(name);
            let args = self.args(args);
            self.emit(sec, ir::InstrKind::CallProcedure { callee, args }, span);
            return;
        }
        if !self.required_shape(sec, name, args, SIGNAL_PARAMS, span) {
            return;
        }
        let Some(signal) = args.first().and_then(Arg::required_value) else {
            self.diags.push(Diagnostic::error(
                span,
                "internal lowering error: signal argument extraction",
            ));
            return;
        };
        let signal = self.expr(signal);
        let kind = match value {
            Some(value) => ir::InstrKind::SetSignal {
                signal,
                value: num_lit(value, span),
            },
            None => ir::InstrKind::InvertSignal { signal },
        };
        self.emit(sec, kind, span);
    }

    /// `WaitDI/WaitDO Signal Value [\MaxTime] [\TimeFlag]`: two required
    /// arguments, optional ones pass through as extras (verified signatures).
    fn lower_wait_signal(&mut self, sec: &mut Section, name: &Ident, args: &[Arg], span: Span) {
        if !self.required_shape(sec, name, args, WAIT_SIGNAL_PARAMS, span) {
            return;
        }
        let mut positionals = Vec::new();
        let mut extras = Vec::new();
        self.split_args(args, &mut positionals, &mut extras);
        let mut it = positionals.into_iter();
        let (Some(signal), Some(expected)) = (it.next(), it.next()) else {
            self.diags.push(Diagnostic::error(
                span,
                "internal lowering error: wait-signal argument extraction",
            ));
            return;
        };
        self.emit(
            sec,
            ir::InstrKind::WaitSignal {
                signal,
                expected,
                extras,
            },
            span,
        );
    }

    /// `WaitTime [\InPos] Time`: one required argument, optional ones pass
    /// through (verified signature).
    fn lower_wait_time(&mut self, sec: &mut Section, name: &Ident, args: &[Arg], span: Span) {
        if !self.required_shape(sec, name, args, WAIT_TIME_PARAMS, span) {
            return;
        }
        let mut positionals = Vec::new();
        let mut extras = Vec::new();
        self.split_args(args, &mut positionals, &mut extras);
        let Some(seconds) = positionals.into_iter().next() else {
            self.diags.push(Diagnostic::error(
                span,
                "internal lowering error: wait-time argument extraction",
            ));
            return;
        };
        self.emit(sec, ir::InstrKind::WaitTime { seconds, extras }, span);
    }

    fn split_args(
        &mut self,
        args: &[Arg],
        positionals: &mut Vec<ir::ExprIr>,
        extras: &mut Vec<ir::ArgIr>,
    ) {
        for arg in args {
            match arg {
                Arg::Positional(expr) | Arg::Named { value: expr, .. } => {
                    positionals.push(self.expr(expr));
                }
                Arg::Switch { name, value, span } => {
                    extras.push(self.switch_arg(name, value.as_ref(), *span));
                }
                Arg::Conditional { name, param, span } => {
                    extras.push(self.conditional_arg(name, param, *span));
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Expressions, places, names
    // ------------------------------------------------------------------

    fn expr(&mut self, expr: &Expr) -> ir::ExprIr {
        match expr {
            Expr::Num { value, span } => ir::ExprIr::Lit {
                value: ir::LitIr::Num(*value),
                span: sp(*span),
            },
            Expr::Str { value, span } => ir::ExprIr::Lit {
                value: ir::LitIr::Str(value.clone()),
                span: sp(*span),
            },
            Expr::Bool { value, span } => ir::ExprIr::Lit {
                value: ir::LitIr::Bool(*value),
                span: sp(*span),
            },
            Expr::Ref(_) | Expr::Index { .. } | Expr::Field { .. } => match self.place(expr) {
                Some(place) => ir::ExprIr::Load { place },
                None => {
                    // place() already reported why.
                    bool_lit(false, expr.span())
                }
            },
            Expr::Call { name, args, span } => ir::ExprIr::CallFunction {
                callee: self.callee(name),
                args: self.args(args),
                span: sp(*span),
            },
            Expr::Unary { op, operand, span } => match op {
                // Unary plus is the identity on numbers; it dissolves.
                UnOp::Pos => self.expr(operand),
                UnOp::Neg => ir::ExprIr::Unary {
                    op: ir::UnOpIr::Neg,
                    operand: Box::new(self.expr(operand)),
                    span: sp(*span),
                },
                UnOp::Not => ir::ExprIr::Unary {
                    op: ir::UnOpIr::Not,
                    operand: Box::new(self.expr(operand)),
                    span: sp(*span),
                },
            },
            Expr::Binary { op, lhs, rhs, span } => ir::ExprIr::Binary {
                op: binop(*op),
                lhs: Box::new(self.expr(lhs)),
                rhs: Box::new(self.expr(rhs)),
                span: sp(*span),
            },
            Expr::Aggregate { items, span } => ir::ExprIr::Aggregate {
                items: items.iter().map(|e| self.expr(e)).collect(),
                span: sp(*span),
            },
            // Grouping carries no runtime meaning; the tree keeps the shape.
            Expr::Paren { inner, .. } => self.expr(inner),
            Expr::Error { span } => {
                self.diags.push(Diagnostic::error(
                    *span,
                    "cannot lower: an expression did not parse (fix the syntax errors first)",
                ));
                bool_lit(false, *span)
            }
        }
    }

    fn place(&mut self, expr: &Expr) -> Option<ir::Place> {
        match expr {
            Expr::Ref(ident) => Some(ir::Place {
                base: self.resolve(ident),
                projections: Vec::new(),
                span: sp(ident.span),
            }),
            Expr::Index {
                base,
                indices,
                span,
            } => {
                let mut place = self.place_base(base)?;
                let indices = indices.iter().map(|e| self.expr(e)).collect();
                place.projections.push(ir::Projection::Index(indices));
                place.span = sp(*span);
                Some(place)
            }
            Expr::Field { base, name, span } => {
                let mut place = self.place_base(base)?;
                place
                    .projections
                    .push(ir::Projection::Component(name_of(name)));
                place.span = sp(*span);
                Some(place)
            }
            Expr::Paren { inner, .. } => self.place(inner),
            Expr::Error { span } => {
                self.diags.push(Diagnostic::error(
                    *span,
                    "cannot lower: an expression did not parse (fix the syntax errors first)",
                ));
                None
            }
            _ => None,
        }
    }

    /// Like [`Self::place`], but reports element/component access on computed
    /// values (the one place shape IR cannot express).
    fn place_base(&mut self, base: &Expr) -> Option<ir::Place> {
        let place = self.place(base);
        if place.is_none() && !matches!(base, Expr::Error { .. }) {
            self.diags.push(Diagnostic::error(
                base.span(),
                "element/component access on a computed value is not supported: \
                 assign it to a variable first",
            ));
        }
        place
    }

    fn resolve(&mut self, ident: &Ident) -> ir::SlotRef {
        let k = key(ident);
        if let Some(binding) = self.bindings.get(&k) {
            return binding.clone();
        }
        if let Some(&index) = self.data_index.get(&k) {
            return ir::SlotRef::ModuleData(index);
        }
        // Signals, system data, other modules: symbolic until link (A9/M4).
        ir::SlotRef::External(name_of(ident))
    }

    fn callee(&self, ident: &Ident) -> ir::Callee {
        match self.routine_index.get(&key(ident)) {
            Some(&index) => ir::Callee::Routine(index),
            None => ir::Callee::External(name_of(ident)),
        }
    }

    fn args(&mut self, args: &[Arg]) -> Vec<ir::ArgIr> {
        args.iter()
            .map(|arg| match arg {
                // A named required argument binds by position like any other
                // (kernel §3.11); the checker verifies the name.
                Arg::Positional(expr) | Arg::Named { value: expr, .. } => {
                    ir::ArgIr::Positional(self.expr(expr))
                }
                Arg::Switch { name, value, span } => self.switch_arg(name, value.as_ref(), *span),
                Arg::Conditional { name, param, span } => self.conditional_arg(name, param, *span),
            })
            .collect()
    }

    /// `\name ? param` (kernel §3.11): `param` must be an optional parameter
    /// of the routine being lowered. The IR keeps its index, so the
    /// interpreter passes the argument exactly when that parameter is
    /// present.
    fn conditional_arg(&mut self, name: &Ident, param: &Expr, span: Span) -> ir::ArgIr {
        if let Expr::Ref(ident) = param
            && let Some(ir::SlotRef::Param(index)) = self.bindings.get(&key(ident))
            && self.optional_params.get(*index).copied().unwrap_or(false)
        {
            return ir::ArgIr::Conditional {
                name: name_of(name),
                param: *index,
                span: sp(span),
            };
        }
        self.diags.push(Diagnostic::error(
            param.span(),
            format!(
                "conditional argument '\\{} ? …' must name an optional parameter of this \
                 routine (kernel §3.11)",
                name.text
            ),
        ));
        // Placeholder only: the error above refuses the whole module.
        ir::ArgIr::Named {
            name: name_of(name),
            value: None,
            span: sp(span),
        }
    }

    fn switch_arg(&mut self, name: &Ident, value: Option<&Expr>, span: Span) -> ir::ArgIr {
        ir::ArgIr::Named {
            name: name_of(name),
            value: value.map(|e| self.expr(e)),
            span: sp(span),
        }
    }

    // ------------------------------------------------------------------
    // Slots
    // ------------------------------------------------------------------

    fn push_slot(
        &mut self,
        name: ir::Name,
        ty: ir::TypeRef,
        origin: ir::SlotOrigin,
        span: Span,
    ) -> usize {
        let index = self.slots.len();
        self.slots.push(ir::SlotIr {
            name,
            storage: ir::Storage::Variable,
            ty,
            dims: Vec::new(),
            init: None,
            origin,
            span: sp(span),
        });
        index
    }

    fn push_temp(&mut self, name: String, ty: ir::TypeRef, span: Span) -> usize {
        // `$` cannot appear in a RAPID identifier, so temps never collide.
        let name = ir::Name::new(name.clone(), name);
        self.push_slot(name, ty, ir::SlotOrigin::Temp, span)
    }
}

// ----------------------------------------------------------------------
// Small IR builders
// ----------------------------------------------------------------------

fn load_slot(index: usize, span: Span) -> ir::ExprIr {
    ir::ExprIr::Load {
        place: ir::Place {
            base: ir::SlotRef::Slot(index),
            projections: Vec::new(),
            span: sp(span),
        },
    }
}

fn assign_slot(index: usize, value: ir::ExprIr, span: Span) -> ir::InstrKind {
    ir::InstrKind::Assign {
        place: ir::Place {
            base: ir::SlotRef::Slot(index),
            projections: Vec::new(),
            span: sp(span),
        },
        value,
    }
}

fn bin(op: ir::BinOpIr, lhs: ir::ExprIr, rhs: ir::ExprIr, span: Span) -> ir::ExprIr {
    ir::ExprIr::Binary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        span: sp(span),
    }
}

fn num_lit(value: f64, span: Span) -> ir::ExprIr {
    ir::ExprIr::Lit {
        value: ir::LitIr::Num(value),
        span: sp(span),
    }
}

fn bool_lit(value: bool, span: Span) -> ir::ExprIr {
    ir::ExprIr::Lit {
        value: ir::LitIr::Bool(value),
        span: sp(span),
    }
}

fn binop(op: BinOp) -> ir::BinOpIr {
    match op {
        BinOp::Mul => ir::BinOpIr::Mul,
        BinOp::Div => ir::BinOpIr::Div,
        BinOp::IntDiv => ir::BinOpIr::IntDiv,
        BinOp::Mod => ir::BinOpIr::Mod,
        BinOp::Add => ir::BinOpIr::Add,
        BinOp::Sub => ir::BinOpIr::Sub,
        BinOp::Lt => ir::BinOpIr::Lt,
        BinOp::Gt => ir::BinOpIr::Gt,
        BinOp::Le => ir::BinOpIr::Le,
        BinOp::Ge => ir::BinOpIr::Ge,
        BinOp::Eq => ir::BinOpIr::Eq,
        BinOp::Ne => ir::BinOpIr::Ne,
        BinOp::And => ir::BinOpIr::And,
        BinOp::Or => ir::BinOpIr::Or,
        BinOp::Xor => ir::BinOpIr::Xor,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::{LowerOutcome, lower_module};
    use crate::ast;
    use crate::lexer::Span;
    use crate::parser::parse_module;
    use program_ir::text::module_to_text;

    /// The required-parameter lists lowering uses (rev J, decisions.md) and
    /// the generated RobotWare 6 table (rev AC Syntax blocks) name the same
    /// parameters in the same order for every instruction lowering knows
    /// (M5-b1: the palette's forms and lowering must not disagree).
    #[test]
    fn move_params_agree_with_lowering() {
        use super::{
            MOVE_PARAMS, MOVEABSJ_PARAMS, MOVEC_PARAMS, SIGNAL_PARAMS, WAIT_SIGNAL_PARAMS,
            WAIT_TIME_PARAMS,
        };
        use crate::target::{BuiltinKind, rw6_signature};
        let lists: [(&[&str], &[&str]); 6] = [
            (MOVE_PARAMS, &["MoveJ", "MoveL"]),
            (MOVEC_PARAMS, &["MoveC"]),
            (MOVEABSJ_PARAMS, &["MoveAbsJ"]),
            (SIGNAL_PARAMS, &["Set", "Reset", "InvertDO"]),
            (WAIT_SIGNAL_PARAMS, &["WaitDI", "WaitDO"]),
            (WAIT_TIME_PARAMS, &["WaitTime"]),
        ];
        let mut checked = 0;
        for (list, names) in lists {
            for name in names {
                let sig = rw6_signature(name, BuiltinKind::Instruction)
                    .unwrap_or_else(|| panic!("{name}: no row"));
                let required: Vec<&str> = sig
                    .params
                    .iter()
                    .filter(|p| !p.optional)
                    .map(|p| p.name)
                    .collect();
                assert_eq!(required, list, "{name}");
                checked += 1;
            }
        }
        assert_eq!(checked, 10);
    }

    /// Nesting at the parser's guard lowers even when the caller's thread
    /// has a small stack: lowering runs on its own large-stack thread. Found
    /// by the RAPID fuzzer (M1-a2b): 500 nested IF blocks overflowed a 2 MiB
    /// thread in a debug build (regression file
    /// `tests/corpus/fuzz/nested-if-500.mod`).
    #[test]
    fn lowering_deep_nesting_needs_no_caller_stack() {
        let depth = crate::parser::MAX_NESTING_DEPTH;
        let source = format!(
            "MODULE m\nPROC main()\n{}x := 1;{}\nENDPROC\nENDMODULE\n",
            "IF TRUE THEN\n".repeat(depth),
            "\nENDIF".repeat(depth)
        );
        let module = parse_module(&source).module.expect("module");
        // The tree goes back out, so it is dropped on the test's own thread.
        let (outcome, _module) = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || (lower_module(&module), module))
            .unwrap()
            .join()
            .expect("lowering on a 256 KiB thread");
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let ir = outcome.module.expect("lowered module");
        assert!(program_ir::validate::validate(&ir).is_empty());
    }

    /// Parse (asserting success), then lower.
    fn lower_src(source: &str) -> LowerOutcome {
        let parsed = parse_module(source);
        assert!(
            parsed.diagnostics.is_empty(),
            "test source must parse clean, got: {:?}",
            parsed.diagnostics
        );
        lower_module(&parsed.module.expect("module"))
    }

    /// Parse, lower (asserting success), dump.
    fn dump(source: &str) -> String {
        let outcome = lower_src(source);
        assert!(
            outcome.diagnostics.is_empty(),
            "lowering must be clean, got: {:?}",
            outcome.diagnostics
        );
        module_to_text(&outcome.module.expect("lowered module"))
    }

    fn refused(source: &str) -> Vec<String> {
        let outcome = lower_src(source);
        assert!(
            outcome.module.is_none(),
            "lowering should refuse this module"
        );
        assert!(!outcome.diagnostics.is_empty());
        outcome.diagnostics.into_iter().map(|d| d.message).collect()
    }

    #[test]
    fn if_elseif_else_lowers_to_branches() {
        let text = dump(
            "MODULE m\nPROC p()\nIF a > 1 THEN\nx := 1;\nELSEIF a > 2 THEN\nx := 2;\n\
             ELSE\nx := 3;\nENDIF\nENDPROC\nENDMODULE\n",
        );
        let expected = "\
module m
routine r0: proc p
  body:
    0: jump-if-not (ext:a > 1) -> 3
    1: ext:x := 1
    2: jump -> 7
    3: jump-if-not (ext:a > 2) -> 6
    4: ext:x := 2
    5: jump -> 7
    6: ext:x := 3
";
        assert_eq!(text, expected);
    }

    #[test]
    fn compact_if_is_one_branch() {
        let text = dump("MODULE m\nPROC p()\nIF x > 0 RETURN;\nn := 1;\nENDPROC\nENDMODULE\n");
        assert!(text.contains("0: jump-if-not (ext:x > 0) -> 2\n"), "{text}");
        assert!(text.contains("1: return\n"), "{text}");
        assert!(text.contains("2: ext:n := 1\n"), "{text}");
    }

    #[test]
    fn while_jumps_back_to_the_condition() {
        let text =
            dump("MODULE m\nPROC p()\nWHILE n < 3 DO\nn := n + 1;\nENDWHILE\nENDPROC\nENDMODULE\n");
        let expected = "\
module m
routine r0: proc p
  body:
    0: jump-if-not (ext:n < 3) -> 3
    1: ext:n := (ext:n + 1)
    2: jump -> 0
";
        assert_eq!(text, expected);
    }

    /// The verified FOR scaffold (p. 108–109): bounds evaluated once, default
    /// step 1 or −1 when start > end, inclusive between-start-and-end test.
    #[test]
    fn for_without_step_emits_the_verified_scaffold() {
        let text = dump(
            "MODULE m\nPROC p()\nFOR i FROM 1 TO 3 DO\nacc := acc + i;\nENDFOR\nENDPROC\nENDMODULE\n",
        );
        let expected = "\
module m
routine r0: proc p
  slot s0: var num i (loop-counter)
  slot s1: var num $start1 (temp)
  slot s2: var num $end1 (temp)
  slot s3: var num $step1 (temp)
  body:
    0: s0 := 1
    1: s1 := s0
    2: s2 := 3
    3: s3 := 1
    4: jump-if-not (s1 > s2) -> 6
    5: s3 := -1
    6: jump-if-not (((s1 <= s0) and (s0 <= s2)) or ((s2 <= s0) and (s0 <= s1))) -> 10
    7: ext:acc := (ext:acc + s0)
    8: s0 := (s0 + s3)
    9: jump -> 6
";
        assert_eq!(text, expected);
    }

    #[test]
    fn for_with_step_has_no_default_step_logic() {
        let text = dump(
            "MODULE m\nPROC p()\nFOR i FROM 10 TO 2 STEP -2 DO\nq;\nENDFOR\nENDPROC\nENDMODULE\n",
        );
        assert!(text.contains("3: s3 := (-2)\n"), "{text}");
        // pc 4 is already the loop-head condition: no descending-check pair.
        assert!(
            text.contains(
                "4: jump-if-not (((s1 <= s0) and (s0 <= s2)) or ((s2 <= s0) and (s0 <= s1))) -> 8\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn for_counter_shadows_only_inside_the_body() {
        let text = dump(
            "MODULE m\nVAR num i;\nPROC p()\ni := 1;\nFOR i FROM 1 TO 2 DO\nx := i;\nENDFOR\ni := 2;\nENDPROC\nENDMODULE\n",
        );
        assert!(text.contains("0: d0 := 1\n"), "{text}");
        assert!(text.contains("ext:x := s0\n"), "{text}");
        assert!(text.contains("d0 := 2\n"), "{text}");
    }

    /// A10: the subject is stored once; CASE values compare against the temp.
    #[test]
    fn test_evaluates_its_subject_once() {
        let text = dump(
            "MODULE m\nPROC p()\nTEST n\nCASE 1, 2:\na;\nCASE 3:\nb;\nDEFAULT:\nc;\nENDTEST\nENDPROC\nENDMODULE\n",
        );
        let expected = "\
module m
routine r0: proc p
  slot s0: var unknown $test1 (temp)
  body:
    0: s0 := ext:n
    1: jump-if-not ((s0 = 1) or (s0 = 2)) -> 4
    2: call ext:a
    3: jump -> 8
    4: jump-if-not (s0 = 3) -> 7
    5: call ext:b
    6: jump -> 8
    7: call ext:c
";
        assert_eq!(text, expected);
    }

    #[test]
    fn goto_patches_backward_and_forward_including_end() {
        let text = dump(
            "MODULE m\nPROC p()\nstart:\nn := n + 1;\nIF n < 3 GOTO start;\nGOTO done;\nn := 99;\ndone:\nENDPROC\nENDMODULE\n",
        );
        let expected = "\
module m
routine r0: proc p
  body:
    0: ext:n := (ext:n + 1)
    1: jump-if-not (ext:n < 3) -> 3
    2: jump -> 0
    3: jump -> 5
    4: ext:n := 99
";
        assert_eq!(text, expected);
    }

    /// A12: sections are separate pc spaces.
    #[test]
    fn cross_section_goto_is_refused() {
        let messages = refused(
            "MODULE m\nPROC p()\nGOTO handler;\nERROR\nhandler:\nRETRY;\nENDPROC\nENDMODULE\n",
        );
        assert!(
            messages
                .iter()
                .any(|m| m.contains("different routine section")),
            "{messages:?}"
        );
    }

    #[test]
    fn unknown_goto_label_is_refused() {
        let messages = refused("MODULE m\nPROC p()\nGOTO nowhere;\nENDPROC\nENDMODULE\n");
        assert!(
            messages.iter().any(|m| m.contains("does not declare")),
            "{messages:?}"
        );
    }

    #[test]
    fn movej_lowers_to_a_motion_node() {
        let text = dump(
            "MODULE m\nPROC p()\nMoveJ p10, v1000, z50, tool0 \\WObj:=wobj1;\nENDPROC\nENDMODULE\n",
        );
        assert!(
            text.contains(
                "0: motion joint target=ext:p10 speed=ext:v1000 zone=ext:z50 tool=ext:tool0 wobj=ext:wobj1\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn motion_switches_pass_through_in_source_order() {
        let text = dump(
            "MODULE m\nPROC p()\nMoveL \\Conc, p1 \\ID:=20, v100 \\T:=5, fine, tool0;\nENDPROC\nENDMODULE\n",
        );
        assert!(
            text.contains(
                "0: motion linear target=ext:p1 speed=ext:v100 zone=ext:fine tool=ext:tool0 extras=[\\Conc, \\ID:=20, \\T:=5]\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn movec_takes_the_via_point_first() {
        let text = dump("MODULE m\nPROC p()\nMoveC p1, p2, v500, z1, tool0;\nENDPROC\nENDMODULE\n");
        assert!(
            text.contains(
                "0: motion circular via=ext:p1 target=ext:p2 speed=ext:v500 zone=ext:z1 tool=ext:tool0\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn motion_with_wrong_shape_is_refused() {
        let messages = refused("MODULE m\nPROC p()\nMoveJ p10, v1000;\nENDPROC\nENDMODULE\n");
        assert!(
            messages.iter().any(|m| m.contains(
                "MoveJ expects 4 required arguments (ToPoint, Speed, Zone, Tool; 3HAC16581-1 rev J), found 2"
            )),
            "{messages:?}"
        );
    }

    /// Kernel §4.6/§3.11: required arguments may carry their parameter's
    /// name; they still bind in order, so they lower positionally.
    #[test]
    fn named_required_arguments_lower_positionally() {
        let text = dump(
            "MODULE m\nPROC p()\nMoveJ ToPoint:=p10, Speed:=v1000, z50, tool0;\nSet Signal:=do1;\nf dist:=1, 2;\nENDPROC\nENDMODULE\n",
        );
        assert!(
            text.contains(
                "0: motion joint target=ext:p10 speed=ext:v1000 zone=ext:z50 tool=ext:tool0\n"
            ),
            "{text}"
        );
        assert!(text.contains("1: set-signal ext:do1 := 1\n"), "{text}");
        assert!(text.contains("2: call ext:f(1, 2)\n"), "{text}");
    }

    #[test]
    fn misnamed_required_argument_is_refused() {
        let messages = refused(
            "MODULE m\nPROC p()\nMoveL Speed:=p10, v100, fine, tool0;\nENDPROC\nENDMODULE\n",
        );
        assert!(
            messages
                .iter()
                .any(|m| m.contains("MoveL expects its parameter ToPoint here")),
            "{messages:?}"
        );
    }

    /// Kernel §3.11: `\name ? param` keeps the caller's optional-parameter
    /// index, for calls and for recognized instructions' extras alike.
    #[test]
    fn conditional_arguments_lower_with_the_parameter_index() {
        let text = dump(
            "MODULE m\nPROC p(num a, \\num base, \\switch fast)\nq \\base ? base, a \\fast ? fast;\nWaitTime \\InPos ? fast, a;\nENDPROC\nENDMODULE\n",
        );
        assert!(
            text.contains("0: call ext:q(\\base?p1, p0, \\fast?p2)\n"),
            "{text}"
        );
        assert!(
            text.contains("1: wait-time p0 extras=[\\InPos?p2]\n"),
            "{text}"
        );
    }

    #[test]
    fn conditional_argument_needs_an_optional_parameter() {
        let messages = refused("MODULE m\nPROC p(num a)\nq \\x ? a;\nENDPROC\nENDMODULE\n");
        assert!(
            messages
                .iter()
                .any(|m| m.contains("must name an optional parameter")),
            "{messages:?}"
        );
    }

    /// The motion node's work object is unconditional: a conditional
    /// `\WObj` is refused rather than silently dropped.
    #[test]
    fn conditional_work_object_on_motion_is_refused() {
        let messages = refused(
            "MODULE m\nPROC p(\\wobjdata w)\nMoveL p1, v100, fine, tool0 \\WObj ? w;\nENDPROC\nENDMODULE\n",
        );
        assert!(
            messages.iter().any(|m| m.contains("conditional \\WObj")),
            "{messages:?}"
        );
    }

    /// Kernel §4.8/§4.9: BREAK jumps past the loop; in a WHILE, CONTINUE
    /// re-evaluates the condition.
    #[test]
    fn while_break_and_continue_patch_to_end_and_head() {
        let text = dump(
            "MODULE m\nPROC p()\nWHILE n < 9 DO\nIF n = 3 BREAK;\nIF n = 1 CONTINUE;\nn := n + 1;\nENDWHILE\nENDPROC\nENDMODULE\n",
        );
        let expected = "\
module m
routine r0: proc p
  body:
    0: jump-if-not (ext:n < 9) -> 7
    1: jump-if-not (ext:n = 3) -> 3
    2: jump -> 7
    3: jump-if-not (ext:n = 1) -> 5
    4: jump -> 0
    5: ext:n := (ext:n + 1)
    6: jump -> 0
";
        assert_eq!(text, expected);
    }

    /// §4.9's own example: CONTINUE in a FOR still steps the counter, so it
    /// lands on the counter update, not on the range test.
    #[test]
    fn for_continue_jumps_to_the_counter_update() {
        let text = dump(
            "MODULE m\nPROC p()\nFOR i FROM 1 TO 5 DO\nIF i > 3 CONTINUE;\nq;\nENDFOR\nENDPROC\nENDMODULE\n",
        );
        // pcs 0–5 are the verified scaffold (see the FOR tests above).
        assert!(
            text.contains(
                "6: jump-if-not (((s1 <= s0) and (s0 <= s2)) or ((s2 <= s0) and (s0 <= s1))) -> 12\n"
            ),
            "{text}"
        );
        assert!(text.contains("7: jump-if-not (s0 > 3) -> 9\n"), "{text}");
        assert!(text.contains("8: jump -> 10\n"), "{text}");
        assert!(text.contains("9: call ext:q\n"), "{text}");
        assert!(text.contains("10: s0 := (s0 + s3)\n"), "{text}");
        assert!(text.contains("11: jump -> 6\n"), "{text}");
    }

    /// BREAK and CONTINUE act on the smallest enclosing loop (§4.8).
    #[test]
    fn break_and_continue_bind_to_the_innermost_loop() {
        let text = dump(
            "MODULE m\nPROC p()\nWHILE a DO\nWHILE b DO\nBREAK;\nENDWHILE\nCONTINUE;\nENDWHILE\nENDPROC\nENDMODULE\n",
        );
        let expected = "\
module m
routine r0: proc p
  body:
    0: jump-if-not ext:a -> 6
    1: jump-if-not ext:b -> 4
    2: jump -> 4
    3: jump -> 1
    4: jump -> 0
    5: jump -> 0
";
        assert_eq!(text, expected);
    }

    #[test]
    fn break_outside_a_loop_is_refused() {
        let messages = refused("MODULE m\nPROC p()\nBREAK;\nENDPROC\nENDMODULE\n");
        assert!(
            messages
                .iter()
                .any(|m| m.contains("only allowed inside a WHILE or FOR loop")),
            "{messages:?}"
        );
    }

    /// Kernel §2.15: alias definitions survive lowering for the M4 linker.
    #[test]
    fn aliases_lower_to_alias_entries() {
        let text = dump("MODULE m\nALIAS num level;\nLOCAL ALIAS bool flag;\nENDMODULE\n");
        assert_eq!(
            text,
            "module m\nalias level = num\nalias local flag = bool\n"
        );
    }

    #[test]
    fn signal_and_wait_instructions_lower_to_neutral_nodes() {
        let text = dump(
            "MODULE m\nPROC p()\nSet do1;\nReset do2;\nInvertDO do3;\nWaitDI di1, 1;\n\
             WaitDO do1, 0 \\MaxTime:=5;\nWaitTime 0.5;\nWaitTime \\InPos, 1;\nENDPROC\nENDMODULE\n",
        );
        let expected = "\
module m
routine r0: proc p
  body:
    0: set-signal ext:do1 := 1
    1: set-signal ext:do2 := 0
    2: invert-signal ext:do3
    3: wait-signal ext:di1 = 1
    4: wait-signal ext:do1 = 0 extras=[\\MaxTime:=5]
    5: wait-time 0.5
    6: wait-time 1 extras=[\\InPos]
";
        assert_eq!(text, expected);
    }

    #[test]
    fn set_with_wrong_shape_is_refused() {
        let messages = refused("MODULE m\nPROC p()\nSet do1, do2;\nENDPROC\nENDMODULE\n");
        assert!(
            messages
                .iter()
                .any(|m| m.contains("Set expects 1 required argument (Signal")),
            "{messages:?}"
        );
        let messages = refused("MODULE m\nPROC p()\nReset do1 \\Sync;\nENDPROC\nENDMODULE\n");
        assert!(
            messages
                .iter()
                .any(|m| m.contains("Reset takes no optional arguments")),
            "{messages:?}"
        );
    }

    #[test]
    fn connect_binds_the_interrupt_to_the_trap() {
        let text = dump(
            "MODULE m\nTRAP t\nq;\nENDTRAP\nPROC p()\nCONNECT intnomove WITH t;\nENDPROC\nENDMODULE\n",
        );
        assert!(
            text.contains("0: bind-interrupt ext:intnomove -> r0\n"),
            "{text}"
        );
        assert!(text.contains("routine r0: event t\n"), "{text}");
    }

    #[test]
    fn same_module_calls_resolve_by_index_and_unknowns_stay_symbolic() {
        let text =
            dump("MODULE m\nPROC a()\nb;\nOther;\nENDPROC\nPROC b()\nq;\nENDPROC\nENDMODULE\n");
        assert!(text.contains("0: call r1\n"), "{text}");
        assert!(text.contains("1: call ext:Other\n"), "{text}");
    }

    #[test]
    fn names_resolve_params_then_locals_then_module_data_then_external() {
        let text = dump(
            "MODULE m\nVAR num g;\nPROC p(num a, \\num b)\nVAR num l;\nl := a + b + g + elsewhere;\nENDPROC\nENDMODULE\n",
        );
        assert!(text.contains("  param p0: num a\n"), "{text}");
        assert!(text.contains("  param p1: opt(g1) num b\n"), "{text}");
        assert!(text.contains("  slot s0: var num l\n"), "{text}");
        assert!(
            text.contains("0: s0 := (((p0 + p1) + d0) + ext:elsewhere)\n"),
            "{text}"
        );
    }

    /// A11: IN parameters pass by value; VAR/PERS/INOUT by reference; `switch`
    /// becomes the neutral Flag type.
    #[test]
    fn param_modes_and_switch_types_lower_faithfully() {
        let text = dump(
            "MODULE m\nPROC p(num a, VAR num b, INOUT num c, \\switch fast)\nq;\nENDPROC\nENDMODULE\n",
        );
        assert!(text.contains("  param p0: num a\n"), "{text}");
        assert!(text.contains("  param p1: ref num b\n"), "{text}");
        assert!(text.contains("  param p2: ref num c\n"), "{text}");
        assert!(text.contains("  param p3: opt(g1) flag fast\n"), "{text}");
    }

    #[test]
    fn records_data_and_attributes_lower() {
        let text = dump(
            "MODULE m (SYSMODULE, NOSTEPIN)\nRECORD point\nnum x;\nnum y;\nENDRECORD\n\
             LOCAL CONST num c := 3;\nVAR num arr{2,3};\nTASK PERS num tp := 1;\nENDMODULE\n",
        );
        assert!(text.contains("module m (sysmodule, nostepin)\n"), "{text}");
        assert!(text.contains("record point: num x, num y\n"), "{text}");
        assert!(text.contains("data d0: local const num c := 3\n"), "{text}");
        assert!(text.contains("data d1: var num arr[2, 3]\n"), "{text}");
        assert!(text.contains("data d2: task pers num tp := 1\n"), "{text}");
    }

    #[test]
    fn unary_plus_and_parens_dissolve() {
        let text = dump("MODULE m\nPROC p()\nx := +(y);\nENDPROC\nENDMODULE\n");
        assert!(text.contains("0: ext:x := ext:y\n"), "{text}");
    }

    #[test]
    fn function_calls_in_expressions_lower_to_call_function() {
        let text = dump(
            "MODULE m\nFUNC num twice(num v)\nRETURN v * 2;\nENDFUNC\nPROC p()\nx := twice(3) + Abs(-1);\nENDPROC\nENDMODULE\n",
        );
        assert!(text.contains("routine r0: func num twice\n"), "{text}");
        assert!(
            text.contains("0: ext:x := (r0(3) + ext:Abs((-1)))\n"),
            "{text}"
        );
    }

    #[test]
    fn projection_on_a_computed_value_is_refused() {
        let messages = refused("MODULE m\nPROC p()\nx := CRobT().trans;\nENDPROC\nENDMODULE\n");
        assert!(
            messages.iter().any(|m| m.contains("computed value")),
            "{messages:?}"
        );
    }

    #[test]
    fn places_keep_projection_order() {
        let text =
            dump("MODULE m\nPROC p()\ngrid{1,2}.pos.x := targets{i}.y;\nENDPROC\nENDMODULE\n");
        assert!(
            text.contains("0: ext:grid[1, 2].pos.x := ext:targets[ext:i].y\n"),
            "{text}"
        );
    }

    #[test]
    fn backward_error_undo_sections_lower_separately() {
        let text = dump(
            "MODULE m\nPROC p()\nq;\nBACKWARD\nr;\nERROR (42)\nRETRY;\nUNDO\ns;\nENDPROC\nENDMODULE\n",
        );
        assert!(text.contains("  body:\n    0: call ext:q\n"), "{text}");
        assert!(text.contains("  backward:\n    0: call ext:r\n"), "{text}");
        assert!(
            text.contains("  error (filter: 42):\n    0: retry\n"),
            "{text}"
        );
        assert!(text.contains("  undo:\n    0: call ext:s\n"), "{text}");
    }

    #[test]
    fn control_statements_lower_directly() {
        let text = dump(
            "MODULE m\nTRAP t\nRETURN;\nENDTRAP\nPROC p()\nRAISE 5;\nEXIT;\nERROR\nTRYNEXT;\nRAISE;\nENDPROC\nENDMODULE\n",
        );
        assert!(text.contains("0: raise 5\n"), "{text}");
        assert!(text.contains("1: exit-program\n"), "{text}");
        assert!(text.contains("0: skip-failed\n"), "{text}");
        assert!(text.contains("1: raise\n"), "{text}");
    }

    #[test]
    fn recovered_ast_nodes_refuse_lowering() {
        // Hand-built: a module whose only statement did not parse.
        let span = Span { start: 0, end: 1 };
        let module = ast::Module {
            name: ast::Ident {
                text: "m".to_owned(),
                span,
            },
            attributes: vec![],
            decls: vec![ast::Decl::Routine(ast::RoutineDecl {
                local: false,
                kind: ast::RoutineKind::Proc,
                name: ast::Ident {
                    text: "p".to_owned(),
                    span,
                },
                params: vec![],
                locals: vec![],
                body: vec![ast::Stmt::Error { span }],
                backward: None,
                error: None,
                undo: None,
                span,
            })],
            span,
        };
        let outcome = lower_module(&module);
        assert!(outcome.module.is_none());
        assert!(
            outcome.diagnostics[0].message.contains("did not parse"),
            "{:?}",
            outcome.diagnostics
        );
    }

    #[test]
    fn assignment_to_a_literal_is_refused() {
        let span = Span { start: 0, end: 1 };
        let module = ast::Module {
            name: ast::Ident {
                text: "m".to_owned(),
                span,
            },
            attributes: vec![],
            decls: vec![ast::Decl::Routine(ast::RoutineDecl {
                local: false,
                kind: ast::RoutineKind::Proc,
                name: ast::Ident {
                    text: "p".to_owned(),
                    span,
                },
                params: vec![],
                locals: vec![],
                body: vec![ast::Stmt::Assign {
                    target: ast::Expr::Num { value: 1.0, span },
                    value: ast::Expr::Num { value: 2.0, span },
                    span,
                }],
                backward: None,
                error: None,
                undo: None,
                span,
            })],
            span,
        };
        let outcome = lower_module(&module);
        assert!(outcome.module.is_none());
        assert!(
            outcome.diagnostics[0]
                .message
                .contains("assignment target is not a variable"),
            "{:?}",
            outcome.diagnostics
        );
    }
}
