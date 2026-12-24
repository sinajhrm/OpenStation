//! RAPID spelling of the system procedures, functions and data that the
//! virtual controller interprets itself (ADR "RAPID I/O, wait, error and
//! interrupt instructions are interpreted inside the virtual controller",
//! decision of record D3).
//!
//! The engine's semantics stay neutral (`faults.rs`, `exec.rs` and
//! `machine.rs`); every RAPID name added since M4 lives here: the `ERR_*`
//! error constants and their numbers, the mapping from a neutral
//! [`Fault`] to its constant, the `dionum` constants `high`/`low`/`edge`,
//! the system procedures the engine runs (`TPWrite`, `Stop`,
//! `ResetRetryCount`, `BookErrNo`, the signal and wait instructions, and
//! the interrupt instructions `ISignalDI`, `ISignalDO`, `ITimer`,
//! `IDelete`, `ISleep`, `IWatch`, `IDisable`, `IEnable`: their names, what
//! they do, their messages and the number format `TPWrite` prints), the
//! interrupt instructions that are honest "not supported yet" errors
//! (`ISignalAI` and the others of [`interrupt_not_yet`]), `INTNO`, and the
//! messages of the error handler
//! and trap routine rules that use the keywords `RETRY`, `TRYNEXT`,
//! `RAISE`, `CONNECT` and `TRAP`. `sysdata.rs` keeps the predefined motion
//! data it had before (ADR-006 debt).
//!
//! Sources: 3HAC050917-001 rev AC (RAPID instructions, functions and data
//! types, RobotWare 6.16.04; "Instr" below) and 3HAC050946-001 rev L
//! (RAPID kernel, RobotWare 6.16.03; "Kernel" below).

use program_ir::ir::{ArgIr, Callee, ExprIr, Instr, InstrKind, Name, Place, SlotRef, Span};

use crate::exec::{
    Engine, ExecMark, Flow, Frame, OptArg, OptValue, Step, fatal, fmt_num, fmt_value, raise,
    split_call_args, switch_only, unknown_option,
};
use crate::execlog::LogKind;
use crate::faults::Fault;
use crate::interrupts::{Edge, OrderError, SleepError, Source};
use crate::io::{ArgAt, EventKind, SigId, SignalKind, WaitOpts, group_holds};
use crate::machine::{Blocked, TimeoutAction, WaitKind};
use crate::value::Value;

/// Every `ERR_*` error constant and the number OpenStation gives it.
///
/// The names are the 182 of Instr pp. 1665-1672 (section 3.27 errnum) in
/// the manual's order, then the kernel-only `ERR_MAXINTVAL` (Kernel
/// p. 137). The numbers are written out, never computed, so inserting a
/// name later cannot renumber the others.
// ASSUMPTION: A-M4-U1 - ABB's numeric values of the ERR_* constants are
// not printed in any manual on file. OpenStation numbers them 1001.. in
// this order. A program that compares ERRNO with a constant behaves as on
// a controller; one that prints or stores the number sees OpenStation's
// number (docs/decisions.md).
pub(crate) const ERR_TABLE: &[(&str, f64)] = &[
    ("ERR_ACC_TOO_LOW", 1001.0),
    ("ERR_ACTIV_PROF", 1002.0),
    ("ERR_ALIASCAM_DEF", 1003.0),
    ("ERR_ALIASIO_DEF", 1004.0),
    ("ERR_ALIASIO_TYPE", 1005.0),
    ("ERR_ALRDY_MOVING", 1006.0),
    ("ERR_ALRDYCNT", 1007.0),
    ("ERR_AO_LIM", 1008.0),
    ("ERR_ARGDUPCND", 1009.0),
    ("ERR_ARGNAME", 1010.0),
    ("ERR_ARGNOTPER", 1011.0),
    ("ERR_ARGNOTVAR", 1012.0),
    ("ERR_ARGVALERR", 1013.0),
    ("ERR_AXIS_ACT", 1014.0),
    ("ERR_AXIS_IND", 1015.0),
    ("ERR_AXIS_MOVING", 1016.0),
    ("ERR_AXIS_PAR", 1017.0),
    ("ERR_BUSSTATE", 1018.0),
    ("ERR_BWDLIMIT", 1019.0),
    ("ERR_CALC_DIVZERO", 1020.0),
    ("ERR_CALC_NEG", 1021.0),
    ("ERR_CALC_OVERFLOW", 1022.0),
    ("ERR_CALLPROC", 1023.0),
    ("ERR_CAM_BUSY", 1024.0),
    ("ERR_CAM_COM_TIMEOUT", 1025.0),
    ("ERR_CAM_GET_MISMATCH", 1026.0),
    ("ERR_CAM_MAXTIME", 1027.0),
    ("ERR_CAM_NO_MORE_DATA", 1028.0),
    ("ERR_CAM_NO_PROGMODE", 1029.0),
    ("ERR_CAM_NO_RUNMODE", 1030.0),
    ("ERR_CAM_NOT_ON_NETWORK", 1031.0),
    ("ERR_CAM_SET_MISMATCH", 1032.0),
    ("ERR_CFG_ILL_DOMAIN", 1033.0),
    ("ERR_CFG_ILLTYPE", 1034.0),
    ("ERR_CFG_INTERNAL", 1035.0),
    ("ERR_CFG_LIMIT", 1036.0),
    ("ERR_CFG_NOTFND", 1037.0),
    ("ERR_CFG_OUTOFBOUNDS", 1038.0),
    ("ERR_CFG_WRITEFILE", 1039.0),
    ("ERR_CNTNOTVAR", 1040.0),
    ("ERR_CNV_CONNECT", 1041.0),
    ("ERR_CNV_DROPPED", 1042.0),
    ("ERR_CNV_NOT_ACT", 1043.0),
    ("ERR_CNV_OBJ_LOST", 1044.0),
    ("ERR_COLL_STOP", 1045.0),
    ("ERR_COMM_INIT", 1046.0),
    ("ERR_CONC_MAX", 1047.0),
    ("ERR_DEV_MAXTIME", 1048.0),
    ("ERR_DIPLAG_LIM", 1049.0),
    ("ERR_DIVZERO", 1050.0),
    ("ERR_EXCRTYMAX", 1051.0),
    ("ERR_EXECPHR", 1052.0),
    ("ERR_FILEACC", 1053.0),
    ("ERR_FILEEXIST", 1054.0),
    ("ERR_FILEOPEN", 1055.0),
    ("ERR_FILNOTFND", 1056.0),
    ("ERR_FIT_NOT_PLANE", 1057.0),
    ("ERR_FIT_NUMPOINTS", 1058.0),
    ("ERR_FIT_POINTS_IN_LINE", 1059.0),
    ("ERR_FIT_POINTS_NOT_LINE", 1060.0),
    ("ERR_FIT_POINTS_TOO_CLOSE", 1061.0),
    ("ERR_FIT_TOO_FEW_POINTS", 1062.0),
    ("ERR_FIT_TOO_MANY_POINTS", 1063.0),
    ("ERR_FNCNORET", 1064.0),
    ("ERR_FRAME", 1065.0),
    ("ERR_GO_LIM", 1066.0),
    ("ERR_ILLDIM", 1067.0),
    ("ERR_ILLQUAT", 1068.0),
    ("ERR_ILLRAISE", 1069.0),
    ("ERR_INDCNV_ORDER", 1070.0),
    ("ERR_INOISSAFE", 1071.0),
    ("ERR_INOMAX", 1072.0),
    ("ERR_INT_MAXVAL", 1073.0),
    ("ERR_INT_NOTVAL", 1074.0),
    ("ERR_INVDIM", 1075.0),
    ("ERR_IODISABLE", 1076.0),
    ("ERR_IOENABLE", 1077.0),
    ("ERR_IOERROR", 1078.0),
    ("ERR_LINKREF", 1079.0),
    ("ERR_LOADED", 1080.0),
    ("ERR_LOADID_FATAL", 1081.0),
    ("ERR_LOADID_RETRY", 1082.0),
    ("ERR_LOADNO_INUSE", 1083.0),
    ("ERR_LOADNO_NOUSE", 1084.0),
    ("ERR_MOD_NOT_LOADED", 1085.0),
    ("ERR_MODULE", 1086.0),
    ("ERR_NAME_INVALID", 1087.0),
    ("ERR_NO_ALIASIO_DEF", 1088.0),
    ("ERR_NO_SGUN", 1089.0),
    ("ERR_NORUNUNIT", 1090.0),
    ("ERR_NOT_MOVETASK", 1091.0),
    ("ERR_NOTARR", 1092.0),
    ("ERR_NOTEQDIM", 1093.0),
    ("ERR_NOTINTVAL", 1094.0),
    ("ERR_NOTPRES", 1095.0),
    ("ERR_NOTSAVED", 1096.0),
    ("ERR_NUM_LIMIT", 1097.0),
    ("ERR_ORIENT_VALUE", 1098.0),
    ("ERR_OUTOFBND", 1099.0),
    ("ERR_OUTSIDE_REACH", 1100.0),
    ("ERR_OVERFLOW", 1101.0),
    ("ERR_PATH", 1102.0),
    ("ERR_PATH_STOP", 1103.0),
    ("ERR_PATHDIST", 1104.0),
    ("ERR_PERSSUPSEARCH", 1105.0),
    ("ERR_PID_MOVESTOP", 1106.0),
    ("ERR_PID_RAISE_PP", 1107.0),
    ("ERR_PRGMEMFULL", 1108.0),
    ("ERR_PROCSIGNAL_OFF", 1109.0),
    ("ERR_PROGSTOP", 1110.0),
    ("ERR_RANYBIN_CHK", 1111.0),
    ("ERR_RANYBIN_EOF", 1112.0),
    ("ERR_RCVDATA", 1113.0),
    ("ERR_REFUNKDAT", 1114.0),
    ("ERR_REFUNKFUN", 1115.0),
    ("ERR_REFUNKPRC", 1116.0),
    ("ERR_REFUNKTRP", 1117.0),
    ("ERR_RMQ_DIM", 1118.0),
    ("ERR_RMQ_FULL", 1119.0),
    ("ERR_RMQ_INVALID", 1120.0),
    ("ERR_RMQ_INVMSG", 1121.0),
    ("ERR_RMQ_MSGSIZE", 1122.0),
    ("ERR_RMQ_NAME", 1123.0),
    ("ERR_RMQ_NOMSG", 1124.0),
    ("ERR_RMQ_TIMEOUT", 1125.0),
    ("ERR_RMQ_VALUE", 1126.0),
    ("ERR_ROBLIMIT", 1127.0),
    ("ERR_SC_WRITE", 1128.0),
    ("ERR_SGUN_ESTOP", 1129.0),
    ("ERR_SGUN_MOTOFF", 1130.0),
    ("ERR_SGUN_NEGVAL", 1131.0),
    ("ERR_SGUN_NOTACT", 1132.0),
    ("ERR_SGUN_NOTINIT", 1133.0),
    ("ERR_SGUN_NOTOPEN", 1134.0),
    ("ERR_SGUN_NOTSYNC", 1135.0),
    ("ERR_SIG_NOT_VALID", 1136.0),
    ("ERR_SIGSUPSEARCH", 1137.0),
    ("ERR_SOCK_ADDR_INUSE", 1138.0),
    ("ERR_SOCK_ADDR_INVALID", 1139.0),
    ("ERR_SOCK_CLOSED", 1140.0),
    ("ERR_SOCK_EXEC_LEVEL", 1141.0),
    ("ERR_SOCK_IS_BOUND", 1142.0),
    ("ERR_SOCK_IS_CONN", 1143.0),
    ("ERR_SOCK_NET_UNREACH", 1144.0),
    ("ERR_SOCK_NOT_BOUND", 1145.0),
    ("ERR_SOCK_NOT_CONN", 1146.0),
    ("ERR_SOCK_TIMEOUT", 1147.0),
    ("ERR_SOCK_UNSPEC", 1148.0),
    ("ERR_SPEED_REFRESH_LIM", 1149.0),
    ("ERR_SPEEDLIM_VALUE", 1150.0),
    ("ERR_STARTMOVE", 1151.0),
    ("ERR_STORE_PROF", 1152.0),
    ("ERR_STRTOOLNG", 1153.0),
    ("ERR_SYM_ACCESS", 1154.0),
    ("ERR_SYMBOL_TYPE", 1155.0),
    ("ERR_SYNCMOVEOFF", 1156.0),
    ("ERR_SYNCMOVEON", 1157.0),
    ("ERR_SYNTAX", 1158.0),
    ("ERR_TASKNAME", 1159.0),
    ("ERR_TP_DIBREAK", 1160.0),
    ("ERR_TP_DOBREAK", 1161.0),
    ("ERR_TP_MAXTIME", 1162.0),
    ("ERR_TP_NO_CLIENT", 1163.0),
    ("ERR_TRUSTLEVEL", 1164.0),
    ("ERR_TXTNOEXIST", 1165.0),
    ("ERR_UDPUC_COMM", 1166.0),
    ("ERR_UI_BUTTONS", 1167.0),
    ("ERR_UI_ICON", 1168.0),
    ("ERR_UI_INITVALUE", 1169.0),
    ("ERR_UI_MAXMIN", 1170.0),
    ("ERR_UI_NOTINT", 1171.0),
    ("ERR_UISHOW_FATAL", 1172.0),
    ("ERR_UISHOW_FULL", 1173.0),
    ("ERR_UNIT_PAR", 1174.0),
    ("ERR_UNKINO", 1175.0),
    ("ERR_UNKPROC", 1176.0),
    ("ERR_UNLOAD", 1177.0),
    ("ERR_USE_PROF", 1178.0),
    ("ERR_WAIT_MAXTIME", 1179.0),
    ("ERR_WAITSYNCTASK", 1180.0),
    ("ERR_WHLSEARCH", 1181.0),
    ("ERR_WOBJ_MOVING", 1182.0),
    // Kernel p. 137 only.
    ("ERR_MAXINTVAL", 1183.0),
];

