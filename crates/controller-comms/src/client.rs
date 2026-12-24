//! The typed Robot Web Services client: one function for each thing
//! OpenStation asks of a controller.
//!
//! [`Rws`] is one signed-in session over one connection. Each function
//! names the page of the manual it follows (Application manual - Robot Web
//! Services, 3HAC050973-001 rev M, released with RobotWare 6.16; the facts
//! are listed in `docs/plan/m6-rws.md`), and three rules hold for all of
//! them:
//!
//! - **What goes out is checked first.** A task, module or routine name, a
//!   file name, a signal's place, a speed: each is refused with a sentence
//!   that says what is wrong, before anything is sent.
//! - **What comes back is network input.** A value outside what the manual
//!   documents is an error that names it ([`RwsError::Protocol`]); a word
//!   the manual does not list is kept as `Unknown`, never guessed at.
//! - **A refusal is the controller's own words.** An answer outside 2xx
//!   becomes [`RwsError::Controller`] with the return code, its name and
//!   description, and the controller's message.
//!
//! Requests are kept 50 ms apart, as the manual recommends; a stop is the
//! one request that never waits for that.
//!
//! Nothing here has been run against a controller: the tests use the mock
//! of this crate, which follows the manual's documents.

use std::collections::HashMap;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::cookies::CookieJar;
use crate::dialect::{Address, Dialect, Domain};
use crate::digest::{Secret, Session};
use crate::error::{
    CtrlState, Doing, NotAllowed, OpMode, RwsError, SYS_CTRL_E_DENIED, SYS_CTRL_E_MASTER_REJECT,
    SYS_CTRL_E_NO_SUCH_REQUEST, SYS_CTRL_E_RESOURCE_NOT_HELD, SYS_CTRL_S_GRANTED,
    SYS_CTRL_S_PENDING, tidy,
};
use crate::form;
use crate::http::{Request, Response, Transport, TransportError};
use crate::xhtml::{self, Doc, Item, Status};

// ---- Limits and times ----------------------------------------------------------

/// The time each phase of a request gets unless [`Config::timeout`] names
/// another.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// The shortest time between two requests: "it is recommended to make API
/// request at an interval of 50ms or maximum 20 requests per second" (rev
/// M, index, "System Level Specification").
pub const MIN_INTERVAL: Duration = Duration::from_millis(50);

/// [`Rws::keepalive_if_idle`] asks once the session was quiet this long.
/// The manual recommends a request every 30 seconds to see that a
/// connection is alive, and a session is removed after five minutes
/// without one (rev M, index); 20 seconds stays inside both.
pub const KEEPALIVE_AFTER: Duration = Duration::from_secs(20);

/// How often a pending request for remote access in manual mode is
/// polled: "After 10 seconds, if this resource is not called then the
/// request made for RMMP will be automatically removed" (page
/// `user_rmmp_poll_page`), so every 2 seconds keeps it alive.
pub const RMMP_POLL_EVERY: Duration = Duration::from_secs(2);

/// How long OpenStation waits for the person at the FlexPendant to answer
/// a request for remote access. An OpenStation limit.
pub const RMMP_LIMIT: Duration = Duration::from_secs(120);

/// A form body must be smaller than this: "RWS supports less then 100KB
/// data as input parameter, except file operation" (rev M, index).
// ASSUMPTION: KB and MB in the manual's limits are read as 1000 and
// 1 000 000 bytes, the smaller reading, so that a body OpenStation sends
// is inside the limit either way.
pub const MAX_FORM_BYTES: usize = 100_000;

/// A file must be smaller than this: "Maximum supported file size is less
/// than 800MB" (page `fs_file_upload_page`).
pub const MAX_UPLOAD_BYTES: usize = 800_000_000;

/// The longest task, module or routine name OpenStation sends. An
/// OpenStation guard, not a RAPID rule.
pub const MAX_NAME: usize = 64;

/// "For high priority subscription, the limit is 64 resources" (rev M,
/// index, "Subscriptions").
pub const MAX_HIGH_PRIORITY: usize = 64;

/// The most resources of one subscription. An OpenStation guard.
const MAX_RESOURCES: usize = 200;

/// The most pages of the signal list [`Rws::all_signals`] follows.
const MAX_SIGNAL_PAGES: usize = 500;

/// The longest value read from an answer; longer text is cut.
const MAX_VALUE: usize = 400;

/// The longest text of an event log message read; longer text is cut.
const MAX_LONG_TEXT: usize = 4000;

/// Return codes whose description was asked for and is remembered.
const MAX_RETCODES: usize = 256;

/// The longest file name OpenStation sends.
const MAX_FILE_NAME: usize = 100;

/// The file name endings OpenStation sends to a controller: RAPID modules
/// and a program file.
const FILE_ENDINGS: [&str; 4] = [".mod", ".modx", ".sys", ".pgf"];

/// While waiting, the cancel flag is looked at this often.
const CANCEL_LOOK: Duration = Duration::from_millis(50);

/// The free text OpenStation registers itself with.
const CLIENT_NAME: &str = "OpenStation";

fn not_sent(why: impl fmt::Display) -> RwsError {
    RwsError::NotAllowed {
        reason: NotAllowed::NotSent(format!("Not sent: {why}")),
    }
}

fn unexpected(what: impl Into<String>) -> RwsError {
    RwsError::Protocol(what.into())
}

/// Text a caller handed in, safe to show back in a message.
fn shown(text: &str) -> String {
    tidy(text, 80).unwrap_or_default()
}

fn refused(words: &str) -> Doing {
    Doing::Request(words.to_string())
}

fn is_success(status: u16) -> bool {
    (200..300).contains(&status)
}

// ---- The clock -------------------------------------------------------------------

/// Where the client reads the time and how it waits. A test hands in its
/// own, so that 20 quiet seconds or a wait of two minutes take no time.
pub trait Clock: Send {
    /// The time now.
    fn now(&self) -> Instant;
    /// Waits for `time`.
    fn sleep(&self, time: Duration);
}

/// The system's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The transport with the manual's pace: at least [`MIN_INTERVAL`] from
/// the start of one request to the start of the next, the requests of a
/// sign-in included.
struct Paced {
    inner: Box<dyn Transport>,
    clock: Box<dyn Clock>,
    /// When the last request went out.
    last: Option<Instant>,
    /// The next requests go out at once (a stop).
    urgent: bool,
}

impl Paced {
    /// Waits until the pace lets the next request go out. A request sent
    /// right after it goes out at once.
    fn wait(&mut self) {
        if let Some(last) = self.last {
            let since = self.clock.now().saturating_duration_since(last);
            if let Some(wait) = MIN_INTERVAL.checked_sub(since).filter(|w| !w.is_zero()) {
                self.clock.sleep(wait);
            }
        }
    }
}

impl Transport for Paced {
    fn send(&mut self, req: &Request, timeout: Duration) -> Result<Response, TransportError> {
        if !self.urgent {
            self.wait();
        }
        self.last = Some(self.clock.now());
        self.inner.send(req, timeout)
    }

    fn scheme(&self) -> &'static str {
        self.inner.scheme()
    }

    fn peer_cert_sha256(&self) -> Option<[u8; 32]> {
        self.inner.peer_cert_sha256()
    }
}

// ---- What a caller hands in --------------------------------------------------------

/// How to reach a controller and who signs in.
///
/// Build it with [`Config::new`]; more settings come with later steps (a
/// certificate pin with the HTTPS session).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Config {
    /// The address as a person enters it: `192.168.125.1`,
    /// `robot.local:8080`, `http://192.168.125.1`. It is used for
    /// messages; the connection itself is the transport's.
    pub address: String,
    /// The user of the controller's user list (UAS).
    pub user: String,
    /// That user's password.
    pub password: Secret,
    /// The time each phase of a request gets ([`DEFAULT_TIMEOUT`]).
    pub timeout: Duration,
    /// The generation to speak; `None` to go by the transport's scheme
    /// and the version the controller reports.
    pub dialect: Option<Dialect>,
}

impl Config {
    /// A configuration with the default timeout and no fixed dialect.
    #[must_use]
    pub fn new(address: impl Into<String>, user: impl Into<String>, password: Secret) -> Self {
        Self {
            address: address.into(),
            user: user.into(),
            password,
            timeout: DEFAULT_TIMEOUT,
            dialect: None,
        }
    }

    /// The same configuration with another timeout.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The same configuration with the dialect fixed.
    #[must_use]
    pub fn with_dialect(mut self, dialect: Dialect) -> Self {
        self.dialect = Some(dialect);
        self
    }
}

/// A task, module, routine or mechanical unit name as OpenStation sends
/// it: ASCII letters, digits and `_`, starting with a letter, at most
/// [`MAX_NAME`] characters.
fn check_name(kind: &str, text: &str) -> Result<(), RwsError> {
    let mut chars = text.chars();
    let plain = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && text.len() <= MAX_NAME;
    if plain {
        Ok(())
    } else {
        Err(not_sent(format_args!(
            "\"{}\" is not a {kind} name. A {kind} name has letters, digits and _ only, starts \
             with a letter and has at most {MAX_NAME} characters.",
            shown(text)
        )))
    }
}

/// Free text for the controller (a user name, an application name): not
/// empty, at most [`MAX_NAME`] characters, no control character.
fn check_text(what: &str, text: &str) -> Result<(), RwsError> {
    let fits = !text.trim().is_empty()
        && text.chars().count() <= MAX_NAME
        && !text.chars().any(char::is_control);
    if fits {
        Ok(())
    } else {
        Err(not_sent(format_args!(
            "the {what} is empty, longer than {MAX_NAME} characters, or has a line break or \
             another control character."
        )))
    }
}

/// A file in the controller's home folder.
///
/// The manual writes that folder `$home` in a file path and `$HOME` in a
/// module path; OpenStation writes each as its own page does. The file
/// name has letters, digits, `_`, `-` and `.` only, starts with a letter,
/// a digit or `_`, and ends in `.mod`, `.modx`, `.sys` or `.pgf`, so it can
/// never name another folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePath {
    file: String,
}

impl RemotePath {
    /// The file `file` in the home folder.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a name outside the rule above.
    pub fn home(file: &str) -> Result<Self, RwsError> {
        let lower = file.to_ascii_lowercase();
        let has_ending = FILE_ENDINGS.iter().any(|ending| lower.ends_with(ending));
        let plain = file
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            && file
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            && file.len() <= MAX_FILE_NAME;
        if has_ending && plain {
            Ok(Self {
                file: file.to_string(),
            })
        } else {
            Err(Self::wrong(file))
        }
    }

    /// Reads `$home/<file>` or `$HOME/<file>`.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for any other folder and for a name outside
    /// the rule of [`RemotePath`].
    pub fn parse(text: &str) -> Result<Self, RwsError> {
        let file = text
            .strip_prefix("$home/")
            .or_else(|| text.strip_prefix("$HOME/"))
            .ok_or_else(|| Self::wrong(text))?;
        Self::home(file).map_err(|_| Self::wrong(text))
    }

    fn wrong(text: &str) -> RwsError {
        not_sent(format_args!(
            "\"{}\" is not a file OpenStation sends to a controller. It sends $home/<name>, \
             where the name has letters, digits, _, - and . only and ends in .mod, .modx, .sys \
             or .pgf.",
            shown(text)
        ))
    }

    /// The file name, `Station.mod`.
    #[must_use]
    pub fn file(&self) -> &str {
        &self.file
    }

    /// The file name without its ending, `Station`: the name a module
    /// file is usually called by.
    #[must_use]
    pub fn stem(&self) -> &str {
        self.file
            .rsplit_once('.')
            .map_or(self.file.as_str(), |(stem, _)| stem)
    }
}

impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "$home/{}", self.file)
    }
}

/// Where a signal is: `network/unit/name` (page `ios_signal_get_page`:
/// `/rw/iosystem/signals/{network}/{unit}/{signal}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalPath {
    network: String,
    unit: String,
    name: String,
}

impl SignalPath {
    /// The signal `name` on `unit` of `network`.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal when a part is empty, is `.` or `..`, has a
    /// `/` or a control character, or is longer than [`MAX_NAME`]
    /// characters.
    pub fn new(network: &str, unit: &str, name: &str) -> Result<Self, RwsError> {
        let plain = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part.chars().count() <= MAX_NAME
                && !part.chars().any(|c| c == '/' || c.is_control())
        };
        if plain(network) && plain(unit) && plain(name) {
            Ok(Self {
                network: network.to_string(),
                unit: unit.to_string(),
                name: name.to_string(),
            })
        } else {
            Err(Self::wrong(&format!("{network}/{unit}/{name}")))
        }
    }

    /// Reads `network/unit/name`.
    ///
    /// # Errors
    ///
    /// As [`SignalPath::new`], and when the text is not three parts.
    pub fn parse(text: &str) -> Result<Self, RwsError> {
        let mut parts = text.split('/');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(network), Some(unit), Some(name), None) => Self::new(network, unit, name),
            _ => Err(Self::wrong(text)),
        }
    }

    fn wrong(text: &str) -> RwsError {
        not_sent(format_args!(
            "\"{}\" is not the place of a signal. OpenStation addresses a signal as \
             network/unit/name, three parts without \"/\".",
            shown(text)
        ))
    }

    /// The network.
    #[must_use]
    pub fn network(&self) -> &str {
        &self.network
    }

    /// The unit (the device).
    #[must_use]
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// The signal's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for SignalPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.network, self.unit, self.name)
    }
}

/// How a started program repeats: "cycle={forever | asis | once}" (page
/// `rapid_execution_start_page`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cycle {
    /// `once`.
    Once,
    /// `forever`.
    Forever,
    /// `asis`: as the controller is set.
    AsIs,
}

impl Cycle {
    /// The controller's word.
    #[must_use]
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Forever => "forever",
            Self::AsIs => "asis",
        }
    }
}

/// How a program is stopped: "stopmode={cycle | instr | stop | qstop}
/// (default: stop)" (page `rapid_execution_stop_page`). The page lists the
/// words without saying what each does on the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopMode {
    /// `stop`, the controller's default.
    Stop,
    /// `cycle`.
    Cycle,
    /// `instr`.
    Instruction,
    /// `qstop`.
    Quick,
}

impl StopMode {
    /// The controller's word.
    #[must_use]
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Cycle => "cycle",
            Self::Instruction => "instr",
            Self::Quick => "qstop",
        }
    }
}

/// What remote access in manual mode is asked for: "privilege={modify|exec}"
/// (page `user_rmmp_grant_request_page`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Privilege {
    /// `modify`.
    Modify,
    /// `exec`.
    Exec,
}

impl Privilege {
    /// The controller's word.
    #[must_use]
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Modify => "modify",
            Self::Exec => "exec",
        }
    }
}

/// How soon a subscription's events are sent: "2 means "High", priority 1
/// means "Medium", and priority 0 means "Low"" (rev M, index,
/// "Subscriptions"). High is "applicable only for persistent RAPID
/// variables and IO signals".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// `0`: within 5 seconds.
    Low,
    /// `1`: within 200 ms.
    Medium,
    /// `2`: signals and persistent variables only.
    High,
}

impl Priority {
    /// The controller's number.
    #[must_use]
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Low => "0",
            Self::Medium => "1",
            Self::High => "2",
        }
    }
}

/// One module to send and load ([`Rws::upload_and_load`]).
#[derive(Clone, Copy)]
pub struct ModuleLoad<'a> {
    /// The RAPID task that gets the module.
    pub task: &'a str,
    /// The file in the controller's home folder the bytes are stored as.
    pub file: &'a RemotePath,
    /// The module's name, as its `MODULE` line has it: the name the
    /// task's module list must show after the load.
    pub module: &'a str,
    /// The file's content, byte for byte as the controller is to store it
    /// (a RobotWare 6 controller's text is ISO Latin-1).
    pub bytes: &'a [u8],
    /// Modules to unload first, by name.
    pub unload: &'a [String],
    /// Whether a module of the same name is replaced: the `replace` of
    /// the load request, sent as it is given. With `false`, a module of
    /// that name that is loaded and is not among `unload` is left to the
    /// controller, whose refusal is then the result.
    pub replace: bool,
}

/// What a load that worked left behind
/// ([`Rws::upload_and_load_reporting`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LoadOutcome {
    /// The controller's refusal to take the mastership of the program
    /// back after the load, when it refused. The module is loaded all the
    /// same; the mastership then stays with this session until it ends.
    pub release_refused: Option<RwsError>,
}

/// The two fields of a stop: `stopmode`, and `usetsp=normal`, the page's
/// default (page `rapid_execution_stop_page`). One place for the client
/// and for the stop that goes out on a connection of its own.
pub(crate) fn stop_fields(mode: StopMode) -> [(&'static str, &'static str); 2] {
    [("stopmode", mode.as_wire()), ("usetsp", "normal")]
}

// ---- What a controller answers -----------------------------------------------------

