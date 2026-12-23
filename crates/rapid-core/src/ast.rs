//! Full-fidelity RAPID AST: every node carries the byte [`Span`] of the
//! source text it came from (`docs/milestones/m1-rapid-toolchain.md`).
//!
//! Grammar source: the RAPID kernel manual's syntax summary (3HAC098388-001
//! rev C, chapter 10, pp. 131–139), cross-checked against the statement
//! shapes of 3HAC16581-1 rev J. Section numbers in the docs below refer to
//! the kernel manual.

use crate::lexer::{Span, fold_ident};

pub mod normalize;

/// An identifier with its original spelling (RAPID compares identifiers
/// case-insensitively; the semantic layer owns that rule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ident {
    /// Spelling exactly as written.
    pub text: String,
    /// Where it was written.
    pub span: Span,
}

impl Ident {
    /// Case-insensitive comparison, as RAPID resolves names (§2.3) —
    /// accented ISO 8859-1 letters included.
    #[must_use]
    pub fn eq_ignore_case(&self, other: &str) -> bool {
        fold_ident(&self.text) == fold_ident(other)
    }
}

/// A whole RAPID module.
#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    /// Module name.
    pub name: Ident,
    /// Module attributes (`SYSMODULE`, `NOSTEPIN`, `VIEWONLY`, `READONLY`,
    /// `NOVIEW`), spelled as written.
    pub attributes: Vec<Ident>,
    /// Declarations in source order.
    pub decls: Vec<Decl>,
    /// Span of the whole `MODULE … ENDMODULE` text.
    pub span: Span,
}

/// A top-level declaration inside a module.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Decl {
    /// `VAR` / `PERS` / `CONST` data declaration.
    Data(DataDecl),
    /// `PROC` / `FUNC` / `TRAP` routine.
    Routine(RoutineDecl),
    /// `RECORD … ENDRECORD` type declaration.
    Record(RecordDecl),
    /// `ALIAS base name;` type definition (§2.15).
    Alias(AliasDecl),
    /// A declaration the parser recognized but could not parse; carries the
    /// skipped span. Diagnostics explain why.
    Error(Span),
}

/// `[LOCAL] ALIAS <data type> <identifier>;` — a type equal to `base`
/// (§2.11, §2.15).
#[derive(Debug, Clone, PartialEq)]
pub struct AliasDecl {
    /// `LOCAL` prefix present.
    pub local: bool,
    /// The type the alias stands for.
    pub base: Ident,
    /// The alias type's name.
    pub name: Ident,
    /// Whole-definition span.
    pub span: Span,
}

/// Storage class of a data declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataKind {
    /// `VAR`
    Var,
    /// `PERS`
    Pers,
    /// `CONST`
    Const,
}

/// `[LOCAL] VAR|PERS|CONST type name [{dims}] [:= init];` or
/// `TASK VAR|PERS …` (§2.18). The parser admits only these prefix shapes;
/// where a prefix may appear (module level only) is checked semantically.
#[derive(Debug, Clone, PartialEq)]
pub struct DataDecl {
    /// `LOCAL` prefix present.
    pub local: bool,
    /// `TASK` prefix present (task-global `VAR`/`PERS`).
    pub task: bool,
    /// Storage class.
    pub kind: DataKind,
    /// Type name (resolution is semantic-phase work).
    pub ty: Ident,
    /// Declared name.
    pub name: Ident,
    /// Array dimensions, if any (`{10}`, `{3,4}`).
    pub dims: Vec<Expr>,
    /// Initializer, if any.
    pub init: Option<Expr>,
    /// Whole-declaration span.
    pub span: Span,
}

/// `RECORD name  (type name;)*  ENDRECORD`
#[derive(Debug, Clone, PartialEq)]
pub struct RecordDecl {
    /// `LOCAL` prefix present.
    pub local: bool,
    /// Record type name.
    pub name: Ident,
    /// Components in order: (type, name, span).
    pub components: Vec<(Ident, Ident, Span)>,
    /// Whole-declaration span.
    pub span: Span,
}