/// The lower-case identity of `LONG_JMP_ALL_ERR`: a filter word that
/// catches "all kinds of errors at the error recovery point" (Kernel
/// p. 101), not an error number. Long jumps are not modelled, so reading
/// it is an honest "not supported yet" error, never a number that would
/// silently catch nothing.
pub(crate) const LONG_JMP_ALL_ERR: &str = "long_jmp_all_err";

/// The message for any use of `LONG_JMP_ALL_ERR`.
pub(crate) const LONG_JMP_NOT_YET: &str =
    "error recovery with long jump (LONG_JMP_ALL_ERR) is not supported yet";

/// The error numbers a program may raise itself: "in the range from 1 to
/// 90" (Kernel p. 74 and p. 98).
pub(crate) const RAISE_MIN: f64 = 1.0;
/// See [`RAISE_MIN`].
pub(crate) const RAISE_MAX: f64 = 90.0;

/// The first number `BookErrNo` hands out.
// ASSUMPTION: A-M4-U1 - the numbers BookErrNo books are not printed in
// the manual (Instr p. 51 only says the variable must start at -1);
// OpenStation books 20001, 20002, ... in execution order per run, far
// from 1..90 and from the ERR_* numbers (docs/decisions.md).
pub(crate) const FIRST_BOOKED_ERRNO: f64 = 20001.0;

/// The RAPID error constant of a fault.
pub(crate) fn err_name(f: Fault) -> &'static str {
    match f {
        Fault::DivisionByZero => "ERR_DIVZERO",
        Fault::NotInteger => "ERR_NOTINTVAL",
        Fault::IndexOutOfBounds => "ERR_OUTOFBND",
        Fault::ArgumentNotPresent => "ERR_NOTPRES",
        Fault::FunctionWithoutReturn => "ERR_FNCNORET",
        Fault::IllegalRaise => "ERR_ILLRAISE",
        Fault::WaitTimeout => "ERR_WAIT_MAXTIME",
        Fault::RetryLimit => "ERR_EXCRTYMAX",
        Fault::ArgumentValue => "ERR_ARGVALERR",
        Fault::AnalogLimit => "ERR_AO_LIM",
        Fault::GroupLimit => "ERR_GO_LIM",
        Fault::InterruptAlreadyConnected => "ERR_ALRDYCNT",
        Fault::NoMoreInterrupts => "ERR_INOMAX",
        Fault::UnknownInterrupt => "ERR_UNKINO",
        Fault::InterruptIsSafe => "ERR_INOISSAFE",
    }
}

/// What a fault means, for the run's messages. The texts follow the
/// causes the errnum table gives (Instr pp. 1665-1672), worded for the
/// person reading the log.
pub(crate) fn fault_text(f: Fault) -> &'static str {
    match f {
        Fault::DivisionByZero => "division by zero",
        Fault::NotInteger => "not an integer value (DIV and MOD need integer operands)",
        Fault::IndexOutOfBounds => "array index out of range",
        Fault::ArgumentNotPresent => {
            "optional parameter is not present (check with Present before use)"
        }
        Fault::FunctionWithoutReturn => "function ended without RETURN",
        Fault::IllegalRaise => {
            "error number in RAISE is out of range (1 to 90, or a number booked with BookErrNo)"
        }
        Fault::WaitTimeout => "the maximum waiting time ran out",
        Fault::RetryLimit => "maximum number of retries exceeded",
        Fault::ArgumentValue => "an argument value is outside its allowed range",
        Fault::AnalogLimit => "the analog output value is outside the signal's limits",
        Fault::GroupLimit => "the group output value is outside its limits",
        Fault::InterruptAlreadyConnected => {
            "the interrupt variable is already connected to a trap routine"
        }
        Fault::NoMoreInterrupts => "no more interrupt numbers are available",
        Fault::UnknownInterrupt => "the interrupt number is unknown",
        Fault::InterruptIsSafe => "a safe interrupt cannot be put to sleep with ISleep",
    }
}

/// The number of an `ERR_*` name, given as a lower-case identity (or in
/// any case).
pub(crate) fn errno_of(name: &str) -> Option<f64> {
    ERR_TABLE
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| *v)
}

/// The number a fault raises. Every fault's constant is in the table (a
/// unit test pins it); `None` would only follow a broken table.
pub(crate) fn fault_errno(f: Fault) -> Option<f64> {
    errno_of(err_name(f))
}

/// The `ERR_*` name of a number, when it is one of the table's.
pub(crate) fn name_of(n: f64) -> Option<&'static str> {
    ERR_TABLE
        .iter()
        .find(|(_, v)| *v == n)
        .map(|(name, _)| *name)
}

/// The fault whose constant has this number.
pub(crate) fn fault_of(n: f64) -> Option<Fault> {
    Fault::ALL.into_iter().find(|f| fault_errno(*f) == Some(n))
}

/// An error number for the log: its `ERR_*` name when it has one, else
/// the number.
pub(crate) fn error_label(n: f64) -> String {
    name_of(n).map_or_else(|| fmt_num(n), str::to_owned)
}

/// [`error_label`], followed by what the fault means when the number is a
/// fault's: "ERR_DIVZERO (division by zero)".
pub(crate) fn error_label_long(n: f64) -> String {
    match fault_of(n) {
        Some(f) => format!("{} ({})", error_label(n), fault_text(f)),
        None => error_label(n),
    }
}

/// Predefined data this module answers, by lower-case identity: the
/// `ERR_*` constants (type `errnum`) and the `dionum` constants of Instr
/// p. 1659 ("CONST dionum low:=0; CONST dionum high:=1; CONST dionum
/// edge:=2;"). Returns the value and its type name.
pub(crate) fn predefined(identity: &str) -> Option<(Value, &'static str)> {
    match identity {
        "low" => Some((Value::Num(0.0), "dionum")),
        "high" => Some((Value::Num(1.0), "dionum")),
        "edge" => Some((Value::Num(2.0), "dionum")),
        other => errno_of(other).map(|n| (Value::Num(n), "errnum")),
    }
}

/// Whether a type name (lower-case identity) is one of the predefined
/// alias types of `num` this module answers: `errnum`, `dionum` and
/// `intnum` (the interrupt variables CONNECT writes), all listed as alias
/// data types of `num` by rapid-core's checker (`ALIAS_TYPES` in
/// `check.rs`, from the kernel manual's section on alias types and the
/// data types' Characteristics blocks). Lowering keeps them as named
/// types; data of these types defaults to 0 like a `num`.
pub(crate) fn num_alias(type_identity: &str) -> bool {
    matches!(type_identity, "errnum" | "dionum" | "intnum")
}

/// The RAPID system procedures this module names and the engine runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SysProc {
    /// `TPWrite String [\Num] | [\Bool] | [\Pos] | [\Orient] | [\Dnum]`
    /// (Instr pp. 884-885).
    TpWrite,
    /// `Stop` (Instr p. 819).
    Stop,
    /// `ResetRetryCount` (Instr p. 620): resets the system retry counter.
    ResetRetryCount,
    /// `BookErrNo ErrorName` (Instr p. 51): books a new error number.
    BookErrNo,
    /// `SetDO [\SDelay]|[\Sync] Signal Value` (Instr pp. 708-709).
    SetDo,
    /// `PulseDO [\High] [\PLength] Signal` (Instr pp. 577-579).
    PulseDo,
    /// `SetAO Signal Value` (Instr pp. 698-699).
    SetAo,
    /// `SetGO [\SDelay] Signal Value | Dvalue` (Instr pp. 711-713).
    SetGo,
    /// `ErrWrite [\W]|[\I] Header Reason [\RL2] [\RL3] [\RL4]` (Instr
    /// pp. 208-209).
    ErrWrite,
    /// `Break` (Kernel p. 135: "a temporary stop of program execution").
    Break,
    /// `ISignalDI [\Single] | [\SingleSafe] Signal TriggValue Interrupt`
    /// (Instr pp. 322-324).
    ISignalDi,
    /// `ISignalDO`, the same for a `signaldo` (Instr pp. 325-326).
    ISignalDo,
    /// `ITimer [\Single] | [\SingleSafe] Time Interrupt` (Instr
    /// pp. 336-337).
    ITimer,
    /// `IDelete Interrupt` (Instr p. 255).
    IDelete,
    /// `ISleep Interrupt` (Instr pp. 334-335).
    ISleep,
    /// `IWatch Interrupt` (Instr pp. 342-343).
    IWatch,
    /// `IDisable` (Instr p. 256).
    IDisable,
    /// `IEnable` (Instr p. 257).
    IEnable,
    /// An interrupt instruction of the manual that the engine does not run
    /// yet: its name as the manual spells it. Running it is an honest "not
    /// supported yet" error ([`interrupt_not_yet`]).
    NotYet(&'static str),
}

/// The system procedure a lower-case procedure name stands for.
pub(crate) fn sys_proc(identity: &str) -> Option<SysProc> {
    match identity {
        "isignaldi" => Some(SysProc::ISignalDi),
        "isignaldo" => Some(SysProc::ISignalDo),
        "itimer" => Some(SysProc::ITimer),
        "idelete" => Some(SysProc::IDelete),
        "isleep" => Some(SysProc::ISleep),
        "iwatch" => Some(SysProc::IWatch),
        "idisable" => Some(SysProc::IDisable),
        "ienable" => Some(SysProc::IEnable),
        // The interrupt instructions of the manual that order interrupts
        // the engine does not model (catalogue pages of 3HAC050917-001 rev
        // AC): ISignalAI p. 308, ISignalAO p. 318, ISignalGI p. 328,
        // ISignalGO p. 331, IError p. 258, IPers p. 302, IVarValue p. 339.
        "isignalai" => Some(SysProc::NotYet("ISignalAI")),
        "isignalao" => Some(SysProc::NotYet("ISignalAO")),
        "isignalgi" => Some(SysProc::NotYet("ISignalGI")),
        "isignalgo" => Some(SysProc::NotYet("ISignalGO")),
        "ierror" => Some(SysProc::NotYet("IError")),
        "ipers" => Some(SysProc::NotYet("IPers")),
        "ivarvalue" => Some(SysProc::NotYet("IVarValue")),
        "tpwrite" => Some(SysProc::TpWrite),
        "stop" => Some(SysProc::Stop),
        "resetretrycount" => Some(SysProc::ResetRetryCount),
        "bookerrno" => Some(SysProc::BookErrNo),
        "setdo" => Some(SysProc::SetDo),
        "pulsedo" => Some(SysProc::PulseDo),
        "setao" => Some(SysProc::SetAo),
        "setgo" => Some(SysProc::SetGo),
        "errwrite" => Some(SysProc::ErrWrite),
        "break" => Some(SysProc::Break),
        _ => None,
    }
}

// ---- Signals ----------------------------------------------------------------

