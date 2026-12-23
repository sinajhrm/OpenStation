//! Semantic checker, v1 (M1): single-module analysis over the parsed AST.
//!
//! Every rule cites the RAPID kernel manual 3HAC098388-001 rev C (RobotWare
//! 8.3; "§" below — `docs/decisions.md`, "M1 verification log — RAPID
//! kernel"). Each finding is an actionable, spanned diagnostic.
//!
//! - **Module:** attribute duplicates, order and exclusions (§9.2); type
//!   definitions → data → routines order (§9.2); duplicate names (§2.20,
//!   §5.3); a global object named like its module (§9.2); empty records
//!   (§2.14); an alias defined upon an alias (§2.15).
//! - **Data:** LOCAL / TASK / PERS only at module level (§2.18, §2.23); LOCAL
//!   and TASK persistents initialized (§2.23); constants initialized (§2.24);
//!   persistent initializers are literal expressions (§3.3); VAR / CONST
//!   initializers and every dimension are constant expressions (§3.2); array
//!   degree 1–3 and foldable dimensions integers > 0 (§2.22–§2.24);
//!   initializer types where trivially known; `CONST num` folding (division
//!   by zero, cycles).
//! - **Routines:** switch parameters optional, mode-less and scalar (§5.2);
//!   BACKWARD only in procedures (§5.4–§5.6); a function contains a RETURN
//!   (§5.5); ERROR-list items (§7.2); labels unique and distinct from
//!   parameter and data names (§2.20, §4.4).
//! - **Statements:** BREAK / CONTINUE only inside WHILE / FOR (§4.8, §4.9);
//!   RETRY / TRYNEXT only in ERROR handlers (§4.13, §4.14); RAISE placement
//!   and numbers 1..90 (§4.11); RETURN values (§4.10); GOTO targets exist
//!   and lie in the GOTO's own or an enclosing statement list (§4.7); the
//!   FOR loop variable is read-only (§4.18); CONNECT targets (§4.15); no
//!   assignment to constants; IF / WHILE / FOR / TEST / RETURN / assignment
//!   types where trivially known.
//! - **Types** are compared by §2.17 (alias names replaced by their
//!   definition types; a numeric literal serves num and dnum, §2.13), and
//!   only between types the checker knows — the atomic types, pos / orient /
//!   pose and this module's records. Others may be declared elsewhere (A9).
//! - **Calls:** a conditional argument names an optional parameter of the
//!   calling routine (§3.11). For same-module callees: routine kind,
//!   required arity, names of named required arguments, optional-argument
//!   names, switch arguments without values, mutually exclusive optionals,
//!   parameter order (§3.11, §4.6) and the access-mode table (§5.2, p. 91).
//!
//! - **Target RobotWare** ([`check_module_for`], ADR-009): BREAK / CONTINUE
//!   statements, dividing a pos (where its type is trivially known),
//!   builtins, their optional arguments and the data types declarations use,
//!   each against the target's release and options ([`crate::target`]). A
//!   name this module declares itself is never judged as a builtin. Under a
//!   RobotWare 5 or 6 target, `Break` inside a loop (the instruction that
//!   stops execution, not a loop exit) and RobotWare 6 `Continue` calls are
//!   warned about.
//!
//! Deliberately **not** errors (assumption A9, `docs/decisions.md`): names
//! this module does not declare — RAPID programs resolve I/O signals from
//! system configuration and data/routines from other modules, so a
//! single-file checker cannot call them undeclared without lying.
//! Whole-program checking arrives with multi-module loading.

use crate::ast::{
    AliasDecl, Arg, BinOp, DataDecl, DataKind, Decl, Expr, Ident, Module, Param, ParamGroup,
    ParamMode, RecordDecl, RoutineDecl, RoutineKind, Stmt, UnOp,
};
use crate::diag::Diagnostic;
use crate::lexer::{Span, fold_ident};
use crate::target::{self, Answer, BuiltinKind, LanguageFeature, RobotWareLine, Target};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

/// Check one module for "any RobotWare" (the union of the manuals on file,
/// ADR-009). Returns semantic diagnostics (empty = clean). Total: recovered
/// parse trees (`Stmt::Error` and friends) are tolerated.
#[must_use]
pub fn check_module(module: &Module) -> Vec<Diagnostic> {
    run_checks(module, None)
}

/// Check one module for `target`: every rule of [`check_module`] plus the
/// target-conformance checks listed in the module docs. Errors mark what
/// the target lacks; warnings mark what the manuals on file cannot settle,
/// each reason reported once per module. Parse with
/// [`crate::parser::parse_module_for`] and the same target first.
#[must_use]
pub fn check_module_for(module: &Module, target: &Target) -> Vec<Diagnostic> {
    run_checks(module, Some(target))
}

fn run_checks<'m>(module: &'m Module, target: Option<&'m Target>) -> Vec<Diagnostic> {
    let mut ck = Checker::new(module, target);
    ck.check_attributes();
    ck.collect_module_scope();
    ck.check_declaration_order();
    ck.fold_consts();
    ck.check_module_data();
    ck.check_target_types();
    for decl in &module.decls {
        if let Decl::Routine(r) = decl {
            ck.check_routine(r);
        }
    }
    ck.diags
}

/// Name key: RAPID identifiers are case-insensitive (§2.3).
fn key(name: &str) -> String {
    fold_ident(name)
}

/// Built-in alias data types: `errnum` and `intnum` (§2.15) plus every
/// data-type section of 3HAC16581-1 rev J whose Characteristics block states
/// "<name> is an alias data type for <base>". An alias is equal to its base
/// type, so `VAR errnum e := 0;` and the manual's own
/// `CONST dionum close := 1;` are legal.
const ALIAS_TYPES: &[(&str, &str)] = &[
    ("aiotrigg", "num"),
    ("btnres", "num"),
    ("busstate", "num"),
    ("buttondata", "num"),
    ("byte", "num"),
    ("dionum", "num"),
    ("errdomain", "num"),
    ("errnum", "num"),
    ("errstr", "string"),
    ("errtype", "num"),
    ("event_type", "num"),
    ("exec_level", "num"),
    ("handler_type", "num"),
    ("icondata", "num"),
    ("identno", "num"),
    ("intnum", "num"),
    ("iounit_state", "num"),
    ("loadidnum", "num"),
    ("opcalc", "num"),
    ("opnum", "num"),
    ("paridnum", "num"),
    ("paridvalidnum", "num"),
    ("socketstatus", "num"),
    ("stoppoint", "num"),
    ("symnum", "num"),
    ("testsignal", "num"),
    ("tpnum", "num"),
    ("tunetype", "num"),
    ("uishownum", "num"),
];

/// Resolve a built-in alias type to its base type; other names pass
/// through. Takes and returns lower-cased names.
fn resolve_alias(ty: &str) -> &str {
    ALIAS_TYPES
        .iter()
        .find_map(|(alias, base)| (*alias == ty).then_some(*base))
        .unwrap_or(ty)
}

/// Module attributes in the kernel's table order (§9.2).
const ATTRIBUTE_ORDER: [&str; 5] = ["SYSMODULE", "NOVIEW", "NOSTEPIN", "VIEWONLY", "READONLY"];

/// Attribute pairs that exclude each other (§9.2).
const ATTRIBUTE_EXCLUSIONS: [(&str, &str); 4] = [
    ("NOVIEW", "NOSTEPIN"),
    ("NOVIEW", "VIEWONLY"),
    ("NOVIEW", "READONLY"),
    ("VIEWONLY", "READONLY"),
];

/// What a module-level name refers to.
enum ModuleSym<'m> {
    Data(&'m DataDecl),
    Record,
    Alias,
    Routine(&'m RoutineDecl),
}

impl ModuleSym<'_> {
    /// The object kind with its article, for messages.
    fn kind_word(&self) -> &'static str {
        match self {
            Self::Data(d) => match d.kind {
                DataKind::Var => "a variable",
                DataKind::Pers => "a persistent",
                DataKind::Const => "a constant",
            },
            Self::Record => "a record type",
            Self::Alias => "an alias type",
            Self::Routine(r) => match r.kind {
                RoutineKind::Proc => "a procedure",
                RoutineKind::Func { .. } => "a function",
                RoutineKind::Trap => "a trap routine",
            },
        }
    }
}

/// What a routine-scope name denotes; drives the assignment and
/// argument-legality rules (§4.18, §5.2).
#[derive(Clone, Copy, PartialEq, Eq)]
enum LocalKind {
    /// A parameter with its access mode (`None` = in).
    Param(Option<ParamMode>),
    /// A routine data declaration.
    Data(DataKind),
    /// A FOR loop variable: read-only inside its loop (§4.18).
    LoopVar,
}

/// A name visible inside a routine body.
#[derive(Clone)]
struct LocalSym {
    /// Type name, lower-cased (`num`, `bool`, `string`, …).
    ty: String,
    /// Declared as an array (or `{*}` parameter)?
    is_array: bool,
    /// What kind of object the name denotes.
    kind: LocalKind,
    /// An optional parameter? (Conditional arguments need one, §3.11.)
    optional: bool,
}

/// One parameter of a same-module callee.
struct ParamInfo {
    key: String,
    display: String,
    mode: Option<ParamMode>,
    is_switch: bool,
    /// Index of the parameter-list entry; `\a | b` alternatives share one.
    position: usize,
}

/// Everything the call checks need to know about a same-module callee,
/// extracted up front so no borrow of the symbol table outlives it.
struct CalleeInfo {
    callee: String,
    kind: RoutineKind,
    required: Vec<ParamInfo>,
    optional: Vec<ParamInfo>,
}

/// The rows of the kernel's argument-legality table (§5.2, p. 91).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArgClass {
    Constant,
    /// For example FOR loop variables (the table's footnote i).
    ReadonlyVariable,
    Variable,
    ParamIn,
    ParamVar,
    ParamPers,
    ParamInout,
    /// A persistent (the table has no row for it) or a name this module
    /// does not declare: nothing to check.
    Unknown,
    /// "any other expression".
    OtherExpression,
}

impl ArgClass {
    fn describe(self) -> &'static str {
        match self {
            Self::Constant => "a constant",
            Self::ReadonlyVariable => "the read-only FOR loop variable",
            Self::Variable => "a variable",
            Self::ParamIn => "an IN parameter",
            Self::ParamVar => "a VAR parameter",
            Self::ParamPers => "a PERS parameter",
            Self::ParamInout => "an INOUT parameter",
            Self::Unknown => "a data object",
            Self::OtherExpression => "a computed value",
        }
    }
}

/// The argument-legality table (§5.2, p. 91): may an argument of `class`
/// be passed to a parameter of access mode `mode`? Blank table cells read
/// as illegal (the legend defines only "X" = legal and "-" = illegal);
/// the INOUT-parameter rows' var/pers cells are execution-time errors
/// (footnote ii), so they pass here.
fn arg_legal(mode: Option<ParamMode>, class: ArgClass) -> bool {
    use ArgClass as C;
    match mode {
        None => true,
        Some(ParamMode::Var) => !matches!(
            class,
            C::Constant | C::ReadonlyVariable | C::ParamPers | C::OtherExpression
        ),
        Some(ParamMode::Pers) => !matches!(
            class,
            C::Constant
                | C::ReadonlyVariable
                | C::Variable
                | C::ParamIn
                | C::ParamVar
                | C::OtherExpression
        ),
        Some(ParamMode::Inout) => !matches!(
            class,
            C::Constant | C::ReadonlyVariable | C::OtherExpression
        ),
    }
}

/// Which routine section a statement belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionKind {
    Body,
    Backward,
    Error,
    Undo,
}

/// Statement context threaded through the walk.
#[derive(Clone, Copy)]
struct StmtCx {
    section: SectionKind,
    /// Inside a WHILE or FOR loop (any depth, nested IF/TEST included)?
    in_loop: bool,
}

struct Checker<'m> {
    module: &'m Module,
    diags: Vec<Diagnostic>,
    scope: HashMap<String, ModuleSym<'m>>,
    /// Same-module alias definitions: alias key → base type key (§2.15).
    aliases: HashMap<String, String>,
    /// Folded `CONST num` values by key; `None` marks "tried, not foldable".
    const_values: HashMap<String, Option<f64>>,
    /// The target RobotWare; `None` checks for "any RobotWare" (ADR-009).
    target: Option<&'m Target>,
    /// Reasons of the unverified-target warnings already given: each is
    /// reported once per module.
    reported: HashSet<String>,
}

impl<'m> Checker<'m> {
    fn new(module: &'m Module, target: Option<&'m Target>) -> Self {
        Self {
            module,
            diags: Vec::new(),
            scope: HashMap::new(),
            aliases: HashMap::new(),
            const_values: HashMap::new(),
            target,
            reported: HashSet::new(),
        }
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diags.push(Diagnostic::error(span, message));
    }

    /// Report a target answer about `what` at `span`: an error each time the
    /// target lacks it, a warning once per module and reason when the
    /// manuals on file cannot settle it. Nothing without a target.
    fn target_answer(&mut self, answer: &Answer, span: Span, what: &str) {
        let Some(target) = self.target else {
            return;
        };
        if let Answer::Unverified(why) = answer
            && !self.reported.insert(why.clone())
        {
            return;
        }
        if let Some(d) = target::diagnostic(answer, span, what, target) {
            self.diags.push(d);
        }
    }

    /// The builtin answers for `name` of `kind`, unless this module declares
    /// the name itself (then it is the module's own object, A9).
    fn target_builtin(&mut self, name: &Ident, kind: BuiltinKind) -> Option<target::BuiltinAnswer> {
        let target = self.target?;
        if self.scope.contains_key(&key(&name.text)) {
            return None;
        }
        let answer = target.builtin(&name.text, kind)?;
        let what = format!("the {} {}", kind.word(), answer.name);
        self.target_answer(&answer.version, name.span, &what);
        // The option question is moot where the release lacks it anyway.
        if let Some(option) = &answer.option
            && !matches!(answer.version, Answer::NotAvailable(_))
        {
            self.target_answer(option, name.span, &what);
        }
        Some(answer)
    }

