//! Palette metadata for visual programming (M5-b1): which instructions the
//! instruction palette offers, in which group, and how a call of one of them
//! is read into a form and written back.
//!
//! This module adds no signature data of its own. Parameter lists come only
//! from the generated RobotWare 6 table ([`BuiltinSignature`], read from the
//! Syntax blocks of 3HAC050917-001 rev AC) and, for a user's own procedure,
//! from its declaration ([`RoutineDecl`]). A form is offered only for a
//! target [`Target::builtin_signature`] answers for (RobotWare 6 up to
//! 6.16.04), so a form never claims more than the checker judges. For "any
//! RobotWare", RobotWare 7/8 or a later RobotWare 6 release the palette still
//! lists the names, and the caller inserts them as text rows checked by the
//! parser and the checker.
//!
//! The palette set is exactly the instructions the M5 brief quotes with
//! their Syntax blocks (`docs/plan/m5-visual.md`, Facts 1-17 and 21); the
//! statement keywords CONNECT, RETRY, RAISE, RETURN, TRYNEXT and EXIT are
//! [`STATEMENT_ROWS`], written by [`write_statement`]. Which group an
//! instruction sits in is OpenStation's choice, not a manual fact.

use super::{Answer, BuiltinKind, BuiltinSignature, SigMode, SignatureParam, Target};
use crate::ast::{Arg, Param, ParamGroup, ParamMode, RoutineDecl, RoutineKind, Stmt};
use crate::lexer::Span;

// ---------------------------------------------------------------------------
// Groups and the palette set
// ---------------------------------------------------------------------------

/// A palette group (OpenStation's grouping of the instructions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    /// Robot motion: MoveJ, MoveL, MoveC, MoveAbsJ, StopMove, StartMove.
    Motion,
    /// Digital outputs: Set, Reset, InvertDO, SetDO, PulseDO.
    Io,
    /// Waiting: WaitDI, WaitDO, WaitTime, WaitUntil.
    Wait,
    /// Interrupts: CONNECT, ISignalDI, ISignalDO, ITimer, IDelete, IDisable.
    Interrupt,
    /// Program flow: Stop, Incr, RETURN, EXIT.
    Flow,
    /// Error handling: RETRY, RAISE, TRYNEXT.
    Error,
    /// Motion settings: ConfJ, ConfL, SingArea, AccSet, VelSet.
    Settings,
    /// Messages: TPWrite, ErrWrite.
    Message,
}

impl Group {
    /// Every group, in the order a palette shows them.
    pub const ALL: [Self; 8] = [
        Self::Motion,
        Self::Io,
        Self::Wait,
        Self::Interrupt,
        Self::Flow,
        Self::Error,
        Self::Settings,
        Self::Message,
    ];

    /// A stable lower-case key ("motion", "io", …) for commands and saved
    /// settings; window labels are translated by the caller.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Motion => "motion",
            Self::Io => "io",
            Self::Wait => "wait",
            Self::Interrupt => "interrupt",
            Self::Flow => "flow",
            Self::Error => "error",
            Self::Settings => "settings",
            Self::Message => "message",
        }
    }

    /// The group whose [`Group::key`] is `key`, ignoring case.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|g| g.key().eq_ignore_ascii_case(key.trim()))
    }
}

/// The palette's instructions, spelled as the manual spells them, with
/// their groups. Every name has a row in the generated table (pinned by the
/// test `every_palette_instruction_has_a_signature_row_for_6_10_01`).
const PALETTE_SET: &[(&str, Group)] = &[
    ("MoveJ", Group::Motion),
    ("MoveL", Group::Motion),
    ("MoveC", Group::Motion),
    ("MoveAbsJ", Group::Motion),
    ("StopMove", Group::Motion),
    ("StartMove", Group::Motion),
    ("Set", Group::Io),
    ("Reset", Group::Io),
    ("InvertDO", Group::Io),
    ("SetDO", Group::Io),
    ("PulseDO", Group::Io),
    ("WaitDI", Group::Wait),
    ("WaitDO", Group::Wait),
    ("WaitTime", Group::Wait),
    ("WaitUntil", Group::Wait),
    ("ISignalDI", Group::Interrupt),
    ("ISignalDO", Group::Interrupt),
    ("ITimer", Group::Interrupt),
    ("IDelete", Group::Interrupt),
    ("IDisable", Group::Interrupt),
    ("Stop", Group::Flow),
    ("Incr", Group::Flow),
    ("ConfJ", Group::Settings),
    ("ConfL", Group::Settings),
    ("SingArea", Group::Settings),
    ("AccSet", Group::Settings),
    ("VelSet", Group::Settings),
    ("TPWrite", Group::Message),
    ("ErrWrite", Group::Message),
];

/// One instruction of the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteItem {
    /// The name as the manual spells it.
    pub name: &'static str,
    /// Its palette group.
    pub group: Group,
    /// The row a form is generated from; `None`: a text row only (the
    /// target is not one the RobotWare 6 table answers for).
    pub form: Option<&'static BuiltinSignature>,
}

impl PaletteItem {
    /// The manual page of the instruction's Syntax block, when a form is
    /// offered.
    #[must_use]
    pub fn page(&self) -> Option<u16> {
        self.form.map(|sig| sig.page)
    }
}

/// The palette for `target` (`None`: "any RobotWare", the union).
///
/// Names are filtered by [`Target::builtin`]: an instruction the target's
/// release or listed options do not have is left out; a name no table row
/// judges stays, as the checker leaves it. `form` is the row
/// [`Target::builtin_signature`] gives, so it is `Some` only for RobotWare 6
/// releases up to 6.16.04.
#[must_use]
pub fn palette(target: Option<&Target>) -> Vec<PaletteItem> {
    PALETTE_SET
        .iter()
        .filter(|(name, _)| has_builtin(target, name))
        .map(|&(name, group)| PaletteItem {
            name,
            group,
            form: target.and_then(|t| t.builtin_signature(name, BuiltinKind::Instruction)),
        })
        .collect()
}

fn has_builtin(target: Option<&Target>, name: &str) -> bool {
    let Some(target) = target else {
        return true;
    };
    match target.builtin(name, BuiltinKind::Instruction) {
        None => true,
        Some(answer) => {
            !matches!(answer.version, Answer::NotAvailable(_))
                && !matches!(answer.option, Some(Answer::NotAvailable(_)))
        }
    }
}

/// The parameters of `sig` a form offers for `target`, in the manual's
/// order. Required parameters always; an optional one unless
/// [`Target::optional_argument`] says the release lacks it. `None` from
/// that table means "no version limit known" and keeps the argument (the
/// checker's rule, assumption A13); it does not prove the release has it.
///
/// Form values ([`read_call`], [`write_call`]) stay indexed by the whole
/// `sig.params`, not by this list: [`offered_indices`] gives the indices of
/// these parameters, and [`given_not_offered`] the arguments a call holds
/// that this list leaves out.
#[must_use]
pub fn offered_params(
    sig: &'static BuiltinSignature,
    target: Option<&Target>,
) -> Vec<&'static SignatureParam> {
    sig.params
        .iter()
        .filter(|p| is_offered(sig, p, target))
        .collect()
}

/// The indices into `sig.params` (and so into a form's values) of the
/// parameters [`offered_params`] gives, in the same order.
#[must_use]
pub fn offered_indices(sig: &'static BuiltinSignature, target: Option<&Target>) -> Vec<usize> {
    sig.params
        .iter()
        .enumerate()
        .filter(|(_, p)| is_offered(sig, p, target))
        .map(|(i, _)| i)
        .collect()
}