/// Declares the words of a value list from the manual, with an `Unknown`
/// for any other word.
macro_rules! wire_words {
    (
        $(#[$meta:meta])*
        $name:ident { $( $(#[$vmeta:meta])* $variant:ident => $word:literal ),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )+
            /// A value the manual does not list, kept as the controller
            /// sent it.
            Unknown(String),
        }

        impl $name {
            /// The value for the controller's word. A word the manual
            /// does not list becomes `Unknown`, never an error.
            #[must_use]
            pub fn from_wire(text: &str) -> Self {
                match text {
                    $( $word => Self::$variant, )+
                    other => Self::Unknown(tidy(other, 40).unwrap_or_default()),
                }
            }

            /// The controller's word for the value.
            #[must_use]
            pub fn as_wire(&self) -> &str {
                match self {
                    $( Self::$variant => $word, )+
                    Self::Unknown(text) => text,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_wire())
            }
        }
    };
}

wire_words! {
    /// Whether a program runs: "ctrlexecstate Rapid execution state
    /// {running | stopped}" (page `rapid_execution_get_page`).
    ExecState {
        /// `running`.
        Running => "running",
        /// `stopped`.
        Stopped => "stopped",
    }
}

wire_words! {
    /// The cycle a controller reports: "{ forever | asis | once | oncedone
    /// }" (page `rapid_execution_get_page`).
    ReportedCycle {
        /// `forever`.
        Forever => "forever",
        /// `asis`.
        AsIs => "asis",
        /// `once`.
        Once => "once",
        /// `oncedone`.
        OnceDone => "oncedone",
    }
}

wire_words! {
    /// A task's `taskstate`: "empty, initiated, linked, loaded" (page
    /// `rapid_tasks_get_page`). The page's own example shows `link`, which
    /// reads as `Unknown`.
    TaskState {
        /// `empty`.
        Empty => "empty",
        /// `initiated`.
        Initiated => "initiated",
        /// `linked`.
        Linked => "linked",
        /// `loaded`.
        Loaded => "loaded",
    }
}

wire_words! {
    /// A task's `excstate`: "ready, stopped, started, uninitialized" (page
    /// `rapid_tasks_get_page`). The page's own example shows `read`, which
    /// reads as `Unknown`.
    TaskExecState {
        /// `ready`.
        Ready => "ready",
        /// `stopped`.
        Stopped => "stopped",
        /// `started`.
        Started => "started",
        /// `uninitialized`.
        Uninitialized => "uninitialized",
    }
}

wire_words! {
    /// A module's type: "{ProgMod | SysMod}" (page
    /// `rapid_modules_get_page`).
    ModuleKind {
        /// `ProgMod`: a program module.
        Program => "ProgMod",
        /// `SysMod`: a system module.
        System => "SysMod",
    }
}

wire_words! {
    /// A signal's type: "{DO | DI | AO | AI | GI | GO}" (page
    /// `ios_signal_get_page`).
    SignalKind {
        /// `DO`: digital output.
        Do => "DO",
        /// `DI`: digital input.
        Di => "DI",
        /// `AO`: analog output.
        Ao => "AO",
        /// `AI`: analog input.
        Ai => "AI",
        /// `GI`: group input.
        Gi => "GI",
        /// `GO`: group output.
        Go => "GO",
    }
}

wire_words! {
    /// An event log message's type: "1 State change ... 2 Warning ... 3
    /// Error" (page `elog_domain_get_page`).
    ElogKind {
        /// `1`: a state change.
        StateChange => "1",
        /// `2`: a warning.
        Warning => "2",
        /// `3`: an error.
        Error => "3",
    }
}

/// Who the controller says it is (`GET /ctrl/identity`, page
/// `ctrl_identity_get_page`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// `ctrl-name`.
    pub name: String,
    /// `ctrl-id`: "available only for RC".
    pub id: Option<String>,
    /// `ctrl-type`: "whether controller is virtual controller or Real
    /// Controller". The manual's example is "Real Controller" and it lists
    /// no other value, so the text is kept as sent.
    pub ctrl_type: Option<String>,
    /// `ctrl-mac`.
    pub mac: Option<String>,
    /// `ctrl-level`.
    pub level: Option<String>,
}

/// The controller's software (`GET /rw/system`, page
/// `rwsystem_get_system`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemInfo {
    /// `rwversion`, such as the manual's "6.05.0047".
    pub rwversion: String,
    /// `rwversionname`.
    pub rwversionname: Option<String>,
    /// `name`.
    pub name: Option<String>,
    /// `sysid`, a GUID "valid for both RC and VC".
    pub sysid: Option<String>,
    /// The installed options (`sys-option-li`), in order.
    pub options: Vec<String>,
}

/// What [`Rws::connect`] learned while signing in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    /// The controller's identity.
    pub identity: Identity,
    /// The controller's software.
    pub system: SystemInfo,
    /// The generation that is spoken with it.
    pub dialect: Dialect,
}

/// The controller's panel: the motors, the key switch and the speed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panel {
    /// The controller state (`/rw/panel/ctrlstate`).
    pub ctrlstate: CtrlState,
    /// The operating mode (`/rw/panel/opmode`).
    pub opmode: OpMode,
    /// The speed ratio, 0 to 100 (`/rw/panel/speedratio`).
    pub speed_ratio: u8,
}

/// The program's execution (`GET /rw/rapid/execution`, page
/// `rapid_execution_get_page`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Execution {
    /// Whether it runs.
    pub state: ExecState,
    /// The cycle.
    pub cycle: ReportedCycle,
}

/// One RAPID task (`GET /rw/rapid/tasks`, page `rapid_tasks_get_page`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInfo {
    /// `name`.
    pub name: String,
    /// `type`; the manual's example is `norm` and it lists no values.
    pub kind: String,
    /// `taskstate`.
    pub state: TaskState,
    /// `excstate`.
    pub exec: TaskExecState,
    /// `active`; the manual's example is `On` and it lists no values.
    pub active: String,
    /// `motiontask`; the manual's example is `TRUE` and it lists no
    /// values.
    pub motiontask: String,
}

impl TaskInfo {
    /// Whether the task moves a robot.
    // ASSUMPTION: `motiontask` reads "TRUE" (in any case) for a motion
    // task. That is the value of the manual's example; the manual does not
    // list the values (docs/plan/m6-rws.md, Fact 64).
    #[must_use]
    pub fn is_motion_task(&self) -> bool {
        self.motiontask.eq_ignore_ascii_case("true")
    }
}

/// One module of a task (`GET /rw/rapid/modules?task=`, page
/// `rapid_modules_get_page`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleInfo {
    /// `name`.
    pub name: String,
    /// `type`.
    pub kind: ModuleKind,
}

/// A place in a module's text, counted from 1 as the controller counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The line.
    pub line: u32,
    /// The column.
    pub col: u32,
}

/// Where a pointer stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pointer {
    /// The module.
    pub module: String,
    /// The routine.
    pub routine: String,
    /// Where the instruction begins.
    pub begin: Position,
    /// Where it ends.
    pub end: Position,
}

/// A task's program pointer and motion pointer (`GET
/// /rw/rapid/tasks/{task}/pcp`, page `rapid_task_pcp_get_page`). `None` is
/// a pointer that is not set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pointers {
    /// The program pointer.
    pub program: Option<Pointer>,
    /// The motion pointer.
    pub motion: Option<Pointer>,
}

/// One signal (pages `ios_signal_get_page` and, for the list, the index's
/// "Representation").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signal {
    /// Where it is, `network/unit/name`: the item's title as the
    /// controller wrote it. [`SignalPath::parse`] makes it an address.
    pub path: String,
    /// `name`.
    pub name: String,
    /// `type`.
    pub kind: SignalKind,
    /// `lvalue`, the logical value, as text.
    pub lvalue: String,
    /// `lstate`: "{simulated | not simulated}". Kept as sent: the manual's
    /// own list example shows `blocked`.
    pub lstate: Option<String>,
    /// `pvalue`, the physical value (not in the list).
    pub pvalue: Option<String>,
    /// `quality` (not in the list).
    pub quality: Option<String>,
}

/// Where the next page of a list starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRef {
    /// The first item of the page, counted from 0.
    pub start: usize,
    /// The most items on it.
    pub limit: usize,
}

/// One page of the signal list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalPage {
    /// The signals of this page.
    pub signals: Vec<Signal>,
    /// The next page, when the list goes on ("If a list returns a link
    /// with a rel=next attribute, then there are more items to retrieve").
    pub next: Option<PageRef>,
}

/// One message of the controller's event log (`GET /rw/elog/{domain}`,
/// page `elog_domain_get_page`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElogMessage {
    /// The message's number in its domain, from the item's title
    /// (`/rw/elog/0/5` is number 5).
    pub seq: u64,
    /// `msgtype` (the manual's example also spells it `msg-type`).
    pub kind: ElogKind,
    /// `code`: the message number of the event.
    pub code: Option<u32>,
    /// `src-name`.
    pub src_name: Option<String>,
    /// `tstamp`, as the controller writes it.
    pub tstamp: Option<String>,
    /// `title`, "only when lang parameter is provided".
    pub title: Option<String>,
    /// `desc`, with a language only.
    pub desc: Option<String>,
    /// `causes`, with a language only.
    pub causes: Option<String>,
    /// `actions`, with a language only.
    pub actions: Option<String>,
    /// `arg1`, `arg2`, ... in order.
    pub args: Vec<String>,
}

/// The base frame of a mechanical unit: `x y z q1 q2 q3 q4` as the
/// controller reports them (page `ms_mechunit_baseframe_page`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BaseFrame {
    /// `x`.
    pub x: f64,
    /// `y`.
    pub y: f64,
    /// `z`.
    pub z: f64,
    /// `q1`.
    pub q1: f64,
    /// `q2`.
    pub q2: f64,
    /// `q3`.
    pub q3: f64,
    /// `q4`.
    pub q4: f64,
}

/// Something that changed on the controller, read from a subscription's
/// answer or from an event document, or something that happened to the
/// event stream itself (the last three kinds, which only [`crate::Link`]
/// makes).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EventKind {
    /// The program started or stopped (`rap-ctrlexecstate-ev`).
    Exec(ExecState),
    /// The controller state changed (`pnl-ctrlstate-ev`).
    Ctrl(CtrlState),
    /// The operating mode changed (`pnl-opmode-ev`).
    OpMode(OpMode),
    /// The speed ratio changed (`pnl-speedratio-ev`).
    Speed(u8),
    /// The program pointer moved (`rap-pp-ev`, which the same page also
    /// calls `rap-pcp-ev`).
    ProgramPointer(Pointer),
    /// A signal changed (`ios-signalstate-ev`).
    Signal {
        /// Where the signal is: `network/unit/name`.
        path: String,
        /// Its logical value, as text.
        lvalue: String,
    },
    /// A message was added to the controller's event log. The manual
    /// documents no event for that; the log is read every two seconds
    /// while the controller is watched.
    Log(ElogMessage),
    /// The event stream ended, or the controller could not be asked for
    /// its state. The text is the reason, as a sentence for the user.
    Lost(String),
    /// From here on the state is read by asking the controller twice a
    /// second, because there is no event stream, or it could not be
    /// opened, or it was lost.
    Polling,
}

/// A subscription the controller accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    /// The group's id, for [`Rws::unsubscribe`].
    pub group: String,
    /// The path of the WebSocket that carries the events. Only the path of
    /// the controller's `Location` is kept: the events are fetched from
    /// the address the session was made with, never from another host.
    pub ws_path: String,
    /// The values at the time of the subscription ("a list of initial
    /// events").
    pub initial: Vec<EventKind>,
}

/// Whether this client has remote access in manual mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteAccess {
    /// No request of this client is known to the controller.
    None,
    /// A request waits for the person at the FlexPendant.
    Pending,
    /// Access is given.
    Granted,
    /// The request was denied.
    Denied,
}

/// The state of a request for remote access in manual mode
/// ([`Rws::rmmp_poll`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RmmpPoll {
    /// What the two answers below add up to.
    pub access: RemoteAccess,
    /// The code of `GET /users/rmmp/poll`, when it sent one.
    pub code: Option<i64>,
    /// The status text of `GET /users/rmmp/poll` ("NO SUCH REQUEST").
    pub status: Option<String>,
    /// The HTTP status of `GET /users/rmmp/poll`.
    pub http_status: u16,
    /// `privilege` of `GET /users/rmmp`: "{none|pending
    /// modify|modify|exec}".
    pub privilege: String,
    /// `rmmpheldbyme` of `GET /users/rmmp`, when it reads `true` or
    /// `false`.
    pub held_by_me: Option<bool>,
}

// ---- Reading answers ---------------------------------------------------------------

fn the_item<'d>(doc: &'d Doc, class: &str, about: &str) -> Result<&'d Item, RwsError> {
    doc.item(class)
        .ok_or_else(|| unexpected(format!("the answer about {about} has no \"{class}\" item.")))
}

/// A property as text, tidied; `None` when it is absent or empty.
fn value(item: &Item, name: &str) -> Option<String> {
    item.span(name).and_then(|text| tidy(text, MAX_VALUE))
}

fn needed(item: &Item, name: &str, about: &str) -> Result<String, RwsError> {
    value(item, name)
        .ok_or_else(|| unexpected(format!("the answer about {about} has no \"{name}\" value.")))
}

/// A finite number.
fn number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

fn needed_number(item: &Item, name: &str, about: &str) -> Result<f64, RwsError> {
    let text = needed(item, name, about)?;
    number(&text).ok_or_else(|| {
        unexpected(format!(
            "\"{name}\" of {about} is \"{}\", not a number.",
            shown(&text)
        ))
    })
}

/// A speed ratio: "{0-100}" (page `panel_speedratio_get_page`).
fn speed_ratio_of(text: &str) -> Result<u8, RwsError> {
    text.trim()
        .parse::<u8>()
        .ok()
        .filter(|ratio| *ratio <= 100)
        .ok_or_else(|| {
            unexpected(format!(
                "the speed ratio is \"{}\", not a number from 0 to 100.",
                shown(text)
            ))
        })
}

fn read_identity(doc: &Doc) -> Result<Identity, RwsError> {
    let about = "the controller's identity";
    let item = the_item(doc, "ctrl-identity-info", about)?;
    Ok(Identity {
        name: needed(item, "ctrl-name", about)?,
        id: value(item, "ctrl-id"),
        ctrl_type: value(item, "ctrl-type"),
        mac: value(item, "ctrl-mac"),
        level: value(item, "ctrl-level"),
    })
}

fn read_system(doc: &Doc) -> Result<SystemInfo, RwsError> {
    let about = "the RobotWare version";
    let item = the_item(doc, "sys-system-li", about)?;
    Ok(SystemInfo {
        rwversion: needed(item, "rwversion", about)?,
        rwversionname: value(item, "rwversionname"),
        name: value(item, "name"),
        sysid: value(item, "sysid"),
        options: doc
            .items_of("sys-option-li")
            .filter_map(|option| value(option, "option"))
            .collect(),
    })
}

fn read_ctrlstate(doc: &Doc) -> Result<CtrlState, RwsError> {
    let about = "the controller state";
    let item = the_item(doc, "pnl-ctrlstate", about)?;
    Ok(CtrlState::from_wire(&needed(item, "ctrlstate", about)?))
}

fn read_opmode(doc: &Doc) -> Result<OpMode, RwsError> {
    let about = "the operating mode";
    let item = the_item(doc, "pnl-opmode", about)?;
    Ok(OpMode::from_wire(&needed(item, "opmode", about)?))
}

fn read_speedratio(doc: &Doc) -> Result<u8, RwsError> {
    let about = "the speed ratio";
    let item = the_item(doc, "pnl-speedratio", about)?;
    speed_ratio_of(&needed(item, "speedratio", about)?)
}

fn read_execution(doc: &Doc) -> Result<Execution, RwsError> {
    let about = "the execution state";
    let item = the_item(doc, "rap-execution", about)?;
    Ok(Execution {
        state: ExecState::from_wire(&needed(item, "ctrlexecstate", about)?),
        cycle: ReportedCycle::from_wire(&value(item, "cycle").unwrap_or_default()),
    })
}

fn read_tasks(doc: &Doc) -> Result<Vec<TaskInfo>, RwsError> {
    doc.items_of("rap-task-li")
        .map(|item| {
            let name = value(item, "name")
                .or_else(|| item.title.as_deref().and_then(|t| tidy(t, MAX_VALUE)))
                .ok_or_else(|| unexpected("a task of the task list has no name."))?;
            Ok(TaskInfo {
                name,
                kind: value(item, "type").unwrap_or_default(),
                state: TaskState::from_wire(&value(item, "taskstate").unwrap_or_default()),
                exec: TaskExecState::from_wire(&value(item, "excstate").unwrap_or_default()),
                active: value(item, "active").unwrap_or_default(),
                motiontask: value(item, "motiontask").unwrap_or_default(),
            })
        })
        .collect()
}

fn read_modules(doc: &Doc) -> Result<Vec<ModuleInfo>, RwsError> {
    doc.items_of("rap-module-info-li")
        .map(|item| {
            Ok(ModuleInfo {
                name: needed(item, "name", "a module of the module list")?,
                kind: ModuleKind::from_wire(&value(item, "type").unwrap_or_default()),
            })
        })
        .collect()
}

/// `9,8`: a line and a column.
fn position(text: &str) -> Option<Position> {
    let (line, col) = text.split_once(',')?;
    Some(Position {
        line: line.trim().parse().ok()?,
        col: col.trim().parse().ok()?,
    })
}