/// `Set` and `Reset` in messages (both lower to one IR instruction).
pub(crate) const SET_RESET: &str = "Set/Reset";
/// `InvertDO` in messages.
pub(crate) const INVERT_DO: &str = "InvertDO";
/// `WaitDI` and `WaitDO` in messages (both lower to one IR instruction).
pub(crate) const WAIT_DI_DO: &str = "WaitDI/WaitDO";

/// The RAPID data type of a signal of `kind`: `signaldi`, `signaldo`, ...
/// (Instr p. 1759, "signalxx"; Set p. 694 and InvertDO p. 286 take a
/// `signaldo`, WaitDI p. 1037 a `signaldi`).
pub(crate) fn signal_type(kind: SignalKind) -> &'static str {
    match kind {
        SignalKind::Di => "signaldi",
        SignalKind::Do => "signaldo",
        SignalKind::Ai => "signalai",
        SignalKind::Ao => "signalao",
        SignalKind::Gi => "signalgi",
        SignalKind::Go => "signalgo",
    }
}

/// An instruction got a signal of another kind than it takes (a program
/// that writes an input, a `WaitDI` on an analog signal, ...).
pub(crate) fn wrong_signal_kind(
    op: &str,
    name: &str,
    kind: SignalKind,
    want: &[SignalKind],
) -> String {
    let with_article = |k: SignalKind| {
        let what = k.describe();
        let article = if what.starts_with('a') { "an" } else { "a" };
        format!("{article} {what} ({})", signal_type(k))
    };
    let wanted: Vec<String> = want.iter().map(|k| with_article(*k)).collect();
    let writes_an_input = kind.is_input() && want.iter().all(|k| !k.is_input());
    format!(
        "{op} cannot use {name}: it is {}{}; {op} takes {}",
        with_article(kind),
        if writes_an_input {
            ", and a program cannot write an input"
        } else {
            ""
        },
        wanted.join(" or ")
    )
}

/// A signal held in the program's own data (`VAR signaldo x;` connected
/// with `AliasIO`), which is not modelled.
pub(crate) fn alias_signal_not_yet(op: &str) -> String {
    format!("{op}: signals declared in RAPID (AliasIO) are not supported yet")
}

/// A signal passed to a routine as a parameter and used there, which is
/// not modelled (the instruction must name the signal itself).
pub(crate) fn param_signal_not_yet(op: &str) -> String {
    format!(
        "{op}: a signal passed as a routine parameter is not supported yet (name the signal \
         itself in the instruction)"
    )
}

/// The functions that return a signal's current value, by lower-case name:
/// their name for messages and the kinds they read. `DInput` (Instr
/// p. 1258) and `DOutput` (p. 1269) "the current value of the signal (0 or
/// 1)", `AInput` (p. 1153) and `AOutput` (p. 1157) "the current value of
/// the signal", `GInput` (p. 1323) and `GOutput` (p. 1328) "the current
/// value of the signal (a positive integer)".
pub(crate) fn signal_function(identity: &str) -> Option<(&'static str, &'static [SignalKind])> {
    match identity {
        "dinput" => Some(("DInput", &[SignalKind::Di])),
        "doutput" => Some(("DOutput", &[SignalKind::Do])),
        "ainput" => Some(("AInput", &[SignalKind::Ai])),
        "aoutput" => Some(("AOutput", &[SignalKind::Ao])),
        "ginput" => Some(("GInput", &[SignalKind::Gi])),
        "goutput" => Some(("GOutput", &[SignalKind::Go])),
        _ => None,
    }
}

/// Whether an argument of a call to `callee` (a lower-case identity) is a
/// signal, for the walk that finds a program's signal names before it
/// runs: the first positional argument of the procedures and functions
/// that take a signal first, and the options that name a signal
/// (`\TimeOutSignal`, `\TimeOutGOSignal`, `\UIActiveSignal`, Instr
/// p. 1039).
pub(crate) fn is_signal_arg(callee: &str, at: ArgAt<'_>) -> bool {
    match at {
        ArgAt::Positional(0) => matches!(
            callee,
            "setdo"
                | "pulsedo"
                | "setao"
                | "setgo"
                | "isignaldi"
                | "isignaldo"
                | "dinput"
                | "doutput"
                | "ainput"
                | "aoutput"
                | "ginput"
                | "goutput"
        ),
        ArgAt::Positional(_) => false,
        ArgAt::Named(option) => matches!(
            option,
            "timeoutsignal" | "timeoutgosignal" | "uiactivesignal"
        ),
    }
}

/// The longest delay `\SDelay` takes, in seconds (SetDO, Instr p. 708:
/// "max. 2000s"; ERR_ARGVALERR beyond it, p. 709).
const MAX_SDELAY_S: f64 = 2000.0;

/// The pulse `PulseDO` gives without `\PLength` (Instr p. 577: "If the
/// argument is omitted a 0.2 second pulse is generated").
const DEFAULT_PULSE_S: f64 = 0.2;

/// The range of `\PLength` (Instr p. 577: "0.001 - 2000 s").
const PULSE_RANGE_S: (f64, f64) = (0.001, 2000.0);

/// The log line `TPWrite` writes for its assembled text.
pub(crate) fn tpwrite_log_line(text: &str) -> String {
    format!("TPWrite: {text}")
}

/// The log line `Stop` writes.
pub(crate) const STOP_LOG_LINE: &str = "Stop";

/// `ResetRetryCount` called with arguments.
pub(crate) const RESET_RETRY_COUNT_NO_ARGUMENTS: &str = "ResetRetryCount takes no arguments";

/// The name `BookErrNo` in messages about its arguments.
pub(crate) const BOOKERRNO: &str = "BookErrNo";

/// `BookErrNo` called with something other than one variable.
pub(crate) const BOOKERRNO_ONE_VARIABLE: &str =
    "BookErrNo takes one errnum variable (declared with the value -1)";

/// `BookErrNo`'s variable does not hold a number.
pub(crate) fn bookerrno_not_a_number(problem: &str) -> String {
    format!("BookErrNo ErrorName: {problem}")
}

/// `BookErrNo`'s variable does not hold -1 (Instr p. 51: "The new error
/// variable must be declared with an initial value of -1").
pub(crate) fn bookerrno_not_minus_one(held: f64) -> String {
    format!(
        "BookErrNo needs an errnum variable that holds -1 (it holds {}); declare it as VAR \
         errnum name := -1",
        fmt_num(held)
    )
}

impl Engine {
    /// Run a RAPID system procedure that this module names
    /// ([`sys_proc`]).
    pub(crate) fn call_sys_proc(
        &mut self,
        proc: SysProc,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        match proc {
            SysProc::TpWrite => {
                // The string, then the optional argument's value directly
                // after it (TPWrite p. 884).
                let (positional, optional) = split_call_args(args, frame);
                let mut line = String::new();
                for e in positional {
                    match self.eval(e, frame, depth)? {
                        Value::Str(s) => line.push_str(&s),
                        other => line.push_str(&fmt_value(&other)),
                    }
                }
                for opt in &optional {
                    let v = match &opt.value {
                        OptValue::Expr(e) => self.eval(e, frame, depth)?,
                        OptValue::Passed(v) => v.clone(),
                        OptValue::Switch => continue,
                    };
                    line.push_str(&tpwrite_option_text(&opt.name.identity, &v));
                }
                self.record(LogKind::Print, tpwrite_log_line(&line));
                Ok(())
            }
            SysProc::Stop => {
                self.record(LogKind::End, STOP_LOG_LINE.to_owned());
                Err(Flow::Stop)
            }
            SysProc::ResetRetryCount => {
                if !args.is_empty() {
                    return Err(fatal(RESET_RETRY_COUNT_NO_ARGUMENTS, span));
                }
                self.retries = 0;
                Ok(())
            }
            SysProc::BookErrNo => self.exec_bookerrno(args, frame, depth, span),
            SysProc::SetDo => self.exec_setdo(args, frame, depth, span),
            SysProc::PulseDo => self.exec_pulsedo(args, frame, depth, span),
            SysProc::SetAo => self.exec_setao(args, frame, depth, span),
            SysProc::SetGo => self.exec_setgo(args, frame, depth, span),
            SysProc::ErrWrite => self.exec_errwrite(args, frame, depth, span),
            SysProc::Break => {
                if !args.is_empty() {
                    return Err(fatal("Break takes no arguments", span));
                }
                // ASSUMPTION: A-M4-U14 - a run nobody can start again does
                // not stop at Break: the log says where it was, and the
                // run goes on (docs/decisions.md, package M4-a2a). On a
                // controller somebody acts on, the run stops before the
                // next statement and a start goes on from there; the moves
                // queued before the Break are made first, as before any
                // instruction that is not a move (A28), where a controller
                // stops the robot at once (docs/decisions.md, package
                // M4-c5).
                self.record(LogKind::Note, format!("Break (t={:.3} s)", self.clock));
                if self.program_stops {
                    self.stop_requested = true;
                }
                Ok(())
            }
            SysProc::ISignalDi => self.exec_isignal(SignalKind::Di, args, frame, depth, span),
            SysProc::ISignalDo => self.exec_isignal(SignalKind::Do, args, frame, depth, span),
            SysProc::ITimer => self.exec_itimer(args, frame, depth, span),
            SysProc::IDelete => self.exec_idelete(args, frame, depth, span),
            SysProc::ISleep => self.exec_isleep_iwatch(true, args, frame, depth, span),
            SysProc::IWatch => self.exec_isleep_iwatch(false, args, frame, depth, span),
            SysProc::IDisable | SysProc::IEnable => {
                let enable = proc == SysProc::IEnable;
                if !args.is_empty() {
                    let op = if enable { "IEnable" } else { "IDisable" };
                    return Err(fatal(format!("{op} takes no arguments"), span));
                }
                // IDisable: "Interrupts that occur during the time in which
                // an IDisable instruction is in effect are placed in a
                // queue. When interrupts are permitted once more, then the
                // interrupt(s) immediately begin generating, executed in
                // 'first in - first out' order in the queue" (Instr
                // p. 256). The queued trap routines start at the entry of
                // the next statement (Kernel p. 115). Interrupts put to
                // sleep stay asleep: "Interrupts disabled by the ISleep
                // instruction are not affected by the IEnable instruction"
                // (p. 257). Inside a trap routine the flag changes too,
                // but no other trap routine starts before the running one
                // returns ("Interrupts are always disabled during the
                // evaluation of a trap routine", Kernel p. 116).
                // ASSUMPTION: A-M4-b1b-2 - a trap routine's return leaves
                // the flag as the program set it: an IDisable inside a
                // trap routine stays in force after its return until an
                // IEnable. The manuals say nothing of a return permitting
                // interrupts again (docs/decisions.md, package M4-b1b).
                self.interrupts.enabled = enable;
                Ok(())
            }
            SysProc::NotYet(name) => Err(fatal(interrupt_not_yet(name), span)),
        }
    }

    /// The instant mark of an instruction that changed a signal now.
    fn mark_now(&mut self, span: Span) {
        self.marks.push(ExecMark {
            t_start: self.clock,
            t_end: self.clock,
            span,
            speed_override: None,
        });
    }

