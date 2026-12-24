//! One connection to a controller, kept by a worker thread.
//!
//! [`Link`] is what the application holds. A thread of its own owns the
//! signed-in client ([`Rws`]) and answers one [`Ask`] at a time, so that no
//! caller ever waits on the network for longer than the time it names. The
//! same thread follows the controller ([`Ask::Watch`]: the subscription's
//! WebSocket, or asking twice a second when there is none), keeps the
//! session alive while it is quiet, and logs out at the end.
//!
//! # A stop never waits
//!
//! The worker answers asks in turn, so a stop sent that way would wait
//! behind a large upload, or behind the up to two minutes a load in manual
//! mode waits for the person at the FlexPendant. [`Link::stop_now`]
//! therefore does not go through the worker at all. It runs on the calling
//! thread and sends `POST /rw/rapid/execution?action=stop` on a connection
//! of its own: "A single session can accommodate a maximum of three
//! connections, that is two HTTP connections and one Websocket connection"
//! (Application manual - Robot Web Services, 3HAC050973-001 rev M, index,
//! "Session"). The worker uses one HTTP connection, the stop the other, and
//! the event stream the WebSocket; nothing else opens a connection. The
//! stop connection carries the session's cookies, which the worker
//! publishes after each of its requests; if the controller no longer knows
//! that session, the stop signs in for itself. The stop page names no
//! mastership (page `rapid_execution_stop_page`), so none is taken.
//!
//! A stop does not wait for the queue, for the 50 ms between requests, for
//! a wait at the FlexPendant or for the worker's connection; it waits only
//! for another stop that is being sent on the same connection.
//!
//! # A start asked before a stop is not carried out after it
//!
//! Before a stop is sent, every ask made earlier becomes void: one that
//! waits for the worker is never carried out, and a start the worker has
//! already begun (it reads the panel first) is not sent, because the worker
//! looks for a stop at the last moment before the start request goes out,
//! after the wait between requests. Such an ask answers
//! [`RwsError::Cancelled`]. Once the stop is answered, whatever else the
//! worker is doing is cancelled where it can be (a load between its steps,
//! a wait for the FlexPendant).
//!
//! One case is left: the stop is asked for in the instant between that
//! last look and the start request, so that the two are on their way to
//! the controller at the same time, on two connections, and the start may
//! arrive last. The worker sees this when the start is answered (a stop
//! was asked for since its last look) and sends the same stop once more,
//! on its own connection and without the wait between requests, so that
//! the program ends up stopped as if the stop had arrived after the
//! start. The start then answers [`RwsError::Cancelled`] too, or the error
//! of that second stop.
//!
//! Whether a real controller answers a stop on the second connection while
//! the first one is busy is not known until one is tried: the tests here
//! run against this crate's mock.
//!
//! # What OpenStation checks before a start
//!
//! [`Ask::Start`] reads the panel first and refuses, before anything is
//! sent, unless the controller is in automatic mode with the motors on and
//! its speed is not above the cap set with [`Link::set_speed_cap`]. These
//! are OpenStation's own rules for a real robot, not the controller's.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::client::{
    BaseFrame, Clock, Config, Cycle, ElogMessage, EventKind, ExecState, Hello, LoadOutcome,
    MAX_HIGH_PRIORITY, ModuleInfo, ModuleLoad, Pointer, RemotePath, ReportedCycle, Rws, Signal,
    SignalPath, StopMode, SystemClock, TaskInfo, stop_fields,
};
use crate::cookies::CookieJar;
use crate::dialect::{Address, Dialect};
use crate::digest::Session;
use crate::error::{CtrlState, Doing, NotAllowed, OpMode, RwsError};
use crate::form;
use crate::http::{Request, Response, Transport, TransportError};
use crate::net::Gate;
use crate::watch::{
    ELOG_DOMAIN, ELOG_LANG, Event, NoStream, PING_EVERY, POLL_EVERY, PONG_WITHIN, Sink, Stream,
    Watch, WsPlace,
};
use crate::xhtml;

/// Makes a transport to the controller. A link asks for two: one for its
/// worker and, when the first stop is sent, one for [`Link::stop_now`].
pub type TransportFactory = Arc<dyn Fn() -> Box<dyn Transport> + Send + Sync>;

/// How long the worker waits for an ask before it does its own work
/// (events, samples, keep-alive).
const TICK: Duration = Duration::from_millis(20);

/// How often a caller that waits for an answer looks at its cancel flag.
const CANCEL_LOOK: Duration = Duration::from_millis(50);

/// The lines [`Link::traffic`] keeps.
const MAX_TRAFFIC: usize = 200;

/// How often the robot's axes are read while a watched program runs.
const JOINTS_EVERY: Duration = Duration::from_millis(200);

/// The value of the speed cap that means "none".
const NO_CAP: u8 = u8::MAX;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // The data behind every lock here is plain and stays usable after a
    // thread failed while holding it.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn not_sent(why: impl fmt::Display) -> RwsError {
    RwsError::NotAllowed {
        reason: NotAllowed::NotSent(format!("Not sent: {why}")),
    }
}

fn closed() -> RwsError {
    not_sent("OpenStation is no longer connected to this controller. Connect again.")
}

/// How long a caller waits for the worker: `requests` times the request
/// timeout and `extra`. A timeout as long as a duration can be gives the
/// longest wait there is, not an overflow.
pub(crate) fn patience_for(timeout: Duration, requests: u32, extra: Duration) -> Duration {
    timeout.saturating_mul(requests).saturating_add(extra)
}

// ---- What a caller asks and gets ---------------------------------------------------

