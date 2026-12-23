//! What can go wrong between OpenStation and a controller, each as a
//! message a person can act on: what happened, in the controller's own
//! words where it gave any, and what to check next.
//!
//! The texts are part of the crate's contract: the end-to-end tests of the
//! Real mode compare them exactly.

use std::fmt;
use std::time::Duration;

use crate::xhtml::Status;

/// The operating mode a controller reports at `/rw/panel/opmode`.
///
/// The values are the manual's list, "{INIT | AUTO_CH | MANF_CH | MANR |
/// MANF | AUTO | UNDEF}" (Application manual - Robot Web Services,
/// 3HAC050973-001 rev M, page `panel_opmode_get_page`). It lives beside
/// the errors because a refusal names the mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpMode {
    /// `INIT`: "State init".
    Init,
    /// `AUTO_CH`: "State change request for automatic mode".
    AutoCh,
    /// `MANF_CH`: "State change request for manual mode & full speed".
    ManFCh,
    /// `MANR`: "State manual mode & reduced speed".
    ManR,
    /// `MANF`: "State manual mode & full speed".
    ManF,
    /// `AUTO`: "State automatic mode".
    Auto,
    /// `UNDEF`: "Undefined".
    Undef,
    /// A value the manual does not list, kept as the controller sent it.
    Unknown(String),
}

impl OpMode {
    /// The mode for the controller's word. A word the manual does not list
    /// becomes [`OpMode::Unknown`], never an error.
    #[must_use]
    pub fn from_wire(text: &str) -> Self {
        match text {
            "INIT" => Self::Init,
            "AUTO_CH" => Self::AutoCh,
            "MANF_CH" => Self::ManFCh,
            "MANR" => Self::ManR,
            "MANF" => Self::ManF,
            "AUTO" => Self::Auto,
            "UNDEF" => Self::Undef,
            other => Self::Unknown(tidy(other, 40).unwrap_or_default()),
        }
    }

    /// The controller's word for the mode.
    #[must_use]
    pub fn as_wire(&self) -> &str {
        match self {
            Self::Init => "INIT",
            Self::AutoCh => "AUTO_CH",
            Self::ManFCh => "MANF_CH",
            Self::ManR => "MANR",
            Self::ManF => "MANF",
            Self::Auto => "AUTO",
            Self::Undef => "UNDEF",
            Self::Unknown(text) => text,
        }
    }

    /// Manual mode, reduced or full speed (`MANR`, `MANF`).
    #[must_use]
    pub fn is_manual(&self) -> bool {
        matches!(self, Self::ManR | Self::ManF)
    }
}

impl fmt::Display for OpMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_wire())
    }
}

/// The controller state (the motors) reported at `/rw/panel/ctrlstate`.
///
/// The values are the manual's list, "{init | motoron | motoroff |
/// guardstop | emergencystop | emergencystopreset | sysfail}"
/// (3HAC050973-001 rev M, page `panel_ctrlstate_get_page`). The variants
/// are documented by their words only: what each state means on the
/// controller is not taken from that page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CtrlState {
    /// `init`.
    Init,
    /// `motoron`.
    MotorOn,
    /// `motoroff`.
    MotorOff,
    /// `guardstop`.
    GuardStop,
    /// `emergencystop`.
    EmergencyStop,
    /// `emergencystopreset`.
    EmergencyStopReset,
    /// `sysfail`.
    SysFail,
    /// A value the manual does not list, kept as the controller sent it.
    Unknown(String),
}

impl CtrlState {
    /// The state for the controller's word. A word the manual does not
    /// list becomes [`CtrlState::Unknown`], never an error.
    #[must_use]
    pub fn from_wire(text: &str) -> Self {
        match text {
            "init" => Self::Init,
            "motoron" => Self::MotorOn,
            "motoroff" => Self::MotorOff,
            "guardstop" => Self::GuardStop,
            "emergencystop" => Self::EmergencyStop,
            "emergencystopreset" => Self::EmergencyStopReset,
            "sysfail" => Self::SysFail,
            other => Self::Unknown(tidy(other, 40).unwrap_or_default()),
        }
    }

    /// The controller's word for the state.
    #[must_use]
    pub fn as_wire(&self) -> &str {
        match self {
            Self::Init => "init",
            Self::MotorOn => "motoron",
            Self::MotorOff => "motoroff",
            Self::GuardStop => "guardstop",
            Self::EmergencyStop => "emergencystop",
            Self::EmergencyStopReset => "emergencystopreset",
            Self::SysFail => "sysfail",
            Self::Unknown(text) => text,
        }
    }
}