    /// The value of `\SDelay`: a time of 0 to 2000 s. Beyond 2000 s it is
    /// the error ERR_ARGVALERR "The value for the SDelay argument exceeds
    /// the maximum value allowed (2000 s)" (Instr p. 709).
    fn sdelay(
        &mut self,
        opt: &OptArg<'_>,
        op: &str,
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<f64, Flow> {
        let d = self.opt_num(opt, &format!("{op} \\SDelay"), frame, depth)?;
        if !(d.is_finite() && d >= 0.0) {
            return Err(fatal(
                format!("{op} \\SDelay must be a time of 0 s or more"),
                opt.span,
            ));
        }
        if d > MAX_SDELAY_S {
            return Err(raise(Fault::ArgumentValue, span));
        }
        Ok(d)
    }

    /// `SetDO [\SDelay]|[\Sync] Signal Value` (Instr pp. 708-709): the
    /// output is 0 for the value 0 and 1 for any other; `\SDelay` sets it
    /// later while "program execution continues directly with the next
    /// instruction"; a SetDO cancels a delayed change of the same signal
    /// that has not happened yet (the Limitation on p. 709).
    fn exec_setdo(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        let [signal, value] = positional.as_slice() else {
            return Err(fatal(
                "SetDO takes a signal and a value, and the optional \\SDelay or \\Sync",
                span,
            ));
        };
        let mut delay = None;
        let mut sync = false;
        for opt in &optional {
            match opt.name.identity.as_str() {
                "sdelay" => delay = Some(self.sdelay(opt, "SetDO", frame, depth, span)?),
                "sync" => {
                    switch_only("SetDO", opt)?;
                    sync = true;
                }
                _ => return Err(unknown_option("SetDO", "\\SDelay or \\Sync", opt)),
            }
        }
        if delay.is_some() && sync {
            return Err(fatal(
                "SetDO takes \\SDelay or \\Sync, not both (SetDO [\\SDelay]|[\\Sync] Signal Value)",
                span,
            ));
        }
        let (id, name) = self.signal_ref(signal, "SetDO", &[SignalKind::Do])?;
        let v = self.signal_value(value, "SetDO Value", frame, depth)?;
        // "0 -> 0, Any value except 0 -> 1" (p. 708).
        let v = if v == 0.0 { 0.0 } else { 1.0 };
        self.cancel_delayed(id);
        match delay {
            Some(d) => {
                self.delayed_write(id, &name, v, d);
                self.record(
                    LogKind::Io,
                    format!(
                        "SetDO {name} := {} in {d:.3} s (t={:.3} s)",
                        fmt_num(v),
                        self.clock
                    ),
                );
            }
            None => {
                if sync {
                    // ASSUMPTION: A-M4-U7 - the "short delay" before a
                    // signal physically changes is not modelled, so \Sync
                    // waits 0 s (docs/decisions.md, package M4-a2a).
                    self.warn_once(
                        "SetDO \\Sync waits 0 s: the time a signal takes to change physically is \
                         not modelled",
                    );
                }
                self.program_write(id, &name, v);
            }
        }
        self.mark_now(span);
        Ok(())
    }

    /// `PulseDO [\High] [\PLength] Signal` (Instr pp. 577-579): the output
    /// is 1 for `\PLength` seconds (0.2 s without it), and "The next
    /// instruction after PulseDO is executed directly after the pulse
    /// starts". With `\High` the signal is set to 1 "independently of its
    /// current state".
    fn exec_pulsedo(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        let [signal] = positional.as_slice() else {
            return Err(fatal(
                "PulseDO takes one signal, and the optional \\High and \\PLength",
                span,
            ));
        };
        let mut high = false;
        let mut length = DEFAULT_PULSE_S;
        for opt in &optional {
            match opt.name.identity.as_str() {
                "high" => {
                    switch_only("PulseDO", opt)?;
                    high = true;
                }
                "plength" => {
                    length = self.opt_num(opt, "PulseDO \\PLength", frame, depth)?;
                    if !(PULSE_RANGE_S.0..=PULSE_RANGE_S.1).contains(&length) {
                        return Err(fatal(
                            format!(
                                "PulseDO \\PLength must be from 0.001 s to 2000 s, got {}",
                                fmt_num(length)
                            ),
                            opt.span,
                        ));
                    }
                }
                _ => return Err(unknown_option("PulseDO", "\\High and \\PLength", opt)),
            }
        }
        let (id, name) = self.signal_ref(signal, "PulseDO", &[SignalKind::Do])?;
        if self.io.value(id) != 0.0 && !high {
            // ASSUMPTION: A-M4-U5 - what PulseDO without \High does to a
            // signal that is already 1 is shown only in a figure without
            // text (Instr p. 578), so it is not modelled
            // (docs/decisions.md, package M4-a2a).
            return Err(fatal(
                format!(
                    "PulseDO on a signal that is already 1 ({name}) needs \\High here (the \
                     manual's figure is not modelled)"
                ),
                span,
            ));
        }
        if !self.pulse(id, &name, length) {
            self.record(
                LogKind::Io,
                format!(
                    "PulseDO {name}: already 1, back to 0 in {} s (t={:.3} s)",
                    fmt_num(length),
                    self.clock
                ),
            );
        }
        self.mark_now(span);
        Ok(())
    }

    /// `SetAO Signal Value` (Instr pp. 698-699): an analog output takes the
    /// value; one outside the signal's limits is ERR_AO_LIM "The programmed
    /// Value argument for the specified analog output signal Signal is
    /// outside limits".
    fn exec_setao(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        if let Some(opt) = optional.first() {
            return Err(unknown_option("SetAO", "no optional arguments", opt));
        }
        let [signal, value] = positional.as_slice() else {
            return Err(fatal("SetAO takes a signal and a value", span));
        };
        let (id, name) = self.signal_ref(signal, "SetAO", &[SignalKind::Ao])?;
        let v = self.num_arg(value, "SetAO Value", frame, depth)?;
        let (min, max) = self.io.sig(id).map_or((None, None), |s| (s.min, s.max));
        if !v.is_finite() || min.is_some_and(|m| v < m) || max.is_some_and(|m| v > m) {
            return Err(raise(Fault::AnalogLimit, span));
        }
        self.program_write(id, &name, v);
        self.mark_now(span);
        Ok(())
    }

    /// `SetGO [\SDelay] Signal Value | Dvalue` (Instr pp. 711-713): a group
    /// output of n bits takes a whole number from 0 to 2^n - 1; any other
    /// value is ERR_GO_LIM "The programmed Value or Dvalue argument ... is
    /// outside limits".
    fn exec_setgo(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        let [signal, value] = positional.as_slice() else {
            return Err(fatal(
                "SetGO takes a signal and a value, and the optional \\SDelay",
                span,
            ));
        };
        let mut delay = None;
        for opt in &optional {
            if opt.name.identity != "sdelay" {
                return Err(unknown_option("SetGO", "only \\SDelay", opt));
            }
            delay = Some(self.sdelay(opt, "SetGO", frame, depth, span)?);
        }
        let (id, name) = self.signal_ref(signal, "SetGO", &[SignalKind::Go])?;
        let v = self.num_arg(value, "SetGO Value", frame, depth)?;
        let bits = self.io.sig(id).and_then(|s| s.bits);
        if !group_holds(bits, v) {
            return Err(raise(Fault::GroupLimit, span));
        }
        // ASSUMPTION: A-M4-a2a-1 - SetGO follows SetDO's rule for a delayed
        // change that has not happened yet: a later SetGO of the same
        // signal cancels it (the manual states the rule for SetDO only;
        // docs/decisions.md, package M4-a2a).
        self.cancel_delayed(id);
        match delay {
            Some(d) => {
                self.delayed_write(id, &name, v, d);
                self.record(
                    LogKind::Io,
                    format!(
                        "SetGO {name} := {} in {d:.3} s (t={:.3} s)",
                        fmt_num(v),
                        self.clock
                    ),
                );
            }
            None => self.program_write(id, &name, v),
        }
        self.mark_now(span);
        Ok(())
    }

    /// `ErrWrite [\W]|[\I] Header Reason [\RL2] [\RL3] [\RL4]` (Instr
    /// pp. 208-209): "ErrWrite generates the program error no. 80001 for an
    /// error, no. 80002 for a warning (\W), and no. 80003 for an
    /// information message (\I)". The run logs the message and goes on.
    fn exec_errwrite(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        let [header, reason] = positional.as_slice() else {
            return Err(fatal(
                "ErrWrite takes a header and a reason, and the optional \\W or \\I and \\RL2 to \
                 \\RL4",
                span,
            ));
        };
        let mut number = 80001;
        let mut extra = Vec::new();
        for opt in &optional {
            match opt.name.identity.as_str() {
                "w" | "i" => {
                    switch_only("ErrWrite", opt)?;
                    if number != 80001 {
                        return Err(fatal("ErrWrite takes \\W or \\I, not both", opt.span));
                    }
                    number = if opt.name.identity == "w" {
                        80002
                    } else {
                        80003
                    };
                }
                "rl2" | "rl3" | "rl4" => {
                    let v = match &opt.value {
                        OptValue::Expr(e) => self.eval(e, frame, depth)?,
                        OptValue::Passed(v) => v.clone(),
                        OptValue::Switch => continue,
                    };
                    extra.push(fmt_value(&v));
                }
                _ => {
                    return Err(unknown_option(
                        "ErrWrite",
                        "\\W, \\I, \\RL2, \\RL3 and \\RL4",
                        opt,
                    ));
                }
            }
        }
        let header = fmt_value(&self.eval(header, frame, depth)?);
        let reason = fmt_value(&self.eval(reason, frame, depth)?);
        let mut line = format!("ErrWrite {number}: {header}: {reason}");
        for text in extra {
            line.push(' ');
            line.push_str(&text);
        }
        self.record(LogKind::Print, line);
        Ok(())
    }

    /// `BookErrNo ErrorName` (3HAC050917-001 rev AC p. 51): give the
    /// errnum variable a new error number that `RAISE` accepts. "The new
    /// error variable must be declared with an initial value of -1".
    fn exec_bookerrno(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        if let Some(opt) = optional.first() {
            return Err(unknown_option(BOOKERRNO, "no optional arguments", opt));
        }
        let [ExprIr::Load { place }] = positional.as_slice() else {
            return Err(fatal(BOOKERRNO_ONE_VARIABLE, span));
        };
        let current = self
            .read_place(place, frame, depth)?
            .as_num()
            .map_err(|e| fatal(bookerrno_not_a_number(&e), place.span))?;
        if current != -1.0 {
            // ASSUMPTION: A-M4-U1 - the manual states the -1 rule but not
            // what a controller does otherwise; OpenStation stops the run.
            return Err(fatal(bookerrno_not_minus_one(current), place.span));
        }
        let n = self.next_booked;
        self.next_booked += 1.0;
        self.write_place(place, frame, Value::Num(n), depth)
    }
}

// ---- Interrupts: CONNECT, ISignalDI / ISignalDO, ITimer, IDelete, ISleep,
// ---- IWatch, IDisable, IEnable, INTNO, TRAP, and the not-yet list ----------

/// The lower-case identity of `INTNO`: "The predefined (readonly) variable
/// INTNO contains the interrupt number and can be used by a trap routine to
/// identify the interrupt" (Kernel p. 117).
pub(crate) const INTNO: &str = "intno";

/// `INTNO` read before any trap routine ran.
pub(crate) const INTNO_BEFORE_ANY_INTERRUPT: &str = "INTNO is read before any interrupt (it \
     holds the number of the most recent interrupt a TRAP responded to)";

/// `INTNO` read with a component or an index.
pub(crate) const INTNO_HAS_NO_COMPONENTS: &str = "INTNO has no components and is not an array";

/// The shortest time of `ITimer \Single` / `\SingleSafe`, and of a cyclic
/// `ITimer` (Instr pp. 336-337: "If Single or SingleSafe is set this time may
/// not be less than 0.01 seconds. The corresponding time for cyclical
/// interrupts is 0.1 seconds.").
const ITIMER_MIN_SINGLE_S: f64 = 0.01;
/// See [`ITIMER_MIN_SINGLE_S`].
const ITIMER_MIN_CYCLIC_S: f64 = 0.1;

/// CONNECT names a routine that is not a trap routine.
pub(crate) fn connect_not_a_trap(routine: &str) -> String {
    format!("CONNECT ... WITH {routine}: '{routine}' is not a TRAP routine")
}

/// CONNECT names a trap routine the program does not have.
pub(crate) fn connect_trap_not_found(name: &str) -> String {
    format!("CONNECT ... WITH {name}: there is no TRAP routine named '{name}' in the program")
}

/// CONNECT's interrupt variable does not hold a number.
pub(crate) fn connect_target_not_a_number(problem: &str) -> String {
    format!("CONNECT needs an intnum variable (a num): {problem}")
}

/// The log line of a trap routine that starts.
pub(crate) fn trap_started_line(trap: &str, intno: u32, t: f64) -> String {
    format!("TRAP {trap} for interrupt {intno} (t={t:.3} s)")
}

/// The log line of a trap routine that returns.
pub(crate) fn trap_returned_line(trap: &str, t: f64) -> String {
    format!("TRAP {trap} returned (t={t:.3} s)")
}

/// The log line of an interrupt that waits in the queue while a trap
/// routine runs.
pub(crate) fn interrupt_queued_line(intno: u32, t: f64) -> String {
    format!("interrupt {intno} queued (t={t:.3} s)")
}

/// An interrupt generated while the queue holds the most it can (intnum,
/// Instr p. 1688: "The maximum number of interrupts, in the queue for
/// execution of trap routine at any one time, is limited to 30.").
pub(crate) fn interrupt_queue_full(intno: u32, t: f64) -> String {
    format!(
        "interrupt queue full ({}): interrupt {intno} at t={t:.3} s found no room (a TRAP runs \
         too long, or interrupts come too fast)",
        crate::interrupts::MAX_QUEUED
    )
}

/// An error that leaves a trap routine: "Since a trap routine can only be
/// called by the system (as a response to an interrupt), any propagation of
/// an error from a trap routine is made to the system error handler"
/// (Kernel p. 98).
pub(crate) fn error_from_trap(errno: Option<f64>, trap: &str) -> String {
    let error = errno.map_or_else(|| "(no number)".to_owned(), error_label_long);
    format!(
        "error {error} in TRAP {trap} reached the system error handler (an error is never passed \
         on from a TRAP)"
    )
}

/// A `RAISE` in a trap routine: "If the RAISE instruction is present in a
/// trap routine, the error is dealt with by the system's error handler"
/// (Instr p. 581).
pub(crate) fn raise_in_trap(errno: Option<f64>, trap: &str) -> String {
    let error = errno.map_or_else(|| "(no number)".to_owned(), error_label_long);
    format!(
        "RAISE of error {error} in TRAP {trap} reached the system error handler (a RAISE in a \
         TRAP is dealt with by the system error handler)"
    )
}

/// A move instruction in a trap routine while the robot is still on the
/// path the trap routine interrupted.
pub(crate) const MOVE_IN_TRAP_WHILE_MOVING: &str = "a move inside a TRAP while the robot is still \
     on its path is not supported (StorePath/RestoPath)";

/// A move instruction in an UNDO handler (it runs because the program
/// pointer is being moved, and the robot stands).
pub(crate) const MOVE_IN_UNDO: &str = "a move inside an UNDO handler is not run: the handler runs \
     while the program pointer is moved, and the robot stands";

/// The log line of an UNDO handler of routine `name` that failed with
/// `problem`.
pub(crate) fn undo_handler_failed(name: &str, problem: &str) -> String {
    format!("error in the UNDO handler of {name}: {problem}")
}

/// A value as a RAPID literal, for the variable watch: `TRUE` / `FALSE`,
/// a number as programs print it, a string between double quotes, a record
/// or an array as an aggregate `[a,b,...]`.
///
/// In a string literal "a back slash or double quote character ... must be
/// written twice" (Kernel p. 25, §2.7), so both are doubled here.
pub(crate) fn literal(v: &Value) -> String {
    let mut out = String::new();
    push_literal(&mut out, v);
    out
}

fn push_literal(out: &mut String, v: &Value) {
    match v {
        Value::Num(n) => out.push_str(&fmt_num(*n)),
        Value::Bool(b) => out.push_str(if *b { "TRUE" } else { "FALSE" }),
        Value::Str(s) => {
            out.push('"');
            for c in s.chars() {
                if c == '"' || c == '\\' {
                    out.push(c);
                }
                out.push(c);
            }
            out.push('"');
        }
        Value::Aggregate(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                push_literal(out, item);
            }
            out.push(']');
        }
    }
}