    /// Target checks of a call to a builtin: the builtin itself, then its
    /// optional arguments (skipped when the builtin is missing altogether).
    fn check_target_call(&mut self, name: &Ident, args: &[Arg], site: CallSite) {
        let Some(target) = self.target else {
            return;
        };
        let kind = match site {
            CallSite::Statement => BuiltinKind::Instruction,
            CallSite::Expression => BuiltinKind::Function,
        };
        if self.scope.contains_key(&key(&name.text)) {
            return;
        }
        if let Some(answer) = self.target_builtin(name, kind)
            && matches!(answer.version, Answer::NotAvailable(_))
        {
            return;
        }
        for a in args {
            let (Arg::Switch { name: opt, .. } | Arg::Conditional { name: opt, .. }) = a else {
                continue;
            };
            if let Some(answer) = target.optional_argument(&name.text, &opt.text) {
                let what = format!("the argument \\{} of {}", opt.text, name.text);
                self.target_answer(&answer, opt.span, &what);
            }
        }
    }

    /// RobotWare 5 and 6 lex `Break` and `Continue` as names (lexer
    /// [`crate::lexer::ReservedWords`]). A `Break` inside a loop is then the
    /// instruction that stops program execution, which code written for
    /// RobotWare 8's BREAK statement does not mean; a RobotWare 6
    /// `Continue` calls a routine of that name. Both are legal, so they are
    /// warnings.
    fn check_loop_word_call(&mut self, name: &Ident, in_loop: bool) {
        let Some(target) = self.target else {
            return;
        };
        let k = key(&name.text);
        if self.scope.contains_key(&k) {
            return;
        }
        let message = match (k.as_str(), target.line()) {
            ("break", RobotWareLine::Rw6) if in_loop => format!(
                "in {target}, Break is the instruction that stops program execution, not a loop \
                 exit: RobotWare 6 has no BREAK statement (kernel 3HAC050946-001 rev L §2.4, p. \
                 22; instructions manual 3HAC050917-001 rev AC, p. 53)"
            ),
            ("break", RobotWareLine::Rw5) if in_loop => format!(
                "in {target}, Break is the instruction that stops program execution (3HAC16581-1 \
                 rev J, p. 32), not a loop exit"
            ),
            ("continue", RobotWareLine::Rw6) => format!(
                "{target} has no CONTINUE statement (kernel 3HAC050946-001 rev L §2.4, p. 22): \
                 this calls a routine named '{}', which this module does not declare",
                name.text
            ),
            _ => return,
        };
        self.diags.push(Diagnostic::warning(name.span, message));
    }

    /// Data types the target's release or options lack: every type name in
    /// this module's declarations that the module does not define itself.
    fn check_target_types(&mut self) {
        if self.target.is_none() {
            return;
        }
        let module = self.module;
        let mut types: Vec<&'m Ident> = Vec::new();
        for decl in &module.decls {
            match decl {
                Decl::Data(d) => types.push(&d.ty),
                Decl::Record(r) => types.extend(r.components.iter().map(|(ty, _, _)| ty)),
                Decl::Alias(a) => types.push(&a.base),
                Decl::Routine(r) => {
                    if let RoutineKind::Func { ret } = &r.kind {
                        types.push(ret);
                    }
                    for group in &r.params {
                        match group {
                            ParamGroup::Required(p) => types.push(&p.ty),
                            ParamGroup::Optional(ps) => types.extend(ps.iter().map(|p| &p.ty)),
                        }
                    }
                    types.extend(r.locals.iter().map(|l| &l.ty));
                }
                Decl::Error(_) => {}
            }
        }
        for ty in types {
            self.target_builtin(ty, BuiltinKind::DataType);
        }
    }

    /// Resolve a lower-cased type name through same-module aliases (§2.15)
    /// and the built-in alias table; other names pass through. A chain of
    /// aliases only exists where §2.15 was already reported; following it
    /// keeps that one error from cascading, and the hop limit stops a cycle
    /// (`ALIAS a b; ALIAS b a;`).
    fn resolve_type(&self, ty: &str) -> String {
        let mut current = ty;
        for _ in 0..=self.aliases.len() {
            match self.aliases.get(current) {
                Some(base) if base != current => current = base,
                _ => break,
            }
        }
        resolve_alias(current).to_owned()
    }

    /// Types whose identity the checker knows: the built-in atomic types
    /// (§2.13), the built-in record types pos, orient and pose (§2.14), and
    /// this module's own record types. Takes an alias-resolved name. Any
    /// other type may be declared in another module or installed (A9), so
    /// nothing is claimed about it.
    fn is_known_type(&self, resolved: &str) -> bool {
        matches!(
            resolved,
            "num" | "dnum" | "bool" | "string" | "pos" | "orient" | "pose"
        ) || matches!(self.scope.get(resolved), Some(ModuleSym::Record))
    }

    /// Whether `value` — of type `value_ty` — is known not to have type
    /// `want`. Types are equal when their names match once alias names are
    /// replaced by their definition types (§2.17), and a numeric literal
    /// serves num and dnum alike (§2.13: "dnum literal usage: value :=
    /// 2E+43;"). Never true when either type is unknown to the checker.
    fn known_unequal(&self, value_ty: &str, value: &Expr, want: &str) -> bool {
        let (got, want) = (self.resolve_type(value_ty), self.resolve_type(want));
        if !self.is_known_type(&got) || !self.is_known_type(&want) {
            return false;
        }
        if is_numeric_literal(value) && matches!(want.as_str(), "num" | "dnum") {
            return false;
        }
        got != want
    }

    // -- module header and scope ---------------------------------------------