/// What kind of routine a [`RoutineDecl`] is.
#[derive(Debug, Clone, PartialEq)]
pub enum RoutineKind {
    /// `PROC`
    Proc,
    /// `FUNC <return type>`
    Func {
        /// Declared return type.
        ret: Ident,
    },
    /// `TRAP`
    Trap,
}

/// One formal parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    /// Access mode (`VAR` / `PERS` / `INOUT`); `None` is the default
    /// in-parameter.
    pub mode: Option<ParamMode>,
    /// Type name (`switch` is an ordinary type name here).
    pub ty: Ident,
    /// Parameter name.
    pub name: Ident,
    /// Array dimension markers: `Some(n)` = `{*,*,…}` with `n` stars.
    pub dims: Option<usize>,
    /// Span of this parameter.
    pub span: Span,
}

/// Parameter access mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamMode {
    /// `VAR`
    Var,
    /// `PERS`
    Pers,
    /// `INOUT`
    Inout,
}

/// A parameter list entry: one required parameter, or an optional group
/// (`\a | b | c` — alternatives sharing one backslash).
#[derive(Debug, Clone, PartialEq)]
pub enum ParamGroup {
    /// Required parameter.
    Required(Param),
    /// Optional parameter with its `|`-alternatives.
    Optional(Vec<Param>),
}

/// `PROC` / `FUNC` / `TRAP` declaration with body and handler sections.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutineDecl {
    /// `LOCAL` prefix present.
    pub local: bool,
    /// Proc, func (with return type), or trap.
    pub kind: RoutineKind,
    /// Routine name.
    pub name: Ident,
    /// Parameter list (`TRAP` routines have none).
    pub params: Vec<ParamGroup>,
    /// Routine-local data declarations, written before the first statement.
    pub locals: Vec<DataDecl>,
    /// Main statement list.
    pub body: Vec<Stmt>,
    /// `BACKWARD` section, if present.
    pub backward: Option<Vec<Stmt>>,
    /// `ERROR` section, if present: optional error-number list + statements.
    pub error: Option<(Vec<Expr>, Vec<Stmt>)>,
    /// `UNDO` section, if present.
    pub undo: Option<Vec<Stmt>>,
    /// Whole-routine span.
    pub span: Span,
}

/// One statement. Shapes follow 3HAC16581-1 rev J syntax summaries.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Stmt {
    /// `target := value;`
    Assign {
        /// Assignment target (variable, element, or component).
        target: Expr,
        /// Right-hand side.
        value: Expr,
        /// Whole-statement span.
        span: Span,
    },
    /// Procedure call: `name arg, arg \Switch:=x;`
    Call {
        /// Procedure name.
        name: Ident,
        /// Arguments as written.
        args: Vec<Arg>,
        /// Whole-statement span.
        span: Span,
    },
    /// Block `IF`/`ELSEIF`/`ELSE`/`ENDIF`, or Compact IF (one statement, no
    /// `THEN`; EBNF p. 60).
    If {
        /// (condition, body) pairs: the `IF` arm then each `ELSEIF` arm.
        arms: Vec<(Expr, Vec<Stmt>)>,
        /// `ELSE` body if present.
        else_body: Option<Vec<Stmt>>,
        /// True for the compact single-statement form.
        compact: bool,
        /// Whole-statement span.
        span: Span,
    },
    /// `WHILE cond DO … ENDWHILE`
    While {
        /// Loop condition.
        cond: Expr,
        /// Loop body.
        body: Vec<Stmt>,
        /// Whole-statement span.
        span: Span,
    },
    /// `FOR i FROM a TO b [STEP s] DO … ENDFOR`
    For {
        /// Loop variable.
        var: Ident,
        /// Start expression.
        from: Expr,
        /// End expression.
        to: Expr,
        /// Optional step expression.
        step: Option<Expr>,
        /// Loop body.
        body: Vec<Stmt>,
        /// Whole-statement span.
        span: Span,
    },
    /// `TEST x CASE v[,v]: … DEFAULT: … ENDTEST`
    Test {
        /// Tested expression.
        subject: Expr,
        /// `CASE` arms: values + body.
        cases: Vec<TestCase>,
        /// `DEFAULT:` body if present.
        default: Option<Vec<Stmt>>,
        /// Whole-statement span.
        span: Span,
    },
    /// `GOTO label;`
    Goto {
        /// Target label name.
        label: Ident,
        /// Whole-statement span.
        span: Span,
    },
    /// `label:`
    Label {
        /// Label name.
        name: Ident,
        /// Whole-statement span.
        span: Span,
    },
    /// `RETURN [expr];`
    Return {
        /// Optional return value (functions).
        value: Option<Expr>,
        /// Whole-statement span.
        span: Span,
    },
    /// `RAISE [errno];`
    Raise {
        /// Optional error number.
        error: Option<Expr>,
        /// Whole-statement span.
        span: Span,
    },
    /// `BREAK;` — leaves the innermost WHILE/FOR loop (§4.8).
    Break {
        /// Whole-statement span.
        span: Span,
    },
    /// `CONTINUE;` — starts the innermost WHILE/FOR loop's next iteration
    /// (§4.9).
    Continue {
        /// Whole-statement span.
        span: Span,
    },
    /// `RETRY;`
    Retry {
        /// Whole-statement span.
        span: Span,
    },
    /// `TRYNEXT;`
    TryNext {
        /// Whole-statement span.
        span: Span,
    },
    /// `EXIT;`
    Exit {
        /// Whole-statement span.
        span: Span,
    },
    /// `CONNECT intvar WITH trapname;`
    Connect {
        /// Interrupt variable (may be an element/component).
        interrupt: Expr,
        /// Trap routine name.
        trap: Ident,
        /// Whole-statement span.
        span: Span,
    },
    /// A statement the parser could not understand; the diagnostics say why.
    Error {
        /// Skipped text.
        span: Span,
    },
}