/// The name of a data type as RAPID writes it (`num`, `bool`, `string`,
/// `switch`, or the type's own name); empty for a compiler temporary whose
/// type has no name.
pub(crate) fn type_name(ty: &program_ir::ir::TypeRef) -> String {
    use program_ir::ir::TypeRef;
    match ty {
        TypeRef::Num => "num".to_owned(),
        TypeRef::Bool => "bool".to_owned(),
        TypeRef::Str => "string".to_owned(),
        TypeRef::Flag => "switch".to_owned(),
        TypeRef::Unknown => String::new(),
        TypeRef::Named(name) => name.clone(),
    }
}

/// The note for `IDelete` of an interrupt that is not connected.
// ASSUMPTION: A-M4-U17 - no error is listed for IDelete of an interrupt
// that is not connected (Instr p. 255); OpenStation does nothing and says
// so once per run (docs/decisions.md, package M4-b1a).
const IDELETE_UNKNOWN_NOTE: &str = "IDelete of an interrupt that is not connected does nothing \
     (no error is documented for it)";

impl Engine {
    /// `\Single` or `\SingleSafe` of ISignalDI / ISignalDO / ITimer, as
    /// (single, safe): whether the interrupt is generated once at the most
    /// (Instr pp. 322-324: "If the argument Single is set, the interrupt
    /// occurs once at the most"), and whether it is safe: `\SingleSafe` is a
    /// single interrupt, and "A safe interrupt cannot be put in sleep with
    /// instruction ISleep" (pp. 322-324).
    fn interrupt_single(op: &str, optional: &[OptArg<'_>]) -> Result<(bool, bool), Flow> {
        let mut given = None;
        for opt in optional {
            match opt.name.identity.as_str() {
                "single" | "singlesafe" => {
                    switch_only(op, opt)?;
                    if given.is_some() {
                        return Err(fatal(
                            format!("{op} takes \\Single or \\SingleSafe, not both"),
                            opt.span,
                        ));
                    }
                    given = Some((true, opt.name.identity == "singlesafe"));
                }
                _ => return Err(unknown_option(op, "\\Single or \\SingleSafe", opt)),
            }
        }
        Ok(given.unwrap_or((false, false)))
    }

    /// Order the connected interrupt the variable value `held` names to
    /// watch `source`.
    fn order_interrupt(
        &mut self,
        op: &str,
        held: f64,
        source: Source,
        (single, safe): (bool, bool),
        span: Span,
    ) -> Result<u32, Flow> {
        // ASSUMPTION: A-M4-U11 - no error is documented for ordering an
        // interrupt that is not connected, or one that is ordered already
        // ("The same variable for interrupt identity cannot be used more
        // than once without first deleting it", Instr pp. 322-324); the run
        // stops with the rule (docs/decisions.md, package M4-b1a).
        self.interrupts.order(held, source, single, safe).map_err(|e| {
            let message = match e {
                OrderError::NotConnected => format!(
                    "{op}: the interrupt variable holds {}, which is no connected interrupt \
                     (CONNECT it to a TRAP first; after IDelete it must be connected again)",
                    fmt_num(held)
                ),
                OrderError::AlreadyOrdered(id) => format!(
                    "{op}: interrupt {id} is ordered already (the same interrupt variable cannot \
                     be used more than once without first deleting it with IDelete)"
                ),
            };
            fatal(message, span)
        })
    }

    /// `ISignalDI [\Single] | [\SingleSafe] Signal TriggValue Interrupt`
    /// (Instr pp. 322-324) and `ISignalDO` (pp. 325-326): the interrupt is
    /// generated when the signal changes to `TriggValue`: 0 (`low`), 1
    /// (`high`) or 2 (`edge`, both flanks). "If the signal changes to the
    /// specified value before the interrupt is ordered no interrupt occurs":
    /// only changes from now on count.
    fn exec_isignal(
        &mut self,
        kind: SignalKind,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let op = if kind == SignalKind::Do {
            "ISignalDO"
        } else {
            "ISignalDI"
        };
        let (positional, optional) = split_call_args(args, frame);
        let once = Self::interrupt_single(op, &optional)?;
        let [signal, trigg, interrupt] = positional.as_slice() else {
            return Err(fatal(
                format!(
                    "{op} takes a signal, a trigger value and an interrupt variable, and the \
                     optional \\Single or \\SingleSafe"
                ),
                span,
            ));
        };
        let (sig, _) = self.signal_ref(signal, op, &[kind])?;
        let trigg_value = self.num_arg(trigg, &format!("{op} TriggValue"), frame, depth)?;
        // "The signal is edge-triggered upon changeover to 0 or 1.
        // TriggValue 2 or symbolic value edge can be used for generation of
        // interrupts on both positive flank (0 -> 1) and negative flank
        // (1 -> 0)" (pp. 322-324); low = 0, high = 1, edge = 2 (p. 1659).
        let edge = if trigg_value == 0.0 {
            Edge::Falling
        } else if trigg_value == 1.0 {
            Edge::Rising
        } else if trigg_value == 2.0 {
            Edge::Both
        } else {
            return Err(fatal(
                format!(
                    "{op} TriggValue must be 0 (low), 1 (high) or 2 (edge), not {}",
                    fmt_num(trigg_value)
                ),
                trigg.span(),
            ));
        };
        let held = self.num_arg(interrupt, &format!("{op} Interrupt"), frame, depth)?;
        self.order_interrupt(
            op,
            held,
            Source::Digital { sig, edge },
            once,
            interrupt.span(),
        )?;
        Ok(())
    }

    /// `ITimer [\Single] | [\SingleSafe] Time Interrupt` (Instr
    /// pp. 336-337): the interrupt is generated `Time` seconds from now,
    /// and, without `\Single`, again every `Time` seconds from when it
    /// occurred.
    fn exec_itimer(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        let once = Self::interrupt_single("ITimer", &optional)?;
        let single = once.0;
        let [time, interrupt] = positional.as_slice() else {
            return Err(fatal(
                "ITimer takes a time and an interrupt variable, and the optional \\Single or \
                 \\SingleSafe",
                span,
            ));
        };
        let seconds = self.num_arg(time, "ITimer Time", frame, depth)?;
        let (least, what) = if single {
            (ITIMER_MIN_SINGLE_S, "with \\Single or \\SingleSafe")
        } else {
            (ITIMER_MIN_CYCLIC_S, "for a cyclic interrupt")
        };
        if !(seconds.is_finite() && seconds >= least) {
            return Err(fatal(
                format!(
                    "ITimer Time {what} may not be less than {} s (got {})",
                    fmt_num(least),
                    fmt_num(seconds)
                ),
                time.span(),
            ));
        }
        let held = self.num_arg(interrupt, "ITimer Interrupt", frame, depth)?;
        let token = self.interrupts.timer_token();
        let id = self.order_interrupt(
            "ITimer",
            held,
            Source::Timer {
                period: seconds,
                token,
            },
            once,
            interrupt.span(),
        )?;
        self.io
            .schedule(self.clock + seconds, EventKind::Timer { id, token });
        Ok(())
    }

    /// `IDelete Interrupt` (Instr p. 255): "The definition of the interrupt
    /// is completely erased. To define it again it must first be
    /// re-connected to the trap routine." An occurrence still waiting in
    /// the queue goes with it.
    fn exec_idelete(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let (positional, optional) = split_call_args(args, frame);
        if let Some(opt) = optional.first() {
            return Err(unknown_option("IDelete", "no optional arguments", opt));
        }
        let [interrupt] = positional.as_slice() else {
            return Err(fatal("IDelete takes one interrupt variable", span));
        };
        let held = self.num_arg(interrupt, "IDelete Interrupt", frame, depth)?;
        if self.interrupts.delete(held).is_none() {
            self.warn_once(IDELETE_UNKNOWN_NOTE);
        }
        Ok(())
    }

    /// `ISleep Interrupt` (Instr pp. 334-335) with `sleep`, else `IWatch
    /// Interrupt` (pp. 342-343). ISleep: "Any generated interrupts of the
    /// specified type are discarded without any trap execution until the
    /// interrupt has been re-activated by means of the instruction IWatch";
    /// ERR_INOISSAFE "If trying to deactivate a safe interrupt temporarily
    /// with ISleep". IWatch: "Interrupts generated during the time the
    /// ISleep instruction was in effect are ignored." Both: ERR_UNKINO "The
    /// interrupt number is unknown."
    fn exec_isleep_iwatch(
        &mut self,
        sleep: bool,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<(), Flow> {
        let op = if sleep { "ISleep" } else { "IWatch" };
        let (positional, optional) = split_call_args(args, frame);
        if let Some(opt) = optional.first() {
            return Err(unknown_option(op, "no optional arguments", opt));
        }
        let [interrupt] = positional.as_slice() else {
            return Err(fatal(format!("{op} takes one interrupt variable"), span));
        };
        let held = self.num_arg(interrupt, &format!("{op} Interrupt"), frame, depth)?;
        let done = if sleep {
            // ASSUMPTION: A-M4-U10 - occurrences already in the queue when
            // ISleep runs stay there and start their trap routine; only
            // what is generated while the interrupt sleeps is discarded
            // (docs/decisions.md, package M4-b1b).
            self.interrupts.sleep(held)
        } else {
            self.interrupts.watch(held)
        };
        match done {
            Ok(_) => Ok(()),
            // ASSUMPTION: A-M4-U18 - an interrupt that is connected but not
            // ordered yet (no ISignalDI, ISignalDO or ITimer) is unknown to
            // ISleep and IWatch too, reading the sentence "Interrupts which
            // have neither been ordered nor enabled are not permitted" (p.
            // 335) as part of the ERR_UNKINO row (docs/decisions.md, package
            // M4-b1b).
            Err(SleepError::Unknown) => Err(raise(Fault::UnknownInterrupt, span)),
            Err(SleepError::Safe(_)) => Err(raise(Fault::InterruptIsSafe, span)),
        }
    }
}

/// The log line of an interrupt discarded because it sleeps (ISleep).
pub(crate) fn interrupt_asleep_line(intno: u32, t: f64) -> String {
    format!("interrupt {intno} ignored: ISleep (t={t:.3} s)")
}

/// The note for interrupts still in the queue when the program ends:
/// "Interrupts that come or have not been handled when program execution
/// is stopped will be neglected" (CONNECT, Instr pp. 163-164).
pub(crate) fn interrupts_dropped_note(count: usize, t: f64) -> String {
    format!(
        "note: {count} interrupt(s) still waiting for their TRAP when the program ended were \
         dropped (t={t:.3} s; interrupts not handled when execution stops are neglected)"
    )
}

/// The message of an interrupt instruction the engine does not run yet
/// (`name` as the manual spells it).
pub(crate) fn interrupt_not_yet(name: &str) -> String {
    // ISignalAI: "At the interrupt subscription time if specified
    // DeltaValue = 0 and after the interrupt subscription time, the signal
    // is sampled" (Instr p. 310); the sample period is not given there.
    let why = if name == "ISignalAI" {
        " (the analog input is sampled, and the manual gives no sample period)"
    } else {
        ""
    };
    format!(
        "{name} is not supported yet{why}; the virtual controller orders interrupts with \
         ISignalDI, ISignalDO and ITimer"
    )
}

// ---- Waits: the options of WaitDI / WaitDO / WaitUntil, and WaitUntil -------

/// `WaitUntil` in messages and in its log lines.
pub(crate) const WAIT_UNTIL: &str = "WaitUntil";

/// How often `WaitUntil` evaluates its condition again without
/// `\PollRate` (Instr pp. 1082-1089, `\PollRate`: "If this argument is not
/// used then the default polling rate is set to 0.1 s"; p. 1085: "checked
/// again every 100 ms").
pub(crate) const DEFAULT_POLL_RATE_S: f64 = 0.1;

/// The smallest `\PollRate` (Instr pp. 1082-1089: "Min. polling rate value
/// 0.004 s").
pub(crate) const MIN_POLL_RATE_S: f64 = 0.004;

/// The options of the waits that only shape the message box on the
/// FlexPendant (WaitDI p. 1036 and WaitUntil p. 1082 syntax: `\Visualize`,
/// `\Header`, `\Message` | `\MsgArray`, `\Wrap`, `\Icon`, `\Image`,
/// `\VisualizeTime`, `\UIActiveSignal`), by lower-case name.
const DISPLAY_OPTIONS: &[&str] = &[
    "visualize",
    "header",
    "message",
    "msgarray",
    "wrap",
    "icon",
    "image",
    "visualizetime",
    "uiactivesignal",
];

/// The note a run writes once when a wait has display options.
// ASSUMPTION: A-M4-U19 - the FlexPendant message box is not simulated, so
// \UIActiveSignal ("set to 1 when the visualization message box is
// activated on the FlexPendant", Instr p. 1039) is never driven
// (docs/decisions.md, package M4-a2b).
const DISPLAY_NOTE: &str = "the display options of the waits (\\Visualize, \\Header, \\Message, \
     \\MsgArray, \\Wrap, \\Icon, \\Image, \\VisualizeTime, \\UIActiveSignal) show a message on \
     the FlexPendant, which is not simulated; \\UIActiveSignal is not driven";

/// Which wait an option list belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaitOp {
    /// `WaitDI` or `WaitDO` (one IR instruction for both).
    Signal,
    /// `WaitUntil`.
    Until,
}

impl WaitOp {
    /// The instruction's name in messages.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Signal => WAIT_DI_DO,
            Self::Until => WAIT_UNTIL,
        }
    }

    /// The optional arguments the instruction has, for messages.
    fn takes(self) -> &'static str {
        match self {
            Self::Signal => {
                "\\MaxTime, \\TimeFlag, \\ErrorNumber, \\TimeOutSignal, \\TimeOutGOSignal, \
                 \\TimeOutGOValue and the display options"
            }
            Self::Until => {
                "\\InPos, \\MaxTime, \\TimeFlag, \\PollRate, \\ErrorNumber, \\TimeOutSignal, \
                 \\TimeOutGOSignal, \\TimeOutGOValue and the display options"
            }
        }
    }
}