    /// §9.2: "An attribute may not be specified more than once. If present,
    /// attributes must be specified in table order … noview excludes
    /// nostepin, viewonly, and readonly (and vice versa). … viewonly
    /// excludes readonly (and vice versa)."
    fn check_attributes(&mut self) {
        let module = self.module;
        let mut seen: Vec<(usize, &'static str, Span)> = Vec::new();
        for attr in &module.attributes {
            let upper = attr.text.to_ascii_uppercase();
            let Some((rank, name)) = ATTRIBUTE_ORDER
                .iter()
                .enumerate()
                .find(|(_, a)| **a == upper)
                .map(|(rank, a)| (rank, *a))
            else {
                continue; // the parser admits only the five attribute words
            };
            if seen.iter().any(|(r, ..)| *r == rank) {
                self.error(
                    attr.span,
                    format!(
                        "module attribute {name} is given twice — an attribute may be \
                         specified only once (kernel §9.2)"
                    ),
                );
                continue;
            }
            let later = seen
                .iter()
                .filter(|(r, ..)| *r > rank)
                .max_by_key(|(r, ..)| *r)
                .map(|(_, later, _)| *later);
            if let Some(later) = later {
                self.error(
                    attr.span,
                    format!(
                        "module attributes go in the order SYSMODULE, NOVIEW, NOSTEPIN, \
                         VIEWONLY, READONLY (kernel §9.2) — write {name} before {later}"
                    ),
                );
            }
            seen.push((rank, name, attr.span));
        }
        for (a, b) in ATTRIBUTE_EXCLUSIONS {
            let has_a = seen.iter().any(|(_, n, _)| *n == a);
            let span_b = seen.iter().find(|(_, n, _)| *n == b).map(|(.., s)| *s);
            if let Some(span_b) = span_b
                && has_a
            {
                self.error(
                    span_b,
                    format!("module attribute {a} excludes {b} (kernel §9.2) — keep only one"),
                );
            }
        }
    }

    fn collect_module_scope(&mut self) {
        let module = self.module;
        let module_key = key(&module.name.text);
        for decl in &module.decls {
            let (name, local, sym) = match decl {
                Decl::Data(d) => (&d.name, d.local, ModuleSym::Data(d)),
                Decl::Record(r) => {
                    self.check_record(r);
                    (&r.name, r.local, ModuleSym::Record)
                }
                Decl::Alias(a) => (&a.name, a.local, ModuleSym::Alias),
                Decl::Routine(r) => (&r.name, r.local, ModuleSym::Routine(r)),
                Decl::Error(_) => continue,
            };
            let k = key(&name.text);
            if !local && k == module_key {
                self.error(
                    name.span,
                    format!(
                        "'{}' has the same name as its module — a module and a global type, \
                         data object or routine may not share a name (kernel §9.2); rename \
                         one of them",
                        name.text
                    ),
                );
            }
            let prev_kind = self.scope.get(&k).map(ModuleSym::kind_word);
            if let Some(prev_kind) = prev_kind {
                self.error(
                    name.span,
                    format!(
                        "'{}' is already declared in this module as {prev_kind} — give one of \
                         them another name",
                        name.text
                    ),
                );
            } else {
                self.scope.insert(k, sym);
            }
        }
        // Aliases resolve once every module-level name is known.
        for decl in &module.decls {
            if let Decl::Alias(a) = decl {
                self.check_alias(a);
            }
        }
    }

    /// §2.14: a record has at least one component; component names are
    /// unique within it.
    fn check_record(&mut self, r: &RecordDecl) {
        if r.components.is_empty() {
            self.error(
                r.name.span,
                format!(
                    "record '{}' has no components — a record definition needs at least one \
                     'type name;' line (kernel §2.14)",
                    r.name.text
                ),
            );
        }
        let mut seen: HashMap<String, Span> = HashMap::new();
        for (_, comp, _) in &r.components {
            if seen.insert(key(&comp.text), comp.span).is_some() {
                self.error(
                    comp.span,
                    format!(
                        "record '{}' already has a component named '{}' — component names \
                         must be unique within a record",
                        r.name.text, comp.text
                    ),
                );
            }
        }
    }

    /// §2.15: "One alias type cannot be defined upon another alias type."
    /// Every same-module alias feeds [`Self::resolve_type`] — a rejected one
    /// too, so its uses resolve through the chain instead of each reporting
    /// a type mismatch of its own.
    fn check_alias(&mut self, a: &AliasDecl) {
        let base = key(&a.base.text);
        let base_is_alias = ALIAS_TYPES.iter().any(|(alias, _)| *alias == base)
            || matches!(self.scope.get(&base), Some(ModuleSym::Alias));
        if base_is_alias {
            self.error(
                a.base.span,
                format!(
                    "'{}' is itself an alias type — one alias type cannot be defined upon \
                     another (kernel §2.15); define '{}' on the base type instead",
                    a.base.text, a.name.text
                ),
            );
        }
        self.aliases.insert(key(&a.name.text), base);
    }

    /// §9.2: a module body holds type definitions, then data declarations,
    /// then routine declarations.
    fn check_declaration_order(&mut self) {
        let module = self.module;
        let mut phase = 0u8;
        for decl in &module.decls {
            let (this, name, what) = match decl {
                Decl::Record(r) => (0u8, &r.name, "type definition"),
                Decl::Alias(a) => (0, &a.name, "type definition"),
                Decl::Data(d) => (1, &d.name, "data declaration"),
                Decl::Routine(r) => (2, &r.name, "routine"),
                Decl::Error(_) => continue,
            };
            if this < phase {
                let after = if phase == 2 {
                    "routines"
                } else {
                    "data declarations"
                };
                self.error(
                    name.span,
                    format!(
                        "{what} '{}' comes after {after} — a module lists type definitions \
                         first, then data declarations, then routines (kernel §9.2)",
                        name.text
                    ),
                );
            } else {
                phase = this;
            }
        }
    }

    // -- constant folding ----------------------------------------------------

    fn fold_consts(&mut self) {
        let const_names: Vec<String> = self
            .module
            .decls
            .iter()
            .filter_map(|d| match d {
                Decl::Data(d) if d.kind == DataKind::Const => Some(key(&d.name.text)),
                _ => None,
            })
            .collect();
        for name in const_names {
            let mut visiting = Vec::new();
            self.fold_const_by_key(&name, &mut visiting);
        }
    }

    /// Fold the named `CONST` if it is a scalar `num` (or an alias of num,
    /// such as `errnum`); memoized, cycle-safe.
    fn fold_const_by_key(&mut self, name_key: &str, visiting: &mut Vec<String>) -> Option<f64> {
        if let Some(v) = self.const_values.get(name_key) {
            return *v;
        }
        // Extract what we need, ending the symbol-table borrow immediately.
        let info = match self.scope.get(name_key) {
            Some(ModuleSym::Data(d)) => Some((
                d.kind,
                d.dims.is_empty() && self.resolve_type(&key(&d.ty.text)) == "num",
                d.init.clone(),
                d.name.text.clone(),
                d.name.span,
            )),
            _ => None,
        };
        let (kind, scalar_num, init, name_text, name_span) = info?;
        if kind != DataKind::Const || !scalar_num {
            self.const_values.insert(name_key.to_owned(), None);
            return None;
        }
        if visiting.iter().any(|v| v == name_key) {
            self.error(
                name_span,
                format!("constant '{name_text}' is defined in terms of itself — break the cycle"),
            );
            self.const_values.insert(name_key.to_owned(), None);
            return None;
        }
        let Some(init) = init else {
            self.const_values.insert(name_key.to_owned(), None);
            return None;
        };
        visiting.push(name_key.to_owned());
        let value = self.fold_expr(&init, visiting);
        visiting.pop();
        self.const_values.insert(name_key.to_owned(), value);
        value
    }

    /// Fold a constant `num` expression; reports division by zero. Unknown
    /// names fold to `None` silently — they may be system-defined constants;
    /// variables and persistents are reported by the constant-expression
    /// rule ([`Self::check_constant_expr`]) instead.
    fn fold_expr(&mut self, e: &Expr, visiting: &mut Vec<String>) -> Option<f64> {
        match e {
            Expr::Num { value, .. } => Some(*value),
            Expr::Paren { inner, .. } => self.fold_expr(inner, visiting),
            Expr::Unary { op, operand, .. } => {
                let v = self.fold_expr(operand, visiting)?;
                match op {
                    UnOp::Neg => Some(-v),
                    UnOp::Pos => Some(v),
                    UnOp::Not => None,
                }
            }
            Expr::Binary {
                op, lhs, rhs, span, ..
            } => {
                let a = self.fold_expr(lhs, visiting);
                let b = self.fold_expr(rhs, visiting);
                let (a, b) = (a?, b?);
                if matches!(op, BinOp::Div | BinOp::IntDiv | BinOp::Mod) && b == 0.0 {
                    self.error(*span, "division by zero in a constant expression");
                    return None;
                }
                fold_binary(*op, a, b)
            }
            Expr::Ref(ident) => {
                let k = key(&ident.text);
                let is_const = matches!(
                    self.scope.get(&k),
                    Some(ModuleSym::Data(d)) if d.kind == DataKind::Const
                );
                if is_const {
                    self.fold_const_by_key(&k, visiting)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Fold a `num` expression without reporting anything: literals,
    /// arithmetic and same-module `CONST num` values (already folded by
    /// [`Self::fold_consts`]). Names bound in `locals` never fold.
    fn try_fold(&self, e: &Expr, locals: &HashMap<String, LocalSym>) -> Option<f64> {
        match e {
            Expr::Num { value, .. } => Some(*value),
            Expr::Paren { inner, .. } => self.try_fold(inner, locals),
            Expr::Unary { op, operand, .. } => {
                let v = self.try_fold(operand, locals)?;
                match op {
                    UnOp::Neg => Some(-v),
                    UnOp::Pos => Some(v),
                    UnOp::Not => None,
                }
            }
            Expr::Binary { op, lhs, rhs, .. } => {
                let a = self.try_fold(lhs, locals)?;
                let b = self.try_fold(rhs, locals)?;
                fold_binary(*op, a, b)
            }
            Expr::Ref(id) => {
                let k = key(&id.text);
                if locals.contains_key(&k) {
                    return None;
                }
                self.const_values.get(&k).copied().flatten()
            }
            _ => None,
        }
    }

    // -- data declarations ---------------------------------------------------

    fn check_module_data(&mut self) {
        let module = self.module;
        let no_locals = HashMap::new();
        for decl in &module.decls {
            if let Decl::Data(d) = decl {
                self.check_data_decl(d, true, &no_locals);
            }
        }
    }

    /// Rules for one data declaration (§2.18, §2.22–§2.24, §3.2, §3.3).
    /// `locals` binds the enclosing routine's names (empty at module level).
    fn check_data_decl(
        &mut self,
        d: &DataDecl,
        module_level: bool,
        locals: &HashMap<String, LocalSym>,
    ) {
        let name = &d.name.text;
        if !module_level {
            if d.local {
                self.error(
                    d.span,
                    format!(
                        "'{name}': LOCAL may only be used at module level, not inside a \
                         routine (kernel §2.18)"
                    ),
                );
            }
            if d.task {
                self.error(
                    d.span,
                    format!(
                        "'{name}': TASK may only be used at module level, not inside a \
                         routine (kernel §2.18)"
                    ),
                );
            }
            if d.kind == DataKind::Pers {
                self.error(
                    d.name.span,
                    format!(
                        "persistent '{name}' is declared inside a routine — persistents can \
                         be declared only at module level (kernel §2.23)"
                    ),
                );
            }
        }
        if d.kind == DataKind::Pers && d.init.is_none() && (d.local || d.task) {
            let class = if d.local { "LOCAL" } else { "TASK" };
            self.error(
                d.name.span,
                format!(
                    "{class} persistent '{name}' must be initialized — only system-global \
                     persistents may omit the initial value (kernel §2.23)"
                ),
            );
        }
        if d.kind == DataKind::Const && d.init.is_none() {
            self.error(
                d.name.span,
                format!(
                    "constant '{name}' needs a value: CONST {} {name} := <constant \
                     expression>; (kernel §2.24)",
                    d.ty.text
                ),
            );
        }
        if d.dims.len() > 3 {
            self.error(
                d.name.span,
                format!(
                    "'{name}' has {} dimensions — arrays have degree 1, 2 or 3 (kernel \
                     §2.22–§2.24)",
                    d.dims.len()
                ),
            );
        }
        for dim in &d.dims {
            self.check_constant_expr(dim, locals, "an array dimension");
            if let Some(v) = self.try_fold(dim, locals)
                && (v.fract() != 0.0 || v <= 0.0)
            {
                self.error(
                    dim.span(),
                    format!(
                        "array dimensions must be integers greater than 0 (kernel \
                         §2.22–§2.24); this one is {v}"
                    ),
                );
            }
        }
        let Some(init) = &d.init else { return };
        if d.kind == DataKind::Pers {
            if let Some(bad) = first_non_literal(init) {
                self.error(
                    bad.span(),
                    format!(
                        "the initial value of persistent '{name}' must be a literal \
                         expression — a literal (a sign may precede a number) or an aggregate \
                         of literals (kernel §3.3)"
                    ),
                );
            }
        } else {
            self.check_constant_expr(init, locals, &format!("the initializer of '{name}'"));
        }
        if d.dims.is_empty() {
            // Array initializers are aggregates: left to later phases.
            let declared = key(&d.ty.text);
            if let Some(init_ty) = self.trivial_type(init, locals)
                && self.known_unequal(&init_ty, init, &declared)
            {
                self.error(
                    init.span(),
                    format!("'{name}' is declared {declared}, but its initializer is a {init_ty}"),
                );
            }
        }
    }

    /// §3.2: a constant expression "may not at any level contain variables,
    /// persistents or function calls". Parameters are not flagged: the
    /// manual names variables and persistents only.
    fn check_constant_expr(&mut self, e: &Expr, locals: &HashMap<String, LocalSym>, what: &str) {
        match e {
            Expr::Call { name, span, .. } => self.error(
                *span,
                format!(
                    "{what} must be a constant expression, but it calls '{}' — function \
                     calls are not allowed there (kernel §3.2)",
                    name.text
                ),
            ),
            Expr::Ref(id) => {
                if let Some(word) = self.variable_word(id, locals) {
                    self.error(
                        id.span,
                        format!(
                            "'{}' is a {word} — {what} must be a constant expression (no \
                             variables, persistents or function calls; kernel §3.2)",
                            id.text
                        ),
                    );
                }
            }
            Expr::Index { base, indices, .. } => {
                self.check_constant_expr(base, locals, what);
                for i in indices {
                    self.check_constant_expr(i, locals, what);
                }
            }
            Expr::Field { base, .. } => self.check_constant_expr(base, locals, what),
            Expr::Unary { operand, .. } => self.check_constant_expr(operand, locals, what),
            Expr::Binary { lhs, rhs, .. } => {
                self.check_constant_expr(lhs, locals, what);
                self.check_constant_expr(rhs, locals, what);
            }
            Expr::Aggregate { items, .. } => {
                for i in items {
                    self.check_constant_expr(i, locals, what);
                }
            }
            Expr::Paren { inner, .. } => self.check_constant_expr(inner, locals, what),
            Expr::Num { .. } | Expr::Str { .. } | Expr::Bool { .. } | Expr::Error { .. } => {}
        }
    }

    /// "variable" / "persistent" when `id` names one (routine scope first).
    fn variable_word(
        &self,
        id: &Ident,
        locals: &HashMap<String, LocalSym>,
    ) -> Option<&'static str> {
        let k = key(&id.text);
        if let Some(l) = locals.get(&k) {
            return match l.kind {
                LocalKind::Data(DataKind::Var) => Some("variable"),
                LocalKind::Data(DataKind::Pers) => Some("persistent"),
                _ => None,
            };
        }
        match self.scope.get(&k) {
            Some(ModuleSym::Data(d)) => match d.kind {
                DataKind::Var => Some("variable"),
                DataKind::Pers => Some("persistent"),
                DataKind::Const => None,
            },
            _ => None,
        }
    }

    // -- routines ------------------------------------------------------------

    fn check_routine(&mut self, routine: &'m RoutineDecl) {
        let name = &routine.name.text;
        // Parameters and locals share the routine scope; duplicates within it
        // are errors. Hiding a module name is allowed (§2.20).
        let mut locals: HashMap<String, LocalSym> = HashMap::new();
        for group in &routine.params {
            let (params, optional): (Vec<&Param>, bool) = match group {
                ParamGroup::Required(p) => (vec![p], false),
                ParamGroup::Optional(ps) => (ps.iter().collect(), true),
            };
            for p in params {
                self.check_param(p, optional);
                match locals.entry(key(&p.name.text)) {
                    Entry::Vacant(slot) => {
                        slot.insert(LocalSym {
                            ty: key(&p.ty.text),
                            is_array: p.dims.is_some(),
                            kind: LocalKind::Param(p.mode),
                            optional,
                        });
                    }
                    Entry::Occupied(_) => self.error(
                        p.name.span,
                        format!(
                            "parameter '{}' is declared twice in '{name}' — rename one",
                            p.name.text
                        ),
                    ),
                }
            }
        }
        for d in &routine.locals {
            match locals.entry(key(&d.name.text)) {
                Entry::Vacant(slot) => {
                    slot.insert(LocalSym {
                        ty: key(&d.ty.text),
                        is_array: !d.dims.is_empty(),
                        kind: LocalKind::Data(d.kind),
                        optional: false,
                    });
                }
                Entry::Occupied(_) => self.error(
                    d.name.span,
                    format!(
                        "'{}' is already a parameter or local of '{name}' — rename one of them",
                        d.name.text
                    ),
                ),
            }
        }
        for d in &routine.locals {
            self.check_data_decl(d, false, &locals);
        }

        if routine.backward.is_some() && !matches!(routine.kind, RoutineKind::Proc) {
            self.error(
                routine.name.span,
                format!(
                    "'{name}' has a BACKWARD handler, but only procedures can have one \
                     (kernel §5.4–§5.6)"
                ),
            );
        }
        if matches!(routine.kind, RoutineKind::Func { .. })
            && !contains_return(&routine.body)
            && !routine
                .error
                .as_ref()
                .is_some_and(|(_, stmts)| contains_return(stmts))
        {
            self.error(
                routine.name.span,
                format!(
                    "function '{name}' has no RETURN statement — the evaluation of a function \
                     must be terminated by RETURN <value>; (kernel §5.5)"
                ),
            );
        }
        if let Some((numbers, _)) = &routine.error {
            for n in numbers {
                if !matches!(n, Expr::Num { .. } | Expr::Ref(_) | Expr::Error { .. }) {
                    self.error(
                        n.span(),
                        "an ERROR list item must be a number or the name of a constant, \
                         variable or persistent (kernel §7.2)",
                    );
                }
            }
        }

        let mut sections: Vec<(SectionKind, &[Stmt])> =
            vec![(SectionKind::Body, routine.body.as_slice())];
        if let Some(b) = &routine.backward {
            sections.push((SectionKind::Backward, b.as_slice()));
        }
        if let Some((_, b)) = &routine.error {
            sections.push((SectionKind::Error, b.as_slice()));
        }
        if let Some(b) = &routine.undo {
            sections.push((SectionKind::Undo, b.as_slice()));
        }

        // Labels are routine-wide (§4.4); GOTOs may not enter a statement list
        // (§4.7): the label's list must be the GOTO's own or an enclosing one.
        let mut jumps = Jumps::default();
        for &(_, stmts) in &sections {
            jumps.next_list += 1;
            let mut path = vec![jumps.next_list];
            jumps.collect(stmts, &mut path);
        }
        self.diags.append(&mut jumps.diags);
        for (label, path) in &jumps.gotos {
            match jumps.label(&key(&label.text)) {
                None => self.error(
                    label.span,
                    format!(
                        "GOTO target '{0}' is not a label in this routine — declare it as \
                         '{0}:' or fix the name",
                        label.text
                    ),
                ),
                Some(site) if !path.starts_with(&site.path) => self.error(
                    label.span,
                    format!(
                        "GOTO '{}' would jump into another statement list — a goto may not \
                         transfer control into a statement list such as an IF/ELSE branch, a \
                         loop or TEST body, or another routine section (kernel §4.7)",
                        label.text
                    ),
                ),
                Some(_) => {}
            }
        }
        for site in &jumps.labels {
            if locals.contains_key(&site.key) {
                self.error(
                    site.name.span,
                    format!(
                        "label '{}' has the same name as a parameter or data object of \
                         '{name}' — a label may not share a name with a routine data object \
                         (kernel §2.20, §4.4)",
                        site.name.text
                    ),
                );
            }
        }

        for &(section, stmts) in &sections {
            let cx = StmtCx {
                section,
                in_loop: false,
            };
            self.check_list(stmts, cx, routine, &mut locals);
        }
    }

    /// §5.2: "The special type switch may (only) be assigned to optional
    /// parameters"; its grammar is `'switch' <identifier>` — no access mode,
    /// no dimensions. Array parameters have degree 1–3 like every array.
    fn check_param(&mut self, p: &Param, optional: bool) {
        let name = &p.name.text;
        if p.ty.eq_ignore_case("switch") {
            if !optional {
                self.error(
                    p.name.span,
                    format!(
                        "switch parameter '{name}' must be optional — write \\switch {name} \
                         (kernel §5.2)"
                    ),
                );
            }
            if p.mode.is_some() {
                self.error(
                    p.span,
                    format!(
                        "switch parameter '{name}' cannot have an access mode — a switch \
                         carries no value (kernel §5.2)"
                    ),
                );
            }
            if p.dims.is_some() {
                self.error(
                    p.span,
                    format!("switch parameter '{name}' cannot be an array (kernel §5.2)"),
                );
            }
        }
        if let Some(n) = p.dims
            && n > 3
        {
            self.error(
                p.span,
                format!(
                    "parameter '{name}' has {n} dimensions — arrays have degree 1, 2 or 3 \
                     (kernel §2.22–§2.24)"
                ),
            );
        }
    }

    fn check_list(
        &mut self,
        stmts: &[Stmt],
        cx: StmtCx,
        routine: &RoutineDecl,
        locals: &mut HashMap<String, LocalSym>,
    ) {
        for stmt in stmts {
            self.check_stmt(stmt, cx, routine, locals);
        }
    }

    fn check_stmt(
        &mut self,
        stmt: &Stmt,
        cx: StmtCx,
        routine: &RoutineDecl,
        locals: &mut HashMap<String, LocalSym>,
    ) {
        match stmt {
            Stmt::Assign { target, value, .. } => {
                self.check_assign(target, value, locals);
                self.check_expr(value, locals);
                self.check_expr(target, locals);
            }
            Stmt::Call { name, args, .. } => {
                self.check_loop_word_call(name, cx.in_loop);
                self.check_call(name, args, CallSite::Statement, locals);
                for a in args {
                    for e in a.exprs() {
                        self.check_expr(e, locals);
                    }
                }
            }
            Stmt::If {
                arms, else_body, ..
            } => {
                for (cond, body) in arms {
                    self.check_condition(cond, locals);
                    self.check_expr(cond, locals);
                    self.check_list(body, cx, routine, locals);
                }
                if let Some(body) = else_body {
                    self.check_list(body, cx, routine, locals);
                }
            }
            Stmt::While { cond, body, .. } => {
                self.check_condition(cond, locals);
                self.check_expr(cond, locals);
                let inner = StmtCx {
                    in_loop: true,
                    ..cx
                };
                self.check_list(body, inner, routine, locals);
            }
            Stmt::For {
                var,
                from,
                to,
                step,
                body,
                ..
            } => {
                for bound in [Some(from), Some(to), step.as_ref()].into_iter().flatten() {
                    self.check_expr(bound, locals);
                    // "must all have num (numeric) type": whether "numeric"
                    // admits dnum is not stated, so dnum is never reported.
                    if let Some(ty) = self.trivial_type(bound, locals)
                        && self.known_unequal(&ty, bound, "num")
                        && self.resolve_type(&ty) != "dnum"
                    {
                        self.error(
                            bound.span(),
                            format!(
                                "FOR bounds and STEP must be num (kernel §4.18); this one is a \
                                 {ty}"
                            ),
                        );
                    }
                }
                // The loop variable is a read-only num scoped to the loop
                // body that hides any other object with its name (§4.18).
                let k = key(&var.text);
                let prev = locals.insert(
                    k.clone(),
                    LocalSym {
                        ty: "num".to_owned(),
                        is_array: false,
                        kind: LocalKind::LoopVar,
                        optional: false,
                    },
                );
                let inner = StmtCx {
                    in_loop: true,
                    ..cx
                };
                self.check_list(body, inner, routine, locals);
                match prev {
                    Some(p) => {
                        locals.insert(k, p);
                    }
                    None => {
                        locals.remove(&k);
                    }
                }
            }
            Stmt::Test {
                subject,
                cases,
                default,
                ..
            } => {
                self.check_expr(subject, locals);
                // A literal subject takes its type from context (num or
                // dnum, §2.13): only a typed subject is compared against.
                let subject_ty = if is_numeric_literal(subject) {
                    None
                } else {
                    self.trivial_type(subject, locals)
                };
                for case in cases {
                    for v in &case.values {
                        self.check_expr(v, locals);
                        if let Some(s) = &subject_ty
                            && let Some(vt) = self.trivial_type(v, locals)
                            && self.known_unequal(&vt, v, s)
                        {
                            self.error(
                                v.span(),
                                format!(
                                    "this CASE value is a {vt}, but the TEST expression is a \
                                     {s} — test values must have the expression's type \
                                     (kernel §4.20)"
                                ),
                            );
                        }
                    }
                    self.check_list(&case.body, cx, routine, locals);
                }
                if let Some(body) = default {
                    self.check_list(body, cx, routine, locals);
                }
            }
            Stmt::Connect {
                interrupt, trap, ..
            } => {
                self.check_expr(interrupt, locals);
                self.check_connect_target(interrupt, locals);
                let wrong_kind = match self.scope.get(&key(&trap.text)) {
                    Some(ModuleSym::Routine(r)) if matches!(r.kind, RoutineKind::Trap) => None,
                    Some(sym) => Some(sym.kind_word()),
                    None => None, // may live in another module (A9)
                };
                if let Some(kind_word) = wrong_kind {
                    self.error(
                        trap.span,
                        format!(
                            "CONNECT needs a TRAP routine after WITH, but '{}' is {kind_word}",
                            trap.text
                        ),
                    );
                }
            }
            Stmt::Return { value, span } => {
                self.check_return(value.as_ref(), *span, routine, locals);
            }
            Stmt::Raise { error, span } => self.check_raise(error.as_ref(), *span, cx, locals),
            Stmt::Break { span } | Stmt::Continue { span } => {
                let is_break = matches!(stmt, Stmt::Break { .. });
                let (word, section) = if is_break {
                    ("BREAK", "§4.8")
                } else {
                    ("CONTINUE", "§4.9")
                };
                if let Some(target) = self.target {
                    let answer = target.language(LanguageFeature::BreakContinue);
                    self.target_answer(&answer, *span, &format!("the {word} statement"));
                    if matches!(answer, Answer::NotAvailable(_)) {
                        return;
                    }
                }
                if !cx.in_loop {
                    // Without a target the RobotWare 8 reading applies; a
                    // RobotWare 5 or 6 program may mean the Break
                    // instruction (3HAC16581-1 rev J p. 32; 3HAC050917-001
                    // rev AC p. 53).
                    let hint = if is_break && self.target.is_none() {
                        " — in RobotWare 5 and 6, Break is the instruction that stops program \
                         execution: check the program against such a target if it is meant for \
                         one"
                    } else {
                        ""
                    };
                    self.error(
                        *span,
                        format!(
                            "{word} may only be used inside a WHILE or FOR loop (kernel \
                             {section}){hint}"
                        ),
                    );
                }
            }
            Stmt::Retry { span } => {
                if cx.section != SectionKind::Error {
                    self.error(
                        *span,
                        "RETRY can only appear in the ERROR handler of a routine (kernel §4.13)",
                    );
                }
            }
            Stmt::TryNext { span } => {
                if cx.section != SectionKind::Error {
                    self.error(
                        *span,
                        "TRYNEXT can only appear in the ERROR handler of a routine (kernel \
                         §4.14)",
                    );
                }
            }
            // GOTO and labels are checked per routine (§4.4, §4.7).
            Stmt::Goto { .. } | Stmt::Label { .. } | Stmt::Exit { .. } | Stmt::Error { .. } => {}
        }
    }

    /// §4.10: procedures and traps return no value; a function returns a
    /// value of its own type (§5.5).
    fn check_return(
        &mut self,
        value: Option<&Expr>,
        span: Span,
        routine: &RoutineDecl,
        locals: &HashMap<String, LocalSym>,
    ) {
        if let Some(e) = value {
            self.check_expr(e, locals);
        }
        let name = &routine.name.text;
        match (&routine.kind, value) {
            (RoutineKind::Proc, Some(e)) => self.error(
                e.span(),
                format!("procedure '{name}' returns no value — write RETURN; (kernel §4.10)"),
            ),
            (RoutineKind::Trap, Some(e)) => self.error(
                e.span(),
                format!("trap routine '{name}' returns no value — write RETURN; (kernel §4.10)"),
            ),
            (RoutineKind::Func { .. }, None) => self.error(
                span,
                format!(
                    "function '{name}' must return a value — write RETURN <expression>; \
                     (kernel §4.10, §5.5)"
                ),
            ),
            (RoutineKind::Func { ret }, Some(e)) => {
                if let Some(got) = self.trivial_type(e, locals)
                    && self.known_unequal(&got, e, &key(&ret.text))
                {
                    self.error(
                        e.span(),
                        format!(
                            "function '{name}' returns {}, but this RETURN gives a {got} — the \
                             types must be equal (kernel §4.10)",
                            ret.text
                        ),
                    );
                }
            }
            (RoutineKind::Proc | RoutineKind::Trap, None) => {}
        }
    }

    /// §4.11: a numbered RAISE (an integer 1..90) must not appear in an
    /// ERROR handler; a bare RAISE (re-raise) may only occur in one.
    fn check_raise(
        &mut self,
        error: Option<&Expr>,
        span: Span,
        cx: StmtCx,
        locals: &HashMap<String, LocalSym>,
    ) {
        let in_handler = cx.section == SectionKind::Error;
        let Some(e) = error else {
            if !in_handler {
                self.error(
                    span,
                    "RAISE without an error number may only occur in an ERROR handler, where \
                     it re-raises the current error (kernel §4.11)",
                );
            }
            return;
        };
        self.check_expr(e, locals);
        if in_handler {
            self.error(
                span,
                "RAISE with an error number must not appear in an ERROR handler — write \
                 RAISE; to propagate the current error (kernel §4.11)",
            );
        }
        if let Some(v) = self.try_fold(e, locals)
            && (v.fract() != 0.0 || !(1.0..=90.0).contains(&v))
        {
            self.error(
                e.span(),
                format!(
                    "RAISE error numbers must be integers from 1 to 90 (kernel §4.11); this \
                     one is {v}"
                ),
            );
        }
    }

    /// Assignment-specific checks: constants and the FOR loop variable are
    /// not assignable (§2.24, §4.18); trivially-known type mismatches (§4.5).
    fn check_assign(&mut self, target: &Expr, value: &Expr, locals: &HashMap<String, LocalSym>) {
        if let Some(root) = lvalue_root(target) {
            let k = key(&root.text);
            let problem = match locals.get(&k).map(|l| l.kind) {
                Some(LocalKind::LoopVar) => Some(format!(
                    "'{}' is the FOR loop variable — it is read-only inside the loop (kernel \
                     §4.18); copy it into a variable and change the copy",
                    root.text
                )),
                Some(LocalKind::Data(DataKind::Const)) => Some(const_assignment(&root.text)),
                Some(_) => None,
                None => match self.scope.get(&k) {
                    Some(ModuleSym::Data(d)) if d.kind == DataKind::Const => {
                        Some(const_assignment(&d.name.text))
                    }
                    _ => None,
                },
            };
            if let Some(message) = problem {
                self.error(root.span, message);
            }
        } else {
            self.error(
                target.span(),
                "the left side of ':=' must be a variable, an array element, or a record \
                 component",
            );
        }

        if let Some(t_ty) = self.trivial_type(target, locals)
            && let Some(v_ty) = self.trivial_type(value, locals)
            && self.known_unequal(&v_ty, value, &t_ty)
        {
            self.error(
                value.span(),
                format!("cannot assign a {v_ty} value to a {t_ty} target"),
            );
        }
    }

    /// Conditions must be bool where the type is trivially known.
    fn check_condition(&mut self, cond: &Expr, locals: &HashMap<String, LocalSym>) {
        if let Some(ty) = self.trivial_type(cond, locals)
            && self.known_unequal(&ty, cond, "bool")
        {
            self.error(
                cond.span(),
                format!("this condition has type {ty}, but IF/WHILE need a bool"),
            );
        }
    }

    /// §4.15: "The connect target must have num (or alias for num) type and
    /// must be (or represent) a module variable (not a routine variable). If
    /// a parameter is used as connect target it must be a VAR or INOUT/VAR
    /// parameter."
    fn check_connect_target(&mut self, target: &Expr, locals: &HashMap<String, LocalSym>) {
        let Some(root) = lvalue_root(target) else {
            self.error(
                target.span(),
                "CONNECT needs a variable or parameter before WITH, not a computed value \
                 (kernel §4.15)",
            );
            return;
        };
        let k = key(&root.text);
        let problem = if let Some(l) = locals.get(&k) {
            match l.kind {
                LocalKind::Param(Some(ParamMode::Var | ParamMode::Inout)) => None,
                LocalKind::Param(None) => Some("an IN parameter"),
                LocalKind::Param(Some(ParamMode::Pers)) => Some("a PERS parameter"),
                LocalKind::Data(_) => Some("a routine data object"),
                LocalKind::LoopVar => Some("the FOR loop variable"),
            }
        } else {
            match self.scope.get(&k) {
                Some(ModuleSym::Data(d)) => match d.kind {
                    DataKind::Var => None,
                    DataKind::Pers => Some("a persistent"),
                    DataKind::Const => Some("a constant"),
                },
                _ => None, // declared elsewhere (A9)
            }
        };
        if let Some(what) = problem {
            self.error(
                root.span,
                format!(
                    "CONNECT's target must be a module variable or a VAR/INOUT parameter \
                     (kernel §4.15) — '{}' is {what}",
                    root.text
                ),
            );
        } else if matches!(target, Expr::Ref(_))
            && let Some(ty) = self.trivial_type(target, locals)
            && self.known_unequal(&ty, target, "num")
        {
            self.error(
                target.span(),
                format!(
                    "CONNECT's target must have type num or an alias of num such as intnum \
                     (kernel §4.15) — '{}' is {ty}",
                    root.text
                ),
            );
        }
    }

    /// Expression walk: function-call checks, recursion into operands.
    fn check_expr(&mut self, e: &Expr, locals: &HashMap<String, LocalSym>) {
        match e {
            Expr::Call { name, args, .. } => {
                self.check_call(name, args, CallSite::Expression, locals);
                for a in args {
                    for x in a.exprs() {
                        self.check_expr(x, locals);
                    }
                }
            }
            Expr::Index { base, indices, .. } => {
                self.check_expr(base, locals);
                for i in indices {
                    self.check_expr(i, locals);
                }
            }
            Expr::Field { base, .. } => self.check_expr(base, locals),
            Expr::Unary { operand, .. } => self.check_expr(operand, locals),
            Expr::Binary { op, lhs, rhs, span } => {
                // `pos / num` (multiplication operators table): judged where
                // the dividend's type is trivially known.
                if let Some(target) = self.target
                    && matches!(op, BinOp::Div)
                    && self
                        .trivial_type(lhs, locals)
                        .is_some_and(|ty| self.resolve_type(&ty) == "pos")
                {
                    let answer = target.language(LanguageFeature::PosDivision);
                    self.target_answer(&answer, *span, "dividing a pos");
                }
                self.check_expr(lhs, locals);
                self.check_expr(rhs, locals);
            }
            Expr::Aggregate { items, .. } => {
                for i in items {
                    self.check_expr(i, locals);
                }
            }
            Expr::Paren { inner, .. } => self.check_expr(inner, locals),
            _ => {}
        }
    }

    /// Same-module callee details, or `None` (builtins, other modules — A9).
    fn callee_info(&self, name: &Ident) -> Option<CalleeInfo> {
        let Some(ModuleSym::Routine(r)) = self.scope.get(&key(&name.text)) else {
            return None;
        };
        let info = |p: &Param, position: usize| ParamInfo {
            key: key(&p.name.text),
            display: p.name.text.clone(),
            mode: p.mode,
            is_switch: p.ty.eq_ignore_case("switch"),
            position,
        };
        let mut required = Vec::new();
        let mut optional = Vec::new();
        for (position, group) in r.params.iter().enumerate() {
            match group {
                ParamGroup::Required(p) => required.push(info(p, position)),
                ParamGroup::Optional(ps) => {
                    optional.extend(ps.iter().map(|p| info(p, position)));
                }
            }
        }
        Some(CalleeInfo {
            callee: r.name.text.clone(),
            kind: r.kind.clone(),
            required,
            optional,
        })
    }

    /// Call checks. Conditional arguments are checked for every call; the
    /// rest only against a *same-module* callee (A9).
    fn check_call(
        &mut self,
        name: &Ident,
        args: &[Arg],
        site: CallSite,
        locals: &HashMap<String, LocalSym>,
    ) {
        for a in args {
            if let Arg::Conditional {
                name: opt, param, ..
            } = a
            {
                self.check_conditional_operand(opt, param, locals);
            }
        }
        self.check_target_call(name, args, site);
        let Some(info) = self.callee_info(name) else {
            return;
        };
        let callee = &info.callee;

        match (&info.kind, site) {
            (RoutineKind::Proc, CallSite::Expression) => {
                self.error(
                    name.span,
                    format!(
                        "'{callee}' is a procedure — it returns no value and cannot be used \
                         inside an expression"
                    ),
                );
                return;
            }
            (RoutineKind::Func { .. }, CallSite::Statement) => {
                self.error(
                    name.span,
                    format!(
                        "'{callee}' is a function — its value must be used, for example \
                         'x := {callee}(...);'"
                    ),
                );
            }
            (RoutineKind::Trap, _) => {
                self.error(
                    name.span,
                    format!(
                        "'{callee}' is a trap routine — it runs via CONNECT and interrupts, \
                         not by calling it"
                    ),
                );
                return;
            }
            _ => {}
        }

        // Required arguments (positional or named) bind to the required
        // parameters in order (§3.11).
        let required_args: Vec<&Arg> = args.iter().filter(|a| a.is_required()).collect();
        let arity_ok = required_args.len() == info.required.len();
        if !arity_ok {
            self.error(
                name.span,
                format!(
                    "'{callee}' takes {} required argument{}, but {} {} given",
                    info.required.len(),
                    if info.required.len() == 1 { "" } else { "s" },
                    required_args.len(),
                    if required_args.len() == 1 {
                        "was"
                    } else {
                        "were"
                    },
                ),
            );
        }
        for (arg, param) in required_args.iter().zip(&info.required) {
            if let Arg::Named { name: arg_name, .. } = arg
                && key(&arg_name.text) != param.key
            {
                self.error(
                    arg_name.span,
                    format!(
                        "'{callee}' expects its parameter '{}' here, but this argument is \
                         named '{}' — required arguments bind in parameter order (kernel \
                         §3.11)",
                        param.display, arg_name.text
                    ),
                );
            }
            if let Some(value) = arg.required_value() {
                self.check_arg_mode(callee, param, value, locals);
            }
        }

        // Optional and conditional arguments.
        let mut present: Vec<(usize, &Ident)> = Vec::new();
        for a in args {
            let (opt, value, conditional) = match a {
                Arg::Switch { name, value, .. } => (name, value.as_ref(), false),
                Arg::Conditional { name, .. } => (name, None, true),
                _ => continue,
            };
            let Some(param) = info.optional.iter().find(|p| p.key == key(&opt.text)) else {
                let names: Vec<&str> = info.optional.iter().map(|p| p.display.as_str()).collect();
                self.error(
                    opt.span,
                    format!(
                        "'{callee}' has no optional parameter '\\{}' — its optional parameters \
                         are: {}",
                        opt.text,
                        if names.is_empty() {
                            "none".to_owned()
                        } else {
                            names.join(", ")
                        }
                    ),
                );
                continue;
            };
            if let Some(value) = value {
                if param.is_switch {
                    self.error(
                        value.span(),
                        format!(
                            "'\\{0}' is a switch — switch arguments carry no value (kernel \
                             §3.11); write '\\{0}'",
                            opt.text
                        ),
                    );
                } else {
                    self.check_arg_mode(callee, param, value, locals);
                }
            }
            // Mutually exclusive alternatives: at most one present (§3.11).
            // Conditional arguments may name several (only one may turn out
            // present at run time), so they do not count here.
            if !conditional {
                let other = present
                    .iter()
                    .find(|(pos, _)| *pos == param.position)
                    .map(|(_, other)| other.text.clone());
                if let Some(other) = other {
                    self.error(
                        opt.span,
                        format!(
                            "'\\{}' and '\\{other}' exclude each other in '{callee}' — give at \
                             most one of them (kernel §3.11)",
                            opt.text
                        ),
                    );
                } else {
                    present.push((param.position, opt));
                }
            }
        }

        // Present arguments follow the parameter order (§3.11).
        if arity_ok {
            let mut required_iter = info.required.iter();
            let mut last: Option<(usize, String)> = None;
            for a in args {
                let placed = if a.is_required() {
                    required_iter
                        .next()
                        .map(|p| (p.position, p.display.clone()))
                } else {
                    let opt = match a {
                        Arg::Switch { name, .. } | Arg::Conditional { name, .. } => Some(name),
                        _ => None,
                    };
                    opt.and_then(|opt| {
                        info.optional
                            .iter()
                            .find(|p| p.key == key(&opt.text))
                            .map(|p| (p.position, format!("\\{}", p.display)))
                    })
                };
                let Some((position, label)) = placed else {
                    continue;
                };
                if let Some((last_position, last_label)) = &last
                    && position < *last_position
                {
                    self.error(
                        a.span(),
                        format!(
                            "arguments to '{callee}' must follow its parameter order (kernel \
                             §3.11) — '{label}' is declared before '{last_label}'"
                        ),
                    );
                    break;
                }
                last = Some((position, label));
            }
        }
    }

    /// §3.11: in `\name ? param`, `param` must be an optional parameter of
    /// the calling routine.
    fn check_conditional_operand(
        &mut self,
        opt: &Ident,
        param: &Expr,
        locals: &HashMap<String, LocalSym>,
    ) {
        let problem = match param {
            Expr::Ref(id) => match locals.get(&key(&id.text)) {
                Some(l) if matches!(l.kind, LocalKind::Param(_)) && l.optional => None,
                Some(l) if matches!(l.kind, LocalKind::Param(_)) => {
                    Some(format!("'{}' is a required parameter", id.text))
                }
                _ => Some(format!("'{}' is not a parameter of this routine", id.text)),
            },
            _ => Some("the operand after '?' is not a parameter name".to_owned()),
        };
        if let Some(problem) = problem {
            self.error(
                param.span(),
                format!(
                    "a conditional argument '\\{} ? …' must name an optional parameter of the \
                     calling routine (kernel §3.11) — {problem}",
                    opt.text
                ),
            );
        }
    }

    /// The argument-legality table row of an argument (§5.2, p. 91).
    fn arg_class(&self, e: &Expr, locals: &HashMap<String, LocalSym>) -> ArgClass {
        let Some(root) = lvalue_root(e) else {
            return ArgClass::OtherExpression;
        };
        let k = key(&root.text);
        if let Some(l) = locals.get(&k) {
            return match l.kind {
                LocalKind::LoopVar => ArgClass::ReadonlyVariable,
                LocalKind::Param(None) => ArgClass::ParamIn,
                LocalKind::Param(Some(ParamMode::Var)) => ArgClass::ParamVar,
                LocalKind::Param(Some(ParamMode::Pers)) => ArgClass::ParamPers,
                LocalKind::Param(Some(ParamMode::Inout)) => ArgClass::ParamInout,
                LocalKind::Data(DataKind::Const) => ArgClass::Constant,
                LocalKind::Data(DataKind::Var) => ArgClass::Variable,
                LocalKind::Data(DataKind::Pers) => ArgClass::Unknown,
            };
        }
        match self.scope.get(&k) {
            Some(ModuleSym::Data(d)) => match d.kind {
                DataKind::Const => ArgClass::Constant,
                DataKind::Var => ArgClass::Variable,
                DataKind::Pers => ArgClass::Unknown,
            },
            _ => ArgClass::Unknown,
        }
    }

    /// Report an argument the parameter's access mode does not accept.
    fn check_arg_mode(
        &mut self,
        callee: &str,
        param: &ParamInfo,
        value: &Expr,
        locals: &HashMap<String, LocalSym>,
    ) {
        let class = self.arg_class(value, locals);
        if arg_legal(param.mode, class) {
            return;
        }
        let mode_word = match param.mode {
            Some(ParamMode::Var) => "VAR",
            Some(ParamMode::Pers) => "PERS",
            _ => "INOUT",
        };
        let p = &param.display;
        let message = match lvalue_root(value) {
            Some(root) if class != ArgClass::OtherExpression => format!(
                "parameter '{p}' of '{callee}' is {mode_word} — '{}' is {}, which a \
                 {mode_word} parameter cannot take (kernel §5.2)",
                root.text,
                class.describe()
            ),
            _ => format!(
                "parameter '{p}' of '{callee}' is {mode_word} — the argument must be a variable \
                 (or element/component), not a computed value"
            ),
        };
        self.error(value.span(), message);
    }

    /// The type of an expression when it is knowable without inference:
    /// literals, direct references, unary ops, and same-module function
    /// calls. `None` = unknown, check nothing.
    fn trivial_type(&self, e: &Expr, locals: &HashMap<String, LocalSym>) -> Option<String> {
        match e {
            Expr::Num { .. } => Some("num".to_owned()),
            Expr::Str { .. } => Some("string".to_owned()),
            Expr::Bool { .. } => Some("bool".to_owned()),
            Expr::Paren { inner, .. } => self.trivial_type(inner, locals),
            Expr::Unary { op, operand, .. } => match op {
                UnOp::Not => Some("bool".to_owned()),
                UnOp::Neg | UnOp::Pos => self.trivial_type(operand, locals).filter(|t| t == "num"),
            },
            Expr::Ref(id) => {
                let k = key(&id.text);
                if let Some(l) = locals.get(&k) {
                    if l.is_array {
                        return None; // whole-array use: left to later phases
                    }
                    return Some(l.ty.clone());
                }
                match self.scope.get(&k) {
                    Some(ModuleSym::Data(d)) if d.dims.is_empty() => Some(key(&d.ty.text)),
                    _ => None,
                }
            }
            Expr::Index { base, .. } => {
                // An element of an array has the array's declared type.
                if let Expr::Ref(id) = base.as_ref() {
                    let k = key(&id.text);
                    if let Some(l) = locals.get(&k) {
                        return l.is_array.then(|| l.ty.clone());
                    }
                    if let Some(ModuleSym::Data(d)) = self.scope.get(&k)
                        && !d.dims.is_empty()
                    {
                        return Some(key(&d.ty.text));
                    }
                }
                None
            }
            Expr::Call { name, .. } => match self.scope.get(&key(&name.text)) {
                Some(ModuleSym::Routine(r)) => match &r.kind {
                    RoutineKind::Func { ret } => Some(key(&ret.text)),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    }
}

/// Where a call appears.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CallSite {
    Statement,
    Expression,
}

fn const_assignment(name: &str) -> String {
    format!("cannot assign to '{name}' — it is declared CONST; use VAR or PERS if it must change")
}

/// A numeric literal, possibly signed or parenthesized. It takes num or dnum
/// type from its context (§2.13: "dnum literal usage: value := 2E+43;").
fn is_numeric_literal(e: &Expr) -> bool {
    match e {
        Expr::Num { .. } => true,
        Expr::Paren { inner, .. } => is_numeric_literal(inner),
        Expr::Unary {
            op: UnOp::Neg | UnOp::Pos,
            operand,
            ..
        } => is_numeric_literal(operand),
        _ => false,
    }
}

/// Arithmetic on folded `num` values; `None` where the result is not a
/// plain number (comparisons, logic) or undefined (division by zero, DIV /
/// MOD on non-integers).
fn fold_binary(op: BinOp, a: f64, b: f64) -> Option<f64> {
    match op {
        BinOp::Add => Some(a + b),
        BinOp::Sub => Some(a - b),
        BinOp::Mul => Some(a * b),
        BinOp::Div => (b != 0.0).then(|| a / b),
        BinOp::IntDiv | BinOp::Mod => {
            if b == 0.0 || a.fract() != 0.0 || b.fract() != 0.0 {
                return None;
            }
            Some(if op == BinOp::IntDiv {
                (a / b).trunc()
            } else {
                a % b
            })
        }
        _ => None,
    }
}

/// §3.3: a literal expression is "either a single literal value (+ or -
/// may precede a numerical literal) or a single aggregate with members that
/// in turn are literal expressions". Returns the first offending part.
fn first_non_literal(e: &Expr) -> Option<&Expr> {
    match e {
        Expr::Num { .. } | Expr::Str { .. } | Expr::Bool { .. } | Expr::Error { .. } => None,
        Expr::Unary {
            op: UnOp::Neg | UnOp::Pos,
            operand,
            ..
        } if matches!(operand.as_ref(), Expr::Num { .. }) => None,
        Expr::Aggregate { items, .. } => items.iter().find_map(first_non_literal),
        other => Some(other),
    }
}

/// Does a statement list contain a RETURN at any nesting depth?
fn contains_return(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Return { .. } => true,
        Stmt::If {
            arms, else_body, ..
        } => {
            arms.iter().any(|(_, body)| contains_return(body))
                || else_body.as_deref().is_some_and(contains_return)
        }
        Stmt::While { body, .. } | Stmt::For { body, .. } => contains_return(body),
        Stmt::Test { cases, default, .. } => {
            cases.iter().any(|c| contains_return(&c.body))
                || default.as_deref().is_some_and(contains_return)
        }
        _ => false,
    })
}

/// The root identifier of an assignable expression (`x`, `x{i}`, `x.f`,
/// `x{i}.f.g`), or `None` when the expression is not assignable.
fn lvalue_root(e: &Expr) -> Option<&Ident> {
    match e {
        Expr::Ref(id) => Some(id),
        Expr::Index { base, .. } | Expr::Field { base, .. } => lvalue_root(base),
        _ => None,
    }
}

/// One label of a routine with the path of statement lists containing it.
struct LabelSite<'a> {
    name: &'a Ident,
    key: String,
    path: Vec<usize>,
}

/// Labels and GOTOs of one routine. Each carries the path of statement
/// lists that contains it — one id per list, outermost (the routine
/// section) first — so §4.7's "may not transfer control into a statement
/// list" becomes "the label's path is a prefix of the GOTO's path".
#[derive(Default)]
struct Jumps<'a> {
    labels: Vec<LabelSite<'a>>,
    gotos: Vec<(&'a Ident, Vec<usize>)>,
    next_list: usize,
    diags: Vec<Diagnostic>,
}

impl<'a> Jumps<'a> {
    fn collect(&mut self, stmts: &'a [Stmt], path: &mut Vec<usize>) {
        for stmt in stmts {
            match stmt {
                Stmt::Label { name, .. } => {
                    let k = key(&name.text);
                    if self.labels.iter().any(|l| l.key == k) {
                        self.diags.push(Diagnostic::error(
                            name.span,
                            format!(
                                "label '{}' is declared twice in this routine — labels must be \
                                 unique (kernel §4.4)",
                                name.text
                            ),
                        ));
                    } else {
                        self.labels.push(LabelSite {
                            name,
                            key: k,
                            path: path.clone(),
                        });
                    }
                }
                Stmt::Goto { label, .. } => self.gotos.push((label, path.clone())),
                Stmt::If {
                    arms, else_body, ..
                } => {
                    for (_, body) in arms {
                        self.nested(body, path);
                    }
                    if let Some(body) = else_body {
                        self.nested(body, path);
                    }
                }
                Stmt::While { body, .. } | Stmt::For { body, .. } => self.nested(body, path),
                Stmt::Test { cases, default, .. } => {
                    for case in cases {
                        self.nested(&case.body, path);
                    }
                    if let Some(body) = default {
                        self.nested(body, path);
                    }
                }
                _ => {}
            }
        }
    }

    fn nested(&mut self, stmts: &'a [Stmt], path: &mut Vec<usize>) {
        self.next_list += 1;
        path.push(self.next_list);
        self.collect(stmts, path);
        path.pop();
    }

    fn label(&self, k: &str) -> Option<&LabelSite<'a>> {
        self.labels.iter().find(|l| l.key == k)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::diag::Severity;
    use crate::parser::{parse_module, parse_module_for};

    /// Parse (asserting no syntax errors) and then check.
    fn check_src(source: &str) -> Vec<Diagnostic> {
        let out = parse_module(source);
        assert!(
            out.diagnostics.is_empty(),
            "test source must parse clean, got {:?}",
            out.diagnostics
        );
        check_module(&out.module.expect("module"))
    }

    /// Parse for `target` (asserting a clean parse), check for it, and
    /// render each diagnostic as `severity: message`.
    fn check_target(source: &str, target: &Target) -> Vec<String> {
        let out = parse_module_for(source, target);
        assert!(
            out.diagnostics.is_empty(),
            "test source must parse clean for {target}, got {:?}",
            out.diagnostics
        );
        check_module_for(&out.module.expect("module"), target)
            .into_iter()
            .map(|d| format!("{}: {}", d.severity, d.message))
            .collect()
    }

    /// [`check_target`] for a version with unknown options.
    fn check_for(source: &str, version: &str) -> Vec<String> {
        check_target(source, &Target::parse(version).unwrap())
    }

    #[test]
    fn robotware_6_break_in_a_loop_is_the_instruction() {
        let src = "MODULE m\nVAR num n := 0;\nPROC p()\nWHILE n < 3 DO\nIncr n;\nBreak;\n\
                   ENDWHILE\nBreak;\nENDPROC\nENDMODULE\n";
        let rw6 = check_for(src, "6.10.01");
        assert_eq!(rw6.len(), 1, "{rw6:?}");
        assert!(
            rw6[0].starts_with("warning: in RobotWare 6.10.01 (IRC5), Break is the instruction"),
            "{rw6:?}"
        );
        let rw5 = check_for(src, "5.16");
        assert_eq!(rw5.len(), 1, "{rw5:?}");
        assert!(rw5[0].contains("3HAC16581-1 rev J, p. 32"), "{rw5:?}");
        // RobotWare 8 reads the same text as two BREAK statements; the one
        // outside the loop is an error.
        let rw8 = check_for(src, "8.3");
        assert_eq!(rw8.len(), 1, "{rw8:?}");
        assert!(
            rw8[0].starts_with("error: BREAK may only be used"),
            "{rw8:?}"
        );
        assert!(!rw8[0].contains("RobotWare 5 and 6"), "{rw8:?}");
        // Without a target, the hint names the RobotWare 6 reading.
        let union = check_src(src);
        assert_eq!(union.len(), 1, "{union:?}");
        assert!(
            union[0]
                .message
                .contains("in RobotWare 5 and 6, Break is the instruction")
        );
    }

    #[test]
    fn robotware_6_continue_is_a_routine_call() {
        let src = "MODULE m\nPROC p()\nContinue;\nENDPROC\nENDMODULE\n";
        let rw6 = check_for(src, "6.10.01");
        assert_eq!(rw6.len(), 1, "{rw6:?}");
        assert!(rw6[0].starts_with("warning: RobotWare 6.10.01 (IRC5) has no CONTINUE"));
        // A routine the module declares is its own business (A9).
        let own = "MODULE m\nPROC p()\nContinue;\nENDPROC\nPROC Continue()\nENDPROC\nENDMODULE\n";
        assert!(check_for(own, "6.10.01").is_empty());
    }

    #[test]
    fn robotware_7_statements_are_unverified_once() {
        let src = "MODULE m\nVAR num n := 0;\nPROC p()\nWHILE TRUE DO\nIF n > 1 BREAK;\n\
                   IF n > 2 BREAK;\nCONTINUE;\nENDWHILE\nENDPROC\nENDMODULE\n";
        let rw7 = check_for(src, "7.10");
        assert_eq!(rw7.len(), 1, "{rw7:?}");
        assert!(
            rw7[0].starts_with("warning: the BREAK statement is unverified for RobotWare 7.10"),
            "{rw7:?}"
        );
        assert!(check_for(src, "8.3").is_empty());
    }

    #[test]
    fn builtins_arguments_and_types_follow_the_target() {
        let src = "MODULE m\nVAR string s := \"\";\nVAR camerastatus cam;\nPROC p()\n\
                   s := StrFormat(\"{1}\" \\Arg1:=\"a\" \\Arg3:=\"c\");\n\
                   s := NumToStr(1, 0 \\Compact);\nWaitDI di1, 1 \\TimeOutSignal:=do1;\n\
                   ENDPROC\nENDMODULE\n";
        // camerastatus belongs to Integrated Vision (3HAC050917-001 rev AC,
        // p. 1620), so the target lists that option.
        let vision = |v: &str| {
            Target::parse(v)
                .unwrap()
                .with_options(["Integrated Vision"])
        };
        let old = check_target(src, &vision("6.10.01"));
        assert_eq!(old.len(), 4, "{old:?}");
        assert!(old[0].starts_with("error: the data type camerastatus is not supported"));
        assert!(old[1].starts_with("error: the function StrFormat is not supported"));
        assert!(old[2].starts_with("error: the argument \\Compact of NumToStr"));
        assert!(old[3].starts_with("error: the argument \\TimeOutSignal of WaitDI"));
        assert!(old.iter().all(|m| !m.contains("Arg3")), "{old:?}");
        // 6.12 has StrFormat with \Arg3 and camerastatus, but \Compact and
        // \TimeOutSignal only arrive in 6.14.
        let mid = check_target(src, &vision("6.12"));
        assert_eq!(mid.len(), 2, "{mid:?}");
        assert!(mid[0].contains("\\Compact") && mid[1].contains("\\TimeOutSignal"));
        assert!(check_target(src, &vision("6.14")).is_empty());
        // Without the option list, camerastatus draws one option warning.
        let unknown = check_for(src, "6.14");
        assert_eq!(unknown.len(), 1, "{unknown:?}");
        assert!(unknown[0].contains("'Integrated Vision'"), "{unknown:?}");
        // The union judges no builtins.
        assert!(check_src(src).is_empty());
    }

    #[test]
    fn options_are_warned_about_once_per_builtin() {
        let src = "MODULE m\nPROC p()\nWZFree zone1;\nWZFree zone2;\nENDPROC\nENDMODULE\n";
        let unknown = check_for(src, "6.10.01");
        assert_eq!(unknown.len(), 1, "{unknown:?}");
        assert!(unknown[0].contains("'World Zones'"), "{unknown:?}");
        assert!(
            unknown[0].contains("the target lists no options"),
            "{unknown:?}"
        );
        let target = Target::parse("6.10.01")
            .unwrap()
            .with_options(["608-1 World Zones"]);
        let module = parse_module_for(src, &target).module.unwrap();
        assert!(check_module_for(&module, &target).is_empty());
    }

    #[test]
    fn pos_division_needs_robotware_6_14() {
        let src = "MODULE m\nVAR pos a := [1, 2, 3];\nVAR num k := 2;\nPROC p()\na := a / 2;\n\
                   k := k / 2;\nENDPROC\nENDMODULE\n";
        let old = check_for(src, "6.10.01");
        assert_eq!(old.len(), 1, "{old:?}");
        assert!(
            old[0].starts_with("error: dividing a pos is not supported"),
            "{old:?}"
        );
        let unclear = check_for(src, "6.13");
        assert_eq!(unclear.len(), 1, "{unclear:?}");
        assert!(unclear[0].starts_with("warning:"), "{unclear:?}");
        assert!(check_for(src, "6.14").is_empty());
        assert!(check_for(src, "8.3").is_empty());
    }

    #[test]
    fn target_diagnostics_are_errors_or_warnings_by_answer() {
        let src = "MODULE m\nPROC p()\nDebugBreak;\nENDPROC\nENDMODULE\n";
        let target = Target::parse("6.10.01").unwrap();
        let module = parse_module_for(src, &target).module.unwrap();
        let diags = check_module_for(&module, &target);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, Severity::Error);
        assert!(check_for(src, "8.3").is_empty());
    }

    fn assert_one_error_containing(diags: &[Diagnostic], needle: &str) {
        assert_eq!(diags.len(), 1, "expected exactly one diagnostic: {diags:?}");
        assert!(
            diags[0].message.contains(needle),
            "expected message containing {needle:?}, got {:?}",
            diags[0].message
        );
    }

    /// Every expected needle appears in some diagnostic, and the counts
    /// match (one diagnostic per needle).
    fn assert_errors(diags: &[Diagnostic], needles: &[&str]) {
        assert_eq!(diags.len(), needles.len(), "{diags:?}");
        for needle in needles {
            assert!(
                diags.iter().any(|d| d.message.contains(needle)),
                "no diagnostic contains {needle:?}: {diags:?}"
            );
        }
    }

    /// Wrap statements in `MODULE m … PROC p() … ENDPROC … ENDMODULE`.
    fn in_proc(head: &str, stmts: &str) -> String {
        format!("MODULE m\n{head}PROC p()\n{stmts}ENDPROC\nENDMODULE\n")
    }

    // -- pre-existing rules --------------------------------------------------

    /// Alias data types (verbatim rev J): `errnum`/`dionum`/… are aliases for
    /// num, `errstr` for string — initializers and assignments in the base
    /// type are legal, including the manual's own `CONST dionum close := 1`.
    #[test]
    fn alias_types_accept_their_base_type() {
        let diags = check_src(
            "MODULE m\n  VAR errnum e := 0;\n  CONST dionum close := 1;\n  VAR errstr why := \"late\";\n  VAR num plain := 0;\n  PROC main()\n    e := 4;\n    plain := e + 1;\n  ENDPROC\nENDMODULE\n",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn alias_types_still_reject_foreign_types() {
        let diags = check_src("MODULE m\n  VAR dionum level := TRUE;\nENDMODULE\n");
        assert_one_error_containing(&diags, "declared dionum, but its initializer is a bool");
    }

    #[test]
    fn clean_module_checks_clean() {
        let diags = check_src(
            "MODULE m\n  VAR num n := 0;\n  PROC main()\n    n := n + 1;\n  ENDPROC\nENDMODULE\n",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn duplicate_module_names_are_reported() {
        let diags = check_src("MODULE m\n  VAR num x := 0;\n  PROC x()\n  ENDPROC\nENDMODULE\n");
        assert_one_error_containing(&diags, "already declared");
    }

    #[test]
    fn case_insensitive_duplicates() {
        let diags = check_src(
            "MODULE m\n  VAR num counter := 0;\n  VAR bool COUNTER := TRUE;\nENDMODULE\n",
        );
        assert_one_error_containing(&diags, "already declared");
    }

    /// §2.3 case-insensitivity covers the ISO 8859-1 letters (§2.1).
    #[test]
    fn latin1_names_collide_case_insensitively() {
        let diags = check_src("MODULE m\n  VAR num grön := 0;\n  VAR num GRÖN := 1;\nENDMODULE\n");
        assert_one_error_containing(&diags, "already declared");
    }

    #[test]
    fn duplicate_params_and_locals() {
        let diags = check_src(
            "MODULE m\n  PROC p(num a, num A)\n  ENDPROC\n  PROC q(num b)\n    VAR num b := 1;\n  ENDPROC\nENDMODULE\n",
        );
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert!(diags[0].message.contains("declared twice"));
        assert!(diags[1].message.contains("already a parameter or local"));
    }

    #[test]
    fn goto_unknown_label_and_duplicate_label() {
        let diags = check_src(
            "MODULE m\n  PROC p()\n    GOTO nowhere;\n    here:\n    here:\n  ENDPROC\nENDMODULE\n",
        );
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert!(diags.iter().any(|d| d.message.contains("declared twice")));
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("'nowhere' is not a label"))
        );
    }

    #[test]
    fn assignment_to_const_is_an_error() {
        let diags = check_src(
            "MODULE m\n  CONST num max := 10;\n  PROC p()\n    max := 11;\n  ENDPROC\nENDMODULE\n",
        );
        assert_one_error_containing(&diags, "declared CONST");
    }

    #[test]
    fn assignment_to_a_routine_constant_is_an_error() {
        let diags = check_src(&in_proc("", "CONST num k := 1;\nk := 2;\n"));
        assert_one_error_containing(&diags, "declared CONST");
    }

    #[test]
    fn local_shadowing_module_const_is_allowed_and_assignable() {
        let diags = check_src(
            "MODULE m\n  CONST num max := 10;\n  PROC p()\n    VAR num max := 0;\n    max := 11;\n  ENDPROC\nENDMODULE\n",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn trivially_known_type_mismatches() {
        let diags = check_src(
            "MODULE m\n  VAR num n := 0;\n  VAR string s := \"x\";\n  PROC p()\n    n := \"oops\";\n    s := TRUE;\n  ENDPROC\nENDMODULE\n",
        );
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert!(diags[0].message.contains("string value to a num target"));
        assert!(diags[1].message.contains("bool value to a string target"));
    }

    #[test]
    fn func_return_type_feeds_assignment_check() {
        let diags = check_src(
            "MODULE m\n  VAR string s := \"\";\n  FUNC num f()\n    RETURN 1;\n  ENDFUNC\n  PROC p()\n    s := f();\n  ENDPROC\nENDMODULE\n",
        );
        assert_one_error_containing(&diags, "num value to a string target");
    }

    #[test]
    fn condition_must_be_bool_when_known() {
        let diags = check_src(
            "MODULE m\n  VAR num n := 0;\n  PROC p()\n    IF n THEN\n      n := 1;\n    ENDIF\n  ENDPROC\nENDMODULE\n",
        );
        assert_one_error_containing(&diags, "IF/WHILE need a bool");
    }

    #[test]
    fn arity_and_switch_names_checked_for_known_callees() {
        let diags = check_src(
            "MODULE m\n  PROC target(num a, \\num opt)\n  ENDPROC\n  PROC p()\n    target 1, 2;\n    target 1 \\wrong:=5;\n  ENDPROC\nENDMODULE\n",
        );
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert!(diags[0].message.contains("takes 1 required argument"));
        assert!(diags[1].message.contains("no optional parameter '\\wrong'"));
    }

    #[test]
    fn inout_argument_must_be_assignable() {
        let diags = check_src(
            "MODULE m\n  PROC scale(INOUT num target)\n    target := target * 2;\n  ENDPROC\n  PROC p()\n    VAR num v := 1;\n    scale v;\n    scale 3 + 4;\n  ENDPROC\nENDMODULE\n",
        );
        assert_one_error_containing(&diags, "must be a variable");
    }

    #[test]
    fn routine_kind_misuse_is_reported() {
        let diags = check_src(
            "MODULE m\n  VAR num n := 0;\n  PROC p()\n  ENDPROC\n  FUNC num f()\n    RETURN 1;\n  ENDFUNC\n  TRAP t\n  ENDTRAP\n  PROC main()\n    f;\n    t;\n    n := p() + 1;\n  ENDPROC\nENDMODULE\n",
        );
        assert_eq!(diags.len(), 3, "{diags:?}");
        assert!(diags[0].message.contains("is a function"));
        assert!(diags[1].message.contains("trap routine"));
        assert!(diags[2].message.contains("is a procedure"));
    }

    #[test]
    fn connect_to_non_trap_is_reported() {
        let diags = check_src(
            "MODULE m\n  VAR intnum i;\n  PROC handler()\n  ENDPROC\n  PROC p()\n    CONNECT i WITH handler;\n  ENDPROC\nENDMODULE\n",
        );
        assert_one_error_containing(&diags, "needs a TRAP routine");
    }

    #[test]
    fn const_folding_catches_div_zero_var_ref_and_cycle() {
        let diags = check_src(
            "MODULE m\n  VAR num v := 1;\n  CONST num a := 1 / 0;\n  CONST num b := v + 1;\n  CONST num c := d + 1;\n  CONST num d := c + 1;\nENDMODULE\n",
        );
        assert_eq!(diags.len(), 3, "{diags:?}");
        assert!(diags.iter().any(|d| d.message.contains("division by zero")));
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("must be a constant expression"))
        );
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("defined in terms of itself"))
        );
    }

    #[test]
    fn const_chain_folds_clean() {
        let diags = check_src(
            "MODULE m\n  CONST num base := 100;\n  CONST num scaled := base * 2 + 17 DIV 5 - 17 MOD 5;\n  CONST num neg := -scaled;\nENDMODULE\n",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn unknown_names_are_tolerated() {
        // System signals, builtins, other-module names: not errors (A9).
        let diags = check_src(
            "MODULE m\n  PROC p()\n    Set do_gripper;\n    WaitDI di_ready, 1 \\MaxTime:=2;\n    TPWrite NumToStr(ERRNO, 0);\n  ENDPROC\nENDMODULE\n",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn for_loop_variable_is_in_scope_and_restored() {
        let diags = check_src(
            "MODULE m\n  VAR string i := \"\";\n  VAR num n := 0;\n  PROC p()\n    FOR i FROM 1 TO 3 DO\n      n := i;\n    ENDFOR\n    i := \"again\";\n  ENDPROC\nENDMODULE\n",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn checker_tolerates_recovered_parse_trees() {
        let out =
            parse_module("MODULE m\n  PROC p()\n    x := ;\n    y := 2;\n  ENDPROC\nENDMODULE\n");
        assert!(!out.diagnostics.is_empty());
        let module = out.module.expect("recovered module");
        let _ = check_module(&module); // must not panic
    }

    // -- module rules (§2.14, §2.15, §9.2) -----------------------------------

    #[test]
    fn module_attributes_follow_the_table() {
        let ok = check_src("MODULE m (SYSMODULE, NOSTEPIN, VIEWONLY)\nENDMODULE\n");
        assert!(ok.is_empty(), "{ok:?}");
        assert_errors(
            &check_src("MODULE m (NOSTEPIN, SYSMODULE, NOSTEPIN)\nENDMODULE\n"),
            &["write SYSMODULE before NOSTEPIN", "NOSTEPIN is given twice"],
        );
        assert_errors(
            &check_src("MODULE m (NOVIEW, READONLY)\nENDMODULE\n"),
            &["NOVIEW excludes READONLY"],
        );
        assert_errors(
            &check_src("MODULE m (VIEWONLY, READONLY)\nENDMODULE\n"),
            &["VIEWONLY excludes READONLY"],
        );
    }

    #[test]
    fn global_objects_may_not_share_the_module_name() {
        assert_errors(
            &check_src("MODULE robot\n  PROC Robot()\n  ENDPROC\nENDMODULE\n"),
            &["same name as its module"],
        );
        // Only *global* objects are covered by the rule.
        let local = check_src("MODULE robot\n  LOCAL VAR num robot := 0;\nENDMODULE\n");
        assert!(local.is_empty(), "{local:?}");
    }

    #[test]
    fn declarations_come_in_kernel_order() {
        assert_errors(
            &check_src(
                "MODULE m\n  PROC p()\n  ENDPROC\n  VAR num late := 0;\n  RECORD r\n    num x;\n  ENDRECORD\nENDMODULE\n",
            ),
            &[
                "data declaration 'late' comes after routines",
                "type definition 'r' comes after routines",
            ],
        );
        assert_errors(
            &check_src("MODULE m\n  VAR num a := 0;\n  ALIAS num level;\nENDMODULE\n"),
            &["type definition 'level' comes after data declarations"],
        );
    }

    #[test]
    fn records_need_components() {
        assert_errors(
            &check_src("MODULE m\n  RECORD hollow\n  ENDRECORD\nENDMODULE\n"),
            &["record 'hollow' has no components"],
        );
    }

    #[test]
    fn same_module_aliases_resolve_and_may_not_stack() {
        let ok = check_src(
            "MODULE m\n  ALIAS num level;\n  CONST level low := 2.5;\n  VAR num n := 0;\n  PROC p()\n    n := low;\n  ENDPROC\nENDMODULE\n",
        );
        assert!(ok.is_empty(), "{ok:?}");
        assert_errors(
            &check_src(
                "MODULE m\n  ALIAS num level;\n  ALIAS level sublevel;\n  ALIAS errnum myerr;\n  VAR level bad := \"x\";\nENDMODULE\n",
            ),
            &[
                "'level' is itself an alias type",
                "'errnum' is itself an alias type",
                "declared level, but its initializer is a string",
            ],
        );
    }

    /// A rejected alias still resolves through its chain, so its uses do not
    /// each report a type mismatch of their own; a cycle terminates.
    #[test]
    fn rejected_alias_does_not_cascade() {
        assert_errors(
            &check_src(
                "MODULE m\n  ALIAS num level;\n  ALIAS level sublevel;\n  VAR sublevel depth := 0;\n  PROC p()\n    depth := 2;\n  ENDPROC\nENDMODULE\n",
            ),
            &["'level' is itself an alias type"],
        );
        let cycle = check_src("MODULE m\n  ALIAS b a;\n  ALIAS a b;\n  VAR a x := 0;\nENDMODULE\n");
        assert!(
            cycle
                .iter()
                .all(|d| d.message.contains("is itself an alias type")),
            "{cycle:?}"
        );
    }

    /// §2.13: a numeric literal serves num and dnum alike ("dnum literal
    /// usage: value := 2E+43;"); a num value is not a dnum value (§2.17).
    #[test]
    fn dnum_takes_numeric_literals_but_not_num_values() {
        let ok = check_src(
            "MODULE m\n  VAR dnum big := 2E+43;\n  VAR dnum small := -1;\n  FUNC dnum half()\n    RETURN 0.5;\n  ENDFUNC\n  PROC p()\n    big := 2E+43;\n    small := (3);\n  ENDPROC\nENDMODULE\n",
        );
        assert!(ok.is_empty(), "{ok:?}");
        assert_errors(
            &check_src(
                "MODULE m\n  VAR num n := 1;\n  VAR dnum d := 0;\n  PROC p()\n    d := n;\n  ENDPROC\nENDMODULE\n",
            ),
            &["cannot assign a num value to a dnum target"],
        );
    }

    /// Types the checker cannot know — declared in another module, or
    /// installed (A9) — are never reported as mismatches; the kernel's
    /// built-in records are (§2.14).
    #[test]
    fn only_known_types_are_compared() {
        let diags = check_src(&in_proc(
            "VAR level depth := 0;\nVAR mybool ready := TRUE;\n",
            "depth := 1;\nIF ready THEN\n  depth := 2;\nENDIF\n",
        ));
        assert!(diags.is_empty(), "{diags:?}");
        assert_one_error_containing(
            &check_src("MODULE m\n  VAR pos p := 5;\nENDMODULE\n"),
            "'p' is declared pos, but its initializer is a num",
        );
    }

    // -- data declarations (§2.18–§2.24, §3.2, §3.3) -------------------------

    #[test]
    fn routine_data_may_not_be_local_task_or_persistent() {
        let diags = check_src(&in_proc(
            "",
            "LOCAL VAR num a := 0;\nTASK VAR num b := 0;\nPERS num c := 0;\n",
        ));
        assert_errors(
            &diags,
            &[
                "LOCAL may only be used at module level",
                "TASK may only be used at module level",
                "persistent 'c' is declared inside a routine",
            ],
        );
    }

    #[test]
    fn local_and_task_persistents_must_be_initialized() {
        let diags = check_src(
            "MODULE m\n  PERS num shared;\n  LOCAL PERS num mine;\n  TASK PERS num ours;\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "LOCAL persistent 'mine' must be initialized",
                "TASK persistent 'ours' must be initialized",
            ],
        );
    }

    #[test]
    fn constants_need_a_value() {
        assert_errors(
            &check_src("MODULE m\n  CONST num k;\nENDMODULE\n"),
            &["constant 'k' needs a value"],
        );
    }

    #[test]
    fn persistent_initializers_are_literal_expressions() {
        let ok = check_src(
            "MODULE m\n  PERS pos home := [1, -2, +3.5];\n  PERS bool on := TRUE;\n  PERS string s := \"x\";\nENDMODULE\n",
        );
        assert!(ok.is_empty(), "{ok:?}");
        let diags = check_src(
            "MODULE m\n  CONST num k := 3;\n  PERS num a := k;\n  PERS pos b := [1, 2 * k, 3];\n  PERS num c := -(4);\nENDMODULE\n",
        );
        assert_eq!(diags.len(), 3, "{diags:?}");
        assert!(
            diags
                .iter()
                .all(|d| d.message.contains("literal expression"))
        );
    }

    #[test]
    fn initializers_and_dimensions_are_constant_expressions() {
        let diags = check_src(
            "MODULE m\n  VAR num v := 1;\n  PERS num p := 2;\n  CONST num k := 3;\n  VAR num a := Abs(-1);\n  VAR num b := v + k;\n  CONST num c := p;\n  VAR num d{v};\n  VAR pos ok := [k, k * 2, 0];\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "it calls 'Abs'",
                "'v' is a variable — the initializer of 'b'",
                "'p' is a persistent — the initializer of 'c'",
                "'v' is a variable — an array dimension",
            ],
        );
    }

    #[test]
    fn routine_variable_initializers_may_not_read_routine_variables() {
        let diags = check_src(&in_proc("", "VAR num a := 1;\nVAR num b := a;\n"));
        assert_one_error_containing(&diags, "'a' is a variable — the initializer of 'b'");
    }

    #[test]
    fn array_degree_and_dimension_values() {
        let diags = check_src(
            "MODULE m\n  CONST num n := 3;\n  VAR num ok{n, 2};\n  VAR num deep{2, 2, 2, 2};\n  VAR num zero{0};\n  VAR num half{2.5};\n  VAR num neg{n - 4};\n  PROC p(num grid{*, *, *, *})\n  ENDPROC\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "'deep' has 4 dimensions",
                "this one is 0",
                "this one is 2.5",
                "this one is -1",
                "parameter 'grid' has 4 dimensions",
            ],
        );
    }

    // -- routine rules (§4.4, §5.2, §5.4–§5.6, §7.2) -------------------------

    #[test]
    fn switch_parameters_are_optional_modeless_scalars() {
        let diags = check_src(
            "MODULE m\n  PROC p(switch req, \\VAR switch moded, \\switch arr{*})\n  ENDPROC\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "switch parameter 'req' must be optional",
                "switch parameter 'moded' cannot have an access mode",
                "switch parameter 'arr' cannot be an array",
            ],
        );
    }

    #[test]
    fn backward_handlers_belong_to_procedures() {
        let diags = check_src(
            "MODULE m\n  FUNC num f()\n    RETURN 1;\n  BACKWARD\n    q;\n  ENDFUNC\nENDMODULE\n",
        );
        assert_one_error_containing(&diags, "only procedures can have one");
    }

    #[test]
    fn functions_need_a_return() {
        let diags = check_src("MODULE m\n  FUNC num f()\n    q;\n  ENDFUNC\nENDMODULE\n");
        assert_one_error_containing(&diags, "function 'f' has no RETURN statement");
        // A RETURN in the error handler terminates the evaluation too.
        let ok = check_src(
            "MODULE m\n  FUNC num f()\n    q;\n  ERROR\n    RETURN 0;\n  ENDFUNC\nENDMODULE\n",
        );
        assert!(ok.is_empty(), "{ok:?}");
    }

    #[test]
    fn error_list_items_are_numbers_or_names() {
        let ok = check_src(&in_proc("", "q;\nERROR (56, ERR_DIVZERO)\nRETURN;\n"));
        assert!(ok.is_empty(), "{ok:?}");
        let diags = check_src(&in_proc("", "q;\nERROR (1 + 2)\nRETURN;\n"));
        assert_one_error_containing(&diags, "an ERROR list item must be a number");
    }

    #[test]
    fn labels_may_not_share_routine_data_names() {
        let diags = check_src("MODULE m\n  PROC p(num count)\n    count:\n  ENDPROC\nENDMODULE\n");
        assert_one_error_containing(&diags, "label 'count' has the same name");
    }

    // -- statements (§4.7–§4.20) ---------------------------------------------

    #[test]
    fn goto_may_not_enter_a_statement_list() {
        let diags = check_src(&in_proc(
            "",
            "GOTO inner;\nIF TRUE THEN\ninner:\nENDIF\nWHILE TRUE DO\nGOTO other;\nENDWHILE\nIF TRUE THEN\nother:\nENDIF\n",
        ));
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert!(
            diags
                .iter()
                .all(|d| d.message.contains("into another statement list"))
        );
    }

    #[test]
    fn goto_may_leave_nested_lists_and_stay_in_its_own() {
        let diags = check_src(&in_proc(
            "",
            "top:\nWHILE TRUE DO\nIF TRUE THEN\nGOTO top;\nENDIF\nGOTO again;\nagain:\nENDWHILE\n",
        ));
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn goto_may_not_cross_routine_sections() {
        let diags = check_src(&in_proc("", "GOTO fix;\nERROR\nfix:\nRETRY;\n"));
        assert_one_error_containing(&diags, "into another statement list");
    }

    #[test]
    fn break_and_continue_need_a_loop() {
        let ok = check_src(&in_proc(
            "",
            "WHILE TRUE DO\nIF TRUE THEN\nBREAK;\nENDIF\nCONTINUE;\nENDWHILE\nFOR i FROM 1 TO 2 DO\nCONTINUE;\nENDFOR\n",
        ));
        assert!(ok.is_empty(), "{ok:?}");
        assert_errors(
            &check_src(&in_proc("", "BREAK;\nIF TRUE THEN\nCONTINUE;\nENDIF\n")),
            &["BREAK may only be used", "CONTINUE may only be used"],
        );
    }

    #[test]
    fn retry_and_trynext_need_an_error_handler() {
        let ok = check_src(&in_proc(
            "",
            "q;\nERROR\nIF TRUE THEN\nRETRY;\nENDIF\nTRYNEXT;\n",
        ));
        assert!(ok.is_empty(), "{ok:?}");
        assert_errors(
            &check_src(&in_proc("", "RETRY;\nTRYNEXT;\nUNDO\nRETRY;\n")),
            &[
                "RETRY can only appear",
                "TRYNEXT can only appear",
                "RETRY can only appear",
            ],
        );
    }

    #[test]
    fn raise_placement_and_number_range() {
        // The manual's own §4.11 example: a named errnum constant.
        let ok = check_src(&in_proc(
            "CONST errnum escape := 10;\n",
            "RAISE escape;\nRAISE 90;\nERROR\nRAISE;\n",
        ));
        assert!(ok.is_empty(), "{ok:?}");
        let diags = check_src(&in_proc(
            "CONST errnum too_big := 100;\n",
            "RAISE;\nRAISE 0;\nRAISE 91;\nRAISE 2.5;\nRAISE too_big;\nERROR\nRAISE 5;\n",
        ));
        assert_errors(
            &diags,
            &[
                "RAISE without an error number may only occur",
                "this one is 0",
                "this one is 91",
                "this one is 2.5",
                "this one is 100",
                "RAISE with an error number must not appear",
            ],
        );
    }

    #[test]
    fn return_values_match_the_routine_kind() {
        let diags = check_src(
            "MODULE m\n  PROC p()\n    RETURN 1;\n  ENDPROC\n  TRAP t\n    RETURN 2;\n  ENDTRAP\n  FUNC num f()\n    IF TRUE RETURN;\n    RETURN \"text\";\n  ENDFUNC\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "procedure 'p' returns no value",
                "trap routine 't' returns no value",
                "function 'f' must return a value",
                "returns num, but this RETURN gives a string",
            ],
        );
    }

    #[test]
    fn for_loop_variable_is_read_only() {
        let diags = check_src(
            "MODULE m\n  PROC bump(VAR num x)\n    x := x + 1;\n  ENDPROC\n  PROC show(num x)\n  ENDPROC\n  PROC p()\n    FOR i FROM 1 TO 3 DO\n      i := 5;\n      bump i;\n      show i;\n    ENDFOR\n  ENDPROC\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "'i' is the FOR loop variable — it is read-only",
                "'i' is the read-only FOR loop variable",
            ],
        );
    }

    #[test]
    fn for_bounds_and_test_values_are_typed() {
        let diags = check_src(&in_proc(
            "VAR num n := 0;\n",
            "FOR i FROM \"a\" TO 3 DO\nq;\nENDFOR\nTEST n\nCASE 1, \"two\":\nq;\nENDTEST\n",
        ));
        assert_errors(
            &diags,
            &[
                "FOR bounds and STEP must be num",
                "this CASE value is a string",
            ],
        );
    }

    #[test]
    fn connect_targets_are_module_variables_or_var_params() {
        let ok = check_src(
            "MODULE m\n  VAR intnum irq;\n  TRAP t\n  ENDTRAP\n  PROC p(VAR intnum v, INOUT intnum io)\n    CONNECT irq WITH t;\n    CONNECT v WITH t;\n    CONNECT io WITH t;\n  ENDPROC\nENDMODULE\n",
        );
        assert!(ok.is_empty(), "{ok:?}");
        let diags = check_src(
            "MODULE m\n  PERS intnum kept := 0;\n  VAR string label := \"\";\n  TRAP t\n  ENDTRAP\n  PROC p(intnum byval)\n    VAR intnum mine;\n    CONNECT mine WITH t;\n    CONNECT byval WITH t;\n    CONNECT kept WITH t;\n    CONNECT label WITH t;\n  ENDPROC\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "'mine' is a routine data object",
                "'byval' is an IN parameter",
                "'kept' is a persistent",
                "'label' is string",
            ],
        );
    }

    // -- calls (§3.11, §4.6, §5.2) -------------------------------------------

    #[test]
    fn conditional_arguments_name_optional_parameters() {
        let ok = check_src(
            "MODULE m\n  PROC p(num req, \\num opt)\n    q \\x ? opt;\n  ENDPROC\nENDMODULE\n",
        );
        assert!(ok.is_empty(), "{ok:?}");
        let diags = check_src(
            "MODULE m\n  PROC p(num req, \\num opt)\n    q \\x ? req;\n    q \\y ? nothere;\n  ENDPROC\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "'req' is a required parameter",
                "'nothere' is not a parameter of this routine",
            ],
        );
    }

    #[test]
    fn named_required_arguments_bind_in_order() {
        let ok = check_src(
            "MODULE m\n  PROC move(num dist, num angle)\n  ENDPROC\n  PROC p()\n    move dist := 1, angle := 2;\n    move 1, angle := 2;\n  ENDPROC\nENDMODULE\n",
        );
        assert!(ok.is_empty(), "{ok:?}");
        let diags = check_src(
            "MODULE m\n  PROC move(num dist, num angle)\n  ENDPROC\n  PROC p()\n    move angle := 2, dist := 1;\n    move dist := 1;\n  ENDPROC\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "expects its parameter 'dist' here, but this argument is named 'angle'",
                "expects its parameter 'angle' here, but this argument is named 'dist'",
                "takes 2 required arguments, but 1 was given",
            ],
        );
    }