impl Stmt {
    /// The statement's span.
    #[must_use]
    pub fn span(&self) -> Span {
        match self {
            Self::Assign { span, .. }
            | Self::Call { span, .. }
            | Self::If { span, .. }
            | Self::While { span, .. }
            | Self::For { span, .. }
            | Self::Test { span, .. }
            | Self::Goto { span, .. }
            | Self::Label { span, .. }
            | Self::Return { span, .. }
            | Self::Raise { span, .. }
            | Self::Break { span }
            | Self::Continue { span }
            | Self::Retry { span }
            | Self::TryNext { span }
            | Self::Exit { span }
            | Self::Connect { span, .. }
            | Self::Error { span } => *span,
        }
    }
}

/// One `CASE` arm of a `TEST`.
#[derive(Debug, Clone, PartialEq)]
pub struct TestCase {
    /// The matched values (`CASE 1, 2, 3:`).
    pub values: Vec<Expr>,
    /// The arm's statements.
    pub body: Vec<Stmt>,
    /// Span of the arm.
    pub span: Span,
}

/// A call argument (§3.11, §4.6).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Arg {
    /// Required argument, unnamed.
    Positional(Expr),
    /// Required argument written with its parameter's name:
    /// `polar(dist := 3.9, angle := 0.78)`. The name is optional decoration —
    /// arguments still bind in parameter order (§3.11).
    Named {
        /// The parameter name before `:=`.
        name: Ident,
        /// The argument value.
        value: Expr,
        /// Span from the name to the end of the value.
        span: Span,
    },
    /// Optional/switch argument: `\Name` or `\Name := expr`.
    Switch {
        /// Switch name after the backslash.
        name: Ident,
        /// Value when given with `:=`.
        value: Option<Expr>,
        /// Span including the backslash.
        span: Span,
    },
    /// Conditional argument `\Name ? param`: passed only when the calling
    /// routine's optional parameter `param` is present (§3.11).
    Conditional {
        /// The callee's optional-parameter name after the backslash.
        name: Ident,
        /// The caller's optional parameter (as parsed; the checker requires
        /// a plain reference to an optional parameter).
        param: Expr,
        /// Span including the backslash.
        span: Span,
    },
}

impl Arg {
    /// True for required arguments (positional or named), which bind to
    /// the callee's required parameters in order.
    #[must_use]
    pub fn is_required(&self) -> bool {
        matches!(self, Self::Positional(_) | Self::Named { .. })
    }