/// One pointer of the `pcp` answer. The example document of the page
/// spells the module `modulemame`, and gives the motion pointer's end as
/// `begposition` where the program pointer has `endposition`; both
/// spellings of each are read.
// ASSUMPTION: a pointer whose places, module and routine are all empty or
// absent is a pointer that is not set. The manual shows only a pointer
// that is set (docs/plan/m6-rws.md, Fact 28); the mock answers so.
fn read_pointer(item: &Item) -> Result<Option<Pointer>, RwsError> {
    let filled = |name: &str| item.span(name).map(str::trim).filter(|t| !t.is_empty());
    let begin = filled("beginposition");
    let end = filled("endposition").or_else(|| filled("begposition"));
    let module = value(item, "modulemame").or_else(|| value(item, "modulename"));
    let routine = value(item, "routinename");
    if begin.is_none() && end.is_none() && module.is_none() && routine.is_none() {
        return Ok(None);
    }
    let place = |text: Option<&str>| {
        text.and_then(position).ok_or_else(|| {
            unexpected(format!(
                "a pointer's place is \"{}\", not a line and a column.",
                shown(text.unwrap_or(""))
            ))
        })
    };
    Ok(Some(Pointer {
        module: module.unwrap_or_default(),
        routine: routine.unwrap_or_default(),
        begin: place(begin)?,
        end: place(end)?,
    }))
}

fn read_pointers(doc: &Doc) -> Result<Pointers, RwsError> {
    let mut pointers = Pointers {
        program: None,
        motion: None,
    };
    for item in doc.items_of("pcp-info") {
        match item.title.as_deref() {
            Some("progpointer") => pointers.program = read_pointer(item)?,
            Some("motionpointer") => pointers.motion = read_pointer(item)?,
            _ => {}
        }
    }
    Ok(pointers)
}

fn read_signal(item: &Item) -> Result<Signal, RwsError> {
    let about = "a signal";
    Ok(Signal {
        path: item
            .title
            .as_deref()
            .and_then(|title| tidy(title, MAX_VALUE))
            .unwrap_or_default(),
        name: needed(item, "name", about)?,
        kind: SignalKind::from_wire(&value(item, "type").unwrap_or_default()),
        lvalue: needed(item, "lvalue", about)?,
        lstate: value(item, "lstate"),
        pvalue: value(item, "pvalue"),
        quality: value(item, "quality"),
    })
}

/// The `start` and `limit` of a list's link to its next page
/// (`signals?start=200&limit=200`).
fn page_ref(href: &str) -> Option<PageRef> {
    let (_, query) = href.split_once('?')?;
    let fields = form::decode(query)?;
    let field = |name: &str| {
        fields
            .iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, text)| text.parse::<usize>().ok())
    };
    Some(PageRef {
        start: field("start")?,
        limit: field("limit")?,
    })
}

fn read_signal_page(doc: &Doc) -> Result<SignalPage, RwsError> {
    let signals = doc
        .items_of("ios-signal-li")
        .map(read_signal)
        .collect::<Result<Vec<_>, _>>()?;
    let next = match doc.link("next") {
        None => None,
        Some(href) => Some(page_ref(href).ok_or_else(|| {
            unexpected(format!(
                "the signal list's link to its next page is \"{}\", without a start and a limit.",
                shown(href)
            ))
        })?),
    };
    Ok(SignalPage { signals, next })
}

fn read_elog(doc: &Doc) -> Result<Vec<ElogMessage>, RwsError> {
    doc.items_of("elog-message-li")
        .map(|item| {
            let title = item.title.as_deref().unwrap_or("");
            let seq = title
                .trim()
                .rsplit('/')
                .next()
                .and_then(|number| number.parse::<u64>().ok())
                .ok_or_else(|| {
                    unexpected(format!(
                        "a message of the event log is titled \"{}\", which does not end in its \
                         number.",
                        shown(title)
                    ))
                })?;
            let kind = value(item, "msgtype").or_else(|| value(item, "msg-type"));
            let long = |name: &str| item.span(name).and_then(|text| tidy(text, MAX_LONG_TEXT));
            let mut args = Vec::new();
            while args.len() < 64 {
                match value(item, &format!("arg{}", args.len() + 1)) {
                    Some(arg) => args.push(arg),
                    None => break,
                }
            }
            Ok(ElogMessage {
                seq,
                kind: ElogKind::from_wire(&kind.unwrap_or_default()),
                code: value(item, "code").and_then(|code| code.parse().ok()),
                src_name: value(item, "src-name"),
                tstamp: value(item, "tstamp"),
                title: long("title"),
                desc: long("desc"),
                causes: long("causes"),
                actions: long("actions"),
                args,
            })
        })
        .collect()
}

fn read_joints(doc: &Doc) -> Result<[f64; 6], RwsError> {
    let about = "the robot's axes";
    let item = the_item(doc, "ms-jointtarget", about)?;
    let mut joints = [0.0; 6];
    for (joint, name) in joints
        .iter_mut()
        .zip(["rax_1", "rax_2", "rax_3", "rax_4", "rax_5", "rax_6"])
    {
        *joint = needed_number(item, name, about)?;
    }
    Ok(joints)
}

fn read_base_frame(doc: &Doc) -> Result<BaseFrame, RwsError> {
    let about = "the base frame";
    let item = the_item(doc, "ms-mechunit-baseframe", about)?;
    let read = |name: &str| needed_number(item, name, about);
    Ok(BaseFrame {
        x: read("x")?,
        y: read("y")?,
        z: read("z")?,
        q1: read("q1")?,
        q2: read("q2")?,
        q3: read("q3")?,
        q4: read("q4")?,
    })
}

/// `privilege` and `rmmpheldbyme` of `GET /users/rmmp`.
fn read_rmmp_state(doc: &Doc) -> Result<(String, Option<bool>), RwsError> {
    let about = "remote access in manual mode";
    let item = the_item(doc, "user-rmmp", about)?;
    let held_by_me = match value(item, "rmmpheldbyme").as_deref() {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    };
    Ok((needed(item, "privilege", about)?, held_by_me))
}

/// What the poll's code and the privilege add up to for this client.
///
/// The manual documents the privilege words ("{none|pending
/// modify|modify|exec}") and, for the poll, only the answer without a
/// request (`-1073445870`, "NO SUCH REQUEST"). So the privilege decides,
/// and the return codes for "denied", "granted" and "pending" are
/// understood where a controller sends them.
// ASSUMPTION: this reading of the two answers is OpenStation's
// (docs/plan/m6-rws.md, R14): `modify` or `exec` held by this client is a
// grant, `pending ...` is a request still open, and `none` after a request
// means it was denied or ran out. No granted or denied answer of the poll
// is documented. To be settled by the live controller checklist.
fn remote_access(code: Option<i64>, privilege: &str, held_by_me: Option<bool>) -> RemoteAccess {
    let mine = held_by_me != Some(false);
    if code == Some(SYS_CTRL_E_DENIED) {
        RemoteAccess::Denied
    } else if code == Some(SYS_CTRL_S_GRANTED) || (mine && matches!(privilege, "modify" | "exec")) {
        RemoteAccess::Granted
    } else if code == Some(SYS_CTRL_S_PENDING) || (mine && privilege.starts_with("pending")) {
        RemoteAccess::Pending
    } else if code == Some(SYS_CTRL_E_NO_SUCH_REQUEST) || !mine || privilege == "none" {
        RemoteAccess::None
    } else {
        // A word OpenStation does not know: not a grant, and not a reason
        // to give up before the time is over.
        RemoteAccess::Pending
    }
}

/// A program pointer event (page `rapid_pcp_subscribe_page`). "On
/// subscription an empty initial event will be generated followed by the
/// current value": the empty one gives `None`.
fn read_pointer_event(item: &Item) -> Result<Option<Pointer>, RwsError> {
    let places =
        ["BegPosLine", "BegPosCol", "EndPosLine", "EndPosCol"].map(|name| value(item, name));
    let module = value(item, "module-name");
    let routine = value(item, "routine-name");
    if places.iter().all(Option::is_none) && module.is_none() && routine.is_none() {
        return Ok(None);
    }
    let mut numbers = [0u32; 4];
    for (number, text) in numbers.iter_mut().zip(&places) {
        *number = text
            .as_deref()
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| {
                unexpected(format!(
                    "a program pointer event has the place \"{}\", not a number.",
                    shown(text.as_deref().unwrap_or(""))
                ))
            })?;
    }
    Ok(Some(Pointer {
        module: module.unwrap_or_default(),
        routine: routine.unwrap_or_default(),
        begin: Position {
            line: numbers[0],
            col: numbers[1],
        },
        end: Position {
            line: numbers[2],
            col: numbers[3],
        },
    }))
}

/// A signal event: the signal is named by the event's own link,
/// `/rw/iosystem/signals/Virtual/Board1/do1;state` (rev M, index,
/// "Subscriptions").
fn read_signal_event(item: &Item) -> Result<EventKind, RwsError> {
    let path = item
        .link("self")
        .and_then(|href| href.split_once("/rw/iosystem/signals/"))
        .map(|(_, rest)| rest.strip_suffix(";state").unwrap_or(rest))
        .and_then(|path| tidy(path, MAX_VALUE))
        .ok_or_else(|| unexpected("a signal event does not say which signal it is about."))?;
    Ok(EventKind::Signal {
        path,
        lvalue: needed(item, "lvalue", "a signal event")?,
    })
}

/// The events of a document: the answer to a subscription, or one message
/// of its WebSocket (a whole document or a bare `<li>`). An item of a
/// class OpenStation does not know is skipped, as is the empty program
/// pointer event a subscription begins with.
///
/// # Errors
///
/// [`RwsError::Protocol`] when an event of a known class lacks its value
/// or carries one outside what the manual documents.
// ASSUMPTION: `pnl-ctrlstate-ev` and `pnl-opmode-ev` carry their value in
// a property named like their resource (`ctrlstate`, `opmode`). The manual
// names the three panel event classes and shows only `pnl-speedratio-ev`
// with its `speedratio` (docs/plan/m6-rws.md, Fact 39); the other two are
// by analogy. To be settled by the live controller checklist.
pub fn events_of(doc: &Doc) -> Result<Vec<EventKind>, RwsError> {
    let mut events = Vec::new();
    for item in &doc.items {
        events.extend(event_of(item)?);
    }
    Ok(events)
}

/// The event of one item of an event document ([`events_of`]); `None` for
/// an item of a class OpenStation does not know, and for the empty program
/// pointer event.
pub(crate) fn event_of(item: &Item) -> Result<Option<EventKind>, RwsError> {
    Ok(match item.class.as_str() {
        "rap-ctrlexecstate-ev" => Some(EventKind::Exec(ExecState::from_wire(&needed(
            item,
            "ctrlexecstate",
            "an execution event",
        )?))),
        // The page's example says `rap-pp-ev`, its resource list
        // `rap-pcp-ev`.
        "rap-pp-ev" | "rap-pcp-ev" => read_pointer_event(item)?.map(EventKind::ProgramPointer),
        "ios-signalstate-ev" => Some(read_signal_event(item)?),
        "pnl-ctrlstate-ev" => Some(EventKind::Ctrl(CtrlState::from_wire(&needed(
            item,
            "ctrlstate",
            "a controller state event",
        )?))),
        "pnl-opmode-ev" => Some(EventKind::OpMode(OpMode::from_wire(&needed(
            item,
            "opmode",
            "an operating mode event",
        )?))),
        "pnl-speedratio-ev" => Some(EventKind::Speed(speed_ratio_of(&needed(
            item,
            "speedratio",
            "a speed ratio event",
        )?)?)),
        _ => None,
    })
}

/// [`events_of`] for the bytes of an event message.
///
/// # Errors
///
/// As [`events_of`], and when the bytes are not a document the reader
/// takes.
pub fn decode_events(bytes: &[u8]) -> Result<Vec<EventKind>, RwsError> {
    events_of(&xhtml::parse(bytes)?)
}

/// A subscription group's id as OpenStation sends it back: letters,
/// digits, `-` and `_` (the manual's samples are numbers).
fn is_group_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// The path of a `Location` such as `ws://localhost/poll/4`.
// ASSUMPTION: only the path of the controller's `Location` is used. The
// manual's samples show `ws://localhost/...` because they were run on the
// controller's own computer (docs/plan/m6-rws.md, R7); OpenStation fetches
// events from the address the session was made with, never another host.
fn location_path(location: &str) -> Option<String> {
    let location = location.trim();
    let path = match location.split_once("://") {
        Some((_, rest)) => &rest[rest.find('/')?..],
        None => location,
    };
    let plain = path.starts_with('/')
        && path.len() <= MAX_VALUE
        && path.bytes().all(|b| b.is_ascii_graphic());
    plain.then(|| path.to_string())
}

/// The id of the group a subscription's answer links: the last part of
/// `<a href="subscription/4" rel="group"/>`.
fn group_of(doc: &Doc) -> Option<String> {
    doc.link("group")
        .and_then(|href| href.trim_end_matches('/').rsplit('/').next())
        .filter(|group| is_group_id(group))
        .map(str::to_string)
}

/// The answer to `POST /subscription`: "Response to this HTTP request is a
/// list of initial events ... along with the location header. The value of
/// the location header is the Websocket address"; the body links its group
/// as `<a href="subscription/4" rel="group"/>` (page
/// `rapid_execution_subscribe_page`).
fn read_subscription(answer: &Response) -> Result<Subscription, RwsError> {
    let doc = xhtml::parse(&answer.body)?;
    let group = group_of(&doc)
        .ok_or_else(|| unexpected("the answer to the subscription does not name its group."))?;
    let ws_path = answer
        .header("Location")
        .and_then(location_path)
        .ok_or_else(|| {
            unexpected(
                "the answer to the subscription has no Location header with the address of its \
                 events.",
            )
        })?;
    Ok(Subscription {
        group,
        ws_path,
        initial: events_of(&doc)?,
    })
}

/// Whether a refusal asks for mastership: one of the two return codes
/// that say the caller does not hold it, `SYS_CTRL_E_MASTER_REJECT` ("The
/// user does not have required mastership for the operation") and
/// `SYS_CTRL_E_RESOURCE_NOT_HELD` ("The resource is not held by caller"),
/// or a 403 that carries no code at all. A 403 with another code (the
/// wrong mode, mastership held by someone else) has its own reason, which
/// mastership would not change.
// ASSUMPTION: the manual does not say which of the two codes a controller
// sends for a start or a program pointer without mastership, or whether it
// sends one at all (docs/plan/m6-rws.md, R2 and Fact 42). Both are read as
// "take mastership and try once more". To be settled by the live
// controller checklist.
fn asks_for_mastership(error: &RwsError) -> bool {
    matches!(
        error,
        RwsError::Controller { status, code, .. }
            if matches!(
                code,
                Some(SYS_CTRL_E_MASTER_REJECT | SYS_CTRL_E_RESOURCE_NOT_HELD)
            ) || (*status == 403 && code.is_none())
    )
}

// ---- The client --------------------------------------------------------------------

/// One signed-in session with a controller.
///
/// Dropping it without [`Rws::logout`] leaves the session on the
/// controller until the controller removes it (five minutes without a
/// request), and a controller allows only a few sessions for one address:
/// log out.
pub struct Rws {
    transport: Paced,
    session: Session,
    dialect: Dialect,
    timeout: Duration,
    /// The descriptions the controller gave for return codes that are not
    /// in the built-in table; `None` for a code it could not describe.
    retcodes: HashMap<i64, Option<String>>,
    /// The session cookies at the time the session registered as a remote
    /// user. A session the controller has replaced since (other cookies)
    /// has not registered.
    registered: Option<String>,
    /// A copy of the session cookies that is kept current for a second
    /// connection of the same session ([`Rws::share_cookies`]).
    shared: Option<Arc<Mutex<CookieJar>>>,
}

impl fmt::Debug for Rws {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rws")
            .field("address", &self.session.address())
            .field("user", &self.session.user())
            .field("dialect", &self.dialect)
            .finish_non_exhaustive()
    }
}

impl Rws {
    /// Signs in and reads who the controller is: its identity (`GET
    /// /ctrl/identity`) and its software (`GET /rw/system`).
    ///
    /// The transport decides where the requests go; `config.address` is
    /// checked and used in messages. Over `http` the session speaks
    /// RobotWare 6 and signs in by digest.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for an address or user name that cannot be
    /// used and for an `https` transport (RobotWare 7 is not written yet);
    /// [`RwsError::Auth`] for a refused user name or password;
    /// [`RwsError::Protocol`] when the controller reports another
    /// generation than the one spoken; and whatever a request can fail
    /// with. After a failure nothing stays signed in.
    pub fn connect(
        config: Config,
        transport: Box<dyn Transport>,
    ) -> Result<(Self, Hello), RwsError> {
        Self::connect_with_clock(config, transport, Box::new(SystemClock))
    }

    /// [`Rws::connect`] with the clock handed in: for tests, where waits
    /// take no time.
    ///
    /// # Errors
    ///
    /// As [`Rws::connect`].
    pub fn connect_with_clock(
        config: Config,
        transport: Box<dyn Transport>,
        clock: Box<dyn Clock>,
    ) -> Result<(Self, Hello), RwsError> {
        let address = Address::parse(&config.address)?;
        check_text("user name", &config.user)?;
        let Some(dialect) = config
            .dialect
            .or_else(|| Dialect::for_scheme(transport.scheme()))
        else {
            return Err(not_sent(
                "an https address is a RobotWare 7 (OmniCore) controller, and this version of \
                 OpenStation connects to RobotWare 6 controllers only, over http.",
            ));
        };
        let session = match dialect {
            Dialect::Rw6 => Session::digest(address.host_port(), config.user, config.password),
        };
        let mut rws = Self {
            transport: Paced {
                inner: transport,
                clock,
                last: None,
                urgent: false,
            },
            session,
            dialect,
            timeout: config.timeout.max(Duration::from_millis(1)),
            retcodes: HashMap::new(),
            registered: None,
            shared: None,
        };
        match rws.greet() {
            Ok(hello) => Ok((rws, hello)),
            Err(error) => {
                rws.leave();
                Err(error)
            }
        }
    }