impl fmt::Display for CtrlState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_wire())
    }
}

/// What OpenStation was asking for when the controller refused; it picks
/// the wording of [`RwsError::Controller`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doing {
    /// Loading `module` into the RAPID task `task`.
    LoadModule {
        /// The module's name.
        module: String,
        /// The task's name.
        task: String,
    },
    /// Anything else, as words that finish "The controller refused ...":
    /// `to start the program`, `the mastership request`.
    Request(String),
}

/// A precondition of OpenStation's own that stopped a request before it
/// was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAllowed {
    /// Start asked for while the controller is not in automatic mode.
    ManualMode(OpMode),
    /// Start asked for while the motors are not on.
    MotorsOff(CtrlState),
    /// A program is running, and the request needs it stopped.
    Running,
    /// The program text has a character the controller cannot store; the
    /// place is counted from 1.
    NotLatin1 {
        /// Line of the character.
        line: usize,
        /// Column of the character.
        col: usize,
    },
    /// The request body would be larger than Robot Web Services accepts;
    /// the size is in bytes.
    TooLarge(usize),
    /// Another reason a request was held back before anything went out,
    /// as a whole sentence that starts "Not sent:". It is shown as it is.
    NotSent(String),
}

impl fmt::Display for NotAllowed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ManualMode(mode) => {
                let manual = if mode.is_manual() { " (manual)" } else { "" };
                write!(
                    f,
                    "Start refused: the controller is in {mode}{manual}. OpenStation starts a \
                     real controller only in automatic mode."
                )
            }
            Self::MotorsOff(state) => write!(
                f,
                "Start refused: the motors are off ({state}). Turn the motors on first."
            ),
            Self::Running => f.write_str(
                "Refused: a program is running on the controller. Stop it first, then try again.",
            ),
            Self::NotLatin1 { line, col } => write!(
                f,
                "Upload refused: line {line}, column {col} has a character outside ISO Latin-1, \
                 which the controller cannot store. Replace it and send the program again."
            ),
            Self::TooLarge(bytes) => write!(
                f,
                "Not sent: {bytes} bytes is more than Robot Web Services accepts in one \
                 request. Send a smaller file, or split the module."
            ),
            Self::NotSent(why) => f.write_str(why),
        }
    }
}

/// An error of the Robot Web Services client. `Display` is the message for
/// the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RwsError {
    /// Nothing accepted the connection (refused or unreachable).
    Refused {
        /// The address as `host:port`.
        addr: String,
        /// The system's reason, as a short phrase.
        detail: String,
    },
    /// The controller did not answer in time.
    Timeout {
        /// The address as `host:port`.
        addr: String,
        /// What was going on, as words that finish "while ...":
        /// `connecting`, `starting the program`.
        doing: &'static str,
        /// How long OpenStation waited.
        after: Duration,
    },
    /// The controller answered 401 to the user name and password.
    Auth {
        /// The address as `host:port`.
        addr: String,
    },
    /// The host name has only IPv6 addresses, which RobotWare does not
    /// serve.
    Ipv6Only {
        /// The host name that was looked up.
        host: String,
    },
    /// The controller has no free session (HTTP 503).
    SessionLimit {
        /// The address as `host:port`.
        addr: String,
    },
    /// The controller refused a request (an answer outside 2xx).
    Controller {
        /// The HTTP status.
        status: u16,
        /// The request path, with its query.
        path: String,
        /// What was asked for. Boxed to keep the error small enough to
        /// return by value.
        doing: Box<Doing>,
        /// The controller's return code, when the answer carried one.
        code: Option<i64>,
        /// The code's name, when known.
        name: Option<&'static str>,
        /// The code's description, when known.
        description: Option<String>,
        /// The controller's own message text.
        msg: Option<String>,
    },
    /// A precondition of OpenStation's own stopped the request.
    NotAllowed {
        /// Which one.
        reason: NotAllowed,
    },
    /// The answer was not what Robot Web Services documents. The text is a
    /// whole sentence that says what was wrong.
    Protocol(String),
    /// The secure connection could not be set up. The text says why.
    Tls(String),
    /// The user cancelled.
    Cancelled,
    /// OpenStation's network guard refused the connection; `why` is the
    /// guard's own sentence and is shown as it is.
    Denied {
        /// The guard's sentence.
        why: String,
    },
}