/// One thing asked of the connection's worker ([`Link::ask`]).
///
/// There is no ask for a stop: a stop is [`Link::stop_now`], which does
/// not wait for the worker.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Ask {
    /// Read the panel, the execution state and the pointers now; the
    /// answer is [`Answer::State`].
    State,
    /// The controller's RAPID tasks ([`Answer::Tasks`]).
    Tasks,
    /// The modules of a task ([`Answer::Modules`]).
    Modules(String),
    /// Send one module and load it ([`Rws::upload_and_load_reporting`]);
    /// the answer is [`Answer::Loaded`].
    Upload {
        /// The file's name in the controller's home folder
        /// (`Station.mod`), without a folder.
        file: String,
        /// The module's name, as its `MODULE` line has it.
        module: String,
        /// The file's content, byte for byte.
        bytes: Vec<u8>,
        /// The task that gets the module.
        task: String,
        /// Modules to unload first, by name.
        unload: Vec<String>,
        /// Whether a module of the same name is replaced.
        replace: bool,
    },
    /// Program pointer to `main`.
    PpMain,
    /// Program pointer to a routine. Refused before anything is sent while
    /// the controller is in a manual mode: "Controller needs to be in auto
    /// mode." (page `rapid_task_pcp_set_to_routine`).
    PpRoutine {
        /// The task.
        task: String,
        /// The module that holds the routine.
        module: String,
        /// The routine.
        routine: String,
    },
    /// Start the program, after OpenStation's own checks (automatic mode,
    /// motors on, the speed cap).
    Start(Cycle),
    /// Set the speed ratio, 0 to 100.
    Speed(u8),
    /// Motors on or off.
    Motors(bool),
    /// The whole signal list ([`Answer::Signals`]).
    Signals,
    /// Write a signal.
    SetSignal {
        /// Where the signal is: `network/unit/name`.
        path: String,
        /// The logical value, as a number in text.
        value: String,
    },
    /// The event log, oldest first; with `since`, only newer messages
    /// ([`Answer::Elog`]).
    Elog {
        /// The number of the last message already known.
        since: Option<u64>,
    },
    /// The six axes of the named mechanical unit ([`Answer::Joints`]).
    Joints(String),
    /// The base frame of the named mechanical unit
    /// ([`Answer::BaseFrame`]).
    BaseFrame(String),
    /// Follow the controller, or stop following it. `signals` are the
    /// signals to follow too, each as `network/unit/name`; only the first
    /// 64 are taken ("For high priority subscription, the limit is 64
    /// resources"), and [`Snapshot::notes`] says how many were left out.
    /// Signals arrive only over the event stream: when the state is read
    /// by asking instead, a note says that they are not followed. The
    /// answer is [`Answer::Watching`]; it is the controller's refusal when
    /// the controller did not take the subscription with the signals (the
    /// state is then followed without them).
    Watch {
        /// Follow, or stop following.
        on: bool,
        /// The signals to follow.
        signals: Vec<String>,
    },
    /// Withdraw a request for remote access in manual mode, or give the
    /// access back.
    RmmpCancel,
    /// End the watch, give back what is held, log out, and end the worker.
    Disconnect,
}

/// `Debug` shows a module to upload by its name and size, never its text.
impl fmt::Debug for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::State => f.write_str("State"),
            Self::Tasks => f.write_str("Tasks"),
            Self::Modules(task) => write!(f, "Modules({task:?})"),
            Self::Upload {
                file,
                module,
                bytes,
                task,
                unload,
                replace,
            } => f
                .debug_struct("Upload")
                .field("file", file)
                .field("module", module)
                .field("bytes", &bytes.len())
                .field("task", task)
                .field("unload", unload)
                .field("replace", replace)
                .finish(),
            Self::PpMain => f.write_str("PpMain"),
            Self::PpRoutine {
                task,
                module,
                routine,
            } => write!(f, "PpRoutine({task:?}, {module:?}, {routine:?})"),
            Self::Start(cycle) => write!(f, "Start({cycle:?})"),
            Self::Speed(pct) => write!(f, "Speed({pct})"),
            Self::Motors(on) => write!(f, "Motors({on})"),
            Self::Signals => f.write_str("Signals"),
            Self::SetSignal { path, value } => write!(f, "SetSignal({path:?}, {value:?})"),
            Self::Elog { since } => write!(f, "Elog({since:?})"),
            Self::Joints(unit) => write!(f, "Joints({unit:?})"),
            Self::BaseFrame(unit) => write!(f, "BaseFrame({unit:?})"),
            Self::Watch { on, signals } => write!(f, "Watch({on}, {} signals)", signals.len()),
            Self::RmmpCancel => f.write_str("RmmpCancel"),
            Self::Disconnect => f.write_str("Disconnect"),
        }
    }
}

/// The answer to an [`Ask`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Answer {
    /// It was done; there is nothing to tell.
    Done,
    /// The state just read.
    State(Snapshot),
    /// The tasks.
    Tasks(Vec<TaskInfo>),
    /// The modules of the task.
    Modules(Vec<ModuleInfo>),
    /// The module is loaded; what the load left behind.
    Loaded(LoadOutcome),
    /// The signals.
    Signals(Vec<Signal>),
    /// The event log messages, oldest first.
    Elog(Vec<ElogMessage>),
    /// The six axes, as the controller reports them.
    Joints([f64; 6]),
    /// The base frame.
    BaseFrame(BaseFrame),
    /// How the controller is followed now.
    Watching(Stream),
}

/// What is known of the controller's state: the last values read or
/// received. A value is `None` until it was read once.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snapshot {
    /// The controller state (motors).
    pub ctrlstate: Option<CtrlState>,
    /// The operating mode.
    pub opmode: Option<OpMode>,
    /// The speed ratio, 0 to 100.
    pub speed_ratio: Option<u8>,
    /// Whether a program runs.
    pub exec: Option<ExecState>,
    /// The cycle the controller reports.
    pub cycle: Option<ReportedCycle>,
    /// The program pointer, when it is set.
    pub program_pointer: Option<Pointer>,
    /// The motion pointer, when it is set. It has no event: it is read
    /// with [`Ask::State`] and twice a second while a watched program
    /// runs.
    pub motion_pointer: Option<Pointer>,
    /// The robot's six axes, sampled while a watched program runs and a
    /// mechanical unit is named ([`LinkOptions::with_mechunit`]).
    pub joints: Option<[f64; 6]>,
    /// How the state arrives.
    pub stream: Stream,
    /// Things the user should know about the watch, as sentences: signals
    /// that are not followed, and why.
    pub notes: Vec<String>,
}

fn fold(snapshot: &mut Snapshot, kind: &EventKind) {
    match kind {
        EventKind::Exec(state) => snapshot.exec = Some(state.clone()),
        EventKind::Ctrl(state) => snapshot.ctrlstate = Some(state.clone()),
        EventKind::OpMode(mode) => snapshot.opmode = Some(mode.clone()),
        EventKind::Speed(pct) => snapshot.speed_ratio = Some(*pct),
        EventKind::ProgramPointer(pointer) => snapshot.program_pointer = Some(pointer.clone()),
        _ => {}
    }
}

/// How a link is made, beside the address and the user.
///
/// Build it from [`LinkOptions::default`] with the `with_` functions.
#[non_exhaustive]
pub struct LinkOptions {
    /// The clock of the worker's client; the system's when `None`. A test
    /// hands in its own so that 20 quiet seconds take no time.
    pub clock: Option<Box<dyn Clock>>,
    /// The check asked before the event stream's socket is opened. (The
    /// HTTP connections are the factory's transports, which carry their
    /// own.)
    pub gate: Option<Gate>,
    /// Whether events are fetched over the subscription's WebSocket.
    /// Without it the state is read by asking.
    pub websocket: bool,
    /// The mechanical unit whose axes are sampled while a watched program
    /// runs. `None`: the axes are not sampled.
    pub mechunit: Option<String>,
}