/// The indices of the parameters `values` gives an argument for that
/// [`offered_params`] leaves out for `target`: a call read on a release that
/// lacks one of its optional arguments. A form showing only the offered
/// parameters would drop them on writing, so a non-empty answer means the
/// statement stays a text row. "Given" is what [`write_call`] writes: a
/// switch `Present` (or with any value), a non-empty value.
#[must_use]
pub fn given_not_offered(
    sig: &'static BuiltinSignature,
    values: &[FormValue],
    target: Option<&Target>,
) -> Vec<usize> {
    sig.params
        .iter()
        .zip(values)
        .enumerate()
        .filter(|(_, (p, value))| {
            let given = match value {
                FormValue::Absent => false,
                FormValue::Present => p.mode == SigMode::Switch,
                FormValue::Value(v) => p.mode == SigMode::Switch || !v.trim().is_empty(),
            };
            given && !is_offered(sig, p, target)
        })
        .map(|(i, _)| i)
        .collect()
}

fn is_offered(sig: &BuiltinSignature, p: &SignatureParam, target: Option<&Target>) -> bool {
    !p.optional
        || target.is_none_or(|t| {
            !matches!(
                t.optional_argument(sig.name, p.name),
                Some(Answer::NotAvailable(_))
            )
        })
}

// ---------------------------------------------------------------------------
// Help notes
// ---------------------------------------------------------------------------

/// A remark the palette shows beside an instruction or one of its
/// parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Note {
    /// The simulation does not model it (lead note L3, `docs/plan/README.md`).
    RunLogDefaults,
    /// The manual prints `'='` where every other optional argument has
    /// `':='`; the form writes `:=`.
    ManualPrintsEquals,
}

impl Note {
    /// The English text; the window translates it.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::RunLogDefaults => {
                "accepted and noted in the run log; the simulation runs at the default values"
            }
            Self::ManualPrintsEquals => "manual prints '='",
        }
    }
}

/// The note for the palette instruction `instruction`, or for its parameter
/// `param` when given. Names compare without case.
#[must_use]
pub fn note(instruction: &str, param: Option<&str>) -> Option<Note> {
    let is = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    match param {
        None if is(instruction, "VelSet") => Some(Note::RunLogDefaults),
        Some(p) if is(instruction, "SingArea") && is(p, "Wrist") => Some(Note::RunLogDefaults),
        // ASSUMPTION: the '=' the manual prints for these three arguments of
        // WaitDI (p. 1041), WaitDO (pp. 1046-1047) and WaitUntil (p. 1089) is
        // a misprint for ':=' (docs/plan/m5-visual.md, Assumptions; the
        // generator reads it so). Not verified against the kernel's argument
        // grammar or a controller.
        Some(p)
            if ["WaitDI", "WaitDO", "WaitUntil"]
                .iter()
                .any(|w| is(instruction, w))
                && ["TimeOutSignal", "TimeOutGOSignal", "TimeOutGOValue"]
                    .iter()
                    .any(|a| is(p, a)) =>
        {
            Some(Note::ManualPrintsEquals)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Field kinds
// ---------------------------------------------------------------------------

/// Which kind of signal a signal field lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SignalKind {
    /// `signaldi`
    Di,
    /// `signaldo`
    Do,
    /// `signalgo`
    Go,
}

/// The field a form shows for one parameter ([`field_kind`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    /// `robtarget`: a target list plus Pick in 3D.
    Target,
    /// `jointtarget`: declared names.
    JointTarget,
    /// `speeddata`: predefined plus declared names.
    Speed,
    /// `zonedata`: predefined plus declared names.
    Zone,
    /// `tooldata`: the tools.
    Tool,
    /// `wobjdata`: the work objects.
    WorkObject,
    /// A signal of this kind: signal names.
    Signal(SignalKind),
    /// `dionum`: 0 or 1.
    DioNum,
    /// `num` or `dnum`: a number field.
    Number,
    /// `bool`: TRUE or FALSE.
    Bool,
    /// `string`: text, quoted on write ([`rapid_string`]).
    Text,
    /// `intnum`: declared intnum names plus New.
    IntNum,
    /// Declared names of this (lower-cased) type. For an `IN` parameter a
    /// typed expression is accepted too, checked by parsing; for `VAR`,
    /// `PERS`, `INOUT` and `REF` only a declared name.
    DeclaredOfType(String),
    /// A typed expression, checked by parsing: the access mode is not known
    /// ([`SigMode::Unknown`]) or the type is not.
    Expression,
    /// A switch: a check box, no field.
    Switch,
    /// An array parameter (`\MsgArray`): declared arrays of this type with
    /// this many dimensions.
    Array {
        /// Lower-cased element type.
        ty: String,
        /// Number of dimensions, 1 to 3.
        dims: u8,
    },
}

/// The field for a parameter of type `ty` (any case), access `mode` and
/// `dims` array dimensions. Switches and arrays come first, then an unknown
/// access mode (a typed expression), then the type. A value type passed by
/// reference (`VAR`, `PERS`, `INOUT`, `REF` of num, bool, …) is a list of
/// declared names, never an expression.
#[must_use]
pub fn field_kind(ty: &str, mode: SigMode, dims: u8) -> FieldKind {
    let ty = ty.trim().to_ascii_lowercase();
    if mode == SigMode::Switch {
        return FieldKind::Switch;
    }
    if dims > 0 {
        return FieldKind::Array { ty, dims };
    }
    if mode == SigMode::Unknown {
        return FieldKind::Expression;
    }
    let by_value = mode == SigMode::In;
    match ty.as_str() {
        "robtarget" => FieldKind::Target,
        "jointtarget" => FieldKind::JointTarget,
        "speeddata" => FieldKind::Speed,
        "zonedata" => FieldKind::Zone,
        "tooldata" => FieldKind::Tool,
        "wobjdata" => FieldKind::WorkObject,
        "signaldi" => FieldKind::Signal(SignalKind::Di),
        "signaldo" => FieldKind::Signal(SignalKind::Do),
        "signalgo" => FieldKind::Signal(SignalKind::Go),
        "intnum" => FieldKind::IntNum,
        "dionum" if by_value => FieldKind::DioNum,
        "num" | "dnum" if by_value => FieldKind::Number,
        "bool" if by_value => FieldKind::Bool,
        "string" if by_value => FieldKind::Text,
        "" => FieldKind::Expression,
        _ => FieldKind::DeclaredOfType(ty),
    }
}

/// `text` as a RAPID string literal: in double quotes, a quote doubled, a
/// backslash doubled, and a control character as `\xx` (two hex digits).
/// Escapes VERIFIED: kernel §2.7 p. 27 (see `lexer::lex_string`).
#[must_use]
pub fn rapid_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\"\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() && u32::from(c) < 0x100 => {
                out.push_str(&format!("\\{:02X}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------
// Forms: reading and writing a call
// ---------------------------------------------------------------------------

/// What a form edits: a builtin row of the generated table, or a user
/// `PROC` read from its declaration.
///
/// Its parameters are read one by one ([`FormSig::len`],
/// [`FormSig::param_name`], …) from either source; for a procedure a
/// declared access maps to [`SigMode`] (none to `In`, `VAR` to `Var`, `PERS`
/// to `Pers`, `INOUT` to `Inout`, a `switch` parameter to `Switch`), and the
/// alternatives of one optional `|` group share a group number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FormSig<'a> {
    /// A RobotWare 6 builtin.
    Builtin(&'static BuiltinSignature),
    /// A user procedure.
    Proc(&'a RoutineDecl),
}

impl<'a> FormSig<'a> {
    /// The form of a user routine: `Some` for a `PROC` only (a `FUNC` is
    /// not called as a statement, a `TRAP` is not called at all).
    #[must_use]
    pub fn for_routine(decl: &'a RoutineDecl) -> Option<Self> {
        (decl.kind == RoutineKind::Proc).then_some(Self::Proc(decl))
    }

    /// The instruction or procedure name, as the manual or the declaration
    /// spells it; [`write_call`] writes this spelling.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Builtin(sig) => sig.name,
            Self::Proc(decl) => &decl.name.text,
        }
    }

    /// The manual page of a builtin's Syntax block; `None` for a procedure.
    #[must_use]
    pub fn page(&self) -> Option<u16> {
        match self {
            Self::Builtin(sig) => Some(sig.page),
            Self::Proc(_) => None,
        }
    }

    /// The number of parameters (each alternative counts).
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Builtin(sig) => sig.params.len(),
            Self::Proc(decl) => decl
                .params
                .iter()
                .map(|g| match g {
                    ParamGroup::Required(_) => 1,
                    ParamGroup::Optional(alts) => alts.len(),
                })
                .sum(),
        }
    }

    /// True when the routine takes no parameters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The name of parameter `i`.
    #[must_use]
    pub fn param_name(&self, i: usize) -> Option<&str> {
        match self {
            Self::Builtin(sig) => sig.params.get(i).map(|p| p.name),
            Self::Proc(_) => self.proc_param(i).map(|(p, ..)| p.name.text.as_str()),
        }
    }

    /// Whether parameter `i` is optional (written with `\`).
    #[must_use]
    pub fn is_optional(&self, i: usize) -> Option<bool> {
        match self {
            Self::Builtin(sig) => sig.params.get(i).map(|p| p.optional),
            Self::Proc(_) => self.proc_param(i).map(|(_, optional, _)| optional),
        }
    }

    /// The position of parameter `i` in the list; `|` alternatives share
    /// it.
    #[must_use]
    pub fn group(&self, i: usize) -> Option<u8> {
        match self {
            Self::Builtin(sig) => sig.params.get(i).map(|p| p.group),
            Self::Proc(_) => self.proc_param(i).map(|(.., group)| group),
        }
    }

    /// How parameter `i` takes its argument.
    #[must_use]
    pub fn mode(&self, i: usize) -> Option<SigMode> {
        match self {
            Self::Builtin(sig) => sig.params.get(i).map(|p| p.mode),
            Self::Proc(_) => self.proc_param(i).map(|(p, ..)| proc_mode(p)),
        }
    }

    /// The data type of parameter `i`: lower-cased for a builtin, as
    /// declared for a procedure; "" for a builtin switch.
    #[must_use]
    pub fn ty(&self, i: usize) -> Option<&str> {
        match self {
            Self::Builtin(sig) => sig.params.get(i).map(|p| p.ty),
            Self::Proc(_) => self.proc_param(i).map(|(p, ..)| p.ty.text.as_str()),
        }
    }

    /// The array dimensions of parameter `i` (0 for a scalar).
    #[must_use]
    pub fn dims(&self, i: usize) -> Option<u8> {
        match self {
            Self::Builtin(sig) => sig.params.get(i).map(|p| p.dims),
            Self::Proc(_) => self
                .proc_param(i)
                .map(|(p, ..)| p.dims.map_or(0, |d| u8::try_from(d).unwrap_or(u8::MAX))),
        }
    }

    /// The field a form shows for parameter `i` ([`field_kind`]).
    #[must_use]
    pub fn field(&self, i: usize) -> Option<FieldKind> {
        Some(field_kind(self.ty(i)?, self.mode(i)?, self.dims(i)?))
    }

    /// The `i`-th declared parameter of a procedure, with its optionality
    /// and group number.
    fn proc_param(&self, i: usize) -> Option<(&'a Param, bool, u8)> {
        let Self::Proc(decl) = *self else {
            return None;
        };
        let mut seen = 0usize;
        for (g, entry) in decl.params.iter().enumerate() {
            let group = u8::try_from(g).unwrap_or(u8::MAX);
            let (alts, optional): (&[Param], bool) = match entry {
                ParamGroup::Required(p) => (std::slice::from_ref(p), false),
                ParamGroup::Optional(alts) => (alts.as_slice(), true),
            };
            if let Some(p) = i.checked_sub(seen).and_then(|k| alts.get(k)) {
                return Some((p, optional, group));
            }
            seen += alts.len();
        }
        None
    }

    /// The index of the first parameter of each required position, in
    /// order.
    fn required_heads(&self) -> Vec<usize> {
        (0..self.len())
            .filter(|&i| {
                self.is_optional(i) == Some(false) && (i == 0 || self.group(i) != self.group(i - 1))
            })
            .collect()
    }
}