impl RwsError {
    /// The refusal for a controller answer outside 2xx: the return code
    /// and message come from the answer's status block, the code's name
    /// and description from the built-in table ([`retcode`]).
    ///
    /// The controller's message is network input: control characters are
    /// taken out and a very long text is cut.
    #[must_use]
    pub fn controller(
        status: u16,
        path: impl Into<String>,
        doing: Doing,
        answer: Option<&Status>,
    ) -> Self {
        let code = answer.and_then(|s| s.code);
        let known = code.and_then(retcode);
        Self::Controller {
            status,
            path: path.into(),
            doing: Box::new(doing),
            code,
            name: known.map(|r| r.name),
            description: known.map(|r| r.description.to_string()),
            msg: answer
                .and_then(|s| s.msg.as_deref())
                .and_then(|m| tidy(m, 600)),
        }
    }
}

impl fmt::Display for RwsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused { addr, detail } => {
                write!(f, "Nothing answers at {addr}: {detail}. Check the address ")?;
                match port_of(addr) {
                    Some(port) => write!(
                        f,
                        "and that Robot Web Services is reachable on port {port}."
                    ),
                    None => f.write_str("and that Robot Web Services is reachable there."),
                }
            }
            Self::Timeout { addr, doing, after } => write!(
                f,
                "The controller at {addr} did not answer within {} while {doing}. Check the \
                 address, the cable and that the controller is on, then try again.",
                wait_text(*after)
            ),
            Self::Auth { addr } => write!(
                f,
                "The controller at {addr} refused the user name or password (HTTP 401). Check \
                 the user and password in the controller's user list (UAS) and connect again."
            ),
            Self::Ipv6Only { host } => write!(
                f,
                "{host} has only IPv6 addresses, and Robot Web Services does not answer over \
                 IPv6. Enter the controller's IPv4 address instead."
            ),
            Self::SessionLimit { .. } => f.write_str(
                "The controller has no free Robot Web Services session (HTTP 503). Close other \
                 RWS clients or wait 5 minutes for idle sessions to end.",
            ),
            Self::Controller {
                status,
                path,
                doing,
                code,
                name,
                description,
                msg,
            } => {
                let code_text = match (name, code) {
                    (Some(name), Some(code)) => Some(format!("{name} ({code})")),
                    (None, Some(code)) => Some(format!("code {code}")),
                    (Some(name), None) => Some((*name).to_string()),
                    (None, None) => None,
                };
                if let Some(file) = uploaded_file(path) {
                    write!(f, "The controller refused the file {file} (HTTP {status}")?;
                    if let Some(code_text) = &code_text {
                        write!(f, ", {code_text}")?;
                    }
                    f.write_str(").")?;
                } else {
                    match doing.as_ref() {
                        Doing::LoadModule { module, task } => {
                            write!(
                                f,
                                "The controller refused to load module {module} into {task}"
                            )?;
                            if code_text.is_none() && description.is_none() {
                                write!(f, " (HTTP {status})")?;
                            }
                        }
                        Doing::Request(what) => {
                            write!(f, "The controller refused {what} (HTTP {status})")?;
                        }
                    }
                    if let Some(code_text) = &code_text {
                        write!(f, ": {code_text}")?;
                    }
                    match description {
                        Some(text) if text.ends_with(['.', '!', '?']) => write!(f, ": {text}")?,
                        Some(text) => write!(f, ": {text}.")?,
                        None => f.write_str(".")?,
                    }
                }
                if let Some(msg) = msg {
                    write!(f, " Controller says: {msg}")?;
                }
                Ok(())
            }
            Self::NotAllowed { reason } => fmt::Display::fmt(reason, f),
            Self::Protocol(what) => write!(f, "Unexpected answer from the controller: {what}"),
            Self::Tls(why) => write!(f, "The secure connection to the controller failed: {why}"),
            Self::Cancelled => f.write_str("Cancelled before the controller finished."),
            Self::Denied { why } => f.write_str(why),
        }
    }
}

impl std::error::Error for RwsError {}

/// The port of a `host:port` address, when it has one.
fn port_of(addr: &str) -> Option<&str> {
    let (_, port) = addr.rsplit_once(':')?;
    let is_port = !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit());
    is_port.then_some(port)
}

/// A wait with its unit, so that a short one never reads as zero: `10 s`
/// for whole seconds, `1.5 s` (one decimal) for other waits of a second or
/// more, `500 ms` (whole milliseconds) under a second, and `less than 1 ms`
/// under a millisecond.
fn wait_text(wait: Duration) -> String {
    if wait.subsec_nanos() == 0 {
        format!("{} s", wait.as_secs())
    } else if wait.as_secs() >= 1 {
        format!("{:.1} s", wait.as_secs_f64())
    } else if wait.subsec_millis() >= 1 {
        format!("{} ms", wait.subsec_millis())
    } else {
        "less than 1 ms".to_string()
    }
}