impl Default for LinkOptions {
    /// The system's clock, no gate, events over the WebSocket, no
    /// mechanical unit.
    fn default() -> Self {
        Self {
            clock: None,
            gate: None,
            websocket: true,
            mechunit: None,
        }
    }
}

impl LinkOptions {
    /// The same options with a clock.
    #[must_use]
    pub fn with_clock(mut self, clock: Box<dyn Clock>) -> Self {
        self.clock = Some(clock);
        self
    }

    /// The same options with a gate for the event stream's socket.
    #[must_use]
    pub fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = Some(gate);
        self
    }

    /// The same options without the WebSocket: the state is read by
    /// asking.
    #[must_use]
    pub fn without_websocket(mut self) -> Self {
        self.websocket = false;
        self
    }

    /// The same options with the mechanical unit whose axes are sampled.
    #[must_use]
    pub fn with_mechunit(mut self, mechunit: impl Into<String>) -> Self {
        self.mechunit = Some(mechunit.into());
        self
    }
}

impl fmt::Debug for LinkOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkOptions")
            .field("clock", &self.clock.as_ref().map(|_| "set"))
            .field("gate", &self.gate.as_ref().map(|_| "set"))
            .field("websocket", &self.websocket)
            .field("mechunit", &self.mechunit)
            .finish()
    }
}

// ---- What the threads share ----------------------------------------------------------

/// One ask on its way to the worker.
struct Job {
    ask: Ask,
    reply: Sender<Result<Answer, RwsError>>,
    /// The count of stops and cancels when the ask was made. An ask from
    /// before the latest one is void.
    epoch: u64,
    /// Set when the caller gave up waiting or cancelled this one ask. An
    /// ask that has not begun is then never carried out; one that runs
    /// ends where it can be ended (a load between its steps).
    cancel: Arc<AtomicBool>,
    /// Set by the worker when it takes the ask up, before it looks at
    /// `cancel`. A caller that sets `cancel` and then finds this unset
    /// knows the ask will never be carried out.
    begun: Arc<AtomicBool>,
}

/// What an ask in progress looks at to learn that it should not go on.
struct Pass<'a> {
    /// [`Job::epoch`].
    epoch: u64,
    /// [`Job::cancel`].
    cancel: &'a AtomicBool,
}

impl Pass<'_> {
    /// Whether a stop or a cancel came after the ask was made, or the ask
    /// itself was cancelled or given up on.
    fn stale(&self, shared: &Shared) -> bool {
        self.cancel.load(Ordering::SeqCst) || self.epoch < shared.epoch.load(Ordering::SeqCst)
    }
}

/// What the worker, the event reader, the callers and the stop share.
struct Shared {
    snapshot: Mutex<Snapshot>,
    traffic: Mutex<VecDeque<String>>,
    /// Counts stops and cancels ([`Job::epoch`]).
    epoch: AtomicU64,
    /// Counts stops only. A stop adds to `epoch` first and to this
    /// second, both before it is sent: a start that saw neither change at
    /// its last look and finds this one changed when it is answered has
    /// crossed a stop on the way to the controller.
    stops: AtomicU64,
    /// The mode of the stop asked for last.
    last_stop: Mutex<StopMode>,
    /// The cancel flag of the ask the worker is carrying out.
    current: Mutex<Option<Arc<AtomicBool>>>,
    /// The worker has begun to log out, or is gone.
    closed: AtomicBool,
    speed_cap: AtomicU8,
    /// The worker's session cookies, kept current by its client.
    cookies: Arc<Mutex<CookieJar>>,
    /// The stop's own connection, made with the first stop.
    stop: Mutex<Option<StopLine>>,
}

impl Shared {
    fn new() -> Self {
        Self {
            snapshot: Mutex::new(Snapshot::default()),
            traffic: Mutex::new(VecDeque::new()),
            epoch: AtomicU64::new(0),
            stops: AtomicU64::new(0),
            last_stop: Mutex::new(StopMode::Stop),
            current: Mutex::new(None),
            closed: AtomicBool::new(false),
            speed_cap: AtomicU8::new(NO_CAP),
            cookies: Arc::new(Mutex::new(CookieJar::new())),
            stop: Mutex::new(None),
        }
    }

    fn note_traffic(&self, line: String) {
        let mut traffic = lock(&self.traffic);
        if traffic.len() >= MAX_TRAFFIC {
            traffic.pop_front();
        }
        traffic.push_back(line);
    }

    fn cancel_current(&self) {
        if let Some(flag) = lock(&self.current).as_ref() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    fn speed_cap(&self) -> Option<u8> {
        Some(self.speed_cap.load(Ordering::SeqCst)).filter(|cap| *cap != NO_CAP)
    }
}

/// A transport that notes each exchange as one line: the redacted request
/// (method, target, header names), the status and the milliseconds. No
/// header value and no body is ever in a line.
struct Logged {
    inner: Box<dyn Transport>,
    shared: Arc<Shared>,
}

impl Transport for Logged {
    fn send(&mut self, req: &Request, timeout: Duration) -> Result<Response, TransportError> {
        let started = Instant::now();
        let answer = self.inner.send(req, timeout);
        let ms = started.elapsed().as_millis();
        let line = match &answer {
            Ok(response) => format!("{} -> {} in {ms} ms", req.redacted(), response.status),
            Err(error) => format!("{} -> no answer after {ms} ms: {error}", req.redacted()),
        };
        self.shared.note_traffic(line);
        answer
    }

    fn scheme(&self) -> &'static str {
        self.inner.scheme()
    }

    fn peer_cert_sha256(&self) -> Option<[u8; 32]> {
        self.inner.peer_cert_sha256()
    }
}

/// The stop's own connection and its place in the session.
struct StopLine {
    transport: Box<dyn Transport>,
    session: Session,
    /// The worker's cookies as this line last took them over.
    adopted: CookieJar,
    /// The line had to sign in for itself, so it has a session of its own
    /// that has to be logged out at the end.
    own: bool,
}

impl StopLine {
    fn new(inner: &Inner) -> Self {
        let session = match inner.dialect {
            Dialect::Rw6 => Session::digest(
                inner.address.clone(),
                inner.config.user.clone(),
                inner.config.password.clone(),
            ),
        };
        Self {
            transport: Box::new(Logged {
                inner: (inner.factory)(),
                shared: Arc::clone(&inner.shared),
            }),
            session,
            adopted: CookieJar::new(),
            own: false,
        }
    }