    fn greet(&mut self) -> Result<Hello, RwsError> {
        let identity = self.identity()?;
        let system = self.system()?;
        if Dialect::for_rwversion(&system.rwversion) != Some(self.dialect) {
            return Err(unexpected(format!(
                "it reports RobotWare {}, and this version of OpenStation speaks the Robot Web \
                 Services of {} only. Connect to a controller of that generation.",
                shown(&system.rwversion),
                self.dialect
            )));
        }
        Ok(Hello {
            identity,
            system,
            dialect: self.dialect,
        })
    }

    /// Logs out without a report, when a session exists: a failed connect
    /// must not use up one of the controller's few sessions.
    fn leave(&mut self) {
        if self.session.is_signed_in() {
            let request = self.request("GET", self.dialect.logout());
            let _ = self.exchange(request, "logging out");
            self.session.forget();
            self.publish_cookies();
        }
    }

    /// Keeps `shared` a current copy of the session cookies, renewed after
    /// every request, for the one other connection the session may have
    /// ("A single session can accommodate ... two HTTP connections", rev
    /// M, index, "Session"): a stop that must not wait for this
    /// connection. The copy is empty while no session exists.
    pub(crate) fn share_cookies(&mut self, shared: Arc<Mutex<CookieJar>>) {
        self.shared = Some(shared);
        self.publish_cookies();
    }

    fn publish_cookies(&self) {
        if let Some(shared) = &self.shared {
            let mut held = shared.lock().unwrap_or_else(PoisonError::into_inner);
            if *held != *self.session.cookies() {
                *held = self.session.cookies().clone();
            }
        }
    }

    /// The time by this client's clock.
    pub(crate) fn now(&self) -> Instant {
        self.transport.clock.now()
    }

    /// The controller's address as `host:port`.
    #[must_use]
    pub fn address(&self) -> &str {
        self.session.address()
    }

    /// The generation spoken with the controller.
    #[must_use]
    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// The time each phase of a request gets.
    #[must_use]
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// The session: its user and its cookies, which a WebSocket of a
    /// subscription has to send too.
    #[must_use]
    pub fn session(&self) -> &Session {
        &self.session
    }

    // ---- Requests ---------------------------------------------------------------

    fn request(&self, method: &'static str, target: String) -> Request {
        let request = Request::new(method, target);
        match self.dialect.accept() {
            Some(accept) => request.with_header("Accept", accept),
            None => request,
        }
    }

    /// Sends one request and returns the answer whatever its status.
    fn exchange(&mut self, request: Request, during: &'static str) -> Result<Response, RwsError> {
        let answer = self
            .session
            .send(&mut self.transport, request, during, self.timeout);
        // A sign-in on the way may have changed the cookies, also when
        // the request failed in the end.
        self.publish_cookies();
        answer
    }

    /// Sends one request; an answer outside 2xx is the refusal as an
    /// error.
    fn accepted(
        &mut self,
        request: Request,
        during: &'static str,
        doing: Doing,
    ) -> Result<Response, RwsError> {
        let target = request.target.clone();
        let answer = self.exchange(request, during)?;
        if is_success(answer.status) {
            Ok(answer)
        } else {
            Err(self.refusal(&answer, target, doing))
        }
    }

    /// The error for an answer outside 2xx. A return code that is not in
    /// the built-in table is looked up on the controller, once.
    fn refusal(&mut self, answer: &Response, target: String, doing: Doing) -> RwsError {
        let status = xhtml::parse(&answer.body).ok().and_then(|doc| doc.status);
        let mut error = RwsError::controller(answer.status, target, doing, status.as_ref());
        if let RwsError::Controller {
            code: Some(code),
            name: None,
            description,
            ..
        } = &mut error
        {
            *description = self.describe_code(*code);
        }
        error
    }

    /// The controller's description of a return code, asked once for each
    /// code: "It is also possible to get a specific error description by
    /// retrieving /rw/retcode?code={error-code}" (rev M, index, "Error
    /// handling").
    fn describe_code(&mut self, code: i64) -> Option<String> {
        if let Some(known) = self.retcodes.get(&code) {
            return known.clone();
        }
        if self.retcodes.len() >= MAX_RETCODES {
            return None;
        }
        let found = self.ask_code(code);
        self.retcodes.insert(code, found.clone());
        found
    }

    /// One `GET /rw/retcode?code=`. Whatever goes wrong with it is no
    /// error: the refusal that was being described is the one to report.
    // ASSUMPTION: the answer lists the code as an item that holds its
    // number as the property `code` (or as its title) and its text as the
    // property `description`. The manual says the service returns the
    // codes "with their description" and prints no document. An answer of
    // another shape is ignored, so a wrong guess costs the description
    // and nothing else. To be settled by the live controller checklist.
    fn ask_code(&mut self, code: i64) -> Option<String> {
        let request = self.request("GET", self.dialect.retcode(code));
        let answer = self.exchange(request, "reading a return code").ok()?;
        if !is_success(answer.status) {
            return None;
        }
        let doc = xhtml::parse(&answer.body).ok()?;
        let wanted = code.to_string();
        doc.items
            .iter()
            .find(|item| {
                item.span("code").map(str::trim) == Some(wanted.as_str())
                    || item.title.as_deref().map(str::trim) == Some(wanted.as_str())
            })
            .and_then(|item| item.span("description"))
            .and_then(|text| tidy(text, MAX_VALUE))
    }

    fn get(&mut self, target: String, during: &'static str, words: &str) -> Result<Doc, RwsError> {
        let request = self.request("GET", target);
        let answer = self.accepted(request, during, refused(words))?;
        xhtml::parse(&answer.body)
    }

    fn post(
        &mut self,
        target: String,
        fields: &[(&str, &str)],
        during: &'static str,
        doing: Doing,
    ) -> Result<Response, RwsError> {
        let mut request = self.request("POST", target);
        if !fields.is_empty() {
            let body = form::encode(fields);
            if body.len() >= MAX_FORM_BYTES {
                return Err(RwsError::NotAllowed {
                    reason: NotAllowed::TooLarge(body.len()),
                });
            }
            request = request
                .with_header("Content-Type", self.dialect.form_type())
                .with_body(body);
        }
        self.accepted(request, during, doing)
    }

    /// Runs `action`; when the controller refuses it for want of
    /// mastership, takes mastership of the program, runs it once more and
    /// gives the mastership back.
    // ASSUMPTION: the manual names no mastership for start, resetpp and
    // set-pp-routine on RobotWare 6, so they are sent without it and
    // repeated once under mastership when the controller asks for it
    // (docs/plan/m6-rws.md, R2). To be settled by the live controller
    // checklist.
    fn with_mastership_if_asked<T>(
        &mut self,
        action: impl Fn(&mut Self) -> Result<T, RwsError>,
    ) -> Result<T, RwsError> {
        match action(self) {
            Err(error) if asks_for_mastership(&error) => {
                let mut guard = self.mastership(self.dialect.program_domain())?;
                let again = action(&mut guard);
                // What `action` did is what is reported: a start that
                // worked must not read as failed because the release was
                // refused. Mastership ends with the session at the latest.
                let _ = guard.release();
                again
            }
            other => other,
        }
    }

    // ---- Who and what ---------------------------------------------------------------

    /// The controller's identity: `GET /ctrl/identity` (page
    /// `ctrl_identity_get_page`).
    ///
    /// # Errors
    ///
    /// The refusal or failure of the request, or [`RwsError::Protocol`]
    /// for an answer without the documented item.
    pub fn identity(&mut self) -> Result<Identity, RwsError> {
        let doc = self.get(
            self.dialect.identity(),
            "reading the controller's identity",
            "to give its identity",
        )?;
        read_identity(&doc)
    }

    /// The controller's software: `GET /rw/system` (page
    /// `rwsystem_get_system`).
    ///
    /// # Errors
    ///
    /// As [`Rws::identity`].
    pub fn system(&mut self) -> Result<SystemInfo, RwsError> {
        let doc = self.get(
            self.dialect.system(),
            "reading the RobotWare version",
            "to give its RobotWare version",
        )?;
        read_system(&doc)
    }

    /// The controller state: `GET /rw/panel/ctrlstate` (page
    /// `panel_ctrlstate_get_page`).
    ///
    /// # Errors
    ///
    /// As [`Rws::identity`].
    pub fn ctrl_state(&mut self) -> Result<CtrlState, RwsError> {
        let doc = self.get(
            self.dialect.ctrlstate(),
            "reading the controller state",
            "to give its controller state",
        )?;
        read_ctrlstate(&doc)
    }

    /// The operating mode: `GET /rw/panel/opmode` (page
    /// `panel_opmode_get_page`). The manual documents no way to set it.
    ///
    /// # Errors
    ///
    /// As [`Rws::identity`].
    pub fn op_mode(&mut self) -> Result<OpMode, RwsError> {
        let doc = self.get(
            self.dialect.opmode(),
            "reading the operating mode",
            "to give its operating mode",
        )?;
        read_opmode(&doc)
    }

    /// The speed ratio, 0 to 100: `GET /rw/panel/speedratio` (page
    /// `panel_speedratio_get_page`).
    ///
    /// # Errors
    ///
    /// As [`Rws::identity`], and [`RwsError::Protocol`] for a value that is
    /// not a number from 0 to 100.
    pub fn speed_ratio(&mut self) -> Result<u8, RwsError> {
        let doc = self.get(
            self.dialect.speedratio(),
            "reading the speed ratio",
            "to give its speed ratio",
        )?;
        read_speedratio(&doc)
    }

    /// The panel: the controller state, the operating mode and the speed
    /// ratio, by three requests.
    ///
    /// # Errors
    ///
    /// As the three readings.
    pub fn panel(&mut self) -> Result<Panel, RwsError> {
        Ok(Panel {
            ctrlstate: self.ctrl_state()?,
            opmode: self.op_mode()?,
            speed_ratio: self.speed_ratio()?,
        })
    }

    /// Whether a program runs, and its cycle: `GET /rw/rapid/execution`
    /// (page `rapid_execution_get_page`).
    ///
    /// # Errors
    ///
    /// As [`Rws::identity`].
    pub fn execution(&mut self) -> Result<Execution, RwsError> {
        let doc = self.get(
            self.dialect.execution(),
            "reading the execution state",
            "to give its execution state",
        )?;
        read_execution(&doc)
    }

    /// The RAPID tasks: `GET /rw/rapid/tasks` (page
    /// `rapid_tasks_get_page`).
    ///
    /// # Errors
    ///
    /// As [`Rws::identity`].
    pub fn tasks(&mut self) -> Result<Vec<TaskInfo>, RwsError> {
        let doc = self.get(
            self.dialect.tasks(),
            "reading the task list",
            "to list its tasks",
        )?;
        read_tasks(&doc)
    }

    /// The modules of a task: `GET /rw/rapid/modules?task={task}` (page
    /// `rapid_modules_get_page`).
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a task name OpenStation does not send;
    /// otherwise as [`Rws::identity`].
    pub fn modules(&mut self, task: &str) -> Result<Vec<ModuleInfo>, RwsError> {
        check_name("task", task)?;
        let words = format!("to list the modules of task {task}");
        let doc = self.get(
            self.dialect.modules(task),
            "reading the module list",
            &words,
        )?;
        read_modules(&doc)
    }

    /// The program pointer and the motion pointer of a task: `GET
    /// /rw/rapid/tasks/{task}/pcp` (page `rapid_task_pcp_get_page`).
    ///
    /// # Errors
    ///
    /// As [`Rws::modules`], and [`RwsError::Protocol`] for a place that is
    /// not a line and a column.
    pub fn pointers(&mut self, task: &str) -> Result<Pointers, RwsError> {
        check_name("task", task)?;
        let words = format!("to give the program pointer of task {task}");
        let doc = self.get(
            self.dialect.pcp(task),
            "reading the program pointer",
            &words,
        )?;
        read_pointers(&doc)
    }

    // ---- Files and modules ------------------------------------------------------------

    /// Stores a file in the controller's home folder: `PUT
    /// /fileservice/$home/{file}` with "The file content"; "If the file
    /// exists, the file is overwritten" (page `fs_file_upload_page`).
    ///
    /// # Errors
    ///
    /// A refusal before sending for an empty file and for one of 800 MB or
    /// more; the controller's refusal, which names the file.
    pub fn upload(&mut self, remote: &RemotePath, bytes: &[u8]) -> Result<(), RwsError> {
        if bytes.is_empty() {
            return Err(not_sent(format_args!(
                "the file {} would be empty.",
                remote.file()
            )));
        }
        if bytes.len() >= MAX_UPLOAD_BYTES {
            return Err(RwsError::NotAllowed {
                reason: NotAllowed::TooLarge(bytes.len()),
            });
        }
        let request = self
            .request("PUT", self.dialect.file(remote.file()))
            .with_header("Content-Type", self.dialect.upload_type())
            .with_body(bytes);
        self.accepted(request, "sending a file", refused("to store a file"))
            .map(drop)
    }

    /// Loads a module from a file in the home folder into a task: `POST
    /// /rw/rapid/tasks/{task}?action=loadmod` with `modulepath` and
    /// `replace`; "Rapid Mastership Required" (page
    /// `rapid_task_loadmod_page`). Take [`Rws::mastership`] first.
    ///
    /// `modulepath` is `$HOME/<file>` (or `$home/<file>`; it is sent as
    /// the page writes it, `$HOME/...`). A refusal names the module by its
    /// file name without the ending.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a task or file OpenStation does not
    /// send; the controller's refusal with its code and message.
    pub fn load_module(
        &mut self,
        task: &str,
        modulepath: &str,
        replace: bool,
    ) -> Result<(), RwsError> {
        let remote = RemotePath::parse(modulepath)?;
        self.load_as(task, &remote, remote.stem(), replace)
    }

    fn load_as(
        &mut self,
        task: &str,
        remote: &RemotePath,
        module: &str,
        replace: bool,
    ) -> Result<(), RwsError> {
        check_name("task", task)?;
        let path = self.dialect.module_path(remote.file());
        let fields = [
            ("modulepath", path.as_str()),
            ("replace", if replace { "true" } else { "false" }),
        ];
        let doing = Doing::LoadModule {
            module: module.to_string(),
            task: task.to_string(),
        };
        self.post(
            self.dialect.loadmod(task),
            &fields,
            "loading a module",
            doing,
        )
        .map(drop)
    }

    /// Unloads a module from a task: `POST
    /// /rw/rapid/tasks/{task}?action=unloadmod` with `module`; "Rapid
    /// Mastership Required" (page `rapid_task_unloadmod_page`).
    ///
    /// # Errors
    ///
    /// As [`Rws::load_module`].
    pub fn unload_module(&mut self, task: &str, module: &str) -> Result<(), RwsError> {
        check_name("task", task)?;
        check_name("module", module)?;
        let words = format!("to unload module {module} from task {task}");
        self.post(
            self.dialect.unloadmod(task),
            &[("module", module)],
            "unloading a module",
            refused(&words),
        )
        .map(drop)
    }

