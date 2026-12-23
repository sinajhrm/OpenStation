//! The IR node set (ADR-006, `docs/decisions.md`).
//!
//! A module lowers to [`ModuleIr`]: records, module data and routines. Each
//! routine body is a **flat instruction array** — the program counter is the
//! index into [`Body::instrs`], control flow is [`InstrKind::Jump`] /
//! [`InstrKind::JumpIfNot`] plus fallthrough, and `pc == instrs.len()` is the
//! legal "end of body" target. Expressions stay trees.
//!
//! Brand-neutral concepts are first-class instructions (motion, signal I/O,
//! waits, routine calls); everything else is a [`InstrKind::CallProcedure`]
//! whose callee may stay symbolic ([`Callee::External`]) until a task image is
//! linked (M4). Every node carries a [`Span`] into the originating source.

/// A byte range into the source text of the module this IR was lowered from.
///
/// Consumers map spans back to text through whatever owns the source (the
/// frontend crate or the station workspace); the IR itself never stores text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    /// Byte offset of the first byte.
    pub start: usize,
    /// Byte offset one past the last byte.
    pub end: usize,
}

impl Span {
    /// A span covering `start..end`.
    #[must_use]
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// A declared name.
///
/// `identity` is the matching key, already normalized by the frontend
/// (RAPID lowercases it, implementing RAPID's case-insensitivity); consumers
/// compare identities **exactly**, so no language's case rule leaks into the
/// linker. `display` preserves the original spelling for UIs and messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    /// Frontend-normalized matching key.
    pub identity: String,
    /// The name as originally written.
    pub display: String,
}

impl Name {
    /// Build a name from its normalized identity and original spelling.
    #[must_use]
    pub fn new(identity: impl Into<String>, display: impl Into<String>) -> Self {
        Self {
            identity: identity.into(),
            display: display.into(),
        }
    }
}

/// Reference to a value type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeRef {
    /// The numeric type (RAPID `num`; IEEE double semantics).
    Num,
    /// The boolean type.
    Bool,
    /// The string type.
    Str,
    /// A presence-only parameter type (RAPID `switch`).
    Flag,
    /// Not statically known: compiler temps whose type the frontend cannot
    /// name (a TEST subject, for example). Values carry their type at runtime.
    Unknown,
    /// Any other type, by normalized identity; resolved when a task is linked.
    Named(String),
}

/// Storage class of a data declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    /// Plain variable (RAPID `VAR`).
    Variable,
    /// Persistent variable — writes survive program resets (RAPID `PERS`).
    Persistent,
    /// Constant (RAPID `CONST`).
    Constant,
}

/// How an argument is passed to a parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassMode {
    /// The routine works on a copy; writes stay local (RAPID `IN`, A11).
    ByValue,
    /// The routine aliases the caller's data (RAPID `VAR`/`PERS`/`INOUT`).
    ByRef,
}

/// Whether a parameter is required or part of an optional group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Optionality {
    /// A positional, mandatory parameter.
    Required,
    /// An optional parameter, passed by name. Parameters sharing a `group`
    /// are mutually exclusive alternatives (RAPID `\a | b`).
    Optional {
        /// Exclusivity group id, unique per routine.
        group: u32,
    },
}

/// A whole lowered module.
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleIr {
    /// The module's name.
    pub name: Name,
    /// Module attributes, normalized to lowercase (e.g. `sysmodule`).
    pub attributes: Vec<String>,
    /// Alias type definitions (RAPID `ALIAS num level;`): a name that is
    /// equal to another type. Kept for the M4 linker, which resolves
    /// [`TypeRef::Named`] references across modules.
    pub aliases: Vec<AliasIr>,
    /// Record (composite) type declarations.
    pub records: Vec<RecordIr>,
    /// Module-level data declarations, in source order.
    pub data: Vec<DataIr>,
    /// Routines, in source order.
    pub routines: Vec<RoutineIr>,
    /// The whole module's source range.
    pub span: Span,
}