/// A procedure parameter's access as a [`SigMode`].
fn proc_mode(p: &Param) -> SigMode {
    if p.ty.eq_ignore_case("switch") {
        return SigMode::Switch;
    }
    match p.mode {
        None => SigMode::In,
        Some(ParamMode::Var) => SigMode::Var,
        Some(ParamMode::Pers) => SigMode::Pers,
        Some(ParamMode::Inout) => SigMode::Inout,
    }
}

/// One parameter's value in a form, in the order of the parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormValue {
    /// Not given (an optional parameter left out, or an alternative not
    /// chosen).
    Absent,
    /// A switch that is given (`\Conc`).
    Present,
    /// The argument's RAPID text as written (`p10`, `"Arc lost"`, `2`).
    Value(String),
}

/// Read the arguments of a call into one [`FormValue`] per parameter of
/// `sig`. `text` is the source the argument spans index into.
///
/// `None` when the call is not form-editable, so it stays a text row: a
/// named required argument (`Signal := di1`) or a conditional argument
/// (`\V ? v`); an optional argument `sig` lacks, or one spelt otherwise than
/// `sig` spells it (writing it back would change the spelling); a switch
/// given a value, or a valued parameter written as a bare switch; two
/// alternatives of one position, or arguments out of the parameter order
/// (writing back would reorder them); too few or too many required
/// arguments. A required position with `|` alternatives (Incr: `Name` |
/// `Dname`) cannot be told apart without types, so its value goes to the
/// first alternative; the text written back is the same.
///
/// `read_call` takes no target: a builtin is read against its whole row, so
/// on a release that lacks one of the row's optional arguments a call
/// holding it still reads, with the value at that parameter's index. The
/// values are always indexed by the whole signature, not by
/// [`offered_params`]; [`given_not_offered`] names such arguments so the
/// caller can keep the statement a text row.
#[must_use]
pub fn read_call(sig: &FormSig<'_>, args: &[Arg], text: &str) -> Option<Vec<FormValue>> {
    let count = sig.len();
    let required = sig.required_heads();
    let mut values = vec![FormValue::Absent; count];
    let mut next_required = 0usize;
    let mut last_group: Option<u8> = None;
    for arg in args {
        let (i, value) = match arg {
            Arg::Positional(expr) => {
                let i = *required.get(next_required)?;
                next_required += 1;
                (i, FormValue::Value(slice(text, expr.span())?))
            }
            Arg::Switch { name, value, .. } => {
                let i = (0..count).find(|&i| {
                    sig.is_optional(i) == Some(true)
                        && sig.param_name(i) == Some(name.text.as_str())
                })?;
                let value = match (sig.mode(i)?, value) {
                    (SigMode::Switch, None) => FormValue::Present,
                    (SigMode::Switch, Some(_)) | (_, None) => return None,
                    (_, Some(expr)) => FormValue::Value(slice(text, expr.span())?),
                };
                (i, value)
            }
            _ => return None,
        };
        let group = sig.group(i)?;
        if last_group.is_some_and(|last| group <= last) {
            return None;
        }
        last_group = Some(group);
        *values.get_mut(i)? = value;
    }
    (next_required == required.len()).then_some(values)
}