    fn request(dialect: Dialect, method: &'static str, target: String) -> Request {
        let request = Request::new(method, target);
        match dialect.accept() {
            Some(accept) => request.with_header("Accept", accept),
            None => request,
        }
    }

    /// Sends the stop, in the worker's session when the controller still
    /// knows it, else in a session this line signs in for itself.
    fn stop(
        &mut self,
        dialect: Dialect,
        mode: StopMode,
        timeout: Duration,
        cookies: &Mutex<CookieJar>,
    ) -> Result<(), RwsError> {
        if !self.own {
            let now = lock(cookies).clone();
            if now != self.adopted {
                self.session.adopt_cookies(now.clone());
                self.adopted = now;
            }
        }
        let target = dialect.exec_stop();
        let request = Self::request(dialect, "POST", target.clone())
            .with_header("Content-Type", dialect.form_type())
            .with_body(form::encode(&stop_fields(mode)));
        let answer = self.session.send(
            &mut *self.transport,
            request,
            "stopping the program",
            timeout.max(Duration::from_millis(1)),
        );
        if *self.session.cookies() != self.adopted {
            // The controller gave this line cookies of its own: it signed
            // in anew, because the worker's session was gone.
            self.own = true;
        }
        let answer = answer?;
        if (200..300).contains(&answer.status) {
            Ok(())
        } else {
            let status = xhtml::parse(&answer.body).ok().and_then(|doc| doc.status);
            Err(RwsError::controller(
                answer.status,
                target,
                Doing::Request("to stop the program".to_string()),
                status.as_ref(),
            ))
        }
    }

    /// Ends the session this line signed in for itself, if it did.
    fn leave(mut self, dialect: Dialect, timeout: Duration) {
        if self.own && self.session.is_signed_in() {
            let request = Self::request(dialect, "GET", dialect.logout());
            let _ = self
                .session
                .send(&mut *self.transport, request, "logging out", timeout);
        }
    }
}

/// What a [`Link`] and its [`Stopper`]s share.
struct Inner {
    shared: Arc<Shared>,
    jobs: Sender<Job>,
    events: Mutex<Receiver<Event>>,
    factory: TransportFactory,
    config: Config,
    dialect: Dialect,
    /// The controller as `host:port`, for messages.
    address: String,
}

impl Inner {
    fn stop_now(&self, mode: StopMode, timeout: Duration) -> Result<(), RwsError> {
        let shared = &self.shared;
        // Whatever was asked before is void from here on: an ask that
        // waits for the worker is not carried out, and a start the worker
        // has begun is not sent (it looks at the epoch right before its
        // request). Memory only, in this order (see `Shared::stops`).
        *lock(&shared.last_stop) = mode;
        shared.epoch.fetch_add(1, Ordering::SeqCst);
        shared.stops.fetch_add(1, Ordering::SeqCst);
        let result = {
            // Held by stops only, and once by the worker when it leaves.
            let mut line = lock(&shared.stop);
            if shared.closed.load(Ordering::SeqCst) {
                return Err(not_sent(
                    "OpenStation is no longer connected to this controller, so it cannot stop \
                     the program from here. Stop it at the controller, or connect again.",
                ));
            }
            line.get_or_insert_with(|| StopLine::new(self)).stop(
                self.dialect,
                mode,
                timeout,
                &shared.cookies,
            )
        };
        // The stop is out. What the worker is doing (a load, a wait for
        // the FlexPendant) ends too. Not before: the worker would withdraw
        // a request for remote access on its connection while the stop is
        // still on its way on the other one, and the stop comes first.
        shared.cancel_current();
        result
    }

    fn cancel(&self) {
        self.shared.epoch.fetch_add(1, Ordering::SeqCst);
        self.shared.cancel_current();
    }
}

/// A handle that can stop the program and cancel the worker's work from
/// any thread, also while the thread that owns the [`Link`] waits in an
/// ask. Clone it freely.
#[derive(Clone)]
pub struct Stopper {
    inner: Arc<Inner>,
}

impl Stopper {
    /// [`Link::stop_now`].
    ///
    /// # Errors
    ///
    /// As [`Link::stop_now`].
    pub fn stop_now(&self, mode: StopMode, timeout: Duration) -> Result<(), RwsError> {
        self.inner.stop_now(mode, timeout)
    }

    /// [`Link::cancel`].
    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

impl fmt::Debug for Stopper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Stopper {{ {} }}", self.inner.address)
    }
}

// ---- The link ----------------------------------------------------------------------

/// One connection to a controller: see the module's description.
///
/// Dropping it ends the watch and logs out in the background;
/// [`Link::disconnect`] does the same and waits for it.
pub struct Link {
    inner: Arc<Inner>,
    hello: Hello,
    task: String,
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Link")
            .field("address", &self.inner.address)
            .field("user", &self.inner.config.user)
            .field("task", &self.task)
            .finish_non_exhaustive()
    }
}

/// What the worker tells [`Link::spawn_with`] once it is connected.
struct Ready {
    hello: Hello,
    task: String,
}

impl Link {
    /// Connects, signs in and starts the worker, with the default
    /// [`LinkOptions`]. It returns when the controller has said who it is
    /// and what state it is in, or with the reason it could not be asked.
    ///
    /// # Errors
    ///
    /// As [`Rws::connect`]; the refusal or failure of the first requests
    /// (tasks, panel, execution state, pointers), after which nothing
    /// stays signed in.
    pub fn spawn(config: Config, factory: TransportFactory) -> Result<Self, RwsError> {
        Self::spawn_with(config, factory, LinkOptions::default())
    }