/// An alias type definition: `name` is equal to `target` for every type
/// rule; the alias only classifies objects (RAPID kernel 3HAC098388-001
/// rev C §2.15).
#[derive(Clone, Debug, PartialEq)]
pub struct AliasIr {
    /// The alias type's name.
    pub name: Name,
    /// True when visibility is restricted to the declaring module.
    pub local: bool,
    /// The type the alias stands for (never itself an alias, §2.15).
    pub target: TypeRef,
    /// Source range of the definition.
    pub span: Span,
}

/// A record (composite) type declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordIr {
    /// The record type's name.
    pub name: Name,
    /// True when visibility is restricted to the declaring module.
    pub local: bool,
    /// The components, in declaration order.
    pub components: Vec<ComponentIr>,
    /// Source range of the declaration.
    pub span: Span,
}

/// One component of a record type.
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentIr {
    /// The component's type.
    pub ty: TypeRef,
    /// The component's name.
    pub name: Name,
    /// Source range of the component.
    pub span: Span,
}

/// A module-level data declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct DataIr {
    /// The data object's name.
    pub name: Name,
    /// True when visibility is restricted to the declaring module.
    pub local: bool,
    /// True for task-scoped persistents (RAPID `TASK PERS`).
    pub task: bool,
    /// Storage class.
    pub storage: Storage,
    /// Declared type.
    pub ty: TypeRef,
    /// Array dimension expressions; empty for scalars. Indexing is 1-based.
    pub dims: Vec<ExprIr>,
    /// Initial-value expression, when declared with one.
    pub init: Option<ExprIr>,
    /// Source range of the declaration.
    pub span: Span,
}

/// What kind of routine this is.
#[derive(Clone, Debug, PartialEq)]
pub enum RoutineKindIr {
    /// A procedure: called as a statement, returns nothing.
    Procedure,
    /// A function returning the given type: called inside expressions.
    Function(TypeRef),
    /// An event handler, invoked by the runtime, never called directly
    /// (RAPID `TRAP`).
    EventHandler,
}

/// A lowered routine.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutineIr {
    /// The routine's name.
    pub name: Name,
    /// True when visibility is restricted to the declaring module.
    pub local: bool,
    /// Procedure, function or event handler.
    pub kind: RoutineKindIr,
    /// Declared parameters, in order.
    pub params: Vec<ParamIr>,
    /// Routine storage: declared locals, loop counters and compiler temps.
    pub slots: Vec<SlotIr>,
    /// The main instruction body.
    pub body: Body,
    /// Backward-step handler body, when declared.
    pub backward: Option<Body>,
    /// Error handler, when declared.
    pub error_handler: Option<ErrorHandlerIr>,
    /// Undo handler body, when declared.
    pub undo: Option<Body>,
    /// Source range of the whole routine.
    pub span: Span,
}

/// A routine parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamIr {
    /// The parameter's name.
    pub name: Name,
    /// Declared type ([`TypeRef::Flag`] for presence-only switches).
    pub ty: TypeRef,
    /// By value or by reference.
    pub mode: PassMode,
    /// Required, or optional with an exclusivity group.
    pub optionality: Optionality,
    /// Number of array dimensions for conformant-array parameters
    /// (RAPID `{*}`), `None` for scalars.
    pub dims: Option<usize>,
    /// Source range of the parameter.
    pub span: Span,
}

/// Why a routine slot exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotOrigin {
    /// Declared by the program as a routine-local data object.
    Declared,
    /// The implicit, named loop counter of a FOR statement.
    LoopCounter,
    /// A hidden temporary introduced by lowering (FOR bounds, TEST subject).
    Temp,
}