    /// Takes mastership of a domain: `POST
    /// /rw/mastership/{domain}?action=request` (page
    /// `msh_domain_request_page`). The guard gives it back when it is
    /// released or dropped, and stands in for the client meanwhile.
    ///
    /// "In manual mode, mastership can be gained after getting RMMP"
    /// ([`Rws::rmmp_request`]).
    ///
    /// # Errors
    ///
    /// The controller's refusal: held by someone else, the wrong mode.
    pub fn mastership(&mut self, domain: Domain) -> Result<MastershipGuard<'_>, RwsError> {
        self.post(
            self.dialect.mastership_request(domain),
            &[],
            "requesting mastership",
            refused("the mastership request"),
        )?;
        Ok(MastershipGuard {
            rws: self,
            domain,
            held: true,
        })
    }

    /// `POST /rw/mastership/{domain}?action=release` (page
    /// `msh_domain_release_page`).
    fn release_mastership(&mut self, domain: Domain) -> Result<(), RwsError> {
        self.post(
            self.dialect.mastership_release(domain),
            &[],
            "releasing mastership",
            refused("to release mastership"),
        )
        .map(drop)
    }

    /// Sends one module and loads it:
    ///
    /// 1. the program must be stopped;
    /// 2. the file is stored in the home folder;
    /// 3. in manual mode, remote access is asked for and waited for (the
    ///    person at the FlexPendant has to allow it);
    /// 4. under mastership of the program: the modules of `unload` are
    ///    unloaded and the file is loaded (with `replace` as `load` has
    ///    it); the mastership is given back whether that worked or not;
    /// 5. the task's module list must then show the module.
    ///
    /// `cancel` is looked at before each step up to the fourth, and all
    /// the time while waiting for remote access. A cancelled load leaves
    /// the stored file on the controller and nothing loaded.
    ///
    /// What is reported is what became of the module. A controller that
    /// refuses to take the mastership back does not turn a load that
    /// worked into an error, nor does it replace the error of a load that
    /// did not: the mastership then ends with the session at the latest
    /// ([`Rws::logout`]).
    ///
    /// # Errors
    ///
    /// [`NotAllowed::Running`] while a program runs; [`RwsError::Cancelled`];
    /// the controller's refusal of any step; a refusal when remote access
    /// was denied or not given within [`RMMP_LIMIT`]; and
    /// [`RwsError::Protocol`] when the controller took the module and does
    /// not list it afterwards.
    // ASSUMPTION: after a load, the module is looked for in the task's
    // module list, without regard to case. A return code "Operation
    // completed but with syntax error(s)" exists, and the manual does not
    // say how a load that answers 204 would report it
    // (docs/plan/m6-rws.md, R17). The check finds a module that was not
    // loaded, not one that loaded with errors.
    pub fn upload_and_load(
        &mut self,
        load: &ModuleLoad<'_>,
        cancel: &AtomicBool,
    ) -> Result<(), RwsError> {
        self.upload_and_load_reporting(load, cancel).map(drop)
    }

    /// [`Rws::upload_and_load`], which also tells what a load that worked
    /// left behind: a controller that refused to take the mastership back
    /// afterwards ([`LoadOutcome::release_refused`]). The load is a
    /// success all the same; the caller can pass the refusal on as a
    /// warning.
    ///
    /// # Errors
    ///
    /// As [`Rws::upload_and_load`].
    pub fn upload_and_load_reporting(
        &mut self,
        load: &ModuleLoad<'_>,
        cancel: &AtomicBool,
    ) -> Result<LoadOutcome, RwsError> {
        check_name("task", load.task)?;
        check_name("module", load.module)?;
        for module in load.unload {
            check_name("module", module)?;
        }
        let cancelled = || cancel.load(Ordering::SeqCst);

        if cancelled() {
            return Err(RwsError::Cancelled);
        }
        match self.execution()?.state {
            ExecState::Stopped => {}
            ExecState::Running => {
                return Err(RwsError::NotAllowed {
                    reason: NotAllowed::Running,
                });
            }
            ExecState::Unknown(word) => {
                return Err(unexpected(format!(
                    "the execution state is \"{word}\", which OpenStation does not know, and it \
                     loads a module only while the program is stopped."
                )));
            }
        }
        if cancelled() {
            return Err(RwsError::Cancelled);
        }
        self.upload(load.file, load.bytes)?;
        if cancelled() {
            return Err(RwsError::Cancelled);
        }
        if self.op_mode()?.is_manual() {
            self.gain_remote_access(cancel)?;
        }
        if cancelled() {
            return Err(RwsError::Cancelled);
        }

        let mut guard = self.mastership(self.dialect.program_domain())?;
        let loaded = load
            .unload
            .iter()
            .try_for_each(|module| guard.unload_module(load.task, module))
            .and_then(|()| guard.load_as(load.task, load.file, load.module, load.replace));
        // What became of the module is what is reported: a load that
        // worked must not read as failed because the release was refused
        // (a caller would send the module again). Mastership ends with
        // the session at the latest.
        let released = guard.release();
        loaded?;

        let listed = self
            .modules(load.task)?
            .iter()
            .any(|module| module.name.eq_ignore_ascii_case(load.module));
        if !listed {
            return Err(unexpected(format!(
                "it took module {module} for task {task} without an error, but its module list \
                 does not show {module} afterwards. Look at the controller's event log for what \
                 went wrong with the module.",
                module = load.module,
                task = load.task
            )));
        }
        Ok(LoadOutcome {
            release_refused: released.err(),
        })
    }

    /// Gives the mastership of the program back, for a session that still
    /// holds it because an earlier release was refused
    /// ([`LoadOutcome::release_refused`]).
    pub(crate) fn release_program_mastership(&mut self) -> Result<(), RwsError> {
        self.release_mastership(self.dialect.program_domain())
    }

    // ---- Remote access in manual mode ---------------------------------------------------

    /// Registers this session as a remote user: `POST /users` with
    /// `username`, `application`, `location` and `ulocale=remote`, all
    /// "used only as free-text information" (page
    /// `users_registration_page`). The user name is the session's.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for an empty or overlong text; the
    /// controller's refusal.
    pub fn register_remote(&mut self, app: &str, location: &str) -> Result<(), RwsError> {
        check_text("application name", app)?;
        check_text("location", location)?;
        let user = self.session.user().to_string();
        let fields = [
            ("username", user.as_str()),
            ("application", app),
            ("location", location),
            ("ulocale", "remote"),
        ];
        self.post(
            self.dialect.users(),
            &fields,
            "registering as a remote user",
            refused("to register OpenStation as a remote user"),
        )?;
        self.registered = self.session.cookies().header();
        Ok(())
    }

    /// Asks for remote access in manual mode: `POST /users/rmmp` with
    /// `privilege`; the controller answers "ACCEPTED(202)" and the person
    /// at the FlexPendant decides (page `user_rmmp_grant_request_page`).
    /// Poll with [`Rws::rmmp_poll`] at least every 10 seconds, or the
    /// controller forgets the request.
    ///
    /// # Errors
    ///
    /// The controller's refusal.
    pub fn rmmp_request(&mut self, privilege: Privilege) -> Result<(), RwsError> {
        self.post(
            self.dialect.rmmp(),
            &[("privilege", privilege.as_wire())],
            "asking for remote access in manual mode",
            refused("the request for remote access in manual mode"),
        )
        .map(drop)
    }

    /// Keeps a request for remote access alive and reads how it stands:
    /// `GET /users/rmmp/poll` (page `user_rmmp_poll_page`), then `GET
    /// /users/rmmp` (page `user_rmmp_resource_page`), whose `privilege`
    /// tells a grant.
    ///
    /// # Errors
    ///
    /// The refusal or failure of either request. A poll that is refused
    /// with "no such request" or "denied" is not an error: it is the
    /// state.
    pub fn rmmp_poll(&mut self) -> Result<RmmpPoll, RwsError> {
        let during = "waiting for remote access in manual mode";
        let target = self.dialect.rmmp_poll();
        let request = self.request("GET", target.clone());
        let answer = self.exchange(request, during)?;
        let http_status = answer.status;
        let (code, status) = if is_success(http_status) {
            let doc = xhtml::parse(&answer.body)?;
            let item = doc.item("user-rmmp-poll");
            (
                item.and_then(|i| i.span("code"))
                    .and_then(|code| code.trim().parse::<i64>().ok()),
                item.and_then(|i| value(i, "status")),
            )
        } else {
            let block = xhtml::parse(&answer.body).ok().and_then(|doc| doc.status);
            let code = block.as_ref().and_then(|block| block.code);
            if !matches!(code, Some(SYS_CTRL_E_NO_SUCH_REQUEST | SYS_CTRL_E_DENIED)) {
                return Err(self.refusal(
                    &answer,
                    target,
                    refused("to tell whether remote access in manual mode was given"),
                ));
            }
            let text = block
                .and_then(|block| block.msg)
                .and_then(|msg| tidy(&msg, MAX_VALUE));
            (code, text)
        };
        let (privilege, held_by_me) = self.rmmp_state()?;
        Ok(RmmpPoll {
            access: remote_access(code, &privilege, held_by_me),
            code,
            status,
            http_status,
            privilege,
            held_by_me,
        })
    }

    /// `privilege` and `rmmpheldbyme` of `GET /users/rmmp`.
    fn rmmp_state(&mut self) -> Result<(String, Option<bool>), RwsError> {
        let doc = self.get(
            self.dialect.rmmp(),
            "waiting for remote access in manual mode",
            "to tell who has remote access in manual mode",
        )?;
        read_rmmp_state(&doc)
    }

    /// Withdraws this client's request for remote access, or gives the
    /// access back: `POST /users/rmmp?action=cancel` (page
    /// `user_rmmp_cance_page`).
    ///
    /// # Errors
    ///
    /// The controller's refusal.
    pub fn rmmp_cancel(&mut self) -> Result<(), RwsError> {
        self.post(
            self.dialect.rmmp_cancel(),
            &[],
            "withdrawing the request for remote access",
            refused("to withdraw the request for remote access in manual mode"),
        )
        .map(drop)
    }

    /// Asks for `modify` access in manual mode and waits until the person
    /// at the FlexPendant allows it. Access this client already has is
    /// used as it is, so several modules ask once.
    // ASSUMPTION: the session registers as a remote user (`POST /users`)
    // once before its first request for remote access. That the request
    // needs it is not documented; registering is "free-text information"
    // only (docs/plan/m6-rws.md, R9).
    fn gain_remote_access(&mut self, cancel: &AtomicBool) -> Result<(), RwsError> {
        let (privilege, held_by_me) = self.rmmp_state()?;
        if privilege == "modify" && held_by_me != Some(false) {
            return Ok(());
        }
        let registered =
            self.registered.is_some() && self.registered == self.session.cookies().header();
        if !registered {
            self.register_remote(CLIENT_NAME, CLIENT_NAME)?;
        }
        self.rmmp_request(Privilege::Modify)?;
        let started = self.transport.clock.now();
        loop {
            if cancel.load(Ordering::SeqCst) {
                let _ = self.rmmp_cancel();
                return Err(RwsError::Cancelled);
            }
            let poll = self.rmmp_poll()?;
            match poll.access {
                RemoteAccess::Granted => return Ok(()),
                RemoteAccess::Denied | RemoteAccess::None => {
                    return Err(self.no_remote_access(
                        &poll,
                        "remote access in manual mode: it was denied on the FlexPendant, or \
                         nobody answered there in time",
                    ));
                }
                RemoteAccess::Pending => {}
            }
            let waited = self
                .transport
                .clock
                .now()
                .saturating_duration_since(started);
            if waited >= RMMP_LIMIT {
                // The question on the FlexPendant goes away with it.
                let _ = self.rmmp_cancel();
                let words = format!(
                    "remote access in manual mode: nobody allowed it on the FlexPendant within \
                     {} s",
                    RMMP_LIMIT.as_secs()
                );
                return Err(self.no_remote_access(&poll, &words));
            }
            if self.nap(RMMP_POLL_EVERY, cancel) {
                let _ = self.rmmp_cancel();
                return Err(RwsError::Cancelled);
            }
        }
    }

    /// The refusal for remote access that was not given, carrying the
    /// poll's own code and status text.
    fn no_remote_access(&self, poll: &RmmpPoll, words: &str) -> RwsError {
        RwsError::controller(
            poll.http_status,
            self.dialect.rmmp_poll(),
            refused(words),
            Some(&Status {
                code: poll.code,
                msg: poll.status.clone(),
            }),
        )
    }

    /// Waits for `total`, looking at `cancel` every [`CANCEL_LOOK`];
    /// whether it was set.
    fn nap(&self, total: Duration, cancel: &AtomicBool) -> bool {
        let mut left = total;
        while !left.is_zero() {
            if cancel.load(Ordering::SeqCst) {
                return true;
            }
            let slice = left.min(CANCEL_LOOK);
            self.transport.clock.sleep(slice);
            left -= slice;
        }
        cancel.load(Ordering::SeqCst)
    }

    // ---- Running ------------------------------------------------------------------------

    /// Sets the program pointer to `main`: `POST
    /// /rw/rapid/execution?action=resetpp`, "Data Params None" (page
    /// `rapid_execution_resetpp_page`). When the controller asks for
    /// mastership, it is taken for this one request.
    ///
    /// # Errors
    ///
    /// The controller's refusal.
    pub fn reset_pp(&mut self) -> Result<(), RwsError> {
        self.with_mastership_if_asked(|rws| {
            rws.post(
                rws.dialect.exec_resetpp(),
                &[],
                "setting the program pointer to main",
                refused("to set the program pointer to main"),
            )
            .map(drop)
        })
    }

    /// Sets the program pointer to a routine: `POST
    /// /rw/rapid/tasks/{task}/pcp?action=set-pp-routine` with `module` and
    /// `routine`; "Controller needs to be in auto mode." (page
    /// `rapid_task_pcp_set_to_routine`). When the controller asks for
    /// mastership, it is taken for this one request.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a name OpenStation does not send; the
    /// controller's refusal.
    // ASSUMPTION: the page's third field, `userlevel` ("{true | false}"),
    // is not sent. It is not marked Required and the manual does not say
    // what it does, so the controller's own default applies. To be settled
    // by the live controller checklist.
    pub fn pp_to_routine(
        &mut self,
        task: &str,
        module: &str,
        routine: &str,
    ) -> Result<(), RwsError> {
        check_name("task", task)?;
        check_name("module", module)?;
        check_name("routine", routine)?;
        let words = format!("to set the program pointer to routine {routine} of module {module}");
        self.with_mastership_if_asked(|rws| {
            rws.post(
                rws.dialect.pp_routine(task),
                &[("module", module), ("routine", routine)],
                "setting the program pointer",
                refused(&words),
            )
            .map(drop)
        })
    }

    /// Starts the program: `POST /rw/rapid/execution?action=start` with
    /// the page's six fields, all "Required": `regain=continue`,
    /// `execmode=continue`, `cycle`, `condition=none`, `stopatbp=disabled`,
    /// `alltaskbytsp=false` (page `rapid_execution_start_page`). When the
    /// controller asks for mastership, it is taken for this one request.
    ///
    /// This is the request as it is. The checks OpenStation makes before
    /// it starts a real robot (automatic mode, motors on, the speed) are
    /// the caller's: read [`Rws::panel`] first.
    ///
    /// # Errors
    ///
    /// The controller's refusal.
    pub fn start(&mut self, cycle: Cycle) -> Result<(), RwsError> {
        self.start_if(cycle, &|| true)
    }

    /// [`Rws::start`] that asks `go` at the last moment before the start
    /// request goes out: after the wait for the pace, and again before the
    /// request is repeated under mastership. When `go` says no, nothing
    /// more is sent and the answer is [`RwsError::Cancelled`].
    ///
    /// This is for the connection's worker, which must not send a start
    /// once a stop was asked for.
    pub(crate) fn start_if(&mut self, cycle: Cycle, go: &dyn Fn() -> bool) -> Result<(), RwsError> {
        let fields = [
            ("regain", "continue"),
            ("execmode", "continue"),
            ("cycle", cycle.as_wire()),
            ("condition", "none"),
            ("stopatbp", "disabled"),
            ("alltaskbytsp", "false"),
        ];
        self.with_mastership_if_asked(|rws| {
            // The pace first: `go` is asked when the request can go out
            // at once, not 50 ms before it does.
            rws.transport.wait();
            if !go() {
                return Err(RwsError::Cancelled);
            }
            rws.post(
                rws.dialect.exec_start(),
                &fields,
                "starting the program",
                refused("to start the program"),
            )
            .map(drop)
        })
    }

    /// Stops the program: `POST /rw/rapid/execution?action=stop` with
    /// `stopmode` and `usetsp=normal`, the page's default (page
    /// `rapid_execution_stop_page`). A stop goes out at once: it does not
    /// wait for the 50 ms between requests.
    ///
    /// # Errors
    ///
    /// The controller's refusal.
    pub fn stop(&mut self, mode: StopMode) -> Result<(), RwsError> {
        self.transport.urgent = true;
        let stopped = self.post(
            self.dialect.exec_stop(),
            &stop_fields(mode),
            "stopping the program",
            refused("to stop the program"),
        );
        self.transport.urgent = false;
        stopped.map(drop)
    }

    /// Sets the speed ratio: `POST
    /// /rw/panel/speedratio?action=setspeedratio` with `speed-ratio`,
    /// "between 0 and 100"; "Only supported in auto mode." (page
    /// `panel_speedratio_set_page`).
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a number over 100; the controller's
    /// refusal.
    pub fn set_speed_ratio(&mut self, pct: u8) -> Result<(), RwsError> {
        if pct > 100 {
            return Err(not_sent(format_args!(
                "{pct} is not a speed ratio. The speed ratio is a whole number from 0 to 100."
            )));
        }
        let text = pct.to_string();
        let words = format!("to set the speed ratio to {pct} %");
        self.post(
            self.dialect.speedratio_set(),
            &[("speed-ratio", text.as_str())],
            "setting the speed ratio",
            refused(&words),
        )
        .map(drop)
    }

    /// Switches the motors: `POST
    /// /rw/panel/ctrlstate?action=setctrlstate` with `ctrl-state`,
    /// "{motoron | motoroff}" (page `panel_ctrlstate_set_page`).
    ///
    /// # Errors
    ///
    /// The controller's refusal.
    pub fn set_motors(&mut self, on: bool) -> Result<(), RwsError> {
        let (state, words) = if on {
            ("motoron", "to switch the motors on")
        } else {
            ("motoroff", "to switch the motors off")
        };
        self.post(
            self.dialect.ctrlstate_set(),
            &[("ctrl-state", state)],
            "switching the motors",
            refused(words),
        )
        .map(drop)
    }

    // ---- Signals ------------------------------------------------------------------------

    /// One page of the signal list: `GET
    /// /rw/iosystem/signals?start=&limit=` (rev M, index,
    /// "Representation"). [`SignalPage::next`] tells where the list goes
    /// on.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a limit of 0; otherwise as
    /// [`Rws::identity`].
    pub fn signals(&mut self, start: usize, limit: usize) -> Result<SignalPage, RwsError> {
        if limit == 0 {
            return Err(not_sent(
                "a page of the signal list has at least one signal.",
            ));
        }
        self.signal_page(Some((start, limit)))
    }

    fn signal_page(&mut self, page: Option<(usize, usize)>) -> Result<SignalPage, RwsError> {
        let doc = self.get(
            self.dialect.signals(page),
            "reading the signal list",
            "to list its signals",
        )?;
        read_signal_page(&doc)
    }

    /// The whole signal list: the first page, then every `rel="next"`
    /// link until there is none ("If a list returns a link with a rel=next
    /// attribute, then there are more items to retrieve").
    ///
    /// # Errors
    ///
    /// As [`Rws::identity`], and [`RwsError::Protocol`] for a list that
    /// does not move on or has more pages than OpenStation follows.
    pub fn all_signals(&mut self) -> Result<Vec<Signal>, RwsError> {
        let mut all = Vec::new();
        let mut page = None;
        let mut reached = 0;
        for _ in 0..MAX_SIGNAL_PAGES {
            let read = self.signal_page(page)?;
            all.extend(read.signals);
            let Some(next) = read.next else {
                return Ok(all);
            };
            if next.start <= reached || next.limit == 0 {
                return Err(unexpected(
                    "the signal list's link to its next page does not move on.",
                ));
            }
            reached = next.start;
            page = Some((next.start, next.limit));
        }
        Err(unexpected(format!(
            "the signal list has more than the {MAX_SIGNAL_PAGES} pages OpenStation reads."
        )))
    }

    /// One signal: `GET /rw/iosystem/signals/{network}/{unit}/{signal}`
    /// (page `ios_signal_get_page`).
    ///
    /// # Errors
    ///
    /// As [`Rws::identity`]; a signal that does not exist is the
    /// controller's refusal.
    pub fn signal(&mut self, path: &SignalPath) -> Result<Signal, RwsError> {
        let words = format!("to read signal {path}");
        let doc = self.get(
            self.dialect.signal(&path.network, &path.unit, &path.name),
            "reading a signal",
            &words,
        )?;
        read_signal(the_item(&doc, "ios-signal", "a signal")?)
    }

    /// Writes a signal: `POST
    /// /rw/iosystem/signals/{network}/{device}/{signal}?action=set` with
    /// `lvalue`, the "logical signal value" (page `ios_signal_value_page`).
    /// Only `lvalue` is sent; the page's optional fields (mode, pulses,
    /// delay) are not used.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a value that is not a number; the
    /// controller's refusal.
    pub fn set_signal(&mut self, path: &SignalPath, lvalue: &str) -> Result<(), RwsError> {
        let is_number = lvalue.len() <= 32
            && number(lvalue).is_some()
            && lvalue
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'));
        if !is_number {
            return Err(not_sent(format_args!(
                "\"{}\" is not a signal value. A value is a number, such as 1 or 2.5.",
                shown(lvalue)
            )));
        }
        let words = format!("to set signal {path} to {lvalue}");
        self.post(
            self.dialect
                .signal_set(&path.network, &path.unit, &path.name),
            &[("lvalue", lvalue)],
            "setting a signal",
            refused(&words),
        )
        .map(drop)
    }

    // ---- Event log, motion --------------------------------------------------------------

    /// The messages of one domain of the event log, oldest first: `GET
    /// /rw/elog/{domain-number}` with `lang` and `elogseqnum` (page
    /// `elog_domain_get_page`). With `since`, only messages with a higher
    /// number are returned. The title and the description of a message
    /// come "only when lang parameter is provided" (`en`).
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a language that is not a short word;
    /// otherwise as [`Rws::identity`], and [`RwsError::Protocol`] for a
    /// message without its number.
    // ASSUMPTION: `elogseqnum=N` is sent for "from message N on". The page
    // names the parameter without saying what it does. The answer is
    // filtered and put in order here as well, so the result is the same
    // whichever way a controller reads the parameter, as long as it
    // returns the newer messages at all.
    pub fn elog(
        &mut self,
        domain: u32,
        since: Option<u64>,
        lang: Option<&str>,
    ) -> Result<Vec<ElogMessage>, RwsError> {
        if let Some(lang) = lang {
            let word = (2..=8).contains(&lang.len())
                && lang.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-');
            if !word {
                return Err(not_sent(format_args!(
                    "\"{}\" is not a language of the event log. A language is a short word, \
                     such as en.",
                    shown(lang)
                )));
            }
        }
        let doc = self.get(
            self.dialect.elog(domain, since, lang),
            "reading the event log",
            "to give its event log",
        )?;
        let mut messages = read_elog(&doc)?;
        if let Some(since) = since {
            messages.retain(|message| message.seq > since);
        }
        messages.sort_by_key(|message| message.seq);
        Ok(messages)
    }

    /// The six robot axes of a mechanical unit, `rax_1` to `rax_6` as the
    /// controller reports them: `GET
    /// /rw/motionsystem/mechunits/{mechunit}/jointtarget` (page
    /// `ms_mechunit_jointtarget_page`).
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a unit name OpenStation does not send;
    /// otherwise as [`Rws::identity`], and [`RwsError::Protocol`] for a
    /// value that is not a number.
    pub fn joints(&mut self, mechunit: &str) -> Result<[f64; 6], RwsError> {
        check_name("mechanical unit", mechunit)?;
        let words = format!("to give the axis positions of {mechunit}");
        let doc = self.get(
            self.dialect.jointtarget(mechunit),
            "reading the robot's axes",
            &words,
        )?;
        read_joints(&doc)
    }

    /// The base frame of a mechanical unit: `GET
    /// /rw/motionsystem/mechunits/{mechunit}/baseframe` (page
    /// `ms_mechunit_baseframe_page`).
    ///
    /// # Errors
    ///
    /// As [`Rws::joints`].
    pub fn base_frame(&mut self, mechunit: &str) -> Result<BaseFrame, RwsError> {
        check_name("mechanical unit", mechunit)?;
        let words = format!("to give the base frame of {mechunit}");
        let doc = self.get(
            self.dialect.baseframe(mechunit),
            "reading the base frame",
            &words,
        )?;
        read_base_frame(&doc)
    }

    // ---- Subscriptions ------------------------------------------------------------------

    /// Subscribes to resources, each with its priority: `POST
    /// /subscription` with the manual's body, `resources=1&1=/rw/...&1-p=1`
    /// (rev M, index, "Subscriptions"). The answer names the group, the
    /// WebSocket that carries the events, and the values now.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for no resource, for more than 64 of high
    /// priority, and for a resource that is not a path; the controller's
    /// refusal; [`RwsError::Protocol`] for an answer without its group or
    /// its `Location`, or with a first value outside what the manual
    /// documents. A subscription whose answer cannot be read is ended
    /// again, so that it does not use up one of the client's two groups.
    // ASSUMPTION: several resources are listed as the manual's sample
    // lists its one: each under its own number N, as the fields
    // `resources=N`, `N=<resource>` and `N-p=<priority>`. The manual's
    // body has a single resource (docs/plan/m6-rws.md, Fact 14). To be
    // settled by the live controller checklist.
    pub fn subscribe(
        &mut self,
        resources: &[(String, Priority)],
    ) -> Result<Subscription, RwsError> {
        if resources.is_empty() || resources.len() > MAX_RESOURCES {
            return Err(not_sent(format_args!(
                "a subscription names from 1 to {MAX_RESOURCES} resources, not {}.",
                resources.len()
            )));
        }
        let high = resources
            .iter()
            .filter(|(_, priority)| *priority == Priority::High)
            .count();
        if high > MAX_HIGH_PRIORITY {
            return Err(not_sent(format_args!(
                "{high} resources of high priority are more than the {MAX_HIGH_PRIORITY} Robot \
                 Web Services takes in one subscription."
            )));
        }
        for (resource, _) in resources {
            let is_path = resource.starts_with('/')
                && resource.len() <= MAX_VALUE
                && resource.bytes().all(|b| b.is_ascii_graphic());
            if !is_path {
                return Err(not_sent(format_args!(
                    "\"{}\" is not a resource to subscribe to. A resource is a path such as \
                     /rw/rapid/execution;ctrlexecstate.",
                    shown(resource)
                )));
            }
        }
        let numbers: Vec<String> = (1..=resources.len()).map(|n| n.to_string()).collect();
        let priorities: Vec<String> = numbers.iter().map(|n| format!("{n}-p")).collect();
        let mut fields: Vec<(&str, &str)> = Vec::with_capacity(resources.len() * 3);
        for (index, (resource, priority)) in resources.iter().enumerate() {
            fields.push(("resources", numbers[index].as_str()));
            fields.push((numbers[index].as_str(), resource.as_str()));
            fields.push((priorities[index].as_str(), priority.as_wire()));
        }
        let answer = self.post(
            self.dialect.subscription(),
            &fields,
            "subscribing to events",
            refused("the subscription to its events"),
        )?;
        read_subscription(&answer).inspect_err(|_| {
            // The controller made the subscription. One whose answer
            // cannot be read must not stay behind: a client has only two
            // groups.
            let group = xhtml::parse(&answer.body)
                .ok()
                .and_then(|doc| group_of(&doc));
            if let Some(group) = group {
                let _ = self.unsubscribe(&group);
            }
        })
    }

    /// Ends a subscription: `DELETE /subscription/{group-id}` (page
    /// `subsrv_group_unsub_page`).
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a group id OpenStation does not send;
    /// the controller's refusal.
    pub fn unsubscribe(&mut self, group: &str) -> Result<(), RwsError> {
        if !is_group_id(group) {
            return Err(not_sent(format_args!(
                "\"{}\" is not the id of a subscription group.",
                shown(group)
            )));
        }
        let request = self.request("DELETE", self.dialect.subscription_group(group));
        self.accepted(
            request,
            "ending a subscription",
            refused("to end the subscription"),
        )
        .map(drop)
    }

    // ---- The session --------------------------------------------------------------------

    /// Asks for the controller state when no request went out for
    /// [`KEEPALIVE_AFTER`], so that the session and its subscriptions stay.
    /// Call it regularly while the session is otherwise quiet.
    ///
    /// # Errors
    ///
    /// The refusal or failure of the request.
    pub fn keepalive_if_idle(&mut self) -> Result<(), RwsError> {
        let now = self.transport.clock.now();
        let idle = self
            .transport
            .last
            .is_none_or(|last| now.saturating_duration_since(last) >= KEEPALIVE_AFTER);
        if idle {
            self.get(
                self.dialect.ctrlstate(),
                "keeping the session alive",
                "to give its controller state",
            )?;
        }
        Ok(())
    }

    /// Logs out: `GET /logout`, which "Logs out the user and removes the
    /// associated session" (page `root_resource_logout_page`). Mastership
    /// and subscriptions of the session end with it.
    ///
    /// # Errors
    ///
    /// The refusal or failure of the request; the session may then still
    /// exist on the controller.
    pub fn logout(mut self) -> Result<(), RwsError> {
        let request = self.request("GET", self.dialect.logout());
        self.accepted(request, "logging out", refused("to log out"))?;
        self.session.forget();
        self.publish_cookies();
        Ok(())
    }
}