    /// [`Link::spawn`] with options.
    ///
    /// # Errors
    ///
    /// As [`Link::spawn`].
    pub fn spawn_with(
        config: Config,
        factory: TransportFactory,
        options: LinkOptions,
    ) -> Result<Self, RwsError> {
        let address = Address::parse(&config.address)?;
        let shared = Arc::new(Shared::new());
        let (jobs, asked) = mpsc::channel::<Job>();
        let (events_out, events) = mpsc::channel::<Event>();
        let (ready_out, ready) = mpsc::channel::<Result<Ready, RwsError>>();

        let transport = factory();
        // The WebSocket is a plain socket of this crate: only a controller
        // reached over http has one here.
        let place = (options.websocket && transport.scheme() == "http").then(|| WsPlace {
            host: address.host.clone(),
            port: address.port,
            gate: options.gate.clone(),
            timeout: config.timeout,
            ping_every: PING_EVERY,
            pong_within: PONG_WITHIN,
        });
        let transport: Box<dyn Transport> = Box::new(Logged {
            inner: transport,
            shared: Arc::clone(&shared),
        });
        let clock = options
            .clock
            .unwrap_or_else(|| Box::new(SystemClock) as Box<dyn Clock>);
        let setup = Setup {
            shared: Arc::clone(&shared),
            sink: sink_for(&shared, events_out),
            place,
            mechunit: options.mechunit,
        };
        let for_worker = config.clone();
        thread::Builder::new()
            .name("rws-link".to_string())
            .spawn(
                move || match Worker::connect(for_worker, transport, clock, setup) {
                    Ok((worker, hello)) => {
                        let told = ready_out.send(Ok(Ready {
                            hello,
                            task: worker.task.clone(),
                        }));
                        if told.is_ok() {
                            worker.run(&asked);
                        } else {
                            worker.leave();
                        }
                    }
                    Err(error) => {
                        let _ = ready_out.send(Err(error));
                    }
                },
            )
            .map_err(|error| {
                not_sent(format_args!(
                    "this computer could not start the thread that keeps the connection ({error})."
                ))
            })?;
        let Ready { hello, task } = ready.recv().map_err(|_| {
            not_sent("the thread that keeps the connection ended before it was connected.")
        })??;
        Ok(Self {
            inner: Arc::new(Inner {
                shared,
                jobs,
                events: Mutex::new(events),
                factory,
                dialect: hello.dialect,
                address: address.host_port(),
                config,
            }),
            hello,
            task,
        })
    }

    /// Who the controller said it is when the link was made.
    #[must_use]
    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// The task the link follows: the first motion task the controller
    /// lists, else its first task.
    #[must_use]
    pub fn task(&self) -> &str {
        &self.task
    }

    /// The controller as `host:port`.
    #[must_use]
    pub fn address(&self) -> &str {
        &self.inner.address
    }

    /// The time each phase of a request gets ([`Config::timeout`]).
    #[must_use]
    pub fn timeout(&self) -> Duration {
        self.inner.config.timeout
    }

    /// Asks the worker and waits at most `timeout` for the answer.
    ///
    /// A caller that gives up gets [`RwsError::Timeout`]. Its ask is then
    /// never carried out if the worker had not begun it; one the worker
    /// was already carrying out is cancelled where it can be (a load
    /// between its steps), and otherwise finishes unheard.
    ///
    /// # Errors
    ///
    /// The error of the request itself; [`RwsError::Timeout`] when the
    /// answer did not come in time; [`RwsError::Cancelled`] when a stop or
    /// a cancel came while the ask waited or ran; a "Not sent:" refusal
    /// when the link is closed.
    pub fn ask(&self, ask: Ask, timeout: Duration) -> Result<Answer, RwsError> {
        self.ask_with(ask, timeout, None)
    }

    /// [`Link::ask`] that also cancels this one ask when `cancel` becomes
    /// true. An ask the worker has not begun is then given up at once and
    /// never carried out. One the worker is carrying out is cancelled
    /// where it can be (a load between its steps, a wait for the
    /// FlexPendant), and its real outcome is still waited for, for at most
    /// `timeout`: a load that was past cancelling answers as loaded.
    ///
    /// # Errors
    ///
    /// As [`Link::ask`]; [`RwsError::Cancelled`] when `cancel` ended it.
    pub fn ask_cancellable(
        &self,
        ask: Ask,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<Answer, RwsError> {
        self.ask_with(ask, timeout, Some(cancel))
    }

    fn ask_with(
        &self,
        ask: Ask,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<Answer, RwsError> {
        let shared = &self.inner.shared;
        if shared.closed.load(Ordering::SeqCst) {
            return Err(closed());
        }
        let (reply, answer) = mpsc::channel();
        let own_cancel = Arc::new(AtomicBool::new(false));
        let begun = Arc::new(AtomicBool::new(false));
        let job = Job {
            ask,
            reply,
            epoch: shared.epoch.load(Ordering::SeqCst),
            cancel: Arc::clone(&own_cancel),
            begun: Arc::clone(&begun),
        };
        self.inner.jobs.send(job).map_err(|_| closed())?;
        let started = Instant::now();
        loop {
            let left = timeout.saturating_sub(started.elapsed());
            match answer.recv_timeout(left.min(CANCEL_LOOK)) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Disconnected) => return Err(closed()),
                Err(RecvTimeoutError::Timeout) => {
                    if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                        own_cancel.store(true, Ordering::SeqCst);
                        // The worker sets `begun` before it looks at the
                        // cancel flag, and the flag was set before this
                        // look at `begun`: an ask not begun by now never
                        // will be, so there is nothing to wait for.
                        if !begun.load(Ordering::SeqCst) {
                            return Err(RwsError::Cancelled);
                        }
                    }
                    if started.elapsed() >= timeout {
                        own_cancel.store(true, Ordering::SeqCst);
                        return Err(RwsError::Timeout {
                            addr: self.inner.address.clone(),
                            doing: "OpenStation waited for an earlier request to finish",
                            after: timeout,
                        });
                    }
                }
            }
        }
    }

    /// Stops the program now, from the calling thread, on a connection of
    /// its own: see the module's description. `timeout` is the time each
    /// phase of that one request gets.
    ///
    /// # Errors
    ///
    /// The controller's refusal of the stop, the failure of the request,
    /// or a "Not sent:" refusal once the link has logged out.
    pub fn stop_now(&self, mode: StopMode, timeout: Duration) -> Result<(), RwsError> {
        self.inner.stop_now(mode, timeout)
    }

    /// Cancels what the worker is doing where it can be cancelled (a load
    /// between its steps, a wait for the FlexPendant), and makes void
    /// every ask that waits for the worker.
    pub fn cancel(&self) {
        self.inner.cancel();
    }

    /// A handle for [`Link::stop_now`] and [`Link::cancel`] that another
    /// thread can keep.
    #[must_use]
    pub fn stopper(&self) -> Stopper {
        Stopper {
            inner: Arc::clone(&self.inner),
        }
    }

    /// The speed ratio above which [`Ask::Start`] is refused; `None` for
    /// no cap. A cap over 100 is no cap.
    pub fn set_speed_cap(&self, cap: Option<u8>) {
        let cap = cap.filter(|cap| *cap <= 100).unwrap_or(NO_CAP);
        self.inner.shared.speed_cap.store(cap, Ordering::SeqCst);
    }

    /// The last known state. Nothing is asked.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        lock(&self.inner.shared.snapshot).clone()
    }

    /// The next event, if one waits. Events are handed out in the order
    /// they arrived, each once.
    #[must_use]
    pub fn try_event(&self) -> Option<Event> {
        lock(&self.inner.events).try_recv().ok()
    }

    /// The last 200 exchanges with the controller, oldest first, one line
    /// each: the method, the target, the header names, the status and the
    /// milliseconds. No password, no cookie and no body is in a line.
    #[must_use]
    pub fn traffic(&self) -> Vec<String> {
        lock(&self.inner.shared.traffic).iter().cloned().collect()
    }

    /// Ends the watch, gives back what is held, logs out and ends the
    /// worker, waiting for all of it.
    ///
    /// # Errors
    ///
    /// [`RwsError::Timeout`] when the worker did not get to it in time; it
    /// still logs out when it does.
    pub fn disconnect(self) -> Result<(), RwsError> {
        // The worker's own requests each end within the request timeout.
        let patience = patience_for(self.timeout(), 6, Duration::from_secs(5));
        match self.ask(Ask::Disconnect, patience) {
            Ok(_) => Ok(()),
            // Already closed: there is nothing left to end.
            Err(RwsError::NotAllowed { .. }) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        // Nobody waits for the answer; a worker that is gone is fine too.
        let (reply, _) = mpsc::channel();
        let _ = self.inner.jobs.send(Job {
            ask: Ask::Disconnect,
            reply,
            epoch: u64::MAX,
            cancel: Arc::new(AtomicBool::new(false)),
            begun: Arc::new(AtomicBool::new(false)),
        });
    }
}