/// One storage slot of a routine.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotIr {
    /// The slot's name. Compiler temps use `$`-prefixed identities, which no
    /// frontend identifier can collide with.
    pub name: Name,
    /// Storage class (declared locals only; counters and temps are
    /// [`Storage::Variable`]).
    pub storage: Storage,
    /// Declared type.
    pub ty: TypeRef,
    /// Array dimension expressions; empty for scalars. Indexing is 1-based.
    pub dims: Vec<ExprIr>,
    /// Initial-value expression, when declared with one.
    pub init: Option<ExprIr>,
    /// Declared, loop counter, or compiler temp.
    pub origin: SlotOrigin,
    /// Source range of the declaration (the FOR counter for loop counters;
    /// the owning statement for temps).
    pub span: Span,
}

/// A routine's error handler.
#[derive(Clone, Debug, PartialEq)]
pub struct ErrorHandlerIr {
    /// Error-number filter expressions; empty means "handles every error".
    pub filter: Vec<ExprIr>,
    /// The handler's instruction body.
    pub body: Body,
    /// Source range of the handler.
    pub span: Span,
}

/// A flat instruction sequence. The program counter is the index into
/// [`Body::instrs`]; `instrs.len()` is the legal "end of body" pc.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Body {
    /// The instructions.
    pub instrs: Vec<Instr>,
}

/// A program counter: an index into [`Body::instrs`], or `instrs.len()`
/// meaning "past the end".
pub type Pc = usize;

/// One instruction with its source range.
#[derive(Clone, Debug, PartialEq)]
pub struct Instr {
    /// What the instruction does.
    pub kind: InstrKind,
    /// Source range of the originating statement (or the part of it this
    /// instruction implements).
    pub span: Span,
}

/// The instruction set (ADR-006).
#[derive(Clone, Debug, PartialEq)]
pub enum InstrKind {
    /// Store `value` into `place`.
    Assign {
        /// The assignment target.
        place: Place,
        /// The value to store.
        value: ExprIr,
    },
    /// Call a procedure. Unrecognized and brand-specific instructions lower
    /// to this; unresolved callees stay symbolic until link (M4).
    CallProcedure {
        /// The procedure to call.
        callee: Callee,
        /// The arguments.
        args: Vec<ArgIr>,
    },
    /// A motion instruction (neutral concept; `architecture.md`). Boxed: it
    /// is by far the largest instruction and would bloat every other one.
    Motion(Box<MotionIr>),
    /// Drive a digital output signal to a value (RAPID `Set`/`Reset`).
    SetSignal {
        /// The signal (an expression loading a signal object).
        signal: ExprIr,
        /// The value to drive (0/1 for digital signals).
        value: ExprIr,
    },
    /// Invert a digital output signal (RAPID `InvertDO`).
    InvertSignal {
        /// The signal to invert.
        signal: ExprIr,
    },
    /// Wait until a signal has a value (RAPID `WaitDI`/`WaitDO`).
    WaitSignal {
        /// The signal to watch.
        signal: ExprIr,
        /// The value to wait for.
        expected: ExprIr,
        /// Brand-specific options, passed through by name (`\MaxTime`, …).
        extras: Vec<ArgIr>,
    },
    /// Wait a number of seconds (RAPID `WaitTime`).
    WaitTime {
        /// Seconds to wait.
        seconds: ExprIr,
        /// Brand-specific options, passed through by name (`\InPos`).
        extras: Vec<ArgIr>,
    },
    /// Unconditional jump.
    Jump {
        /// Target pc.
        to: Pc,
    },
    /// Jump when the condition is **false**; fall through when true.
    JumpIfNot {
        /// The condition.
        cond: ExprIr,
        /// Target pc when the condition is false.
        to: Pc,
    },
    /// Leave the routine, optionally yielding a function result.
    Return {
        /// The function result, when there is one.
        value: Option<ExprIr>,
    },
    /// Raise an error (RAPID `RAISE`); without a code, re-raise the current
    /// error (legal only inside an error handler).
    RaiseError {
        /// The error number.
        code: Option<ExprIr>,
    },
    /// From an error handler: re-execute the instruction that failed
    /// (RAPID `RETRY`).
    RetryFailed,
    /// From an error handler: continue after the instruction that failed
    /// (RAPID `TRYNEXT`).
    SkipFailed,
    /// Terminate program execution (RAPID `EXIT`).
    ExitProgram,
    /// Bind an interrupt object to an event-handler routine (RAPID `CONNECT`).
    BindInterrupt {
        /// The interrupt object being bound.
        interrupt: Place,
        /// The event handler to run when the interrupt fires.
        handler: Callee,
    },
}