/// The file name of a file-service path (`/fileservice/$home/a.mod` gives
/// `a.mod`); `None` for any other path.
fn uploaded_file(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/fileservice/")?;
    let rest = rest.split_once('?').map_or(rest, |(before, _)| before);
    let file = rest.rsplit_once('/').map_or(rest, |(_, file)| file);
    (!file.is_empty()).then_some(file)
}

/// Text from the network made safe to show: control characters become
/// spaces, runs of white space become one space, the ends are trimmed, and
/// more than `max` characters are cut with "...". `None` when nothing is
/// left.
pub(crate) fn tidy(text: &str, max: usize) -> Option<String> {
    let mut out = String::new();
    let mut count = 0;
    for word in text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count >= max {
                out.truncate(out.trim_end().len());
                out.push_str("...");
                return Some(out);
            }
            out.push(c);
            count += 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

// ---- Return codes -----------------------------------------------------------

/// A controller return code with its name and description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetCode {
    /// The number the controller sends in `<span class="code">`.
    pub code: i64,
    /// The manual's name for it.
    pub name: &'static str,
    /// The manual's description of it.
    pub description: &'static str,
}

/// "Success."
pub const SYS_CTRL_S_OK: i64 = 294_912;
/// "The operation is pending."
pub const SYS_CTRL_S_PENDING: i64 = 294_914;
/// "The operation is granted."
pub const SYS_CTRL_S_GRANTED: i64 = 294_915;
/// "Operation completed but with syntax error(s)." A success code.
pub const SYS_CTRL_S_RAPID_SYNTAX_ERROR: i64 = 299_008;
/// "The resource is not held by caller."
pub const SYS_CTRL_E_RESOURCE_NOT_HELD: i64 = -1_073_445_880;
/// "An argument specified by the client is not valid for this type of
/// operation."
pub const SYS_CTRL_E_INVALIDARG: i64 = -1_073_445_879;
/// "The max number of the requested resource has been reached."
pub const SYS_CTRL_E_MAX_LIMIT_REACHED: i64 = -1_073_445_871;
/// "No request active for the given user."
pub const SYS_CTRL_E_NO_SUCH_REQUEST: i64 = -1_073_445_870;
/// "Operation/request timed out on controller."
pub const SYS_CTRL_E_TIMEOUT: i64 = -1_073_445_869;
/// "The request was denied."
pub const SYS_CTRL_E_DENIED: i64 = -1_073_445_863;
/// "Requested resource is held by someone else."
pub const SYS_CTRL_E_RESOURCE_HELD: i64 = -1_073_445_862;
/// "The operation is not allowed in current operation mode."
pub const SYS_CTRL_E_MODE_REJECT: i64 = -1_073_445_860;
/// "The user does not have required mastership for the operation."
pub const SYS_CTRL_E_MASTER_REJECT: i64 = -1_073_445_859;
/// "Operation is illegal in current execution state."
pub const SYS_CTRL_E_EXEC_STATE: i64 = -1_073_442_809;
/// "Operation not allowed due to syntax error(s)."
pub const SYS_CTRL_E_RAPID_SYNTAX_ERROR: i64 = -1_073_442_803;
/// "Operation is only valid in manual mode."
pub const SYS_CTRL_E_NOT_MANUAL_MODE: i64 = -1_073_435_895;