/// Mastership of a domain, held until [`MastershipGuard::release`] or the
/// end of the guard's life. It stands in for the client: every request of
/// [`Rws`] can be made through it.
pub struct MastershipGuard<'a> {
    rws: &'a mut Rws,
    domain: Domain,
    held: bool,
}

impl MastershipGuard<'_> {
    /// The domain that is held.
    #[must_use]
    pub fn domain(&self) -> Domain {
        self.domain
    }

    /// Gives the mastership back and reports how that went: `POST
    /// /rw/mastership/{domain}?action=release`.
    ///
    /// # Errors
    ///
    /// The controller's refusal; the mastership then ends with the
    /// session.
    pub fn release(mut self) -> Result<(), RwsError> {
        self.held = false;
        self.rws.release_mastership(self.domain)
    }
}

impl fmt::Debug for MastershipGuard<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MastershipGuard")
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

impl Deref for MastershipGuard<'_> {
    type Target = Rws;

    fn deref(&self) -> &Rws {
        self.rws
    }
}

impl DerefMut for MastershipGuard<'_> {
    fn deref_mut(&mut self) -> &mut Rws {
        self.rws
    }
}

/// Dropping the guard gives the mastership back, without a report: an
/// error path must not leave the controller's program locked.
impl Drop for MastershipGuard<'_> {
    fn drop(&mut self) {
        if self.held {
            let _ = self.rws.release_mastership(self.domain);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::http::TcpTransport;
    use crate::mock::{MockController, MockOptions, RmmpScript};
    use std::sync::{Arc, Mutex};

    const USER: &str = "Default User";
    const PASSWORD: &str = "robotics";

    /// A module the mock can keep: `main` is lines 3 and 4.
    const STATION: &str =
        "MODULE Station\n  PROC main()\n    MoveJ p10;\n    MoveL p20;\n  ENDPROC\nENDMODULE\n";

    /// One of the manual's example documents, by its name in the reader's
    /// tests.
    fn manual(name: &str) -> Doc {
        let (_, text) = crate::xhtml::tests::FIXTURES
            .iter()
            .find(|(known, _)| *known == name)
            .unwrap_or_else(|| panic!("no fixture {name}"));
        xhtml::parse(text.as_bytes()).unwrap()
    }

    fn doc(text: &str) -> Doc {
        xhtml::parse(text.as_bytes()).unwrap()
    }

    fn protocol(error: RwsError) -> String {
        match error {
            RwsError::Protocol(text) => text,
            other => panic!("not a protocol error: {other:?}"),
        }
    }

    /// A clock that stands still unless it is told to wait or moved on.
    #[derive(Clone)]
    struct FakeClock {
        start: Instant,
        /// The time gone by, and every wait that was asked for.
        state: Arc<Mutex<(Duration, Vec<Duration>)>>,
    }

    impl FakeClock {
        fn new() -> Self {
            Self {
                start: Instant::now(),
                state: Arc::new(Mutex::new((Duration::ZERO, Vec::new()))),
            }
        }

        fn advance(&self, time: Duration) {
            self.state.lock().unwrap().0 += time;
        }

        fn elapsed(&self) -> Duration {
            self.state.lock().unwrap().0
        }

        /// The waits asked for since the last call.
        fn take_sleeps(&self) -> Vec<Duration> {
            std::mem::take(&mut self.state.lock().unwrap().1)
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.start + self.state.lock().unwrap().0
        }

        fn sleep(&self, time: Duration) {
            let mut state = self.state.lock().unwrap();
            state.0 += time;
            state.1.push(time);
        }
    }

    fn config(mock: &MockController) -> Config {
        Config::new(
            format!("127.0.0.1:{}", mock.port()),
            USER,
            Secret::new(PASSWORD),
        )
    }

    fn connect_with(mock: &MockController, clock: &FakeClock) -> Rws {
        let transport = TcpTransport::new("127.0.0.1", mock.port());
        Rws::connect_with_clock(config(mock), Box::new(transport), Box::new(clock.clone()))
            .unwrap()
            .0
    }

    fn not_sent_text(result: Result<impl fmt::Debug, RwsError>) -> String {
        match result {
            Err(RwsError::NotAllowed {
                reason: NotAllowed::NotSent(text),
            }) => text,
            other => panic!("not held back: {other:?}"),
        }
    }

    /// Names, files and signal places: what is sent, and what is refused
    /// with the rule.
    #[test]
    fn names_files_and_signal_places_are_checked() {
        for good in ["T_ROB1", "Station", "main", "a", &"x".repeat(64)] {
            check_name("task", good).unwrap();
        }
        for bad in [
            "",
            "1st",
            "_x",
            "T ROB1",
            "T-ROB1",
            "a/b",
            "..",
            "caf\u{e9}",
            "a\r\nb",
            &"x".repeat(65),
        ] {
            assert!(check_name("task", bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            not_sent_text(check_name("task", "T ROB1")),
            "Not sent: \"T ROB1\" is not a task name. A task name has letters, digits and _ \
             only, starts with a letter and has at most 64 characters."
        );

        for good in [
            "Station.mod",
            "a.MOD",
            "My-Module_2.modx",
            "user.sys",
            "p.pgf",
            "_x.mod",
        ] {
            let remote = RemotePath::home(good).unwrap();
            assert_eq!(remote.file(), good);
            assert_eq!(remote.to_string(), format!("$home/{good}"));
            assert_eq!(RemotePath::parse(&format!("$home/{good}")).unwrap(), remote);
            assert_eq!(RemotePath::parse(&format!("$HOME/{good}")).unwrap(), remote);
        }
        assert_eq!(RemotePath::home("Station.mod").unwrap().stem(), "Station");
        assert_eq!(RemotePath::home("a.b.mod").unwrap().stem(), "a.b");
        for bad in [
            "",
            ".mod",
            "..mod",
            "-x.mod",
            "Station",
            "Station.txt",
            "Station.mod.exe",
            "dir/Station.mod",
            "../Station.mod",
            "St ation.mod",
            "St%2Fation.mod",
            "caf\u{e9}.mod",
            &format!("{}.mod", "x".repeat(100)),
        ] {
            assert!(RemotePath::home(bad).is_err(), "{bad:?}");
        }
        for bad in [
            "Station.mod",
            "$temp/Station.mod",
            "$Home/Station.mod",
            "$home/../Station.mod",
            "$home/sub/Station.mod",
            "/hd0a/Station.mod",
        ] {
            assert!(RemotePath::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            not_sent_text(RemotePath::parse("$temp/Station.mod")),
            "Not sent: \"$temp/Station.mod\" is not a file OpenStation sends to a controller. \
             It sends $home/<name>, where the name has letters, digits, _, - and . only and \
             ends in .mod, .modx, .sys or .pgf."
        );

        let path = SignalPath::parse("Virtual1/Board1/do1").unwrap();
        assert_eq!(
            (path.network(), path.unit(), path.name()),
            ("Virtual1", "Board1", "do1")
        );
        assert_eq!(path.to_string(), "Virtual1/Board1/do1");
        assert_eq!(
            SignalPath::new("Local", "DRV_1", "DRV1K1").unwrap().name(),
            "DRV1K1"
        );
        for bad in [
            "do1",
            "Board1/do1",
            "a/b/c/d",
            "a//c",
            "a/../c",
            "a/./c",
            "a/b/c\n",
        ] {
            assert!(SignalPath::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            not_sent_text(SignalPath::parse("do1")),
            "Not sent: \"do1\" is not the place of a signal. OpenStation addresses a signal as \
             network/unit/name, three parts without \"/\"."
        );
    }

    /// Every decoder reads the manual's own example document of its page.
    #[test]
    fn decoders_read_the_manuals_examples() {
        assert_eq!(
            read_identity(&manual("identity")).unwrap(),
            Identity {
                name: "CTRL-NAME".to_string(),
                id: Some("CTRL-ID".to_string()),
                ctrl_type: Some("Real Controller".to_string()),
                mac: Some("00:00:00:00:00:00".to_string()),
                level: Some("System Level".to_string()),
            }
        );
        assert_eq!(
            read_system(&manual("system")).unwrap(),
            SystemInfo {
                rwversion: "6.05.0047".to_string(),
                rwversionname: Some("6.05.00.00 Internal build 0047".to_string()),
                name: Some("6.05.0047".to_string()),
                sysid: Some("{14C798C8-3C47-4E4C-8CD4-040EC9483A10}".to_string()),
                options: vec![
                    "RobotWare Base".to_string(),
                    "English".to_string(),
                    "614-1 FTP and NFS client".to_string(),
                ],
            }
        );
        assert_eq!(
            read_ctrlstate(&manual("ctrlstate")).unwrap(),
            CtrlState::MotorOn
        );
        assert_eq!(read_opmode(&manual("opmode")).unwrap(), OpMode::ManR);
        assert_eq!(read_speedratio(&manual("speedratio")).unwrap(), 100);
        assert_eq!(
            read_execution(&manual("execution")).unwrap(),
            Execution {
                state: ExecState::Stopped,
                cycle: ReportedCycle::Forever,
            }
        );

        // The example's task words are cut short ("link", "read"): they
        // are not the listed words, and are kept as they are.
        let tasks = read_tasks(&manual("tasks")).unwrap();
        assert_eq!(
            tasks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["T_ROB1", "T_ROB2"]
        );
        assert_eq!(tasks[0].kind, "norm");
        assert_eq!(tasks[0].state, TaskState::Unknown("link".to_string()));
        assert_eq!(tasks[0].exec, TaskExecState::Unknown("read".to_string()));
        assert_eq!(tasks[0].active, "On");
        assert!(tasks[0].is_motion_task());

        let place = |line, col| Position { line, col };
        let pointer = Pointer {
            module: "module_test".to_string(),
            routine: "main".to_string(),
            begin: place(9, 8),
            end: place(9, 20),
        };
        assert_eq!(
            read_pointers(&manual("pcp")).unwrap(),
            Pointers {
                program: Some(pointer.clone()),
                // `begposition` and `modulemame`, as printed.
                motion: Some(pointer),
            }
        );

        assert_eq!(
            read_modules(&manual("modules")).unwrap(),
            [
                ("user", ModuleKind::System),
                ("BASE", ModuleKind::System),
                ("MainModule", ModuleKind::Program),
            ]
            .map(|(name, kind)| ModuleInfo {
                name: name.to_string(),
                kind
            })
        );

        assert_eq!(
            read_rmmp_state(&manual("rmmp")).unwrap(),
            ("none".to_string(), Some(true))
        );

        let signal = manual("signal");
        assert_eq!(
            read_signal(signal.item("ios-signal").unwrap()).unwrap(),
            Signal {
                path: "Local/DRV_1/DRV1CHAIN2".to_string(),
                name: "DRV1CHAIN2".to_string(),
                kind: SignalKind::Do,
                lvalue: "0".to_string(),
                lstate: Some("not simulated".to_string()),
                pvalue: Some("0".to_string()),
                quality: Some("1".to_string()),
            }
        );
        let page = read_signal_page(&manual("signals page")).unwrap();
        assert_eq!(
            page.next,
            Some(PageRef {
                start: 200,
                limit: 200
            })
        );
        assert_eq!(page.signals.len(), 1);
        assert_eq!(page.signals[0].path, "Local/DRV_1/DRV1TESTE2");
        // Outside the two documented words, and kept.
        assert_eq!(page.signals[0].lstate.as_deref(), Some("blocked"));
        assert_eq!(page.signals[0].pvalue, None);

        let log = read_elog(&manual("elog")).unwrap();
        assert_eq!(log.iter().map(|m| m.seq).collect::<Vec<_>>(), [5, 4, 3]);
        assert_eq!(log[0].kind, ElogKind::StateChange);
        assert_eq!(log[0].code, Some(10015));
        assert_eq!(log[0].src_name.as_deref(), Some("MC0"));
        assert_eq!(log[0].tstamp.as_deref(), Some("2013-09-08 T 11:22:09"));
        assert_eq!(log[0].title, None);
        assert!(log[0].args.is_empty());
        // The third message spells its type `msg-type`.
        assert_eq!(log[2].kind, ElogKind::StateChange);
        assert_eq!(log[2].args, ["TRAFO", "trafo_dm1"]);

        let subscribed = Response {
            status: 201,
            headers: vec![("Location".to_string(), "ws://localhost/poll/4".to_string())],
            body: crate::xhtml::tests::FIXTURES
                .iter()
                .find(|(name, _)| *name == "subscribed")
                .unwrap()
                .1
                .as_bytes()
                .to_vec(),
        };
        assert_eq!(
            read_subscription(&subscribed).unwrap(),
            Subscription {
                group: "4".to_string(),
                ws_path: "/poll/4".to_string(),
                initial: vec![EventKind::Exec(ExecState::Stopped)],
            }
        );
    }

    /// Pointers: both spellings of the end and of the module, a pointer
    /// that is not set, and a place that is no place.
    #[test]
    fn pointer_places_and_unset_pointers() {
        let item = |spans: &str| {
            doc(&format!(
                "<li class=\"pcp-info\" title=\"progpointer\">{spans}</li>"
            ))
        };
        let span = |name: &str, text: &str| format!("<span class=\"{name}\">{text}</span>");

        let unset = item(&format!(
            "{}{}{}{}",
            span("beginposition", ""),
            span("endposition", " "),
            span("modulemame", ""),
            span("routinename", "")
        ));
        assert_eq!(
            read_pointers(&unset).unwrap(),
            Pointers {
                program: None,
                motion: None
            }
        );
        assert_eq!(read_pointers(&doc("<ul></ul>")).unwrap().program, None);

        // `modulename` spelled right, and an empty `endposition` beside a
        // filled `begposition`.
        let spelled = item(&format!(
            "{}{}{}{}{}",
            span("beginposition", " 12 , 5 "),
            span("endposition", ""),
            span("begposition", "12,40"),
            span("modulename", "Station"),
            span("routinename", "main")
        ));
        assert_eq!(
            read_pointers(&spelled).unwrap().program,
            Some(Pointer {
                module: "Station".to_string(),
                routine: "main".to_string(),
                begin: Position { line: 12, col: 5 },
                end: Position { line: 12, col: 40 },
            })
        );

        for bad in ["9", "9;8", "a,b", "-1,2", "9,8,7", "9,"] {
            let broken = item(&format!(
                "{}{}{}",
                span("beginposition", bad),
                span("endposition", "9,20"),
                span("modulemame", "m")
            ));
            assert_eq!(
                protocol(read_pointers(&broken).unwrap_err()),
                format!("a pointer's place is \"{bad}\", not a line and a column."),
            );
        }
        // A module without any place is half an answer, not "not set".
        let half = item(&span("modulemame", "Station"));
        assert_eq!(
            protocol(read_pointers(&half).unwrap_err()),
            "a pointer's place is \"\", not a line and a column."
        );
        // Another title is not a pointer OpenStation knows.
        let other = doc(
            "<li class=\"pcp-info\" title=\"else\"><span class=\"beginposition\">x</span></li>",
        );
        assert_eq!(read_pointers(&other).unwrap().program, None);
    }

    /// A value outside what the manual documents is named, never taken.
    #[test]
    fn values_outside_the_documented_range_are_refused() {
        let ratio = |text: &str| {
            read_speedratio(&doc(&format!(
                "<li class=\"pnl-speedratio\"><span class=\"speedratio\">{text}</span></li>"
            )))
        };
        assert_eq!(ratio("0").unwrap(), 0);
        assert_eq!(ratio(" 37 ").unwrap(), 37);
        for bad in ["101", "-1", "50%", "fast", "1e1", "256"] {
            assert_eq!(
                protocol(ratio(bad).unwrap_err()),
                format!("the speed ratio is \"{bad}\", not a number from 0 to 100.")
            );
        }
        assert_eq!(
            protocol(ratio("").unwrap_err()),
            "the answer about the speed ratio has no \"speedratio\" value."
        );
        assert_eq!(
            protocol(read_speedratio(&doc("<html><body></body></html>")).unwrap_err()),
            "the answer about the speed ratio has no \"pnl-speedratio\" item."
        );

        let joints = |values: [&str; 6]| {
            let spans: String = values
                .iter()
                .enumerate()
                .map(|(i, v)| format!("<span class=\"rax_{}\">{v}</span>", i + 1))
                .collect();
            read_joints(&doc(&format!("<li class=\"ms-jointtarget\">{spans}</li>")))
        };
        assert_eq!(
            joints(["0", "-12.5", "90", "1e1", " 45.25 ", "360"]).unwrap(),
            [0.0, -12.5, 90.0, 10.0, 45.25, 360.0]
        );
        for bad in ["NaN", "inf", "ten", "1,5"] {
            assert_eq!(
                protocol(joints(["0", "0", bad, "0", "0", "0"]).unwrap_err()),
                format!("\"rax_3\" of the robot's axes is \"{bad}\", not a number.")
            );
        }
        let frame = read_base_frame(&doc(
            "<li class=\"ms-mechunit-baseframe\"><span class=\"x\">1</span><span \
             class=\"y\">2</span><span class=\"z\">3</span><span class=\"q1\">1</span><span \
             class=\"q2\">0</span><span class=\"q3\">0</span></li>",
        ));
        assert_eq!(
            protocol(frame.unwrap_err()),
            "the answer about the base frame has no \"q4\" value."
        );

        // A word the manual does not list is kept, not refused.
        assert_eq!(
            ExecState::from_wire("paused"),
            ExecState::Unknown("paused".to_string())
        );
        assert_eq!(ExecState::from_wire("running").to_string(), "running");
        assert_eq!(
            ReportedCycle::from_wire("oncedone"),
            ReportedCycle::OnceDone
        );
        assert_eq!(ModuleKind::from_wire("progmod").as_wire(), "progmod");
        for (word, kind) in [
            ("DO", SignalKind::Do),
            ("DI", SignalKind::Di),
            ("AO", SignalKind::Ao),
            ("AI", SignalKind::Ai),
            ("GI", SignalKind::Gi),
            ("GO", SignalKind::Go),
        ] {
            assert_eq!(SignalKind::from_wire(word), kind);
            assert_eq!(kind.as_wire(), word);
        }
        for (word, state) in [
            ("empty", TaskState::Empty),
            ("initiated", TaskState::Initiated),
            ("linked", TaskState::Linked),
            ("loaded", TaskState::Loaded),
        ] {
            assert_eq!(TaskState::from_wire(word), state);
        }
        for (word, state) in [
            ("ready", TaskExecState::Ready),
            ("stopped", TaskExecState::Stopped),
            ("started", TaskExecState::Started),
            ("uninitialized", TaskExecState::Uninitialized),
        ] {
            assert_eq!(TaskExecState::from_wire(word), state);
        }
        for (word, kind) in [
            ("1", ElogKind::StateChange),
            ("2", ElogKind::Warning),
            ("3", ElogKind::Error),
        ] {
            assert_eq!(ElogKind::from_wire(word), kind);
        }
        // An event log message without its number cannot be put in order.
        let untitled = doc("<li class=\"elog-message-li\" title=\"/rw/elog/0/x\"></li>");
        assert_eq!(
            protocol(read_elog(&untitled).unwrap_err()),
            "a message of the event log is titled \"/rw/elog/0/x\", which does not end in its \
             number."
        );
        // The words that go out.
        assert_eq!(
            [Cycle::Once, Cycle::Forever, Cycle::AsIs].map(Cycle::as_wire),
            ["once", "forever", "asis"]
        );
        assert_eq!(
            [
                StopMode::Stop,
                StopMode::Cycle,
                StopMode::Instruction,
                StopMode::Quick
            ]
            .map(StopMode::as_wire),
            ["stop", "cycle", "instr", "qstop"]
        );
        assert_eq!(
            [Privilege::Modify, Privilege::Exec].map(Privilege::as_wire),
            ["modify", "exec"]
        );
        assert_eq!(
            [Priority::Low, Priority::Medium, Priority::High].map(Priority::as_wire),
            ["0", "1", "2"]
        );
    }

    /// The decision about remote access: the privilege tells a grant, and
    /// the poll's codes are understood where they come.
    #[test]
    fn rmmp_reads_the_grant_from_the_privilege() {
        use RemoteAccess::{Denied, Granted, None as NoRequest, Pending};
        let unknown_code = Some(12_345);
        let cases = [
            // The privilege alone, with a poll that says nothing useful.
            (None, "modify", Some(true), Granted),
            (unknown_code, "modify", Some(true), Granted),
            (None, "exec", None, Granted),
            (None, "pending modify", Some(true), Pending),
            (None, "pending exec", None, Pending),
            (None, "none", Some(true), NoRequest),
            // The manual's poll example: no such request.
            (
                Some(SYS_CTRL_E_NO_SUCH_REQUEST),
                "none",
                Some(true),
                NoRequest,
            ),
            // Someone else's request or grant is not this client's.
            (None, "modify", Some(false), NoRequest),
            (None, "pending modify", Some(false), NoRequest),
            // The codes, where a controller sends them.
            (Some(SYS_CTRL_E_DENIED), "none", Some(true), Denied),
            (Some(SYS_CTRL_E_DENIED), "modify", Some(true), Denied),
            (Some(SYS_CTRL_S_GRANTED), "none", None, Granted),
            (Some(SYS_CTRL_S_PENDING), "none", None, Pending),
            // The privilege wins over "no such request".
            (
                Some(SYS_CTRL_E_NO_SUCH_REQUEST),
                "modify",
                Some(true),
                Granted,
            ),
            // A word OpenStation does not know is never a grant.
            (None, "something new", Some(true), Pending),
            (None, "", None, Pending),
        ];
        for (code, privilege, held_by_me, want) in cases {
            assert_eq!(
                remote_access(code, privilege, held_by_me),
                want,
                "{code:?} {privilege:?} {held_by_me:?}"
            );
        }
        // The manual's two example documents together: nothing asked.
        let poll = manual("rmmp poll");
        let item = poll.item("user-rmmp-poll").unwrap();
        let code = item.span("code").unwrap().parse::<i64>().ok();
        assert_eq!(code, Some(SYS_CTRL_E_NO_SUCH_REQUEST));
        assert_eq!(value(item, "status").as_deref(), Some("NO SUCH REQUEST"));
        let (privilege, held) = read_rmmp_state(&manual("rmmp")).unwrap();
        assert_eq!(remote_access(code, &privilege, held), NoRequest);
    }

    /// Events from a whole document and from a bare item, in the manual's
    /// own examples; the program pointer event under both of its class
    /// names; what is not known is skipped.
    #[test]
    fn events_are_read_from_documents_and_fragments() {
        assert_eq!(
            events_of(&manual("subscribed")).unwrap(),
            [EventKind::Exec(ExecState::Stopped)]
        );
        assert!(
            events_of(&manual("subscribed, no event"))
                .unwrap()
                .is_empty()
        );
        let pointer = EventKind::ProgramPointer(Pointer {
            module: "MainModule".to_string(),
            routine: "routine1".to_string(),
            begin: Position { line: 3, col: 3 },
            end: Position { line: 3, col: 122 },
        });
        assert_eq!(events_of(&manual("pp event")).unwrap(), [pointer]);
        // Printed with `< a`, an unclosed link and `simulated>`.
        assert_eq!(
            events_of(&manual("signal event")).unwrap(),
            [EventKind::Signal {
                path: "Virtual/Board1/do1".to_string(),
                lvalue: "0".to_string(),
            }]
        );

        let panel = "<ul><li class=\"pnl-ctrlstate-ev\"><span class=\"ctrlstate\">motoroff</span></li>\
             <li class=\"pnl-opmode-ev\"><span class=\"opmode\">MANR</span></li>\
             <li class=\"pnl-speedratio-ev\"><span class=\"speedratio\">25</span></li>\
             <li class=\"some-new-ev\"><span class=\"x\">1</span></li>\
             <li class=\"rap-ctrlexecstate-ev\"><span class=\"ctrlexecstate\">running</span></li></ul>";
        assert_eq!(
            decode_events(panel.as_bytes()).unwrap(),
            [
                EventKind::Ctrl(CtrlState::MotorOff),
                EventKind::OpMode(OpMode::ManR),
                EventKind::Speed(25),
                EventKind::Exec(ExecState::Running),
            ]
        );

        for (bad, want) in [
            (
                "<li class=\"pnl-speedratio-ev\"><span class=\"speedratio\">200</span></li>",
                "the speed ratio is \"200\", not a number from 0 to 100.",
            ),
            (
                "<li class=\"rap-ctrlexecstate-ev\"></li>",
                "the answer about an execution event has no \"ctrlexecstate\" value.",
            ),
            (
                "<li class=\"ios-signalstate-ev\"><span class=\"lvalue\">1</span></li>",
                "a signal event does not say which signal it is about.",
            ),
            (
                "<li class=\"rap-pp-ev\"><span class=\"module-name\">M</span><span \
                 class=\"BegPosLine\">x</span></li>",
                "a program pointer event has the place \"x\", not a number.",
            ),
        ] {
            assert_eq!(protocol(decode_events(bad.as_bytes()).unwrap_err()), want);
        }
    }

    /// Only the path of a `Location` is kept, whatever host it names.
    #[test]
    fn location_gives_only_its_path() {
        for (location, want) in [
            ("ws://localhost/poll/4", Some("/poll/4")),
            ("ws://127.0.0.1:8080/poll/12", Some("/poll/12")),
            ("wss://elsewhere.example/poll/1", Some("/poll/1")),
            (" /poll/7 ", Some("/poll/7")),
            ("ws://localhost", None),
            ("poll/4", None),
            ("ws://host/po ll", None),
            ("ws://host/poll/\r\nX: y", None),
            ("", None),
        ] {
            assert_eq!(location_path(location).as_deref(), want, "{location:?}");
        }
        for (group, ok) in [
            ("4", true),
            ("group-1_a", true),
            ("", false),
            ("1/2", false),
            ("..", false),
            ("1?x", false),
        ] {
            assert_eq!(is_group_id(group), ok, "{group:?}");
        }
        // An answer without its group or its address is not a
        // subscription.
        let body = b"<html><body><div class=\"state\"></div></body></html>".to_vec();
        let no_group = Response {
            status: 201,
            headers: vec![("Location".to_string(), "ws://x/poll/1".to_string())],
            body,
        };
        assert_eq!(
            protocol(read_subscription(&no_group).unwrap_err()),
            "the answer to the subscription does not name its group."
        );
        let no_location = Response {
            status: 201,
            headers: Vec::new(),
            body: b"<a href=\"subscription/1\" rel=\"group\"/>".to_vec(),
        };
        assert_eq!(
            protocol(read_subscription(&no_location).unwrap_err()),
            "the answer to the subscription has no Location header with the address of its \
             events."
        );
    }

    /// Which refusals ask for mastership.
    #[test]
    fn only_a_refusal_for_want_of_mastership_is_repeated() {
        let refusal = |status: u16, code: Option<i64>| {
            RwsError::controller(
                status,
                "/rw/rapid/execution?action=start",
                refused("to start the program"),
                Some(&Status { code, msg: None }),
            )
        };
        assert!(asks_for_mastership(&refusal(
            403,
            Some(SYS_CTRL_E_MASTER_REJECT)
        )));
        assert!(asks_for_mastership(&refusal(
            400,
            Some(SYS_CTRL_E_MASTER_REJECT)
        )));
        // "The resource is not held by caller" says the same of the
        // caller, whatever the status.
        assert!(asks_for_mastership(&refusal(
            403,
            Some(SYS_CTRL_E_RESOURCE_NOT_HELD)
        )));
        assert!(asks_for_mastership(&refusal(
            400,
            Some(SYS_CTRL_E_RESOURCE_NOT_HELD)
        )));
        assert!(asks_for_mastership(&refusal(403, None)));
        // The wrong mode, held by someone else, a bad argument: not this.
        for code in [-1_073_445_860, -1_073_445_862, -1_073_445_879] {
            assert!(!asks_for_mastership(&refusal(403, Some(code))), "{code}");
        }
        assert!(!asks_for_mastership(&refusal(400, None)));
        assert!(!asks_for_mastership(&RwsError::Cancelled));
    }

    /// Requests go out at least 50 ms apart, the two of a sign-in
    /// included; a stop goes out at once.
    #[test]
    fn requests_keep_fifty_milliseconds_apart_and_a_stop_goes_at_once() {
        let mock = MockController::start(MockOptions::default()).unwrap();
        let clock = FakeClock::new();
        let mut rws = connect_with(&mock, &clock);
        // Signing in took three requests on a clock that stands still:
        // the 401, the answer to it, and the system. Each but the first
        // waited the whole interval.
        assert_eq!(mock.log().len(), 3);
        assert_eq!(clock.take_sleeps(), [MIN_INTERVAL; 2]);

        rws.execution().unwrap();
        rws.execution().unwrap();
        assert_eq!(clock.take_sleeps(), [MIN_INTERVAL; 2]);

        // Part of the interval has gone by: only the rest is waited.
        clock.advance(Duration::from_millis(30));
        rws.execution().unwrap();
        assert_eq!(clock.take_sleeps(), [Duration::from_millis(20)]);

        // All of it has gone by: no wait.
        clock.advance(MIN_INTERVAL);
        rws.execution().unwrap();
        assert!(clock.take_sleeps().is_empty());

        // A stop right behind another request does not wait.
        rws.execution().unwrap();
        clock.take_sleeps();
        rws.stop(StopMode::Stop).unwrap();
        assert!(clock.take_sleeps().is_empty(), "a stop waited");
        assert_eq!(
            mock.log().last().map(String::as_str),
            Some("POST /rw/rapid/execution?action=stop 204")
        );
        // And the pace is back for the request after it.
        rws.execution().unwrap();
        assert_eq!(clock.take_sleeps(), [MIN_INTERVAL]);
    }

    /// The keep-alive asks only after 20 quiet seconds, and then once.
    #[test]
    fn keepalive_asks_after_twenty_idle_seconds() {
        let mock = MockController::start(MockOptions::default()).unwrap();
        let clock = FakeClock::new();
        let mut rws = connect_with(&mock, &clock);
        let asked = |mock: &MockController| {
            mock.log()
                .iter()
                .filter(|line| *line == "GET /rw/panel/ctrlstate 200")
                .count()
        };

        rws.keepalive_if_idle().unwrap();
        assert_eq!(asked(&mock), 0, "asked right after signing in");
        clock.advance(KEEPALIVE_AFTER - Duration::from_millis(1));
        rws.keepalive_if_idle().unwrap();
        assert_eq!(asked(&mock), 0, "asked a moment early");
        clock.advance(Duration::from_millis(1));
        rws.keepalive_if_idle().unwrap();
        assert_eq!(asked(&mock), 1);
        // That request counts: the session is not idle any more.
        rws.keepalive_if_idle().unwrap();
        assert_eq!(asked(&mock), 1);
        // Any other request counts the same.
        clock.advance(KEEPALIVE_AFTER - Duration::from_secs(1));
        rws.execution().unwrap();
        clock.advance(Duration::from_secs(2));
        rws.keepalive_if_idle().unwrap();
        assert_eq!(asked(&mock), 1);
        clock.advance(KEEPALIVE_AFTER);
        rws.keepalive_if_idle().unwrap();
        assert_eq!(asked(&mock), 2);
    }

    /// Nobody answers at the FlexPendant: after two minutes OpenStation
    /// gives up, withdraws its request and says what happened. The clock
    /// is a test clock, so the two minutes take no time.
    #[test]
    fn rmmp_wait_gives_up_after_two_minutes() {
        let mock = MockController::start(MockOptions {
            opmode: "MANR",
            rmmp: RmmpScript::NeverAnswer,
            ..MockOptions::default()
        })
        .unwrap();
        let clock = FakeClock::new();
        let mut rws = connect_with(&mock, &clock);
        let file = RemotePath::home("Station.mod").unwrap();
        let load = ModuleLoad {
            task: "T_ROB1",
            file: &file,
            module: "Station",
            bytes: STATION.as_bytes(),
            unload: &[],
            replace: true,
        };
        let before = clock.elapsed();
        let error = rws
            .upload_and_load(&load, &AtomicBool::new(false))
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "The controller refused remote access in manual mode: nobody allowed it on the \
             FlexPendant within 120 s (HTTP 200): SYS_CTRL_S_PENDING (294914): The operation is \
             pending. Controller says: PENDING"
        );
        let waited = clock.elapsed() - before;
        assert!(waited >= RMMP_LIMIT, "gave up after {waited:?}");
        assert!(
            waited < RMMP_LIMIT + Duration::from_secs(10),
            "waited {waited:?}"
        );

        let log = mock.log();
        // Registered once, asked once, polled about every two seconds,
        // and withdrew the request at the end.
        let count = |line: &str| log.iter().filter(|l| *l == line).count();
        assert_eq!(count("POST /users 201"), 1);
        assert_eq!(count("POST /users/rmmp 202"), 1);
        let polls = count("GET /users/rmmp/poll 200");
        assert!((50..=61).contains(&polls), "{polls} polls");
        assert_eq!(
            log.last().map(String::as_str),
            Some("POST /users/rmmp?action=cancel 204")
        );
        // The file was stored, and nothing was loaded or locked.
        assert!(mock.files().contains_key("$home/Station.mod"));
        assert!(mock.loaded("T_ROB1").is_empty());
        assert!(!mock.mastership_held("rapid"));
        assert_eq!(count("POST /rw/mastership/rapid?action=request 204"), 0);
    }

    /// A transport that plays answers from a list: each request must be
    /// the next `METHOD target` of the script, and gets its answer. A
    /// controller that answers 200 without asking for a sign-in is all the
    /// session needs.
    struct Scripted {
        script: std::collections::VecDeque<(&'static str, Response)>,
    }

    fn answer(status: u16, body: &str) -> Response {
        Response {
            status,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    fn manual_text(name: &str) -> &'static str {
        crate::xhtml::tests::FIXTURES
            .iter()
            .find(|(known, _)| *known == name)
            .unwrap_or_else(|| panic!("no fixture {name}"))
            .1
    }

    impl Scripted {
        /// A script that begins with the two requests of a connect,
        /// answered with the manual's example documents, then `more`.
        fn connected(more: Vec<(&'static str, Response)>) -> Rws {
            let mut script = std::collections::VecDeque::from([
                ("GET /ctrl/identity", answer(200, manual_text("identity"))),
                ("GET /rw/system", answer(200, manual_text("system"))),
            ]);
            script.extend(more);
            let config = Config::new("192.168.125.1", USER, Secret::new(PASSWORD));
            let clock = FakeClock::new();
            let (rws, hello) =
                Rws::connect_with_clock(config, Box::new(Self { script }), Box::new(clock))
                    .unwrap();
            assert_eq!(hello.system.rwversion, "6.05.0047");
            rws
        }
    }

    impl Transport for Scripted {
        fn send(&mut self, req: &Request, _: Duration) -> Result<Response, TransportError> {
            let line = format!("{} {}", req.method, req.target);
            match self.script.pop_front() {
                Some((want, response)) if want == line => Ok(response),
                Some((want, _)) => panic!("the client sent {line} where the script has {want}"),
                None => panic!("the client sent {line} after the end of the script"),
            }
        }

        fn scheme(&self) -> &'static str {
            "http"
        }
    }

    /// A poll that the controller refuses with "no such request" is the
    /// state "nothing asked", not an error; a poll refused for any other
    /// reason is the error.
    #[test]
    fn a_refused_rmmp_poll_with_no_such_request_is_a_state() {
        let refusal = |code: &str| {
            format!(
                "<html><body><div class=\"status\">{code}<span class=\"msg\">poll refused \
                 (test)</span></div></body></html>"
            )
        };
        let no_request = refusal("<span class=\"code\">-1073445870</span>");
        let mut rws = Scripted::connected(vec![
            ("GET /users/rmmp/poll", answer(400, &no_request)),
            ("GET /users/rmmp", answer(200, manual_text("rmmp"))),
            ("GET /users/rmmp/poll", answer(500, &refusal(""))),
        ]);
        assert_eq!(
            rws.rmmp_poll().unwrap(),
            RmmpPoll {
                access: RemoteAccess::None,
                code: Some(SYS_CTRL_E_NO_SUCH_REQUEST),
                status: Some("poll refused (test)".to_string()),
                http_status: 400,
                privilege: "none".to_string(),
                held_by_me: Some(true),
            }
        );
        // The second poll is refused without a code: the privilege is not
        // even asked for (the script would refuse the request).
        assert_eq!(
            rws.rmmp_poll().unwrap_err().to_string(),
            "The controller refused to tell whether remote access in manual mode was given \
             (HTTP 500). Controller says: poll refused (test)"
        );
    }

    /// The controller makes a subscription and answers with a first value
    /// OpenStation cannot read: the error is reported, and the
    /// subscription is ended again by its group.
    #[test]
    fn a_subscription_that_cannot_be_read_is_ended_again() {
        let body = "<html><body><div class=\"state\"><a href=\"subscription/7\" \
                    rel=\"group\"/><ul><li class=\"pnl-speedratio-ev\"><span \
                    class=\"speedratio\">fast</span></li></ul></div></body></html>";
        let mut created = answer(201, body);
        created
            .headers
            .push(("Location".to_string(), "ws://localhost/poll/7".to_string()));
        // The script ends with the DELETE: without it, the client's next
        // request would find the script empty.
        let mut rws = Scripted::connected(vec![
            ("POST /subscription", created),
            ("DELETE /subscription/7", answer(200, "")),
            ("GET /rw/panel/opmode", answer(200, manual_text("opmode"))),
        ]);
        let error = rws
            .subscribe(&[("/rw/panel/speedratio".to_string(), Priority::Medium)])
            .unwrap_err();
        assert_eq!(
            protocol(error),
            "the speed ratio is \"fast\", not a number from 0 to 100."
        );
        // The DELETE was the request before this one.
        assert_eq!(rws.op_mode().unwrap(), OpMode::ManR);
    }

    /// A transport that says `https` and must never be asked to send.
    struct Https;

    impl Transport for Https {
        fn send(&mut self, _: &Request, _: Duration) -> Result<Response, TransportError> {
            panic!("a request went out");
        }

        fn scheme(&self) -> &'static str {
            "https"
        }
    }

    /// What `connect` refuses before anything is sent, and a controller of
    /// another generation, which is left again.
    #[test]
    fn connect_refuses_what_it_cannot_speak() {
        let https = Config::new("https://192.168.125.1", USER, Secret::new(PASSWORD));
        assert_eq!(
            not_sent_text(Rws::connect(https, Box::new(Https))),
            "Not sent: an https address is a RobotWare 7 (OmniCore) controller, and this \
             version of OpenStation connects to RobotWare 6 controllers only, over http."
        );
        let no_address = Config::new("not an address", USER, Secret::new(PASSWORD));
        assert!(
            not_sent_text(Rws::connect(no_address, Box::new(Https)))
                .contains("is not a controller address")
        );
        let no_user = Config::new("192.168.125.1", "  ", Secret::new(PASSWORD));
        assert_eq!(
            not_sent_text(Rws::connect(no_user, Box::new(Https))),
            "Not sent: the user name is empty, longer than 64 characters, or has a line break \
             or another control character."
        );

        let mock = MockController::start(MockOptions {
            rwversion: "7.10.0".to_string(),
            ..MockOptions::default()
        })
        .unwrap();
        let transport = TcpTransport::new("127.0.0.1", mock.port());
        let error = Rws::connect(config(&mock), Box::new(transport)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Unexpected answer from the controller: it reports RobotWare 7.10.0, and this \
             version of OpenStation speaks the Robot Web Services of RobotWare 6 only. Connect \
             to a controller of that generation."
        );
        // The session that was made to find that out is gone again.
        assert_eq!(
            mock.log().last().map(String::as_str),
            Some("GET /logout 204")
        );
        assert_eq!(mock.sessions(), 0);
    }

    /// The client can be handed to a worker thread.
    #[test]
    fn the_client_can_move_to_another_thread() {
        fn is_send<T: Send>() {}
        is_send::<Rws>();
        is_send::<Config>();
    }

    /// `Debug` of the client and of its configuration show no password.
    #[test]
    fn debug_shows_no_password() {
        let mock = MockController::start(MockOptions::default()).unwrap();
        let clock = FakeClock::new();
        let rws = connect_with(&mock, &clock);
        let shown = format!("{rws:?} {:?}", config(&mock));
        assert!(shown.contains("Default User"), "{shown}");
        assert!(!shown.contains(PASSWORD), "{shown}");
        assert_eq!(rws.address(), format!("127.0.0.1:{}", mock.port()));
        assert_eq!(rws.dialect(), Dialect::Rw6);
        assert_eq!(rws.timeout(), DEFAULT_TIMEOUT);
        assert_eq!(rws.session().user(), USER);
        assert!(rws.session().cookies().get("ABBCX").is_some());
    }
}