/// Whether a lower-case procedure name is `WaitUntil`.
pub(crate) fn is_waituntil(identity: &str) -> bool {
    identity == "waituntil"
}

/// Whether a lower-case option name is `\InPos`.
pub(crate) fn is_in_pos(identity: &str) -> bool {
    identity == "inpos"
}

/// The condition of a `WaitUntil` instruction: its one positional
/// argument (`WaitUntil [\InPos] Cond ...`, Instr p. 1082).
pub(crate) fn waituntil_condition(instr: &Instr) -> Option<&ExprIr> {
    match &instr.kind {
        InstrKind::CallProcedure {
            callee: Callee::External(name),
            args,
        } if is_waituntil(&name.identity) => args.iter().find_map(|a| match a {
            ArgIr::Positional(e) => Some(e),
            _ => None,
        }),
        _ => None,
    }
}

/// How a wait on a signal names itself in its log lines (the line of a
/// wait that ended in time has the same start).
pub(crate) fn wait_signal_label(name: &str, want: f64) -> String {
    format!("WaitSignal {name} = {}", fmt_num(want))
}

/// The log line of a wait that ran out of time after `waited` seconds, at
/// `t`, with what it does then.
pub(crate) fn wait_timeout_line(what: &str, waited: f64, t: f64, action: TimeoutAction) -> String {
    let then = match action {
        TimeoutAction::Code => format!(", {} in \\ErrorNumber", err_name(Fault::WaitTimeout)),
        TimeoutAction::Flag => ", \\TimeFlag := TRUE".to_owned(),
        TimeoutAction::Raise => format!(", error {}", err_name(Fault::WaitTimeout)),
    };
    format!(
        "{what}: timed out after {} s{then} (t={t:.3} s)",
        fmt_num(waited)
    )
}

/// An optional argument of a wait, as given.
enum Given<'a> {
    /// `\Name` alone.
    Switch,
    /// `\Name := expression`.
    Expr(&'a ExprIr),
    /// `\Name ? parameter`, the calling routine's optional parameter, which
    /// is present.
    Param(usize),
}