// ---- The worker ----------------------------------------------------------------------

fn sink_for(shared: &Arc<Shared>, events: Sender<Event>) -> Sink {
    let shared = Arc::clone(shared);
    Arc::new(move |kind: EventKind| {
        fold(&mut lock(&shared.snapshot), &kind);
        // A link that is gone has nobody to tell.
        let _ = events.send(Event { kind, vtime: None });
    })
}

/// What the worker is given beside the client.
struct Setup {
    shared: Arc<Shared>,
    sink: Sink,
    place: Option<WsPlace>,
    mechunit: Option<String>,
}

struct Worker {
    rws: Rws,
    shared: Arc<Shared>,
    sink: Sink,
    task: String,
    place: Option<WsPlace>,
    watch: Option<Watch>,
    mechunit: Option<String>,
    /// A release of mastership was refused: to be tried again at the end.
    unreleased: bool,
    pointers_due: Instant,
    joints_due: Instant,
}

impl Worker {
    fn connect(
        config: Config,
        transport: Box<dyn Transport>,
        clock: Box<dyn Clock>,
        setup: Setup,
    ) -> Result<(Self, Hello), RwsError> {
        let (mut rws, hello) = Rws::connect_with_clock(config, transport, clock)?;
        rws.share_cookies(Arc::clone(&setup.shared.cookies));
        let now = rws.now();
        let mut worker = Self {
            rws,
            shared: setup.shared,
            sink: setup.sink,
            task: String::new(),
            place: setup.place,
            watch: None,
            mechunit: setup.mechunit,
            unreleased: false,
            pointers_due: now,
            joints_due: now,
        };
        match worker.first_look() {
            Ok(()) => Ok((worker, hello)),
            Err(error) => {
                worker.leave();
                Err(error)
            }
        }
    }

    /// The task to follow, and the state at the start.
    fn first_look(&mut self) -> Result<(), RwsError> {
        let tasks = self.rws.tasks()?;
        let task = tasks
            .iter()
            .find(|task| task.is_motion_task())
            .or(tasks.first())
            .ok_or_else(|| {
                RwsError::Protocol(
                    "it lists no RAPID task, so there is nothing to load a program into."
                        .to_string(),
                )
            })?;
        self.task = task.name.clone();
        self.refresh()
    }

    /// Reads the panel, the execution state and the pointers into the
    /// snapshot.
    fn refresh(&mut self) -> Result<(), RwsError> {
        let panel = self.rws.panel()?;
        let execution = self.rws.execution()?;
        let pointers = self.rws.pointers(&self.task)?;
        let mut snapshot = lock(&self.shared.snapshot);
        snapshot.ctrlstate = Some(panel.ctrlstate);
        snapshot.opmode = Some(panel.opmode);
        snapshot.speed_ratio = Some(panel.speed_ratio);
        snapshot.exec = Some(execution.state);
        snapshot.cycle = Some(execution.cycle);
        snapshot.program_pointer = pointers.program;
        snapshot.motion_pointer = pointers.motion;
        Ok(())
    }

    fn run(mut self, asked: &Receiver<Job>) {
        loop {
            match asked.recv_timeout(TICK) {
                Ok(job) => {
                    if matches!(job.ask, Ask::Disconnect) {
                        self.leave();
                        let _ = job.reply.send(Ok(Answer::Done));
                        return;
                    }
                    self.serve(job);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.leave();
                    return;
                }
            }
            self.between();
        }
    }

    fn serve(&mut self, job: Job) {
        // In this order. `begun` before the look at the cancel flag: see
        // `Job::begun`. The flag published before the look at the epoch: a
        // stop or a cancel adds to the epoch first and sets the published
        // flag second, so it is either seen by the look below or finds
        // this ask's flag to set. Published after it, an ask could slip
        // between the two and be carried out unvoided and uncancelled.
        job.begun.store(true, Ordering::SeqCst);
        *lock(&self.shared.current) = Some(Arc::clone(&job.cancel));
        let pass = Pass {
            epoch: job.epoch,
            cancel: &job.cancel,
        };
        // Stale before it began: asked before the latest stop or cancel,
        // or its caller gave up waiting or cancelled it. It is never
        // carried out.
        let answer = if pass.stale(&self.shared) {
            Err(RwsError::Cancelled)
        } else {
            self.handle(job.ask, &pass)
        };
        *lock(&self.shared.current) = None;
        let _ = job.reply.send(answer);
    }