/// Which kind of motion a [`InstrKind::Motion`] performs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionKind {
    /// Joint-interpolated motion to a cartesian target (RAPID `MoveJ`).
    Joint,
    /// Linear motion to a cartesian target (RAPID `MoveL`).
    Linear,
    /// Circular motion through a via point (RAPID `MoveC`).
    Circular,
    /// Motion to an absolute joint position (RAPID `MoveAbsJ`).
    JointAbsolute,
}

/// A neutral motion instruction. The values flowing through `target`,
/// `speed` and `zone` are frontend-defined record values (ADR-006 notes this
/// as deliberate debt until a second frontend exists).
#[derive(Clone, Debug, PartialEq)]
pub struct MotionIr {
    /// The interpolation kind.
    pub kind: MotionKind,
    /// Circle via point ([`MotionKind::Circular`] only).
    pub via: Option<ExprIr>,
    /// The destination target.
    pub target: ExprIr,
    /// Speed data.
    pub speed: ExprIr,
    /// Zone (corner/blend) data.
    pub zone: ExprIr,
    /// Tool frame, when the language passes one explicitly.
    pub tool: Option<ExprIr>,
    /// Work object, when given (RAPID `\WObj`).
    pub workobject: Option<ExprIr>,
    /// Every other option, passed through by name in source order
    /// (`\Conc`, `\ID`, `\V`, `\T`, `\Z`, `\Inpos`, `\NoEOffs`, `\Corr`,
    /// `\TLoad`, …). Nothing is dropped.
    pub extras: Vec<ArgIr>,
}

/// Who a call targets.
#[derive(Clone, Debug, PartialEq)]
pub enum Callee {
    /// A routine of the same module, by index into [`ModuleIr::routines`].
    Routine(usize),
    /// A symbolic reference, resolved when a task image is linked (M4):
    /// other modules, system procedures, builtins.
    External(Name),
}

/// One call argument.
#[derive(Clone, Debug, PartialEq)]
pub enum ArgIr {
    /// A positional argument.
    Positional(ExprIr),
    /// A named optional argument (RAPID `\Name` or `\Name:=value`).
    Named {
        /// The parameter name.
        name: Name,
        /// The value; `None` for presence-only switches.
        value: Option<ExprIr>,
        /// Source range of the whole argument.
        span: Span,
    },
    /// A conditional optional argument (RAPID `\Name ? param`): passed as
    /// `\Name:=param` when the calling routine's optional parameter `param`
    /// is present, omitted otherwise — presence propagation through call
    /// chains (kernel 3HAC098388-001 rev C §3.11).
    Conditional {
        /// The callee's optional-parameter name.
        name: Name,
        /// Index into the *calling* routine's parameters; always an
        /// optional parameter (validated).
        param: usize,
        /// Source range of the whole argument.
        span: Span,
    },
}

/// A storable location: a base reference plus projections.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// What the place starts from.
    pub base: SlotRef,
    /// Array indexings and record-component selections, in application order
    /// (for `a.b[1].c`: component `b`, index `[1]`, component `c`).
    pub projections: Vec<Projection>,
    /// Source range of the whole place expression.
    pub span: Span,
}