/// The return codes OpenStation knows by heart: name, number and
/// description as the manual gives them (Application manual - Robot Web
/// Services, 3HAC050973-001 rev M, page `common_return_codes`). The
/// controller defines many more; those are asked for at `/rw/retcode`.
pub const RETCODES: [RetCode; 16] = [
    known(SYS_CTRL_S_OK, "SYS_CTRL_S_OK", "Success."),
    known(
        SYS_CTRL_S_PENDING,
        "SYS_CTRL_S_PENDING",
        "The operation is pending.",
    ),
    known(
        SYS_CTRL_S_GRANTED,
        "SYS_CTRL_S_GRANTED",
        "The operation is granted.",
    ),
    known(
        SYS_CTRL_S_RAPID_SYNTAX_ERROR,
        "SYS_CTRL_S_RAPID_SYNTAX_ERROR",
        "Operation completed but with syntax error(s).",
    ),
    known(
        SYS_CTRL_E_RESOURCE_NOT_HELD,
        "SYS_CTRL_E_RESOURCE_NOT_HELD",
        "The resource is not held by caller.",
    ),
    known(
        SYS_CTRL_E_INVALIDARG,
        "SYS_CTRL_E_INVALIDARG",
        "An argument specified by the client is not valid for this type of operation.",
    ),
    known(
        SYS_CTRL_E_MAX_LIMIT_REACHED,
        "SYS_CTRL_E_MAX_LIMIT_REACHED",
        "The max number of the requested resource has been reached.",
    ),
    known(
        SYS_CTRL_E_NO_SUCH_REQUEST,
        "SYS_CTRL_E_NO_SUCH_REQUEST",
        "No request active for the given user.",
    ),
    known(
        SYS_CTRL_E_TIMEOUT,
        "SYS_CTRL_E_TIMEOUT",
        "Operation/request timed out on controller.",
    ),
    known(
        SYS_CTRL_E_DENIED,
        "SYS_CTRL_E_DENIED",
        "The request was denied.",
    ),
    known(
        SYS_CTRL_E_RESOURCE_HELD,
        "SYS_CTRL_E_RESOURCE_HELD",
        "Requested resource is held by someone else.",
    ),
    known(
        SYS_CTRL_E_MODE_REJECT,
        "SYS_CTRL_E_MODE_REJECT",
        "The operation is not allowed in current operation mode. For example, a remote user \
         may not be allowed to perform the operation in manual mode.",
    ),
    known(
        SYS_CTRL_E_MASTER_REJECT,
        "SYS_CTRL_E_MASTER_REJECT",
        "The user does not have required mastership for the operation.",
    ),
    known(
        SYS_CTRL_E_EXEC_STATE,
        "SYS_CTRL_E_EXEC_STATE",
        "Operation is illegal in current execution state.",
    ),
    known(
        SYS_CTRL_E_RAPID_SYNTAX_ERROR,
        "SYS_CTRL_E_RAPID_SYNTAX_ERROR",
        "Operation not allowed due to syntax error(s).",
    ),
    known(
        SYS_CTRL_E_NOT_MANUAL_MODE,
        "SYS_CTRL_E_NOT_MANUAL_MODE",
        "Operation is only valid in manual mode.",
    ),
];

const fn known(code: i64, name: &'static str, description: &'static str) -> RetCode {
    RetCode {
        code,
        name,
        description,
    }
}