    fn handle(&mut self, ask: Ask, pass: &Pass<'_>) -> Result<Answer, RwsError> {
        let cancel = pass.cancel;
        let done = |()| Answer::Done;
        match ask {
            Ask::State => {
                self.refresh()?;
                Ok(Answer::State(lock(&self.shared.snapshot).clone()))
            }
            Ask::Tasks => self.rws.tasks().map(Answer::Tasks),
            Ask::Modules(task) => self.rws.modules(&task).map(Answer::Modules),
            Ask::Upload {
                file,
                module,
                bytes,
                task,
                unload,
                replace,
            } => {
                let file = RemotePath::home(&file)?;
                let load = ModuleLoad {
                    task: &task,
                    file: &file,
                    module: &module,
                    bytes: &bytes,
                    unload: &unload,
                    replace,
                };
                let outcome = self.rws.upload_and_load_reporting(&load, cancel)?;
                self.unreleased = outcome.release_refused.is_some();
                Ok(Answer::Loaded(outcome))
            }
            Ask::PpMain => self.rws.reset_pp().map(done),
            Ask::PpRoutine {
                task,
                module,
                routine,
            } => {
                let mode = self.rws.op_mode()?;
                if mode.is_manual() {
                    return Err(not_sent(format_args!(
                        "the program pointer can be set to a routine only in automatic mode, and \
                         the controller is in {mode} (manual). Switch the controller to \
                         automatic, or set the program pointer on the FlexPendant."
                    )));
                }
                self.rws.pp_to_routine(&task, &module, &routine).map(done)
            }
            Ask::Start(cycle) => self.start(cycle, pass),
            Ask::Speed(pct) => self.rws.set_speed_ratio(pct).map(done),
            Ask::Motors(on) => self.rws.set_motors(on).map(done),
            Ask::Signals => self.rws.all_signals().map(Answer::Signals),
            Ask::SetSignal { path, value } => {
                let path = SignalPath::parse(&path)?;
                self.rws.set_signal(&path, &value).map(done)
            }
            Ask::Elog { since } => self
                .rws
                .elog(ELOG_DOMAIN, since, Some(ELOG_LANG))
                .map(Answer::Elog),
            Ask::Joints(unit) => self.rws.joints(&unit).map(Answer::Joints),
            Ask::BaseFrame(unit) => self.rws.base_frame(&unit).map(Answer::BaseFrame),
            Ask::Watch { on, signals } => self.set_watch(on, &signals),
            Ask::RmmpCancel => self.rws.rmmp_cancel().map(done),
            // The loop ends the worker before an ask gets here.
            Ask::Disconnect => Ok(Answer::Done),
        }
    }

    /// OpenStation's own rules for starting a real robot, checked against
    /// the panel as it is now, then the start, unless a stop or a cancel
    /// came meanwhile: see the module's description.
    fn start(&mut self, cycle: Cycle, pass: &Pass<'_>) -> Result<Answer, RwsError> {
        let panel = self.rws.panel()?;
        {
            let mut snapshot = lock(&self.shared.snapshot);
            snapshot.ctrlstate = Some(panel.ctrlstate.clone());
            snapshot.opmode = Some(panel.opmode.clone());
            snapshot.speed_ratio = Some(panel.speed_ratio);
        }
        if panel.opmode != OpMode::Auto {
            return Err(RwsError::NotAllowed {
                reason: NotAllowed::ManualMode(panel.opmode),
            });
        }
        if panel.ctrlstate != CtrlState::MotorOn {
            return Err(RwsError::NotAllowed {
                reason: NotAllowed::MotorsOff(panel.ctrlstate),
            });
        }
        if let Some(cap) = self.shared.speed_cap()
            && panel.speed_ratio > cap
        {
            return Err(not_sent(format_args!(
                "the speed is {} %, above the {cap} % set as this controller's limit in \
                 OpenStation. Lower the speed to {cap} % or less, then start again.",
                panel.speed_ratio
            )));
        }
        // Reading the panel took three requests. The last look for a stop
        // or a cancel is right before the start request itself goes out.
        let shared = Arc::clone(&self.shared);
        // The count of stops at the last look that let the request go.
        let let_go_at = Cell::new(None);
        let go = || {
            // The count first, then the epoch: see `Shared::stops`.
            let stops = shared.stops.load(Ordering::SeqCst);
            let fresh = !pass.stale(&shared);
            let_go_at.set(fresh.then_some(stops));
            fresh
        };
        let started = self.rws.start_if(cycle, &go);
        if let Some(stops) = let_go_at.get()
            && shared.stops.load(Ordering::SeqCst) != stops
        {
            // A stop was asked for while the start request was on its way:
            // the controller may have got the stop first and the start
            // second. The same stop once more, behind the start.
            let mode = *lock(&shared.last_stop);
            self.rws.stop(mode)?;
            return Err(RwsError::Cancelled);
        }
        started.map(|()| Answer::Done)
    }

    fn set_watch(&mut self, on: bool, signals: &[String]) -> Result<Answer, RwsError> {
        if let Some(watch) = self.watch.take() {
            watch.stop(&mut self.rws);
        }
        {
            let mut snapshot = lock(&self.shared.snapshot);
            snapshot.notes.clear();
            snapshot.stream = Stream::Off;
        }
        if !on {
            return Ok(Answer::Watching(Stream::Off));
        }
        let followed = &signals[..signals.len().min(MAX_HIGH_PRIORITY)];
        if followed.len() < signals.len() {
            lock(&self.shared.snapshot).notes.push(format!(
                "{} of the {} signals are not followed: Robot Web Services takes at most \
                 {MAX_HIGH_PRIORITY} signals in one subscription.",
                signals.len() - followed.len(),
                signals.len()
            ));
        }
        let started = self.start_watch(followed);
        let stream = self.watch.as_ref().map_or(Stream::Off, Watch::kind);
        {
            let mut snapshot = lock(&self.shared.snapshot);
            snapshot.stream = stream;
            if started.is_ok() && stream == Stream::Polling && !followed.is_empty() {
                snapshot.notes.push(
                    "The signals are not followed: the controller's state is read by asking, and \
                     signal changes arrive only over its event stream."
                        .to_string(),
                );
            }
        }
        started.map(|()| Answer::Watching(stream))
    }

    /// Follows the controller: over the WebSocket when that can be had,
    /// else by asking. The one error is a subscription the controller
    /// refused when signals were named in it; the state is then followed
    /// without them. A subscription that was taken and whose WebSocket
    /// could not be opened is not that: the state is read by asking.
    fn start_watch(&mut self, signals: &[String]) -> Result<(), RwsError> {
        let Some(place) = &self.place else {
            // No event stream on this kind of connection: nothing is lost,
            // the state is simply asked for.
            self.watch = Some(Watch::polling(
                &self.rws,
                &self.task,
                Arc::clone(&self.sink),
                None,
            ));
            return Ok(());
        };
        let sink = Arc::clone(&self.sink);
        match Watch::stream(&mut self.rws, place, &self.task, signals, sink) {
            Ok(watch) => {
                self.watch = Some(watch);
                Ok(())
            }
            Err(NoStream::Subscription(error))
                if !signals.is_empty()
                    && matches!(
                        error,
                        RwsError::Controller { .. } | RwsError::NotAllowed { .. }
                    ) =>
            {
                let _ = self.start_watch(&[]);
                lock(&self.shared.snapshot).notes.push(
                    "The signals are not followed: the controller did not take the subscription \
                     with them."
                        .to_string(),
                );
                Err(error)
            }
            Err(NoStream::Subscription(error) | NoStream::Socket(error)) => {
                let why = format!(
                    "The event stream from the controller could not be opened: {error} \
                     OpenStation asks the controller for its state instead."
                );
                self.watch = Some(Watch::polling(
                    &self.rws,
                    &self.task,
                    Arc::clone(&self.sink),
                    Some(&why),
                ));
                Ok(())
            }
        }
    }