impl Engine {
    /// Read the optional arguments of a wait (`args` may hold positional
    /// ones too; they are passed over), when it begins. A conditional
    /// argument (`\Name ? parameter`) counts only when the calling
    /// routine's parameter is present, and then stands for it (its value,
    /// or the parameter itself as the variable to write).
    ///
    /// The manual's rules (WaitDI pp. 1036-1041, the same for WaitDO
    /// pp. 1042-1047; WaitUntil pp. 1082-1089): `\TimeFlag` is "ignored if
    /// the MaxTime argument is not included" (the run notes it once);
    /// "If both TimeFlag and ErrorNumber are used, then the TimeFlag is
    /// ignored"; `\TimeOutSignal` and `\TimeOutGOSignal` "can only be used
    /// if the argument MaxTime is used" (the run stops otherwise);
    /// `\PollRate` is at least 0.004 s. The display options are noted once
    /// and do nothing else.
    pub(crate) fn wait_options(
        &mut self,
        op: WaitOp,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<WaitOpts, Flow> {
        let what = op.name();
        let mut opts = WaitOpts::default();
        let mut seen: Vec<&str> = Vec::new();
        let mut group_signal: Option<(SigId, String)> = None;
        let mut group_value: Option<f64> = None;
        for arg in args {
            let (opt, given, opt_span) = match arg {
                ArgIr::Positional(_) => continue,
                ArgIr::Named { name, value, span } => (
                    name,
                    value.as_ref().map_or(Given::Switch, Given::Expr),
                    *span,
                ),
                ArgIr::Conditional { name, param, span } => {
                    if !matches!(frame.params.get(*param), Some(Some(_))) {
                        continue;
                    }
                    (name, Given::Param(*param), *span)
                }
            };
            let key = opt.identity.as_str();
            if seen.contains(&key) {
                return Err(fatal(
                    format!("{what} \\{} is given twice", opt.display),
                    opt_span,
                ));
            }
            seen.push(key);
            match key {
                "maxtime" => {
                    let t = self.given_num(&given, what, opt, frame, depth, opt_span)?;
                    if !(t.is_finite() && t >= 0.0) {
                        return Err(fatal(
                            format!(
                                "{what} \\MaxTime must be a time of 0 s or more, got {}",
                                fmt_num(t)
                            ),
                            opt_span,
                        ));
                    }
                    opts.max_time = Some(t);
                }
                "timeflag" => opts.time_flag = Some(given_place(&given, what, opt, opt_span)?),
                "errornumber" => {
                    opts.error_number = Some(given_place(&given, what, opt, opt_span)?);
                }
                "timeoutsignal" => {
                    opts.timeout_signal =
                        Some(self.given_signal(&given, what, opt, SignalKind::Do, opt_span)?);
                }
                "timeoutgosignal" => {
                    group_signal =
                        Some(self.given_signal(&given, what, opt, SignalKind::Go, opt_span)?);
                }
                "timeoutgovalue" => {
                    group_value = Some(self.given_num(&given, what, opt, frame, depth, opt_span)?);
                }
                "pollrate" if op == WaitOp::Until => {
                    let p = self.given_num(&given, what, opt, frame, depth, opt_span)?;
                    if !(p.is_finite() && p >= MIN_POLL_RATE_S) {
                        return Err(fatal(
                            format!(
                                "{what} \\PollRate must be at least {} s, got {}",
                                fmt_num(MIN_POLL_RATE_S),
                                fmt_num(p)
                            ),
                            opt_span,
                        ));
                    }
                    opts.poll_rate = Some(p);
                }
                // \InPos: "the robot and external axes must have reached
                // the stop point ... before the execution can continue"
                // (p. 1082). Every wait plays the motion queue and waits
                // for the robot before it runs (A28), so it holds already.
                "inpos" if op == WaitOp::Until => {
                    if matches!(given, Given::Expr(_)) {
                        return Err(fatal(format!("{what} \\InPos takes no value"), opt_span));
                    }
                }
                k if DISPLAY_OPTIONS.contains(&k) => self.warn_once(DISPLAY_NOTE),
                _ => {
                    return Err(fatal(
                        format!(
                            "{what} has no argument \\{} (it takes {})",
                            opt.display,
                            op.takes()
                        ),
                        opt_span,
                    ));
                }
            }
        }
        match (group_signal, group_value) {
            (Some((id, name)), Some(value)) => opts.timeout_group = Some((id, name, value)),
            (None, None) => {}
            // ASSUMPTION: A-M4-a2b-2 - the group output and the value it
            // takes on a time-out are given together; the manual describes
            // them as a pair (Instr p. 1039) without saying what one alone
            // does (docs/decisions.md, package M4-a2b).
            _ => {
                return Err(fatal(
                    format!("{what} takes \\TimeOutGOSignal and \\TimeOutGOValue together"),
                    span,
                ));
            }
        }
        if opts.max_time.is_none() {
            // p. 1039: "This argument can only be used if the argument
            // MaxTime is used."
            let without = if opts.timeout_signal.is_some() {
                Some("\\TimeOutSignal")
            } else if opts.timeout_group.is_some() {
                Some("\\TimeOutGOSignal")
            } else {
                None
            };
            if let Some(option) = without {
                return Err(fatal(
                    format!(
                        "{what} {option} needs \\MaxTime (the signal shows that the maximum \
                         waiting time ran out)"
                    ),
                    span,
                ));
            }
            // p. 1037: "This argument is ignored if the MaxTime argument
            // is not included".
            if opts.time_flag.take().is_some() {
                self.warn_once(&format!(
                    "{what} \\TimeFlag without \\MaxTime is ignored: the flag is not written"
                ));
            }
        }
        // p. 1037: "If both TimeFlag and ErrorNumber are used, then the
        // TimeFlag is ignored."
        if opts.error_number.is_some() {
            opts.time_flag = None;
        }
        Ok(opts)
    }

    /// The number an optional argument of a wait carries.
    fn given_num(
        &mut self,
        given: &Given<'_>,
        what: &str,
        opt: &Name,
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<f64, Flow> {
        let value = match given {
            Given::Expr(e) => self.eval(e, frame, depth)?,
            Given::Param(i) => match frame.params.get(*i) {
                Some(Some(v)) => v.clone(),
                _ => return Err(raise(Fault::ArgumentNotPresent, span)),
            },
            Given::Switch => {
                return Err(fatal(
                    format!(
                        "{what} \\{0} needs a number (write \\{0}:=<number>)",
                        opt.display
                    ),
                    span,
                ));
            }
        };
        value
            .as_num()
            .map_err(|e| fatal(format!("{what} \\{}: {e}", opt.display), span))
    }

    /// The signal an optional argument of a wait names (`want` is its
    /// kind).
    fn given_signal(
        &mut self,
        given: &Given<'_>,
        what: &str,
        opt: &Name,
        want: SignalKind,
        span: Span,
    ) -> Result<(SigId, String), Flow> {
        let op = format!("{what} \\{}", opt.display);
        match given {
            Given::Expr(e) => self.signal_ref(e, &op, &[want]),
            // A signal passed on from the caller's optional parameter.
            Given::Param(_) => Err(fatal(param_signal_not_yet(&op), span)),
            Given::Switch => Err(fatal(
                format!("{op} needs a signal (write \\{}:=<signal>)", opt.display),
                span,
            )),
        }
    }

    /// When a wait with these options that begins now ends at the latest.
    pub(crate) fn wait_deadline(&self, opts: &WaitOpts) -> f64 {
        // ASSUMPTION: A-M4-U3 - the deadline is fixed when the wait begins
        // (its start plus \MaxTime) and nothing that happens during the
        // wait moves it (docs/decisions.md, package M4-a2b).
        opts.max_time.map_or(f64::INFINITY, |t| self.clock + t)
    }

    /// What a wait with these options does as it begins, before it looks
    /// at its condition: `\ErrorNumber` "before used it is set to 0 by the
    /// system", `\TimeOutSignal` "is set to 0 when entering the Wait
    /// instruction" (Instr p. 1039), and the group output of
    /// `\TimeOutGOSignal` likewise. Returns whether the instruction is
    /// over already: a `\TimeOutGOValue` the group cannot hold is
    /// ERR_GO_LIM (one of the constants p. 1039 lists for `\ErrorNumber`),
    /// written into `\ErrorNumber` when there is one.
    pub(crate) fn begin_wait(
        &mut self,
        op: WaitOp,
        opts: &WaitOpts,
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<bool, Flow> {
        if let Some(place) = &opts.error_number {
            self.write_place(place, frame, Value::Num(0.0), depth)?;
        }
        if let Some((id, name, value)) = &opts.timeout_group {
            let bits = self.io.sig(*id).and_then(|s| s.bits);
            // ASSUMPTION: A-M4-a2b-1 - the group output is set to 0 when
            // the wait begins, like \TimeOutSignal, and its value is
            // checked then, before the wait (docs/decisions.md, package
            // M4-a2b).
            if !group_holds(bits, *value) {
                let Some(place) = &opts.error_number else {
                    return Err(raise(Fault::GroupLimit, span));
                };
                let Some(code) = fault_errno(Fault::GroupLimit) else {
                    return Err(fatal("internal: ERR_GO_LIM has no number", span));
                };
                self.write_place(place, frame, Value::Num(code), depth)?;
                self.record(
                    LogKind::Wait,
                    format!(
                        "{} \\TimeOutGOValue {} is outside what {name} holds: {} in \
                         \\ErrorNumber (t={:.3} s)",
                        op.name(),
                        fmt_num(*value),
                        err_name(Fault::GroupLimit),
                        self.clock
                    ),
                );
                return Ok(true);
            }
        }
        if let Some((id, name)) = &opts.timeout_signal {
            self.program_write(*id, name, 0.0);
        }
        if let Some((id, name, _)) = &opts.timeout_group {
            self.program_write(*id, name, 0.0);
        }
        Ok(false)
    }

    /// A wait whose condition holds when it begins: its flag, if it has
    /// one, becomes FALSE (A-M4-U9, see `machine.rs`).
    pub(crate) fn wait_met_now(
        &mut self,
        opts: &WaitOpts,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<(), Flow> {
        match &opts.time_flag {
            Some(flag) => self.write_place(flag, frame, Value::Bool(false), depth),
            None => Ok(()),
        }
    }

    /// Evaluate the condition of a `WaitUntil`: TRUE or FALSE. An error in
    /// it is the instruction's error, for the error handler.
    pub(crate) fn wait_condition(
        &mut self,
        cond: &ExprIr,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<bool, Flow> {
        self.eval(cond, frame, depth)?.as_bool().map_err(|e| {
            fatal(
                format!("{WAIT_UNTIL} needs a condition that is TRUE or FALSE: {e}"),
                cond.span(),
            )
        })
    }

    /// `WaitUntil [\InPos] Cond [\MaxTime] [\TimeFlag] [\PollRate] ...`
    /// (Instr pp. 1082-1089): "WaitUntil first check the condition at
    /// once, and if not TRUE, then after the specified time until TRUE".
    /// The activation then waits ([`WaitKind::Until`]); the condition is
    /// evaluated again every `\PollRate` (0.1 s without it) and once more
    /// at the deadline `\MaxTime` sets. Unlike a wait on a signal, it ends
    /// at the first poll instant at or after the change, and the automatic
    /// answer never answers it (its condition can be anything).
    pub(crate) fn exec_waituntil(
        &mut self,
        args: &[ArgIr],
        frame: &mut Frame,
        depth: usize,
        span: Span,
    ) -> Result<Step, Flow> {
        let positional: Vec<&ExprIr> = args
            .iter()
            .filter_map(|a| match a {
                ArgIr::Positional(e) => Some(e),
                _ => None,
            })
            .collect();
        let [cond] = positional.as_slice() else {
            return Err(fatal(
                format!(
                    "{WAIT_UNTIL} takes one condition (WaitUntil [\\InPos,] Cond [\\MaxTime] ...)"
                ),
                span,
            ));
        };
        let opts = self.wait_options(WaitOp::Until, args, frame, depth, span)?;
        if self.begin_wait(WaitOp::Until, &opts, frame, depth, span)? {
            return Ok(Step::Next);
        }
        if self.wait_condition(cond, frame, depth)? {
            self.wait_met_now(&opts, frame, depth)?;
            return Ok(Step::Next);
        }
        let period = opts.poll_rate.unwrap_or(DEFAULT_POLL_RATE_S);
        let deadline = self.wait_deadline(&opts);
        Ok(Step::Block(Box::new(Blocked {
            kind: WaitKind::Until {
                t0: self.clock,
                period,
                polls: 0,
            },
            since: self.clock,
            deadline,
            span,
            due: false,
            opts,
        })))
    }

    /// A `WaitUntil` whose condition became TRUE: the hold sample, the
    /// mark and the log line.
    pub(crate) fn end_wait_until(&mut self, since: f64, span: Span) {
        self.hold_sample();
        self.marks.push(ExecMark {
            t_start: since,
            t_end: self.clock,
            span,
            speed_override: None,
        });
        self.record(
            LogKind::Wait,
            format!(
                "{WAIT_UNTIL}: {:.3} s (t={:.3} s)",
                self.clock - since,
                self.clock
            ),
        );
    }
}

/// The variable an optional argument of a wait names (`\TimeFlag`,
/// `\ErrorNumber`): a variable of the program, or the calling routine's
/// parameter of a conditional argument.
fn given_place(given: &Given<'_>, what: &str, opt: &Name, span: Span) -> Result<Place, Flow> {
    match given {
        Given::Expr(ExprIr::Load { place }) if !matches!(place.base, SlotRef::External(_)) => {
            Ok(place.clone())
        }
        Given::Param(i) => Ok(Place {
            base: SlotRef::Param(*i),
            projections: Vec::new(),
            span,
        }),
        _ => Err(fatal(
            format!(
                "{what} \\{0} needs a variable of the program to write (\\{0}:=<variable>)",
                opt.display
            ),
            span,
        )),
    }
}

/// TRYNEXT after an error in a lowered condition (or the setup of a FOR or
/// TEST statement): the next instruction would be the first of the body
/// whose condition was never evaluated.
pub(crate) const TRYNEXT_IN_CONDITION: &str = "TRYNEXT after an error in the condition of an \
     IF, WHILE, FOR or TEST statement is not supported yet (the next instruction would run a \
     branch whose condition was never evaluated)";

/// `RETRY` executed where no error is being handled.
pub(crate) const RETRY_OUTSIDE_HANDLER: &str = "RETRY outside an error handler";

/// `TRYNEXT` executed where no error is being handled.
pub(crate) const TRYNEXT_OUTSIDE_HANDLER: &str = "TRYNEXT outside an error handler";

/// A `RETRY` while the handler is handling `ERR_EXCRTYMAX`: the run stops
/// (RETRY, Instr p. 624: "If the maximum number of retries (4 retries) is
/// exceeded then the program execution stops with an error message").
pub(crate) fn retry_limit_exceeded(max_retries: u32) -> String {
    format!(
        "more than {} RETRYs ({}): the system error handler stops execution",
        max_retries,
        err_name(Fault::RetryLimit)
    )
}

/// An error handler reached its end while handling error `errno` (Kernel
/// p. 98: reaching the end of an error handler calls the system error
/// handler, which "just reports the error and stops the execution").
pub(crate) fn handler_reached_its_end(errno: Option<f64>) -> String {
    match errno {
        Some(n) => format!(
            "error {} not recovered: the error handler reached its end (system error handler \
             stops execution)",
            error_label(n)
        ),
        None => "error not recovered: the error handler reached its end (system error handler \
                 stops execution)"
            .to_owned(),
    }
}

/// A `RAISE` with the error number `n` inside the error handler of
/// `routine` (Kernel p. 74: "A raise statement including an error number
/// must not appear in the error handler of a routine.").
pub(crate) fn coded_raise_in_handler(n: f64, routine: &str) -> String {
    format!(
        "RAISE with an error number ({}) inside the error handler of {}: such a RAISE must not \
         appear in an error handler; the system error handler stops execution",
        error_label(n),
        routine
    )
}

/// A `RAISE` with an error number inside the error handler of `routine`
/// that itself failed with error `n` (its number is out of range, or
/// computing it faulted): `n` is that error, not the number the program
/// wrote.
pub(crate) fn failed_coded_raise_in_handler(n: f64, routine: &str) -> String {
    format!(
        "a RAISE with an error number inside the error handler of {} failed with error {}; \
         such a RAISE must not appear in an error handler; the system error handler stops \
         execution",
        routine,
        error_label_long(n)
    )
}

/// The text `TPWrite` appends for its optional argument `option` (a
/// lower-case identity): directly after the string, with no space
/// (Instr p. 884: `TPWrite "No of produced parts="\Num:=reg1;` shows
/// "No of produced parts=5"). A `\Num` value is printed in the standard
/// RAPID format ([`fmt_rapid_num`]).
pub(crate) fn tpwrite_option_text(option: &str, value: &Value) -> String {
    match (option, value) {
        ("num", Value::Num(n)) => fmt_rapid_num(*n),
        _ => fmt_value(value),
    }
}

/// A `num` in the standard RAPID format TPWrite uses (Instr p. 885):
/// "in principle, 6 significant digits. If the decimal part is less than
/// 0.000005 or greater than 0.999995 then the number is rounded to an
/// integer."
// ASSUMPTION: A-M4-U21 - the manual gives only the rule above. Numbers
// are printed without an exponent, trailing zeros after the decimal
// point are dropped, and a number with six or more integer digits and a
// decimal part is printed rounded to an integer (six significant digits
// leave no decimals). Rounding is half away from zero on the shortest
// decimal text of the number (1234.125 -> 1234.13, 123456.5 -> 123457),
// the same rule as the integer branch's `round` (docs/decisions.md).
pub(crate) fn fmt_rapid_num(n: f64) -> String {
    if !n.is_finite() {
        return format!("{n}");
    }
    let decimal = n.abs().fract();
    let text = if decimal < 0.000_005 || decimal > 0.999_995 {
        format!("{:.0}", n.round())
    } else {
        // Digits before the point of |n| minus one (0 for 1..10, -1 for
        // 0.1..1, -2 for 0.01..0.1).
        #[allow(
            clippy::cast_possible_truncation,
            reason = "the logarithm of a finite non-zero f64 lies within about +-325"
        )]
        let magnitude = n.abs().log10().floor() as i32;
        #[allow(clippy::cast_sign_loss, reason = "clamped to 0 or more")]
        let decimals = (5 - magnitude).max(0) as usize;
        let fixed = round_half_away(n, decimals);
        if fixed.contains('.') {
            fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            fixed
        }
    };
    if text == "-0" { "0".to_owned() } else { text }
}

/// `n` with `decimals` digits after the point, rounded half away from
/// zero on its shortest decimal text (Rust's `Display` for `f64`: the
/// shortest digits that read back as `n`, never an exponent).
fn round_half_away(n: f64, decimals: usize) -> String {
    let text = format!("{}", n.abs());
    let (int_part, frac_part) = text.split_once('.').unwrap_or((text.as_str(), ""));
    let sign = if n < 0.0 { "-" } else { "" };
    // The digits kept, as ASCII, the integer part first.
    let mut digits: Vec<u8> = int_part
        .bytes()
        .chain(frac_part.bytes().take(decimals))
        .collect();
    while digits.len() < int_part.len() + decimals {
        digits.push(b'0');
    }
    let mut int_len = int_part.len();
    if frac_part
        .as_bytes()
        .get(decimals)
        .is_some_and(|d| *d >= b'5')
    {
        let mut carry = true;
        for d in digits.iter_mut().rev() {
            if *d == b'9' {
                *d = b'0';
            } else {
                *d += 1;
                carry = false;
                break;
            }
        }
        if carry {
            digits.insert(0, b'1');
            int_len += 1;
        }
    }
    let (int_digits, frac_digits) = digits.split_at(int_len);
    let mut out = String::with_capacity(digits.len() + 2);
    out.push_str(sign);
    out.extend(int_digits.iter().map(|d| char::from(*d)));
    if !frac_digits.is_empty() {
        out.push('.');
        out.extend(frac_digits.iter().map(|d| char::from(*d)));
    }
    out
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn err_table_has_182_manual_names_and_no_duplicates() {
        // 182 names of Instr pp. 1665-1672 plus the kernel's ERR_MAXINTVAL.
        assert_eq!(ERR_TABLE.len(), 183);
        let mut names = HashSet::new();
        let mut numbers = HashSet::new();
        for (i, (name, n)) in ERR_TABLE.iter().enumerate() {
            assert!(name.starts_with("ERR_"), "{name}");
            assert_eq!(name.to_ascii_uppercase(), *name, "{name} is not upper case");
            assert!(names.insert(*name), "{name} twice");
            assert!(numbers.insert(n.to_bits()), "{n} twice");
            // Numbered 1001..=1183 in table order, written out literally.
            #[allow(clippy::cast_precision_loss, reason = "i < 200")]
            let expected = 1001.0 + i as f64;
            assert_eq!(*n, expected, "{name}");
        }
        assert_eq!(
            ERR_TABLE[181].0, "ERR_WOBJ_MOVING",
            "last name of the manual"
        );
        assert_eq!(ERR_TABLE[182], ("ERR_MAXINTVAL", 1183.0));
        // A filter word, not an error number.
        assert!(errno_of(LONG_JMP_ALL_ERR).is_none());
        assert!(!ERR_TABLE.iter().any(|(n, _)| n.contains("LONG_JMP")));
    }

    #[test]
    fn every_fault_has_a_constant_in_the_table() {
        for f in Fault::ALL {
            let n = fault_errno(f).unwrap_or_else(|| panic!("{f:?} has no number"));
            assert_eq!(name_of(n), Some(err_name(f)));
            assert_eq!(fault_of(n), Some(f));
            assert!(!fault_text(f).is_empty());
        }
        assert_eq!(err_name(Fault::DivisionByZero), "ERR_DIVZERO");
        assert_eq!(err_name(Fault::RetryLimit), "ERR_EXCRTYMAX");
        assert_eq!(err_name(Fault::WaitTimeout), "ERR_WAIT_MAXTIME");
    }

    #[test]
    fn lookups_ignore_case_and_label_numbers() {
        assert_eq!(errno_of("err_divzero"), Some(1050.0));
        assert_eq!(errno_of("ERR_DIVZERO"), Some(1050.0));
        assert_eq!(errno_of("err_nonsense"), None);
        assert_eq!(error_label(1050.0), "ERR_DIVZERO");
        assert_eq!(error_label(7.0), "7");
        assert_eq!(error_label_long(1050.0), "ERR_DIVZERO (division by zero)");
        assert_eq!(error_label_long(1001.0), "ERR_ACC_TOO_LOW");
        assert_eq!(error_label_long(56.0), "56");
    }

    #[test]
    fn dionum_constants_follow_the_manual() {
        assert_eq!(predefined("low"), Some((Value::Num(0.0), "dionum")));
        assert_eq!(predefined("high"), Some((Value::Num(1.0), "dionum")));
        assert_eq!(predefined("edge"), Some((Value::Num(2.0), "dionum")));
        // Instr p. 708 example 2 writes `off`, which is not predefined.
        assert_eq!(predefined("off"), None);
        assert_eq!(predefined("on"), None);
        assert_eq!(
            predefined("err_wait_maxtime"),
            Some((Value::Num(1179.0), "errnum"))
        );
    }

    #[test]
    fn rapid_number_format_has_six_significant_digits() {
        let cases = [
            (5.0, "5"),
            (-5.0, "-5"),
            (0.0, "0"),
            (-0.0, "0"),
            (2.5, "2.5"),
            (1.0 / 3.0, "0.333333"),
            (-1.0 / 3.0, "-0.333333"),
            (123.456_789, "123.457"),
            (12_345.67, "12345.7"),
            (0.012_345_678, "0.0123457"),
            // Decimal part below 0.000005 or above 0.999995: an integer.
            (3.000_001, "3"),
            (2.999_999_5, "3"),
            (-7.000_004, "-7"),
            (0.999_999, "1"),
            (10.25, "10.25"),
            // Ties round half away from zero, in both branches (A-M4-U21).
            (1234.125, "1234.13"),
            (-1234.125, "-1234.13"),
            (123_456.5, "123457"),
            (-123_456.5, "-123457"),
            (1.234_565, "1.23457"),
            (99_999.95, "100000"),
            (0.000_123_456_5, "0.000123457"),
        ];
        for (n, want) in cases {
            assert_eq!(fmt_rapid_num(n), want, "{n}");
        }
    }

    #[test]
    fn tpwrite_option_text_has_no_space_and_rapid_numbers() {
        assert_eq!(tpwrite_option_text("num", &Value::Num(5.0)), "5");
        assert_eq!(
            tpwrite_option_text("num", &Value::Num(1.0 / 3.0)),
            "0.333333"
        );
        assert_eq!(tpwrite_option_text("bool", &Value::Bool(true)), "TRUE");
    }

    #[test]
    fn system_procedure_names() {
        assert_eq!(sys_proc("tpwrite"), Some(SysProc::TpWrite));
        assert_eq!(sys_proc("stop"), Some(SysProc::Stop));
        assert_eq!(sys_proc("resetretrycount"), Some(SysProc::ResetRetryCount));
        assert_eq!(sys_proc("bookerrno"), Some(SysProc::BookErrNo));
        assert_eq!(sys_proc("setdo"), Some(SysProc::SetDo));
        assert_eq!(sys_proc("pulsedo"), Some(SysProc::PulseDo));
        assert_eq!(sys_proc("setao"), Some(SysProc::SetAo));
        assert_eq!(sys_proc("setgo"), Some(SysProc::SetGo));
        assert_eq!(sys_proc("errwrite"), Some(SysProc::ErrWrite));
        assert_eq!(sys_proc("break"), Some(SysProc::Break));
        assert_eq!(sys_proc("isignaldi"), Some(SysProc::ISignalDi));
        assert_eq!(sys_proc("isignaldo"), Some(SysProc::ISignalDo));
        assert_eq!(sys_proc("itimer"), Some(SysProc::ITimer));
        assert_eq!(sys_proc("idelete"), Some(SysProc::IDelete));
        assert_eq!(sys_proc("waituntil"), None);
        assert_eq!(sys_proc("isleep"), Some(SysProc::ISleep));
        assert_eq!(sys_proc("iwatch"), Some(SysProc::IWatch));
        assert_eq!(sys_proc("idisable"), Some(SysProc::IDisable));
        assert_eq!(sys_proc("ienable"), Some(SysProc::IEnable));
        // The not-yet list: each one keeps the manual's spelling.
        for (identity, name) in [
            ("isignalai", "ISignalAI"),
            ("isignalao", "ISignalAO"),
            ("isignalgi", "ISignalGI"),
            ("isignalgo", "ISignalGO"),
            ("ierror", "IError"),
            ("ipers", "IPers"),
            ("ivarvalue", "IVarValue"),
        ] {
            assert_eq!(sys_proc(identity), Some(SysProc::NotYet(name)));
            assert_eq!(name.to_ascii_lowercase(), identity);
        }
    }

    #[test]
    fn trap_and_interrupt_lines() {
        assert_eq!(
            trap_started_line("trEye", 3, 1.25),
            "TRAP trEye for interrupt 3 (t=1.250 s)"
        );
        assert_eq!(
            trap_returned_line("trEye", 1.25),
            "TRAP trEye returned (t=1.250 s)"
        );
        assert_eq!(
            interrupt_queued_line(3, 0.5),
            "interrupt 3 queued (t=0.500 s)"
        );
        assert_eq!(
            interrupt_queue_full(3, 0.5),
            "interrupt queue full (30): interrupt 3 at t=0.500 s found no room (a TRAP runs too \
             long, or interrupts come too fast)"
        );
        assert_eq!(
            error_from_trap(errno_of("ERR_DIVZERO"), "tr"),
            "error ERR_DIVZERO (division by zero) in TRAP tr reached the system error handler \
             (an error is never passed on from a TRAP)"
        );
        assert_eq!(
            interrupt_asleep_line(2, 1.5),
            "interrupt 2 ignored: ISleep (t=1.500 s)"
        );
        assert_eq!(
            interrupts_dropped_note(2, 1.0),
            "note: 2 interrupt(s) still waiting for their TRAP when the program ended were \
             dropped (t=1.000 s; interrupts not handled when execution stops are neglected)"
        );
        assert_eq!(
            interrupt_not_yet("IPers"),
            "IPers is not supported yet; the virtual controller orders interrupts with \
             ISignalDI, ISignalDO and ITimer"
        );
    }

    #[test]
    fn signal_arguments_and_functions() {
        assert!(is_signal_arg("setdo", ArgAt::Positional(0)));
        assert!(is_signal_arg("dinput", ArgAt::Positional(0)));
        assert!(!is_signal_arg("setdo", ArgAt::Positional(1)));
        assert!(!is_signal_arg("tpwrite", ArgAt::Positional(0)));
        assert!(is_signal_arg("", ArgAt::Named("timeoutsignal")));
        assert!(!is_signal_arg("", ArgAt::Named("maxtime")));
        assert_eq!(
            signal_function("doutput"),
            Some(("DOutput", &[SignalKind::Do][..]))
        );
        assert_eq!(signal_function("offs"), None);
        assert_eq!(
            wrong_signal_kind("Set/Reset", "diPart", SignalKind::Di, &[SignalKind::Do]),
            "Set/Reset cannot use diPart: it is a digital input (signaldi), and a program \
             cannot write an input; Set/Reset takes a digital output (signaldo)"
        );
    }

    #[test]
    fn errnum_and_dionum_are_num_aliases() {
        assert!(num_alias("errnum"));
        assert!(num_alias("dionum"));
        assert!(num_alias("intnum"));
        assert!(!num_alias("num"));
        assert!(!num_alias("robtarget"));
    }

    #[test]
    fn bookerrno_messages() {
        assert_eq!(
            bookerrno_not_minus_one(0.0),
            "BookErrNo needs an errnum variable that holds -1 (it holds 0); declare it as VAR \
             errnum name := -1"
        );
        assert_eq!(tpwrite_log_line("a=1"), "TPWrite: a=1");
    }
}