/// The base of a [`Place`].
#[derive(Clone, Debug, PartialEq)]
pub enum SlotRef {
    /// A routine parameter, by index into [`RoutineIr::params`].
    Param(usize),
    /// A routine slot, by index into [`RoutineIr::slots`].
    Slot(usize),
    /// Module-level data, by index into [`ModuleIr::data`].
    ModuleData(usize),
    /// A symbolic reference resolved at link (signals, other modules).
    External(Name),
}

/// One projection step of a [`Place`].
#[derive(Clone, Debug, PartialEq)]
pub enum Projection {
    /// Array indexing. **Indices are 1-based** (ADR-006); a 0-based frontend
    /// adjusts during lowering.
    Index(Vec<ExprIr>),
    /// Record-component selection.
    Component(Name),
}

/// A literal value.
#[derive(Clone, Debug, PartialEq)]
pub enum LitIr {
    /// A number (IEEE double).
    Num(f64),
    /// A boolean.
    Bool(bool),
    /// A string (escape sequences already decoded).
    Str(String),
}

/// An expression tree.
#[derive(Clone, Debug, PartialEq)]
pub enum ExprIr {
    /// A literal.
    Lit {
        /// The value.
        value: LitIr,
        /// Source range.
        span: Span,
    },
    /// Read a place.
    Load {
        /// The place to read.
        place: Place,
    },
    /// A unary operation.
    Unary {
        /// The operator.
        op: UnOpIr,
        /// The operand.
        operand: Box<ExprIr>,
        /// Source range.
        span: Span,
    },
    /// A binary operation.
    Binary {
        /// The operator.
        op: BinOpIr,
        /// Left operand.
        lhs: Box<ExprIr>,
        /// Right operand.
        rhs: Box<ExprIr>,
        /// Source range.
        span: Span,
    },
    /// A composite-value literal (RAPID aggregate `[x, y, z]`).
    Aggregate {
        /// The component values, in order.
        items: Vec<ExprIr>,
        /// Source range.
        span: Span,
    },
    /// Call a function inside an expression.
    CallFunction {
        /// The function to call.
        callee: Callee,
        /// The arguments.
        args: Vec<ArgIr>,
        /// Source range.
        span: Span,
    },
}

impl ExprIr {
    /// The expression's source range.
    #[must_use]
    pub fn span(&self) -> Span {
        match self {
            Self::Lit { span, .. }
            | Self::Unary { span, .. }
            | Self::Binary { span, .. }
            | Self::Aggregate { span, .. }
            | Self::CallFunction { span, .. } => *span,
            Self::Load { place } => place.span,
        }
    }
}

/// Unary operators. Unary plus dissolves during lowering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOpIr {
    /// Arithmetic negation.
    Neg,
    /// Logical negation.
    Not,
}

/// Binary operators (all brand-universal).
///
/// Evaluation contract for interpreters: the left operand is evaluated
/// before the right one, and [`BinOpIr::And`] / [`BinOpIr::Or`]
/// short-circuit — the right operand is not evaluated when the left one
/// decides the result (RAPID kernel 3HAC098388-001 rev C §3.1, p. 52).
/// [`BinOpIr::Xor`] always evaluates both operands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOpIr {
    /// Multiplication.
    Mul,
    /// Division.
    Div,
    /// Integer division (RAPID `DIV`).
    IntDiv,
    /// Integer modulo (RAPID `MOD`).
    Mod,
    /// Addition (also string concatenation, per frontend rules).
    Add,
    /// Subtraction.
    Sub,
    /// Less than.
    Lt,
    /// Greater than.
    Gt,
    /// Less than or equal.
    Le,
    /// Greater than or equal.
    Ge,
    /// Equality.
    Eq,
    /// Inequality.
    Ne,
    /// Logical and; short-circuit (see the type docs).
    And,
    /// Logical or; short-circuit (see the type docs).
    Or,
    /// Logical exclusive or.
    Xor,
}