    /// The value of a required argument (positional or named).
    #[must_use]
    pub fn required_value(&self) -> Option<&Expr> {
        match self {
            Self::Positional(e) | Self::Named { value: e, .. } => Some(e),
            _ => None,
        }
    }

    /// Every expression the argument carries, for expression walks.
    #[must_use]
    pub fn exprs(&self) -> Vec<&Expr> {
        match self {
            Self::Positional(e) | Self::Named { value: e, .. } => vec![e],
            Self::Switch { value, .. } => value.iter().collect(),
            Self::Conditional { param, .. } => vec![param],
        }
    }

    /// The argument's whole span.
    #[must_use]
    pub fn span(&self) -> Span {
        match self {
            Self::Positional(e) => e.span(),
            Self::Named { span, .. }
            | Self::Switch { span, .. }
            | Self::Conditional { span, .. } => *span,
        }
    }
}

/// Unary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    /// Unary `-`
    Neg,
    /// Unary `+`
    Pos,
    /// `NOT`
    Not,
}

/// Binary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `DIV` (integer division)
    IntDiv,
    /// `MOD`
    Mod,
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `<`
    Lt,
    /// `>`
    Gt,
    /// `<=`
    Le,
    /// `>=`
    Ge,
    /// `=`
    Eq,
    /// `<>`
    Ne,
    /// `AND`
    And,
    /// `OR`
    Or,
    /// `XOR`
    Xor,
}

/// An expression. Operator priority is the pratt table in the parser,
/// VERIFIED against the kernel's priority table (§3.1, p. 51).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Expr {
    /// Numeric literal with its parsed value.
    Num {
        /// Parsed value.
        value: f64,
        /// Source span (exact spelling recoverable from it).
        span: Span,
    },
    /// String literal with escapes decoded (`""`, `\\`, `\xx`).
    Str {
        /// Decoded contents.
        value: String,
        /// Source span including quotes.
        span: Span,
    },
    /// `TRUE` / `FALSE`.
    Bool {
        /// The value.
        value: bool,
        /// Source span.
        span: Span,
    },
    /// Variable / constant / signal reference.
    Ref(Ident),
    /// Function call `name(args)`.
    Call {
        /// Function name.
        name: Ident,
        /// Arguments.
        args: Vec<Arg>,
        /// Whole-call span.
        span: Span,
    },
    /// Array element access `base{i, j}`.
    Index {
        /// Indexed expression.
        base: Box<Expr>,
        /// One expression per dimension.
        indices: Vec<Expr>,
        /// Whole span.
        span: Span,
    },
    /// Record component access `base.name`.
    Field {
        /// Record-valued expression.
        base: Box<Expr>,
        /// Component name.
        name: Ident,
        /// Whole span.
        span: Span,
    },
    /// Unary operation.
    Unary {
        /// Operator.
        op: UnOp,
        /// Operand.
        operand: Box<Expr>,
        /// Whole span.
        span: Span,
    },
    /// Binary operation.
    Binary {
        /// Operator.
        op: BinOp,
        /// Left operand.
        lhs: Box<Expr>,
        /// Right operand.
        rhs: Box<Expr>,
        /// Whole span.
        span: Span,
    },
    /// Aggregate literal `[a, b, c]`.
    Aggregate {
        /// Items in order.
        items: Vec<Expr>,
        /// Whole span including brackets.
        span: Span,
    },
    /// Parenthesized expression, kept for fidelity.
    Paren {
        /// Inner expression.
        inner: Box<Expr>,
        /// Span including parentheses.
        span: Span,
    },
    /// An expression the parser could not understand.
    Error {
        /// Skipped text.
        span: Span,
    },
}

impl Expr {
    /// The expression's span.
    #[must_use]
    pub fn span(&self) -> Span {
        match self {
            Self::Num { span, .. }
            | Self::Str { span, .. }
            | Self::Bool { span, .. }
            | Self::Call { span, .. }
            | Self::Index { span, .. }
            | Self::Field { span, .. }
            | Self::Unary { span, .. }
            | Self::Binary { span, .. }
            | Self::Aggregate { span, .. }
            | Self::Paren { span, .. }
            | Self::Error { span } => *span,
            Self::Ref(ident) => ident.span,
        }
    }
}