/// [`read_call`] for a whole call statement: `None` as well when `stmt` is
/// not a call, or names its callee otherwise than [`FormSig::name`] spells
/// it.
#[must_use]
pub fn read_stmt(sig: &FormSig<'_>, stmt: &Stmt, text: &str) -> Option<Vec<FormValue>> {
    match stmt {
        Stmt::Call { name, args, .. } if name.text == sig.name() => read_call(sig, args, text),
        _ => None,
    }
}

fn slice(text: &str, span: Span) -> Option<String> {
    let s = text.get(span.start..span.end)?.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

/// Write the call `values` describe, in the parameter order of `sig`, as
/// the manual writes it: `WaitDI diArcOk, 1 \MaxTime:=2;`. A required
/// argument follows a comma, an optional one a space; a switch is written
/// `\Name` (given as `Present`, or as a `Value`), a valued optional
/// `\Name:=value`. Values are written as given, trimmed (a string field
/// passes its text through [`rapid_string`] first).
///
/// A parameter without a usable value is left out: an `Absent` one, an
/// empty value, and a valued optional given only as `Present`. A required
/// one left out makes a call the checker reports; [`missing`] names them
/// before writing.
#[must_use]
pub fn write_call(sig: &FormSig<'_>, values: &[FormValue]) -> String {
    let mut out = sig.name().to_owned();
    let mut first = true;
    for (i, value) in values.iter().enumerate().take(sig.len()) {
        let (Some(name), Some(optional), Some(mode)) =
            (sig.param_name(i), sig.is_optional(i), sig.mode(i))
        else {
            continue;
        };
        let given = match value {
            FormValue::Value(v) if !v.trim().is_empty() => Some(v.trim()),
            _ => None,
        };
        let piece = match (optional, mode, value, given) {
            (true, SigMode::Switch, FormValue::Present | FormValue::Value(_), _) => {
                format!("\\{name}")
            }
            (true, _, _, Some(v)) => format!("\\{name}:={v}"),
            (false, _, _, Some(v)) => v.to_owned(),
            _ => continue,
        };
        out.push_str(if first || optional { " " } else { ", " });
        out.push_str(&piece);
        first = false;
    }
    out.push(';');
    out
}

/// The required positions of `sig` that `values` gives no value for, named
/// by their parameters (`"Name | Dname"` for alternatives).
#[must_use]
pub fn missing(sig: &FormSig<'_>, values: &[FormValue]) -> Vec<String> {
    sig.required_heads()
        .into_iter()
        .filter_map(|head| {
            let group = sig.group(head);
            let alts: Vec<usize> = (head..sig.len())
                .take_while(|&i| sig.group(i) == group)
                .collect();
            let given = alts.iter().any(
                |&i| matches!(values.get(i), Some(FormValue::Value(v)) if !v.trim().is_empty()),
            );
            (!given).then(|| {
                alts.iter()
                    .filter_map(|&i| sig.param_name(i))
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Statement keywords
// ---------------------------------------------------------------------------

/// A statement keyword the palette offers. These are statements of the
/// language, not calls, so they have no parameter list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatementRow {
    /// The keyword as the manual writes it.
    pub keyword: &'static str,
    /// The page of its Syntax block in 3HAC050917-001 rev AC.
    pub page: Option<u16>,
    /// Its palette group.
    pub group: Group,
}

/// The statement keywords of the palette. Pages: the page each Syntax block
/// starts on (the `--tsv` dump of `tools/gen_rw6_signatures.py`, reviewed
/// against the PDF on 2026-12-23); RAISE's and RETURN's sections start a
/// page or two earlier (pp. 580 and 625), CONNECT's on p. 163.
pub const STATEMENT_ROWS: &[StatementRow] = &[
    StatementRow {
        keyword: "CONNECT",
        page: Some(164),
        group: Group::Interrupt,
    },
    StatementRow {
        keyword: "RETRY",
        page: Some(624),
        group: Group::Error,
    },
    StatementRow {
        keyword: "RAISE",
        page: Some(582),
        group: Group::Error,
    },
    StatementRow {
        keyword: "RETURN",
        page: Some(626),
        group: Group::Flow,
    },
    StatementRow {
        keyword: "TRYNEXT",
        page: Some(987),
        group: Group::Error,
    },
    StatementRow {
        keyword: "EXIT",
        page: Some(211),
        group: Group::Flow,
    },
];

/// A statement of [`STATEMENT_ROWS`] with its operands as RAPID text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Statement {
    /// `CONNECT <interrupt> WITH <trap>;` (p. 164).
    Connect {
        /// The intnum variable.
        interrupt: String,
        /// The trap routine.
        trap: String,
    },
    /// `RETRY;` (p. 624): only in an error handler.
    Retry,
    /// `RAISE [<error number>];` (p. 582).
    Raise {
        /// The error number; `None` in a handler propagates the current
        /// error (p. 581).
        error: Option<String>,
    },
    /// `RETURN [<expression>];` (p. 626).
    Return {
        /// The value a function returns.
        value: Option<String>,
    },
    /// `TRYNEXT;` (p. 987).
    TryNext,
    /// `EXIT;` (p. 211).
    Exit,
}

impl Statement {
    /// The keyword, as in [`STATEMENT_ROWS`].
    #[must_use]
    pub fn keyword(&self) -> &'static str {
        match self {
            Self::Connect { .. } => "CONNECT",
            Self::Retry => "RETRY",
            Self::Raise { .. } => "RAISE",
            Self::Return { .. } => "RETURN",
            Self::TryNext => "TRYNEXT",
            Self::Exit => "EXIT",
        }
    }
}

/// Write a statement keyword with its operands, in the manual's syntax.
#[must_use]
pub fn write_statement(statement: &Statement) -> String {
    let operand = |keyword: &str, value: &Option<String>| match value.as_deref().map(str::trim) {
        Some(v) if !v.is_empty() => format!("{keyword} {v};"),
        _ => format!("{keyword};"),
    };
    match statement {
        Statement::Connect { interrupt, trap } => {
            format!("CONNECT {} WITH {};", interrupt.trim(), trap.trim())
        }
        Statement::Raise { error } => operand("RAISE", error),
        Statement::Return { value } => operand("RETURN", value),
        Statement::Retry | Statement::TryNext | Statement::Exit => {
            format!("{};", statement.keyword())
        }
    }
}

/// Read a parsed statement of [`STATEMENT_ROWS`] back; `None` for any other
/// statement. `text` is the source the spans index into.
#[must_use]
pub fn read_statement(stmt: &Stmt, text: &str) -> Option<Statement> {
    let operand = |expr: &Option<crate::ast::Expr>| match expr {
        Some(e) => slice(text, e.span()).map(Some),
        None => Some(None),
    };
    Some(match stmt {
        Stmt::Connect {
            interrupt, trap, ..
        } => Statement::Connect {
            interrupt: slice(text, interrupt.span())?,
            trap: trap.text.clone(),
        },
        Stmt::Retry { .. } => Statement::Retry,
        Stmt::Raise { error, .. } => Statement::Raise {
            error: operand(error)?,
        },
        Stmt::Return { value, .. } => Statement::Return {
            value: operand(value)?,
        },
        Stmt::TryNext { .. } => Statement::TryNext,
        Stmt::Exit { .. } => Statement::Exit,
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::ast::{Decl, Module};
    use crate::parser::parse_module;
    use crate::target::{rw6_catalog, rw6_signature};
    use proptest::prelude::*;

    fn t(text: &str) -> Target {
        Target::parse(text).unwrap()
    }

    fn builtin(name: &str) -> FormSig<'static> {
        FormSig::Builtin(rw6_signature(name, BuiltinKind::Instruction).unwrap())
    }

    fn index(sig: &FormSig<'_>, name: &str) -> usize {
        (0..sig.len())
            .find(|&i| sig.param_name(i) == Some(name))
            .unwrap_or_else(|| panic!("{} has no parameter {name}", sig.name()))
    }

    /// Parse `stmts` as the body of a procedure in a clean module.
    fn module(stmts: &str) -> (String, Module) {
        let src = format!("MODULE m\nPROC p()\n{stmts}\nENDPROC\nENDMODULE\n");
        let out = parse_module(&src);
        assert!(out.diagnostics.is_empty(), "{src}\n{:?}", out.diagnostics);
        (src, out.module.unwrap())
    }

    fn body(m: &Module) -> &[Stmt] {
        m.decls
            .iter()
            .find_map(|d| match d {
                Decl::Routine(r) if r.name.text == "p" => Some(r.body.as_slice()),
                _ => None,
            })
            .unwrap()
    }

    /// Read the one statement of `stmt` through `sig`.
    fn read(sig: &FormSig<'_>, stmt: &str) -> Option<Vec<FormValue>> {
        let (src, m) = module(stmt);
        read_stmt(sig, &body(&m)[0], &src)
    }

    fn value(text: &str) -> FormValue {
        FormValue::Value(text.to_owned())
    }

    #[test]
    fn every_palette_instruction_has_a_signature_row_for_6_10_01() {
        let target = t("6.10.01");
        for &(name, _) in PALETTE_SET {
            let row = rw6_signature(name, BuiltinKind::Instruction)
                .unwrap_or_else(|| panic!("{name}: no row in the generated table"));
            // The palette spells the name as the manual does.
            assert_eq!(row.name, name);
            let gated = target
                .builtin_signature(name, BuiltinKind::Instruction)
                .unwrap_or_else(|| panic!("{name}: no row for 6.10.01"));
            assert!(std::ptr::eq(row, gated), "{name}");
        }
        let items = palette(Some(&target));
        assert_eq!(items.len(), PALETTE_SET.len());
        for (item, &(name, group)) in items.iter().zip(PALETTE_SET) {
            assert_eq!((item.name, item.group), (name, group));
            assert_eq!(item.form.map(|f| f.name), Some(name));
        }
        // Every group holds something, from the palette or the keywords.
        for group in Group::ALL {
            assert!(
                items.iter().any(|i| i.group == group)
                    || STATEMENT_ROWS.iter().any(|r| r.group == group),
                "{group:?} is empty"
            );
            assert_eq!(Group::from_key(group.key()), Some(group));
        }
        assert_eq!(Group::from_key(" Motion "), Some(Group::Motion));
        assert_eq!(Group::from_key("motions"), None);
    }

    #[test]
    fn every_palette_item_names_its_page() {
        // The pages the M5 brief's Facts 1-17 and 21 quote, each read again
        // in the --tsv dump of this package's generator run.
        let pages: &[(&str, u16)] = &[
            ("MoveJ", 442),
            ("MoveL", 466),
            ("MoveC", 412),
            ("MoveAbsJ", 404),
            ("StopMove", 826),
            ("StartMove", 797),
            ("Set", 694),
            ("Reset", 613),
            ("InvertDO", 287),
            ("SetDO", 709),
            ("PulseDO", 579),
            ("WaitDI", 1040),
            ("WaitDO", 1046),
            ("WaitTime", 1081),
            ("WaitUntil", 1089),
            ("ISignalDI", 324),
            ("ISignalDO", 327),
            ("ITimer", 337),
            ("IDelete", 255),
            ("IDisable", 256),
            ("Stop", 821),
            ("Incr", 264),
            ("ConfJ", 159),
            ("ConfL", 162),
            ("SingArea", 735),
            ("AccSet", 28),
            ("VelSet", 1023),
            ("TPWrite", 885),
            ("ErrWrite", 209),
        ];
        let items = palette(Some(&t("6.10.01")));
        assert_eq!(items.len(), pages.len());
        for item in &items {
            let want = pages
                .iter()
                .find(|(name, _)| *name == item.name)
                .map(|&(_, page)| page);
            assert_eq!(item.page(), want, "{}", item.name);
            assert_eq!(builtin(item.name).page(), want, "{}", item.name);
        }
        let catalog: Vec<_> = rw6_catalog().collect();
        for row in STATEMENT_ROWS {
            let page = row
                .page
                .unwrap_or_else(|| panic!("{} has no page", row.keyword));
            let section = catalog
                .iter()
                .find(|e| e.name == row.keyword && e.kind == BuiltinKind::Instruction)
                .unwrap_or_else(|| panic!("{} is not in the catalog", row.keyword));
            // The Syntax block is in the keyword's own section, at most a
            // few pages after its start.
            assert!(
                (section.page..section.page + 4).contains(&page),
                "{} p. {page}",
                row.keyword
            );
        }
        let keywords: Vec<_> = STATEMENT_ROWS.iter().map(|r| r.keyword).collect();
        assert_eq!(
            keywords,
            ["CONNECT", "RETRY", "RAISE", "RETURN", "TRYNEXT", "EXIT"]
        );
    }

    #[test]
    fn waitdi_form_has_maxtime_and_timeflag() {
        let sig = builtin("WaitDI");
        assert_eq!(sig.page(), Some(1040));
        let signal = index(&sig, "Signal");
        let val = index(&sig, "Value");
        let max = index(&sig, "MaxTime");
        let flag = index(&sig, "TimeFlag");
        assert_eq!((signal, val, max, flag), (0, 1, 2, 3));
        assert_eq!(sig.field(signal), Some(FieldKind::Signal(SignalKind::Di)));
        assert_eq!(sig.mode(signal), Some(SigMode::Var));
        assert_eq!(sig.field(val), Some(FieldKind::DioNum));
        assert_eq!(sig.is_optional(max), Some(true));
        assert_eq!(sig.field(max), Some(FieldKind::Number));
        assert_eq!(sig.is_optional(flag), Some(true));
        assert_eq!(sig.mode(flag), Some(SigMode::Var));
        // A VAR bool takes a declared variable, never TRUE or FALSE.
        assert_eq!(
            sig.field(flag),
            Some(FieldKind::DeclaredOfType("bool".into()))
        );
        let msg = index(&sig, "MsgArray");
        assert_eq!(
            sig.field(msg),
            Some(FieldKind::Array {
                ty: "string".into(),
                dims: 1
            })
        );
        assert_eq!(sig.group(msg), sig.group(index(&sig, "Message")));
        // The north-star statement reads into the form and back.
        let values = read(&sig, "WaitDI diArcOk, 1 \\MaxTime:=2;").unwrap();
        assert_eq!(values[signal], value("diArcOk"));
        assert_eq!(values[val], value("1"));
        assert_eq!(values[max], value("2"));
        assert!(values[flag..].iter().all(|v| *v == FormValue::Absent));
        assert_eq!(write_call(&sig, &values), "WaitDI diArcOk, 1 \\MaxTime:=2;");
        assert_eq!(
            note("WaitDI", Some("TimeOutSignal")),
            Some(Note::ManualPrintsEquals)
        );
        assert_eq!(note("WaitDI", Some("MaxTime")), None);
    }

    #[test]
    fn setdo_sdelay_and_sync_are_alternatives() {
        let sig = builtin("SetDO");
        let delay = index(&sig, "SDelay");
        let sync = index(&sig, "Sync");
        assert_eq!(sig.group(delay), sig.group(sync));
        assert_eq!(sig.is_optional(delay), Some(true));
        assert_eq!(sig.is_optional(sync), Some(true));
        assert_eq!(sig.field(delay), Some(FieldKind::Number));
        assert_eq!(sig.field(sync), Some(FieldKind::Switch));
        assert_ne!(sig.group(sync), sig.group(index(&sig, "Signal")));
        // One of the two reads; both at once is not a form.
        let values = read(&sig, "SetDO \\SDelay:=0.2, do1, 1;").unwrap();
        assert_eq!(values[delay], value("0.2"));
        assert_eq!(write_call(&sig, &values), "SetDO \\SDelay:=0.2, do1, 1;");
        let values = read(&sig, "SetDO \\Sync, do1, 0;").unwrap();
        assert_eq!(values[sync], FormValue::Present);
        assert_eq!(write_call(&sig, &values), "SetDO \\Sync, do1, 0;");
        assert_eq!(read(&sig, "SetDO \\SDelay:=0.2 \\Sync, do1, 1;"), None);
    }

    #[test]
    fn idelete_takes_one_var_intnum() {
        let sig = builtin("IDelete");
        assert_eq!(sig.len(), 1);
        assert_eq!(sig.param_name(0), Some("Interrupt"));
        assert_eq!(sig.mode(0), Some(SigMode::Var));
        assert_eq!(sig.ty(0), Some("intnum"));
        assert_eq!(sig.is_optional(0), Some(false));
        assert_eq!(sig.field(0), Some(FieldKind::IntNum));
        assert_eq!(builtin("IDisable").len(), 0);
        assert_eq!(write_call(&builtin("IDisable"), &[]), "IDisable;");
    }

    #[test]
    fn waituntil_starts_with_inpos_switch() {
        let sig = builtin("WaitUntil");
        assert_eq!(sig.page(), Some(1089));
        assert_eq!(sig.param_name(0), Some("InPos"));
        assert_eq!(sig.mode(0), Some(SigMode::Switch));
        assert_eq!(sig.is_optional(0), Some(true));
        assert_eq!(sig.param_name(1), Some("Cond"));
        assert_eq!(sig.field(1), Some(FieldKind::Bool));
        let values = read(&sig, "WaitUntil \\InPos, di1 = 1 \\MaxTime:=5;").unwrap();
        assert_eq!(values[0], FormValue::Present);
        assert_eq!(values[1], value("di1 = 1"));
        assert_eq!(
            write_call(&sig, &values),
            "WaitUntil \\InPos, di1 = 1 \\MaxTime:=5;"
        );
    }

    #[test]
    fn named_or_conditional_arguments_are_not_form_editable() {
        let waitdi = builtin("WaitDI");
        assert!(read(&waitdi, "WaitDI di1, 1;").is_some());
        // A required argument written with its name.
        assert_eq!(read(&waitdi, "WaitDI Signal:=di1, 1;"), None);
        // An optional argument WaitDI does not have.
        assert_eq!(read(&waitdi, "WaitDI di1, 1 \\Bogus:=2;"), None);
        // A valued argument written as a bare switch, and a switch given a
        // value.
        assert_eq!(read(&waitdi, "WaitDI di1, 1 \\MaxTime;"), None);
        assert_eq!(read(&builtin("WaitTime"), "WaitTime \\InPos:=1, 2;"), None);
        // Out of order: writing back would move \ID behind the target.
        let movel = builtin("MoveL");
        assert!(read(&movel, "MoveL p20 \\ID:=11, v500, fine, tool0;").is_some());
        assert_eq!(
            read(&movel, "MoveL \\ID:=11, p20, v500, fine, tool0;"),
            None
        );
        // Spelt otherwise than the manual: writing back would respell it.
        assert_eq!(
            read(&movel, "MoveL p20, v500 \\v:=1200, fine, tool0;"),
            None
        );
        assert_eq!(read(&movel, "movel p20, v500, fine, tool0;"), None);
        // Too few or too many required arguments.
        assert_eq!(read(&movel, "MoveL p20, v500, fine;"), None);
        assert_eq!(read(&movel, "MoveL p20, v500, fine, tool0, x;"), None);
        // Conditional arguments, inside a procedure with an optional
        // parameter.
        let src = "MODULE m\nPROC p(\\num v)\nMoveL p20, v500 \\V ? v, fine, tool0;\nENDPROC\nENDMODULE\n";
        let out = parse_module(src);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        let m = out.module.unwrap();
        let Decl::Routine(r) = &m.decls[0] else {
            panic!("no routine");
        };
        let Stmt::Call { args, .. } = &r.body[0] else {
            panic!("no call");
        };
        assert!(matches!(args[2], Arg::Conditional { .. }));
        assert_eq!(read_call(&movel, args, src), None);
        // Not a call at all.
        let (src, m) = module("x := 1;");
        assert_eq!(read_stmt(&movel, &body(&m)[0], &src), None);
    }

    #[test]
    fn rw6_drops_arguments_added_later() {
        let names = |sig: &str, target: Option<&Target>| -> Vec<&str> {
            let row = rw6_signature(sig, BuiltinKind::Instruction).unwrap();
            offered_params(row, target).iter().map(|p| p.name).collect()
        };
        let timeouts = ["TimeOutSignal", "TimeOutGOSignal", "TimeOutGOValue"];
        // The revision table dates the Wait* time-out arguments 6.14 and
        // MoveL \FollowConveyor 6.15.07 (rev AC pp. 24).
        let old = t("6.10.01");
        let waitdi = names("WaitDI", Some(&old));
        assert!(timeouts.iter().all(|a| !waitdi.contains(a)), "{waitdi:?}");
        assert!(waitdi.contains(&"MaxTime") && waitdi.contains(&"ErrorNumber"));
        assert!(!names("MoveL", Some(&old)).contains(&"FollowConveyor"));
        // WaitUntil \ErrorNumber is dated 6.14 too; WaitDI's is not.
        assert!(!names("WaitUntil", Some(&old)).contains(&"ErrorNumber"));
        let mid = t("6.14");
        assert!(
            timeouts
                .iter()
                .all(|a| names("WaitDI", Some(&mid)).contains(a))
        );
        assert!(!names("MoveL", Some(&mid)).contains(&"FollowConveyor"));
        let new = t("6.16.04");
        assert!(names("MoveL", Some(&new)).contains(&"FollowConveyor"));
        // Without a target nothing is dropped; required ones never are.
        let all = rw6_signature("WaitDI", BuiltinKind::Instruction).unwrap();
        assert_eq!(offered_params(all, None).len(), all.params.len());
        assert_eq!(names("WaitDI", Some(&old))[..2], ["Signal", "Value"]);
    }

    #[test]
    fn arguments_the_release_lacks_are_reported_by_index() {
        let row = rw6_signature("WaitDI", BuiltinKind::Instruction).unwrap();
        let sig = FormSig::Builtin(row);
        let old = t("6.10.01");
        let mid = t("6.14");
        // The indices name the same parameters as offered_params.
        for target in [None, Some(&old), Some(&mid)] {
            let by_index: Vec<_> = offered_indices(row, target)
                .into_iter()
                .map(|i| row.params[i].name)
                .collect();
            let by_param: Vec<_> = offered_params(row, target).iter().map(|p| p.name).collect();
            assert_eq!(by_index, by_param);
        }
        let timeout = index(&sig, "TimeOutSignal");
        assert!(!offered_indices(row, Some(&old)).contains(&timeout));
        // A 6.10.01 statement holding \TimeOutSignal still reads (read_call
        // takes no target), with the value at the full-signature index...
        let values = read(&sig, "WaitDI di1, 1 \\TimeOutSignal:=doX;").unwrap();
        assert_eq!(values[timeout], value("doX"));
        // ...and is reported, so the caller keeps it a text row.
        assert_eq!(given_not_offered(row, &values, Some(&old)), [timeout]);
        assert!(given_not_offered(row, &values, Some(&mid)).is_empty());
        assert!(given_not_offered(row, &values, None).is_empty());
        // Arguments the release has are not reported.
        let values = read(&sig, "WaitDI di1, 1 \\MaxTime:=2;").unwrap();
        assert!(given_not_offered(row, &values, Some(&old)).is_empty());
        // An empty value is not given (write_call leaves it out).
        let mut values = vec![FormValue::Absent; sig.len()];
        values[timeout] = value("  ");
        assert!(given_not_offered(row, &values, Some(&old)).is_empty());
        // Beside a switch the release has: WaitUntil \InPos is offered and
        // not reported, its \ErrorNumber (dated 6.14) is.
        let wu = rw6_signature("WaitUntil", BuiltinKind::Instruction).unwrap();
        let wsig = FormSig::Builtin(wu);
        let values = read(&wsig, "WaitUntil \\InPos, di1 = 1 \\ErrorNumber:=e1;").unwrap();
        assert_eq!(
            given_not_offered(wu, &values, Some(&old)),
            [index(&wsig, "ErrorNumber")]
        );
    }

    #[test]
    fn palette_without_rw6_target_offers_text_rows_only() {
        for target in [None, Some(t("8.3")), Some(t("6.16.05")), Some(t("5.16"))] {
            let items = palette(target.as_ref());
            assert_eq!(items.len(), PALETTE_SET.len(), "{target:?}");
            assert!(items.iter().any(|i| i.name == "MoveL"));
            assert!(
                items.iter().all(|i| i.form.is_none() && i.page().is_none()),
                "{target:?}"
            );
        }
        // A RobotWare 6 release the table answers for gets every form.
        assert!(
            palette(Some(&t("6.16.04")))
                .iter()
                .all(|i| i.form.is_some())
        );
    }

    #[test]
    fn user_proc_declaration_gives_a_form() {
        let src = "MODULE m\n\
                   PROC Grip(VAR num count, PERS tooldata grip, INOUT bool done \\switch Fast, \\num Speed | num Time, robtarget at{*})\n\
                   ENDPROC\n\
                   FUNC num f()\nRETURN 1;\nENDFUNC\n\
                   PROC p()\n\
                   Grip n, tGrip, ok \\Fast, \\Time:=2, pts;\n\
                   ENDPROC\nENDMODULE\n";
        let out = parse_module(src);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        let m = out.module.unwrap();
        let routines: Vec<&RoutineDecl> = m
            .decls
            .iter()
            .filter_map(|d| match d {
                Decl::Routine(r) => Some(r),
                _ => None,
            })
            .collect();
        assert!(FormSig::for_routine(routines[1]).is_none(), "a FUNC");
        let sig = FormSig::for_routine(routines[0]).unwrap();
        assert_eq!((sig.name(), sig.page(), sig.len()), ("Grip", None, 7));
        let row = |i: usize| {
            (
                sig.param_name(i).unwrap(),
                sig.is_optional(i).unwrap(),
                sig.group(i).unwrap(),
                sig.mode(i).unwrap(),
                sig.dims(i).unwrap(),
            )
        };
        assert_eq!(row(0), ("count", false, 0, SigMode::Var, 0));
        assert_eq!(row(1), ("grip", false, 1, SigMode::Pers, 0));
        assert_eq!(row(2), ("done", false, 2, SigMode::Inout, 0));
        assert_eq!(row(3), ("Fast", true, 3, SigMode::Switch, 0));
        assert_eq!(row(4), ("Speed", true, 4, SigMode::In, 0));
        assert_eq!(row(5), ("Time", true, 4, SigMode::In, 0));
        assert_eq!(row(6), ("at", false, 5, SigMode::In, 1));
        assert_eq!(sig.param_name(7), None);
        assert_eq!(sig.field(0), Some(FieldKind::DeclaredOfType("num".into())));
        assert_eq!(sig.field(1), Some(FieldKind::Tool));
        assert_eq!(sig.field(3), Some(FieldKind::Switch));
        assert_eq!(sig.field(4), Some(FieldKind::Number));
        let call = routines[2].body.first().unwrap();
        let values = read_stmt(&sig, call, src).unwrap();
        assert_eq!(
            values,
            [
                value("n"),
                value("tGrip"),
                value("ok"),
                FormValue::Present,
                FormValue::Absent,
                value("2"),
                value("pts"),
            ]
        );
        assert_eq!(
            write_call(&sig, &values),
            "Grip n, tGrip, ok \\Fast \\Time:=2, pts;"
        );
        assert!(missing(&sig, &values).is_empty());
        let mut short = values.clone();
        short[1] = FormValue::Absent;
        short[6] = FormValue::Value("  ".into());
        assert_eq!(missing(&sig, &short), ["grip", "at"]);
        // Both alternatives of the optional group at once is not a form.
        let both = src.replace("\\Time:=2", "\\Speed:=1 \\Time:=2");
        let m2 = parse_module(&both).module.unwrap();
        let Some(Decl::Routine(p)) = m2.decls.get(2) else {
            panic!("no p");
        };
        assert!(matches!(p.body[0], Stmt::Call { .. }));
        assert_eq!(read_stmt(&sig, &p.body[0], &both), None);
    }

    #[test]
    fn missing_names_required_alternatives_together() {
        let incr = builtin("Incr");
        assert_eq!(missing(&incr, &[]), ["Name | Dname"]);
        // A positional value goes to the first alternative.
        let values = read(&incr, "Incr reg1;").unwrap();
        assert_eq!(values, [value("reg1"), FormValue::Absent]);
        assert!(missing(&incr, &values).is_empty());
        assert_eq!(write_call(&incr, &values), "Incr reg1;");
        // The second alternative writes the same positional text.
        assert_eq!(
            write_call(&incr, &[FormValue::Absent, value("big")]),
            "Incr big;"
        );
    }

    #[test]
    fn field_kinds_follow_type_mode_and_dims() {
        use FieldKind as F;
        use SigMode as M;
        let cases: &[(&str, M, u8, F)] = &[
            ("robtarget", M::In, 0, F::Target),
            ("jointtarget", M::In, 0, F::JointTarget),
            ("speeddata", M::In, 0, F::Speed),
            ("zonedata", M::In, 0, F::Zone),
            ("tooldata", M::Pers, 0, F::Tool),
            ("wobjdata", M::Pers, 0, F::WorkObject),
            ("signaldi", M::Var, 0, F::Signal(SignalKind::Di)),
            ("signaldo", M::Var, 0, F::Signal(SignalKind::Do)),
            ("signalgo", M::Var, 0, F::Signal(SignalKind::Go)),
            ("dionum", M::In, 0, F::DioNum),
            ("num", M::In, 0, F::Number),
            ("dnum", M::In, 0, F::Number),
            ("bool", M::In, 0, F::Bool),
            ("string", M::In, 0, F::Text),
            ("intnum", M::Var, 0, F::IntNum),
            ("identno", M::In, 0, F::DeclaredOfType(String::new())),
            ("stoppointdata", M::In, 0, F::DeclaredOfType(String::new())),
            ("loaddata", M::Pers, 0, F::DeclaredOfType(String::new())),
            ("num", M::Inout, 0, F::DeclaredOfType(String::new())),
            ("bool", M::Var, 0, F::DeclaredOfType(String::new())),
            ("string", M::Ref, 0, F::DeclaredOfType(String::new())),
            ("num", M::Unknown, 0, F::Expression),
            ("", M::Switch, 0, F::Switch),
            ("", M::In, 0, F::Expression),
        ];
        for (ty, mode, dims, want) in cases {
            let want = match want {
                F::DeclaredOfType(_) => F::DeclaredOfType((*ty).to_owned()),
                other => other.clone(),
            };
            assert_eq!(field_kind(ty, *mode, *dims), want, "{ty} {mode:?}");
        }
        assert_eq!(field_kind("RobTarget", M::In, 0), F::Target);
        assert_eq!(
            field_kind("String", M::In, 1),
            F::Array {
                ty: "string".into(),
                dims: 1
            }
        );
    }

    #[test]
    fn statement_keywords_write_their_own_syntax() {
        let cases = [
            (
                Statement::Connect {
                    interrupt: "sig1int".into(),
                    trap: "iroutine1".into(),
                },
                "CONNECT sig1int WITH iroutine1;",
            ),
            (Statement::Retry, "RETRY;"),
            (Statement::Raise { error: None }, "RAISE;"),
            (
                Statement::Raise {
                    error: Some("ERR_MY".into()),
                },
                "RAISE ERR_MY;",
            ),
            (Statement::Return { value: None }, "RETURN;"),
            (Statement::TryNext, "TRYNEXT;"),
            (Statement::Exit, "EXIT;"),
        ];
        for (statement, text) in cases {
            assert_eq!(write_statement(&statement), text);
            assert!(
                STATEMENT_ROWS
                    .iter()
                    .any(|r| r.keyword == statement.keyword())
            );
            let (src, m) = module(text);
            assert_eq!(
                read_statement(&body(&m)[0], &src),
                Some(statement),
                "{text}"
            );
        }
        // RETURN with a value, read from a function.
        let src = "MODULE m\nFUNC num f()\nRETURN a + 1;\nENDFUNC\nENDMODULE\n";
        let m = parse_module(src).module.unwrap();
        let Decl::Routine(f) = &m.decls[0] else {
            panic!("no function");
        };
        assert_eq!(
            read_statement(&f.body[0], src),
            Some(Statement::Return {
                value: Some("a + 1".into())
            })
        );
        let (src, m) = module("Set do1;");
        assert_eq!(read_statement(&body(&m)[0], &src), None);
    }

    #[test]
    fn strings_are_quoted_as_rapid_reads_them() {
        for text in ["Arc lost", "say \"hi\"", "back\\slash", "tab\tend", ""] {
            let literal = rapid_string(text);
            let (_, m) = module(&format!("TPWrite {literal};"));
            let Stmt::Call { args, .. } = &body(&m)[0] else {
                panic!("no call");
            };
            let Some(Arg::Positional(crate::ast::Expr::Str { value, .. })) = args.first() else {
                panic!("no string in {literal}");
            };
            assert_eq!(value, text, "{literal}");
        }
        assert_eq!(rapid_string("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn notes_for_rows_the_simulation_does_not_model() {
        assert_eq!(note("VelSet", None), Some(Note::RunLogDefaults));
        assert_eq!(note("singarea", Some("wrist")), Some(Note::RunLogDefaults));
        assert_eq!(note("SingArea", Some("Off")), None);
        assert_eq!(note("AccSet", None), None);
        assert!(Note::RunLogDefaults.text().contains("run log"));
    }

    // -- property: reading a written call gives the values back ------------

    /// The 6.10.01 forms of the palette.
    fn forms() -> Vec<&'static BuiltinSignature> {
        palette(Some(&t("6.10.01")))
            .into_iter()
            .filter_map(|i| i.form)
            .collect()
    }

    fn value_text() -> impl Strategy<Value = String> {
        let ident = "q[a-z0-9_]{0,6}";
        prop_oneof![
            ident.prop_map(|s| s),
            "[0-9]{1,4}(\\.[0-9]{1,2})?".prop_map(|s| s),
            "[0-9]{1,3}".prop_map(|s| format!("-{s}")),
            "[ -~]{0,8}".prop_map(|s| rapid_string(&s)),
            (ident, "[0-9]{1,2}").prop_map(|(a, n)| format!("{a} + {n}")),
            (ident, "[0-9]{1,2}").prop_map(|(a, n)| format!("Offs({a}, {n}, 0, -{n})")),
            Just("TRUE".to_owned()),
        ]
    }

    /// Values for `sig` from a list of choices and texts: a required
    /// position gets a value in its first alternative, an optional one
    /// none or one of its alternatives.
    fn values_for(sig: &FormSig<'_>, picks: &[(u8, String)]) -> Vec<FormValue> {
        let mut values = vec![FormValue::Absent; sig.len()];
        let mut i = 0;
        let mut pick = picks.iter().cycle();
        while i < sig.len() {
            let group = sig.group(i);
            let end = (i..sig.len())
                .take_while(|&j| sig.group(j) == group)
                .last()
                .unwrap()
                + 1;
            let (choice, text) = pick.next().unwrap();
            let chosen = if sig.is_optional(i) == Some(true) {
                let k = usize::from(*choice) % (end - i + 1);
                (k > 0).then(|| i + k - 1)
            } else {
                Some(i)
            };
            if let Some(c) = chosen {
                values[c] = if sig.mode(c) == Some(SigMode::Switch) {
                    FormValue::Present
                } else {
                    FormValue::Value(text.clone())
                };
            }
            i = end;
        }
        values
    }

    proptest! {
        /// Every palette form in every case, each with its own slice of the
        /// generated picks, so no signature can be skipped by a run's draws.
        #[test]
        fn read_then_write_reproduces_the_statement(
            picks in prop::collection::vec((any::<u8>(), value_text()), 1..24),
        ) {
            let forms = forms();
            prop_assert_eq!(forms.len(), PALETTE_SET.len());
            for (n, row) in forms.into_iter().enumerate() {
                let sig = FormSig::Builtin(row);
                let shift = n % picks.len();
                let rotated: Vec<_> = picks[shift..].iter().chain(&picks[..shift]).cloned().collect();
                let values = values_for(&sig, &rotated);
                let text = write_call(&sig, &values);
                let src = format!("MODULE m\nPROC p()\n{text}\nENDPROC\nENDMODULE\n");
                let out = parse_module(&src);
                prop_assert!(out.diagnostics.is_empty(), "{text}: {:?}", out.diagnostics);
                let m = out.module.unwrap();
                let stmt = &body(&m)[0];
                prop_assert_eq!(read_stmt(&sig, stmt, &src), Some(values), "{}", text);
            }
        }
    }
}