    #[test]
    fn optional_arguments_switches_exclusion_and_order() {
        let source = "MODULE m\n  PROC glue(\\switch on | switch off, num pos \\num speed)\n  ENDPROC\n  PROC p()\n    glue \\on, 1 \\speed:=2;\n    glue \\on:=TRUE, 1;\n    glue \\on \\off, 1;\n    glue 1 \\speed:=2 \\on;\n  ENDPROC\nENDMODULE\n";
        assert_errors(
            &check_src(source),
            &[
                "'\\on' is a switch — switch arguments carry no value",
                "'\\off' and '\\on' exclude each other",
                "must follow its parameter order",
            ],
        );
    }

    #[test]
    fn argument_table_rules_for_access_modes() {
        let diags = check_src(
            "MODULE m\n  CONST num k := 1;\n  VAR num v := 0;\n  PERS num pv := 0;\n  PROC wants_var(VAR num x)\n  ENDPROC\n  PROC wants_pers(PERS num x)\n  ENDPROC\n  PROC p(num inp, PERS num pp, VAR num vp)\n    wants_var k;\n    wants_var pp;\n    wants_pers v;\n    wants_pers inp;\n    wants_pers vp;\n    wants_var inp;\n    wants_var vp;\n    wants_pers pv;\n    wants_pers pp;\n  ENDPROC\nENDMODULE\n",
        );
        assert_errors(
            &diags,
            &[
                "'k' is a constant",
                "'pp' is a PERS parameter",
                "'v' is a variable",
                "'inp' is an IN parameter",
                "'vp' is a VAR parameter",
            ],
        );
    }
}