    /// The worker's own work between asks: the watch, the samples of a
    /// running program, and the keep-alive.
    fn between(&mut self) {
        let mut pointers = None;
        if let Some(watch) = &mut self.watch {
            pointers = watch.tick(&mut self.rws);
            lock(&self.shared.snapshot).stream = watch.kind();
            let running = lock(&self.shared.snapshot).exec == Some(ExecState::Running);
            let now = self.rws.now();
            if pointers.is_some() {
                // The round of asking just read them: not again before
                // the next one.
                self.pointers_due = now + POLL_EVERY;
            } else if running && now >= self.pointers_due {
                // The motion pointer has no event.
                pointers = self.rws.pointers(&self.task).ok();
                self.pointers_due = self.rws.now() + POLL_EVERY;
            }
            if running
                && now >= self.joints_due
                && let Some(unit) = &self.mechunit
            {
                if let Ok(joints) = self.rws.joints(unit) {
                    lock(&self.shared.snapshot).joints = Some(joints);
                }
                self.joints_due = self.rws.now() + JOINTS_EVERY;
            }
        }
        if let Some(pointers) = pointers {
            lock(&self.shared.snapshot).motion_pointer = pointers.motion;
        }
        if let Err(error) = self.rws.keepalive_if_idle() {
            (self.sink)(EventKind::Lost(error.to_string()));
        }
    }

    /// Ends the watch, gives the mastership back when an earlier release
    /// was refused, logs out, and ends the session the stop connection may
    /// have made for itself. Each step is a best effort: the next one is
    /// tried whatever the one before did.
    fn leave(mut self) {
        let dialect = self.rws.dialect();
        let timeout = self.rws.timeout();
        // From here on a stop finds the link closed and does not sign in
        // again behind the logout.
        let line = {
            let mut line = lock(&self.shared.stop);
            self.shared.closed.store(true, Ordering::SeqCst);
            line.take()
        };
        if let Some(watch) = self.watch.take() {
            watch.stop(&mut self.rws);
        }
        if self.unreleased {
            let _ = self.rws.release_program_mastership();
        }
        let _ = self.rws.logout();
        if let Some(line) = line {
            line.leave(dialect, timeout);
        }
        lock(&self.shared.snapshot).stream = Stream::Off;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::client::Position;

    /// The traffic log keeps the newest 200 lines.
    #[test]
    fn traffic_keeps_the_last_two_hundred_lines() {
        let shared = Shared::new();
        for number in 0..250 {
            shared.note_traffic(format!("line {number}"));
        }
        let traffic = lock(&shared.traffic);
        assert_eq!(traffic.len(), MAX_TRAFFIC);
        assert_eq!(traffic.front().map(String::as_str), Some("line 50"));
        assert_eq!(traffic.back().map(String::as_str), Some("line 249"));
    }

    /// An event changes the snapshot's value of its kind and nothing else;
    /// the stream's own kinds change nothing.
    #[test]
    fn events_fold_into_the_snapshot() {
        let mut snapshot = Snapshot::default();
        let pointer = Pointer {
            module: "Station".to_string(),
            routine: "main".to_string(),
            begin: Position { line: 3, col: 5 },
            end: Position { line: 3, col: 30 },
        };
        for kind in [
            EventKind::Exec(ExecState::Running),
            EventKind::Ctrl(CtrlState::MotorOn),
            EventKind::OpMode(OpMode::Auto),
            EventKind::Speed(25),
            EventKind::ProgramPointer(pointer.clone()),
            EventKind::Polling,
            EventKind::Lost("gone".to_string()),
        ] {
            fold(&mut snapshot, &kind);
        }
        assert_eq!(
            snapshot,
            Snapshot {
                ctrlstate: Some(CtrlState::MotorOn),
                opmode: Some(OpMode::Auto),
                speed_ratio: Some(25),
                exec: Some(ExecState::Running),
                program_pointer: Some(pointer),
                ..Snapshot::default()
            }
        );
    }

    /// A caller's patience is a few request timeouts and a little more,
    /// and a timeout as long as a duration can be (a caller's "no limit")
    /// gives the longest wait there is instead of an overflow.
    #[test]
    fn patience_is_never_an_overflow() {
        let five = Duration::from_secs(5);
        assert_eq!(
            patience_for(Duration::from_secs(10), 6, five),
            Duration::from_secs(65)
        );
        assert_eq!(patience_for(Duration::MAX, 6, five), Duration::MAX);
        assert_eq!(
            patience_for(Duration::MAX - Duration::from_secs(1), 1, five),
            Duration::MAX
        );
    }

    /// An ask in progress is stale once its own flag is set, or once a
    /// stop or a cancel came after it was made.
    #[test]
    fn an_ask_is_stale_after_a_stop_or_its_own_cancel() {
        let shared = Shared::new();
        let cancel = AtomicBool::new(false);
        let pass = Pass {
            epoch: 0,
            cancel: &cancel,
        };
        assert!(!pass.stale(&shared));
        shared.epoch.fetch_add(1, Ordering::SeqCst);
        assert!(pass.stale(&shared));
        let later = Pass {
            epoch: 1,
            cancel: &cancel,
        };
        assert!(!later.stale(&shared));
        cancel.store(true, Ordering::SeqCst);
        assert!(later.stale(&shared));
    }

    /// The speed cap: none at the start, a number from 0 to 100, and a
    /// number over 100 is no cap.
    #[test]
    fn speed_cap_is_a_percentage_or_nothing() {
        let shared = Shared::new();
        assert_eq!(shared.speed_cap(), None);
        shared.speed_cap.store(10, Ordering::SeqCst);
        assert_eq!(shared.speed_cap(), Some(10));
        shared.speed_cap.store(NO_CAP, Ordering::SeqCst);
        assert_eq!(shared.speed_cap(), None);
    }

    /// `Debug` of an upload names the file and its size, not its text.
    #[test]
    fn debug_of_an_upload_has_no_program_text() {
        let ask = Ask::Upload {
            file: "Station.mod".to_string(),
            module: "Station".to_string(),
            bytes: b"MODULE Station\n  ! planted text\nENDMODULE\n".to_vec(),
            task: "T_ROB1".to_string(),
            unload: Vec::new(),
            replace: true,
        };
        let shown = format!("{ask:?}");
        assert!(
            shown.contains("Station.mod") && shown.contains("bytes: 42"),
            "{shown}"
        );
        assert!(!shown.contains("planted"), "{shown}");
    }
}