/// The built-in entry for a return code; `None` for a code that is not in
/// [`RETCODES`].
#[must_use]
pub fn retcode(code: i64) -> Option<&'static RetCode> {
    RETCODES.iter().find(|r| r.code == code)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn refusal(status: u16, path: &str, doing: Doing, code: Option<i64>, msg: &str) -> RwsError {
        let answer = Status {
            code,
            msg: (!msg.is_empty()).then(|| msg.to_string()),
        };
        RwsError::controller(status, path, doing, Some(&answer))
    }

    fn load(module: &str, task: &str) -> Doing {
        Doing::LoadModule {
            module: module.to_string(),
            task: task.to_string(),
        }
    }

    fn request(what: &str) -> Doing {
        Doing::Request(what.to_string())
    }

    /// Every message, letter for letter. The Real mode's end-to-end tests
    /// compare the same texts.
    #[test]
    fn error_messages_exact() {
        let addr = "192.168.125.1:80".to_string();
        let cases: Vec<(RwsError, &str)> = vec![
            (
                RwsError::Auth { addr: addr.clone() },
                "The controller at 192.168.125.1:80 refused the user name or password (HTTP \
                 401). Check the user and password in the controller's user list (UAS) and \
                 connect again.",
            ),
            (
                RwsError::Timeout {
                    addr: addr.clone(),
                    doing: "starting the program",
                    after: Duration::from_secs(10),
                },
                "The controller at 192.168.125.1:80 did not answer within 10 s while starting \
                 the program. Check the address, the cable and that the controller is on, then \
                 try again.",
            ),
            (
                RwsError::Timeout {
                    addr: addr.clone(),
                    doing: "connecting",
                    after: Duration::from_millis(1500),
                },
                "The controller at 192.168.125.1:80 did not answer within 1.5 s while \
                 connecting. Check the address, the cable and that the controller is on, then \
                 try again.",
            ),
            // A wait under a second is in milliseconds, never "0 s".
            (
                RwsError::Timeout {
                    addr: addr.clone(),
                    doing: "connecting",
                    after: Duration::from_millis(30),
                },
                "The controller at 192.168.125.1:80 did not answer within 30 ms while \
                 connecting. Check the address, the cable and that the controller is on, then \
                 try again.",
            ),
            (
                RwsError::Timeout {
                    addr: addr.clone(),
                    doing: "connecting",
                    after: Duration::from_micros(500),
                },
                "The controller at 192.168.125.1:80 did not answer within less than 1 ms while \
                 connecting. Check the address, the cable and that the controller is on, then \
                 try again.",
            ),
            (
                RwsError::Refused {
                    addr: addr.clone(),
                    detail: "the connection was refused".to_string(),
                },
                "Nothing answers at 192.168.125.1:80: the connection was refused. Check the \
                 address and that Robot Web Services is reachable on port 80.",
            ),
            (
                RwsError::Refused {
                    addr: "robot.local".to_string(),
                    detail: "the name is not known".to_string(),
                },
                "Nothing answers at robot.local: the name is not known. Check the address and \
                 that Robot Web Services is reachable there.",
            ),
            (
                RwsError::SessionLimit { addr: addr.clone() },
                "The controller has no free Robot Web Services session (HTTP 503). Close other \
                 RWS clients or wait 5 minutes for idle sessions to end.",
            ),
            (
                RwsError::Ipv6Only {
                    host: "robot.local".to_string(),
                },
                "robot.local has only IPv6 addresses, and Robot Web Services does not answer \
                 over IPv6. Enter the controller's IPv4 address instead.",
            ),
            // A refused upload: the path decides the wording.
            (
                refusal(
                    403,
                    "/fileservice/$home/Station.mod",
                    request("to store a file"),
                    Some(SYS_CTRL_E_INVALIDARG),
                    "fileservice: write failed (mock)",
                ),
                "The controller refused the file Station.mod (HTTP 403, SYS_CTRL_E_INVALIDARG \
                 (-1073445879)). Controller says: fileservice: write failed (mock)",
            ),
            (
                refusal(
                    404,
                    "/fileservice/$home/Station.mod",
                    request("to store a file"),
                    None,
                    "",
                ),
                "The controller refused the file Station.mod (HTTP 404).",
            ),
            // A refused load.
            (
                refusal(
                    400,
                    "/rw/rapid/tasks/T_ROB1?action=loadmod",
                    load("Station", "T_ROB1"),
                    Some(SYS_CTRL_E_RAPID_SYNTAX_ERROR),
                    "rapid load: syntax error in module (mock)",
                ),
                "The controller refused to load module Station into T_ROB1: \
                 SYS_CTRL_E_RAPID_SYNTAX_ERROR (-1073442803): Operation not allowed due to \
                 syntax error(s). Controller says: rapid load: syntax error in module (mock)",
            ),
            (
                refusal(
                    403,
                    "/rw/rapid/tasks/T_ROB1?action=loadmod",
                    load("Station", "T_ROB1"),
                    None,
                    "",
                ),
                "The controller refused to load module Station into T_ROB1 (HTTP 403).",
            ),
            // Any other refusal, with every part, then with parts missing.
            (
                refusal(
                    403,
                    "/rw/mastership/rapid?action=request",
                    request("the mastership request"),
                    Some(SYS_CTRL_E_RESOURCE_HELD),
                    "mastership held (mock)",
                ),
                "The controller refused the mastership request (HTTP 403): \
                 SYS_CTRL_E_RESOURCE_HELD (-1073445862): Requested resource is held by someone \
                 else. Controller says: mastership held (mock)",
            ),
            (
                refusal(
                    400,
                    "/rw/rapid/execution?action=start",
                    request("to start the program"),
                    Some(-1_073_445_000),
                    "",
                ),
                "The controller refused to start the program (HTTP 400): code -1073445000.",
            ),
            (
                RwsError::controller(
                    500,
                    "/rw/rapid/execution?action=start",
                    request("to start the program"),
                    None,
                ),
                "The controller refused to start the program (HTTP 500).",
            ),
            (
                RwsError::NotAllowed {
                    reason: NotAllowed::ManualMode(OpMode::ManR),
                },
                "Start refused: the controller is in MANR (manual). OpenStation starts a real \
                 controller only in automatic mode.",
            ),
            (
                RwsError::NotAllowed {
                    reason: NotAllowed::ManualMode(OpMode::AutoCh),
                },
                "Start refused: the controller is in AUTO_CH. OpenStation starts a real \
                 controller only in automatic mode.",
            ),
            (
                RwsError::NotAllowed {
                    reason: NotAllowed::MotorsOff(CtrlState::GuardStop),
                },
                "Start refused: the motors are off (guardstop). Turn the motors on first.",
            ),
            (
                RwsError::NotAllowed {
                    reason: NotAllowed::Running,
                },
                "Refused: a program is running on the controller. Stop it first, then try again.",
            ),
            (
                RwsError::NotAllowed {
                    reason: NotAllowed::NotLatin1 { line: 12, col: 7 },
                },
                "Upload refused: line 12, column 7 has a character outside ISO Latin-1, which \
                 the controller cannot store. Replace it and send the program again.",
            ),
            (
                RwsError::NotAllowed {
                    reason: NotAllowed::TooLarge(120_000),
                },
                "Not sent: 120000 bytes is more than Robot Web Services accepts in one request. \
                 Send a smaller file, or split the module.",
            ),
            (
                RwsError::NotAllowed {
                    reason: NotAllowed::NotSent(
                        "Not sent: the address is plain http, and OpenStation sends a user name \
                         and password by Basic sign-in only over https."
                            .to_string(),
                    ),
                },
                "Not sent: the address is plain http, and OpenStation sends a user name and \
                 password by Basic sign-in only over https.",
            ),
            (
                RwsError::Protocol("the document stops in the middle of a tag.".to_string()),
                "Unexpected answer from the controller: the document stops in the middle of a \
                 tag.",
            ),
            (
                RwsError::Tls("the certificate changed since the last connection.".to_string()),
                "The secure connection to the controller failed: the certificate changed since \
                 the last connection.",
            ),
            (
                RwsError::Cancelled,
                "Cancelled before the controller finished.",
            ),
            (
                RwsError::Denied {
                    why: "The network is off for controllers until you connect to one.".to_string(),
                },
                "The network is off for controllers until you connect to one.",
            ),
        ];
        for (error, want) in cases {
            assert_eq!(error.to_string(), want);
        }
    }

    /// The manual's own error answer (rev M, index, "Error handling"): a
    /// request for a signal that does not exist, HTTP 400.
    #[test]
    fn documented_error_answer_becomes_a_message() {
        let body = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml">    <head>        <title>rw</title>        <base href="http://localhost//"/>    </head>    <body>        <div class="status">            <span class="code">-1073445879</span>            <span class="msg">rws_resource_iosystem.cpp[645] ERROR: rws_component_iosystem.cpp[113]: code: 0xc0048409 eio_signal_open_by_name failed with status = -60;  code:-1073445879 icode:-1</span>        </div>    </body></html>"#;
        let doc = crate::xhtml::parse(body.as_bytes()).unwrap();
        let error = RwsError::controller(
            400,
            "/rw/iosystem/signals/Virtual/DUNIT/sig1",
            request("to read signal sig1"),
            doc.status.as_ref(),
        );
        assert_eq!(
            error.to_string(),
            "The controller refused to read signal sig1 (HTTP 400): SYS_CTRL_E_INVALIDARG \
             (-1073445879): An argument specified by the client is not valid for this type of \
             operation. Controller says: rws_resource_iosystem.cpp[645] ERROR: \
             rws_component_iosystem.cpp[113]: code: 0xc0048409 eio_signal_open_by_name failed \
             with status = -60; code:-1073445879 icode:-1"
        );
        let RwsError::Controller { code, name, .. } = error else {
            panic!("not a controller refusal");
        };
        assert_eq!(code, Some(SYS_CTRL_E_INVALIDARG));
        assert_eq!(name, Some("SYS_CTRL_E_INVALIDARG"));
    }

    /// The controller's text is network input: line breaks and control
    /// characters cannot reach the message, and it cannot be endless.
    #[test]
    fn controller_text_is_tidied() {
        let error = refusal(
            400,
            "/rw/panel/speedratio?action=setspeedratio",
            request("the speed change"),
            None,
            "  first line\r\n\tsecond\u{0}\u{1b}[31m line  ",
        );
        assert_eq!(
            error.to_string(),
            "The controller refused the speed change (HTTP 400). Controller says: first line \
             second [31m line"
        );
        let long = "word ".repeat(1000);
        let RwsError::Controller { msg: Some(msg), .. } =
            refusal(400, "/x", request("x"), None, &long)
        else {
            panic!("no message");
        };
        assert_eq!(msg.chars().count(), 599 + 3);
        assert!(msg.starts_with("word word "));
        assert!(msg.ends_with("word..."));
        // A message of white space only is no message.
        let RwsError::Controller { msg, .. } = refusal(400, "/x", request("x"), None, " \r\n ")
        else {
            panic!("not a controller refusal");
        };
        assert_eq!(msg, None);
    }

    /// Name, number and description of every built-in code, as the manual
    /// lists them (rev M, `common_return_codes`).
    #[test]
    fn retcode_table_matches_the_manual() {
        let manual: [(&str, i64, &str); 16] = [
            ("SYS_CTRL_S_OK", 294912, "Success."),
            ("SYS_CTRL_S_PENDING", 294914, "The operation is pending."),
            ("SYS_CTRL_S_GRANTED", 294915, "The operation is granted."),
            (
                "SYS_CTRL_S_RAPID_SYNTAX_ERROR",
                299008,
                "Operation completed but with syntax error(s).",
            ),
            (
                "SYS_CTRL_E_RESOURCE_NOT_HELD",
                -1073445880,
                "The resource is not held by caller.",
            ),
            (
                "SYS_CTRL_E_INVALIDARG",
                -1073445879,
                "An argument specified by the client is not valid for this type of operation.",
            ),
            (
                "SYS_CTRL_E_MAX_LIMIT_REACHED",
                -1073445871,
                "The max number of the requested resource has been reached.",
            ),
            (
                "SYS_CTRL_E_NO_SUCH_REQUEST",
                -1073445870,
                "No request active for the given user.",
            ),
            (
                "SYS_CTRL_E_TIMEOUT",
                -1073445869,
                "Operation/request timed out on controller.",
            ),
            ("SYS_CTRL_E_DENIED", -1073445863, "The request was denied."),
            (
                "SYS_CTRL_E_RESOURCE_HELD",
                -1073445862,
                "Requested resource is held by someone else.",
            ),
            (
                "SYS_CTRL_E_MODE_REJECT",
                -1073445860,
                "The operation is not allowed in current operation mode. For example, a remote \
                 user may not be allowed to perform the operation in manual mode.",
            ),
            (
                "SYS_CTRL_E_MASTER_REJECT",
                -1073445859,
                "The user does not have required mastership for the operation.",
            ),
            (
                "SYS_CTRL_E_EXEC_STATE",
                -1073442809,
                "Operation is illegal in current execution state.",
            ),
            (
                "SYS_CTRL_E_RAPID_SYNTAX_ERROR",
                -1073442803,
                "Operation not allowed due to syntax error(s).",
            ),
            (
                "SYS_CTRL_E_NOT_MANUAL_MODE",
                -1073435895,
                "Operation is only valid in manual mode.",
            ),
        ];
        assert_eq!(RETCODES.len(), manual.len());
        for (name, code, description) in manual {
            let entry = retcode(code).unwrap_or_else(|| panic!("{name} is missing"));
            assert_eq!(entry.name, name);
            assert_eq!(entry.description, description);
            // The error codes are 0xC004xxxx HRESULT-style values: bit 31
            // set, so negative as a signed 32-bit number.
            assert_eq!(code < 0, name.starts_with("SYS_CTRL_E_"), "{name}");
            assert!(i32::try_from(code).is_ok(), "{name}");
        }
        assert_eq!(retcode(0), None);
        assert_eq!(retcode(-1), None);
    }

    /// The manual's value lists read both ways; anything else is kept as
    /// `Unknown`, tidied.
    #[test]
    fn panel_words_read_both_ways() {
        for word in [
            "INIT", "AUTO_CH", "MANF_CH", "MANR", "MANF", "AUTO", "UNDEF",
        ] {
            let mode = OpMode::from_wire(word);
            assert!(!matches!(mode, OpMode::Unknown(_)), "{word}");
            assert_eq!(mode.as_wire(), word);
            assert_eq!(mode.is_manual(), word == "MANR" || word == "MANF");
        }
        for word in [
            "init",
            "motoron",
            "motoroff",
            "guardstop",
            "emergencystop",
            "emergencystopreset",
            "sysfail",
        ] {
            let state = CtrlState::from_wire(word);
            assert!(!matches!(state, CtrlState::Unknown(_)), "{word}");
            assert_eq!(state.as_wire(), word);
        }
        // Exact values only: another case is not the documented word.
        assert_eq!(
            OpMode::from_wire("auto"),
            OpMode::Unknown("auto".to_string())
        );
        assert_eq!(
            CtrlState::from_wire("MotorOn\r\n"),
            CtrlState::Unknown("MotorOn".to_string())
        );
        assert!(!OpMode::from_wire("auto").is_manual());
    }
}
