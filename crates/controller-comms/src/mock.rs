//! A mock controller: a small Robot Web Services server on this computer,
//! for tests, demos and dry runs, so that nothing here needs a robot.
//!
//! It listens on the loopback address only (`127.0.0.1`), on a port the
//! system picks, and speaks what the RobotWare 6 manual documents
//! (Application manual - Robot Web Services, 3HAC050973-001 rev M): digest
//! sign-in and the two session cookies, the resources the client uses with
//! the manual's example documents ([`MockController`] lists them), and
//! subscriptions with their events on a WebSocket.
//!
//! What it is not:
//!
//! - **It does not run RAPID.** A loaded module is kept as text. The mock
//!   finds a `MODULE` line and `PROC` lines in it and nothing more. A
//!   "start" runs for [`MockOptions::run_ms`] while the program pointer
//!   walks the lines of its routine, then stops. With
//!   [`MockBackend::Controller`] a controller stands behind the mock (the
//!   application's tests put the virtual controller there): the program
//!   and the run are then that controller's, the mock still reads no
//!   RAPID itself, and each event it sends carries the controller's
//!   virtual time in an OpenStation-only span (see [`MockBackend`]).
//! - **It is no evidence about a controller.** Where the manual does not
//!   say how a controller answers (what comes back for a third connection,
//!   for a load without mastership, for a start with the motors off), the
//!   mock answers something sensible so that the client has an answer to
//!   handle. Each such answer is marked "OpenStation mock choice" in the
//!   code. Every text it sends (names, versions, messages) is invented.
//!
//! [`Fault`] makes it fail on purpose: a wrong password, silence, a refused
//! upload or load, mastership held elsewhere, no free session, a dropped
//! WebSocket, a load that is accepted and lost, a start that asks for
//! mastership.

mod backend;
mod fixtures;
mod frames;
mod state;

pub use backend::MockBackend;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::http::{self, Broken, Limits, MASK};
use crate::net::{self, Gate};
use state::{MockState, Outcome, Reply, Req};

/// How often the listener looks for a new connection and moves the state
/// on (a run's pointer, a pending request for remote access).
const ACCEPT_POLL: Duration = Duration::from_millis(5);

/// How often an idle connection looks at the stop flag.
const IDLE_POLL: Duration = Duration::from_millis(100);

/// How often a WebSocket looks for events to send, and a silent
/// connection for its end.
const QUIET_POLL: Duration = Duration::from_millis(20);

/// The time a client has to send the rest of a request it began, and to
/// take an answer.
const REQUEST_TIME: Duration = Duration::from_secs(10);

/// Connections served at once; one more is closed at once.
const MAX_CONNECTIONS: usize = 64;

/// The largest request body the mock takes (64 MiB). The manual's own
/// limit for an upload is far higher ("Maximum 800MB of file can be
/// uploaded"); this one keeps a test double small.
const MAX_BODY: u64 = 64 * 1024 * 1024;

/// How the mock answers a request for remote access in manual mode
/// ("RMMP"), in place of the person at the FlexPendant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RmmpScript {
    /// The request is granted this long after it was made.
    GrantAfter(Duration),
    /// The request is denied this long after it was made.
    DenyAfter(Duration),
    /// Nobody answers: the request stays pending for as long as it is
    /// polled.
    NeverAnswer,
}

impl Default for RmmpScript {
    /// Granted at once.
    fn default() -> Self {
        Self::GrantAfter(Duration::ZERO)
    }
}

/// A state of remote access in manual mode that a test puts the mock in
/// ([`MockController::set_rmmp`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RmmpState {
    /// No request.
    None,
    /// A request waits for an answer, until the test sets another state.
    Pending,
    /// Access is granted.
    Granted,
}

/// How a mock controller starts.
///
/// More options come with later steps (another RobotWare dialect), so
/// build one from the default:
/// `MockOptions { run_ms: 400, ..MockOptions::default() }`.
pub struct MockOptions {
    /// The user who can sign in.
    pub user: String,
    /// That user's password.
    pub password: String,
    /// The RobotWare version the mock reports (`rwversion`).
    pub rwversion: String,
    /// The long form of the version (`rwversionname`).
    pub rwversionname: String,
    /// The controller's name (`ctrl-name`).
    pub ctrl_name: String,
    /// What kind of controller it says it is (`ctrl-type`).
    pub ctrl_type: &'static str,
    /// The operating mode at the start, in the controller's word (`AUTO`,
    /// `MANR`).
    pub opmode: &'static str,
    /// The controller state at the start (`motoron`, `motoroff`).
    pub ctrlstate: &'static str,
    /// How long a started program "runs" before it stops by itself, in
    /// milliseconds, whatever its `cycle` (as the brief says: a start runs
    /// for this long, then stops). With `cycle=forever` the program pointer
    /// goes back to the routine's first line after its last one meanwhile.
    pub run_ms: u64,
    /// Who answers a request for remote access in manual mode.
    pub rmmp: RmmpScript,
    /// The check asked before the mock listens (about `127.0.0.1` and the
    /// port, which is 0 for "any"); with none, it listens.
    pub gate: Option<Gate>,
    /// Who decides what the program does: the mock's own script, or a
    /// controller behind the mock. With a controller, [`Self::ctrlstate`]
    /// is handed to it at the start (`motoron` switches its motors on,
    /// `motoroff` off) and [`Self::run_ms`] is not used.
    pub backend: MockBackend,
    /// The network and the device under which the signals of a controller
    /// behind the mock are served: a signal `do1` of the controller is
    /// `/rw/iosystem/signals/Virtual1/Board1/do1` by default.
    // OpenStation mock choice (docs/plan/m6-rws.md, R21): the trait names a
    // signal by its name only. The default is the place of the manual's
    // subscription sample ("/rw/iosystem/signals/Virtual1/Board1/do1").
    pub signal_unit: (String, String),
}

impl Default for MockOptions {
    /// The user and password of the manual's sample calls (`curl --digest
    /// -u "Default User":robotics`), automatic mode, motors on, a run of
    /// one second, remote access granted at once, the mock's own script.
    ///
    /// The identity and the version are invented. The version has the
    /// digits-and-dots form of the manual's example (`6.05.0047`); the
    /// manual's example of a controller type is "Real Controller", and the
    /// mock says "Virtual Controller".
    fn default() -> Self {
        Self {
            user: "Default User".to_string(),
            password: "robotics".to_string(),
            rwversion: "6.10.0100".to_string(),
            rwversionname: "6.10.01.00".to_string(),
            ctrl_name: "OpenStation-Mock".to_string(),
            ctrl_type: "Virtual Controller",
            opmode: "AUTO",
            ctrlstate: "motoron",
            run_ms: 1000,
            rmmp: RmmpScript::default(),
            gate: None,
            backend: MockBackend::Scripted,
            signal_unit: ("Virtual1".to_string(), "Board1".to_string()),
        }
    }
}

/// `Debug` never shows the password.
impl fmt::Debug for MockOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MockOptions")
            .field("user", &self.user)
            .field("password", &MASK)
            .field("rwversion", &self.rwversion)
            .field("rwversionname", &self.rwversionname)
            .field("ctrl_name", &self.ctrl_name)
            .field("ctrl_type", &self.ctrl_type)
            .field("opmode", &self.opmode)
            .field("ctrlstate", &self.ctrlstate)
            .field("run_ms", &self.run_ms)
            .field("rmmp", &self.rmmp)
            .field("gate", &self.gate.as_ref().map(|_| "set"))
            .field("backend", &self.backend)
            .field("signal_unit", &self.signal_unit)
            .finish()
    }
}

/// A failure the mock is told to act out, until
/// [`MockController::clear_faults`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fault {
    /// No sign-in succeeds: every request without a session is answered
    /// 401, whatever credentials it carries. Sessions that exist go on.
    BadPassword,
    /// A request whose path (with its query) starts with `path_prefix` is
    /// read and never answered, until the client gives up or the mock
    /// ends.
    Silent {
        /// The start of the paths that get no answer.
        path_prefix: String,
    },
    /// A file upload is refused with this status, return code and
    /// message.
    RefuseUpload {
        /// The HTTP status of the refusal.
        status: u16,
        /// The controller return code in the answer.
        code: i64,
        /// The controller's message in the answer.
        msg: String,
    },
    /// Loading a module is refused with 400, this return code and
    /// message.
    RefuseLoad {
        /// The controller return code in the answer.
        code: i64,
        /// The controller's message in the answer.
        msg: String,
    },
    /// A mastership request is refused with 403 and
    /// `SYS_CTRL_E_RESOURCE_HELD` (-1073445862): someone else holds it.
    MastershipHeld,
    /// Every request is answered 503: the controller has no free session.
    SessionsFull,
    /// A subscription's WebSocket is dropped, without a goodbye, right
    /// after the first event it carries.
    DropWebSocket,
    /// Loading a module is answered 204 as if it had worked, and the
    /// module is not kept: the task's module list does not show it
    /// afterwards.
    LoadDropsModule,
    /// Starting the program and setting the program pointer (to `main` or
    /// to a routine) are refused with 403 and `SYS_CTRL_E_MASTER_REJECT`
    /// (-1073445859) unless the client holds mastership of the rapid
    /// domain. The manual names no mastership for these requests; this
    /// lets a client's answer to such a refusal be tested.
    ExecutionNeedsMastership,
    /// Giving mastership back is refused with 403 and
    /// `SYS_CTRL_E_MODE_REJECT` (-1073445860), and the mastership stays
    /// with the client that holds it. The manual lists 403 among the
    /// errors of a release and not when it comes; this lets a client's
    /// answer to a refused release be tested.
    RefuseRelease,
}

/// One message of the mock's event log
/// ([`MockController::push_elog`]). The fields are the properties of the
/// manual's event log items (page `elog_domain_get_page`); what a test
/// puts in them is up to the test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElogRow {
    /// `msgtype`: "1 State change ... 2 Warning ... 3 Error".
    pub msgtype: u8,
    /// `code`: the message number.
    pub code: u32,
    /// `src-name`: where the message comes from.
    pub src_name: String,
    /// `tstamp`: the time, as text (`2013-09-08 T 11:22:09` in the
    /// manual's example).
    pub tstamp: String,
    /// `title`, sent only when the request names a language.
    pub title: String,
    /// `desc`, sent only when the request names a language.
    pub desc: String,
}

/// One request the mock received and what it answered.
///
/// It holds no credentials: no header is kept, and a request body is kept
/// only as form fields (an uploaded file's bytes are in
/// [`MockController::files`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exchange {
    /// Which connection carried the request; connections are numbered
    /// from 1 in the order they arrived.
    pub connection: u64,
    /// The method.
    pub method: String,
    /// The path with its query, as sent.
    pub target: String,
    /// The status of the answer; `None` when the mock stayed silent.
    pub status: Option<u16>,
    /// The fields of a form body, decoded, in order; empty otherwise.
    pub form: Vec<(String, String)>,
}

impl Exchange {
    /// The value of the form field `name`.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&str> {
        self.form
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }
}

/// `POST /rw/rapid/execution?action=start 204`, or `... no answer` for a
/// request the mock stayed silent on.
impl fmt::Display for Exchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} ", self.method, self.target)?;
        match self.status {
            Some(status) => write!(f, "{status}"),
            None => f.write_str("no answer"),
        }
    }
}

/// What the listener, the connections and the handle share.
struct Shared {
    state: Mutex<MockState>,
    stop: AtomicBool,
    /// A second handle to every open connection, to end them all at once.
    connections: Mutex<HashMap<u64, TcpStream>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

/// The lock, also after a thread failed while holding it: the state is
/// plain data and stays usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, MockState> {
        lock(&self.state)
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// A running mock controller. It ends, with every connection to it, when
/// the value is dropped.
///
/// # What it serves
///
/// Signed in by HTTP digest (`Digest realm="validusers@robapi.abb",
/// nonce=..., qop="auth", algorithm=MD5`; the realm text is invented), a
/// client gets the cookies `-http-session-` and `ABBCX` and then, with
/// those cookies:
///
/// - `GET /ctrl/identity`, `GET /rw/system`, `GET /rw/retcode` and `GET
///   /rw/retcode?code=` (the shape of that answer is OpenStation's guess:
///   the manual prints none);
/// - `GET /rw/panel/ctrlstate|opmode|speedratio`, `POST
///   /rw/panel/ctrlstate?action=setctrlstate`, `POST
///   /rw/panel/speedratio?action=setspeedratio`;
/// - `GET /rw/rapid/execution`, `POST
///   /rw/rapid/execution?action=start|stop|resetpp`;
/// - `GET /rw/rapid/tasks`, `GET /rw/rapid/modules?task=`, `POST
///   /rw/rapid/tasks/{task}?action=loadmod|unloadmod`, `GET
///   /rw/rapid/tasks/{task}/pcp`, `POST
///   /rw/rapid/tasks/{task}/pcp?action=set-pp-routine`;
/// - `PUT` and `DELETE /fileservice/{place}/{file}`;
/// - `GET /rw/mastership`, `POST /rw/mastership?action=request|release`,
///   `POST /rw/mastership/{domain}?action=request|release`;
/// - `POST /users`, `POST /users/rmmp`, `GET /users/rmmp`, `GET
///   /users/rmmp/poll`, `POST /users/rmmp?action=cancel`;
/// - `GET /rw/iosystem/signals` (in pages), `GET
///   /rw/iosystem/signals/{network}/{unit}/{signal}`, `POST
///   ...?action=set`;
/// - `GET /rw/elog/{domain}`;
/// - `GET /rw/motionsystem/mechunits/{unit}/jointtarget|baseframe`;
/// - `POST /subscription`, the WebSocket at `/poll/{group}`, `DELETE
///   /subscription/{group}` and `DELETE /subscription/{group}/{resource}`;
/// - `GET /logout`.
///
/// Anything else is answered 404. The one task is `T_ROB1`; the signals
/// at the start are `Virtual1/Board1/do1` and `Virtual1/Board1/di1`, or,
/// with a controller behind the mock, that controller's signals under
/// [`MockOptions::signal_unit`].
///
/// # Limits it keeps
///
/// Two HTTP connections and one WebSocket for a session, five sessions,
/// two subscription groups for a session, form data under 100 KB, and a
/// pending request for remote access that is forgotten ten seconds after
/// its last poll: the numbers are the manual's. A session does not run
/// out with time here (the manual's five minutes of inactivity are not
/// modelled).
pub struct MockController {
    addr: SocketAddr,
    shared: Arc<Shared>,
    listener: Option<JoinHandle<()>>,
    /// The thread that moves a controller behind the mock on.
    pump: Option<JoinHandle<()>>,
}

impl MockController {
    /// Starts a mock controller on `127.0.0.1`, on a free port.
    ///
    /// With [`MockBackend::Controller`], a pump thread also calls the
    /// controller's `update` every 2 ms with the wall time measured since
    /// the call before, and every event it returns goes out to the
    /// subscriptions that watch its resource, in order. While a request or
    /// the pump is with the controller, the mock answers nothing else.
    ///
    /// # Errors
    ///
    /// The system's error when the port cannot be opened or a thread
    /// cannot be started; an error of kind `PermissionDenied` with the
    /// gate's sentence when [`MockOptions::gate`] refuses.
    pub fn start(mut options: MockOptions) -> io::Result<Self> {
        let listener = net::listen_loopback(0, options.gate.as_ref())?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let backend = std::mem::take(&mut options.backend);
        let mut state = MockState::new(&options, addr.port());
        let pumped = match backend {
            MockBackend::Scripted => false,
            MockBackend::Controller(controller) => {
                state.attach(controller, Instant::now());
                true
            }
        };
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            stop: AtomicBool::new(false),
            connections: Mutex::new(HashMap::new()),
            threads: Mutex::new(Vec::new()),
        });
        let for_listener = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("mock-rws-listener".to_string())
            .spawn(move || accept_loop(&listener, &for_listener))?;
        let mut mock = Self {
            addr,
            shared,
            listener: Some(handle),
            pump: None,
        };
        if pumped {
            let for_pump = Arc::clone(&mock.shared);
            // On an error here the value is dropped, which ends the
            // listener again.
            mock.pump = Some(
                thread::Builder::new()
                    .name("mock-rws-pump".to_string())
                    .spawn(move || pump_loop(&for_pump))?,
            );
        }
        Ok(mock)
    }

    /// The last error the controller behind the mock gave outside a
    /// request (while it was moved on, or while its signals were read);
    /// `None` when it gave none, and always for the mock's own script. An
    /// error inside a request is the request's answer instead.
    #[must_use]
    pub fn backend_error(&self) -> Option<String> {
        self.shared.state().backend_error()
    }

    /// The address the mock listens on: `127.0.0.1` and its port.
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The port the mock listens on.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Makes the mock act out `fault` from now on, beside any fault
    /// injected earlier.
    pub fn inject(&self, fault: Fault) {
        self.shared.state().inject(fault);
    }

    /// Ends every injected fault. A connection that is being kept silent
    /// stays silent.
    pub fn clear_faults(&self) {
        self.shared.state().clear_faults();
    }

    /// Every request so far as one line, oldest first: `POST
    /// /rw/rapid/execution?action=start 204`. No line holds a password or
    /// a cookie.
    #[must_use]
    pub fn log(&self) -> Vec<String> {
        self.exchanges().iter().map(Exchange::to_string).collect()
    }

    /// Every request so far with its connection, its form fields and the
    /// status of its answer, oldest first.
    #[must_use]
    pub fn exchanges(&self) -> Vec<Exchange> {
        self.shared.state().exchanges()
    }

    /// The uploaded files by their place, `$home/Station.mod`.
    #[must_use]
    pub fn files(&self) -> BTreeMap<String, Vec<u8>> {
        self.shared.state().files()
    }

    /// The names of the modules loaded into `task`, in the order they
    /// were loaded.
    #[must_use]
    pub fn loaded(&self, task: &str) -> Vec<String> {
        self.shared.state().loaded(task)
    }

    /// Turns the key switch and the motors: the operating mode and the
    /// controller state, in the controller's words (`"MANR"`,
    /// `"motoroff"`). Subscribers get the events; a run ends when the
    /// motors go off.
    pub fn set_panel(&self, opmode: &str, ctrlstate: &str) {
        self.shared.state().set_panel(opmode, ctrlstate);
    }

    /// Puts remote access in manual mode into `state`, as the person at
    /// the FlexPendant would: a pending request becomes granted, or is
    /// taken away. With no request yet, `Pending` and `Granted` stand for
    /// a `modify` request of whichever client asks next.
    pub fn set_rmmp(&self, state: RmmpState) {
        self.shared.state().set_rmmp(state, Instant::now());
    }

    /// The speed ratio, 0 to 100.
    #[must_use]
    pub fn speed_ratio(&self) -> u8 {
        self.shared.state().speed_ratio()
    }

    /// Whether a started program is "running" now.
    #[must_use]
    pub fn is_running(&self) -> bool {
        let mut state = self.shared.state();
        state.tick(Instant::now());
        state.is_running()
    }

    /// The number of signed-in sessions.
    #[must_use]
    pub fn sessions(&self) -> usize {
        self.shared.state().sessions()
    }

    /// Whether any client holds mastership of `domain` (`cfg`, `motion`,
    /// `rapid`).
    #[must_use]
    pub fn mastership_held(&self, domain: &str) -> bool {
        self.shared.state().mastership_held(domain)
    }

    /// Adds a signal at `network/unit/name`, or replaces the one there.
    /// `kind` is the manual's type word (`DO`, `DI`, `AO`, `AI`, `GO`,
    /// `GI`).
    pub fn add_signal(&self, network: &str, unit: &str, name: &str, kind: &str, lvalue: &str) {
        self.shared
            .state()
            .add_signal(format!("{network}/{unit}/{name}"), kind, lvalue);
    }

    /// The value of the signal at `network/unit/name`.
    #[must_use]
    pub fn signal(&self, path: &str) -> Option<String> {
        self.shared.state().signal(path)
    }

    /// Adds a message to the event log of `domain`; messages are numbered
    /// from 1 in each domain.
    pub fn push_elog(&self, domain: u32, row: ElogRow) {
        self.shared.state().push_elog(domain, row);
    }

    /// Sets the six robot axes the mock reports, in degrees.
    pub fn set_joints(&self, joints: [f64; 6]) {
        self.shared.state().set_joints(joints);
    }

    /// Sets the base frame the mock reports: `x y z q1 q2 q3 q4`.
    pub fn set_base_frame(&self, frame: [f64; 7]) {
        self.shared.state().set_base_frame(frame);
    }

    /// Ends every session at once, with the mastership, the subscriptions
    /// and the remote access each held, as a controller removes a session
    /// that was quiet for too long ("InactivityTimeout is 5 minutes ...
    /// client session will be removed", manual, index).
    ///
    /// A request that still carries the cookies of an ended session is
    /// answered 503 from then on. That answer is the mock's own choice:
    /// the manual gives 503 for a request without its cookie and does not
    /// say what the cookie of a removed session gets.
    pub fn end_sessions(&self) {
        self.shared.state().end_sessions();
    }

    /// Makes `GET /rw/retcode?code=` know `code` with this name and
    /// description, beside the codes of the manual's own table, which the
    /// mock knows from the start.
    pub fn add_retcode(&self, code: i64, name: &str, description: &str) {
        self.shared.state().add_retcode(code, name, description);
    }
}

impl fmt::Debug for MockController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MockController {{ {} }}", self.addr)
    }
}

impl Drop for MockController {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
        // Closing each connection wakes the thread that waits on it.
        for stream in lock(&self.shared.connections).values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let threads = std::mem::take(&mut *lock(&self.shared.threads));
        for thread in threads {
            let _ = thread.join();
        }
    }
}

// ---- The server -------------------------------------------------------------

fn accept_loop(listener: &TcpListener, shared: &Arc<Shared>) {
    let mut next = 0u64;
    while !shared.stopping() {
        match listener.accept() {
            Ok((stream, _)) => {
                next += 1;
                accept(stream, next, shared);
            }
            Err(_) => {
                // Nobody is waiting (or the system refused one caller):
                // move the clock on and look again.
                shared.state().tick(Instant::now());
                thread::sleep(ACCEPT_POLL);
            }
        }
    }
}

/// Moves the controller behind the mock on every [`backend::PUMP_EVERY`],
/// until the mock ends.
fn pump_loop(shared: &Shared) {
    while !shared.stopping() {
        shared.state().pump(Instant::now());
        thread::sleep(backend::PUMP_EVERY);
    }
}

/// Gives one new connection its own thread. A connection beyond
/// [`MAX_CONNECTIONS`], or one the system cannot give a thread, is closed.
fn accept(stream: TcpStream, id: u64, shared: &Arc<Shared>) {
    let mut threads = lock(&shared.threads);
    let mut index = 0;
    while index < threads.len() {
        if threads[index].is_finished() {
            let _ = threads.swap_remove(index).join();
        } else {
            index += 1;
        }
    }
    if threads.len() >= MAX_CONNECTIONS {
        return;
    }
    // On some systems a connection takes over the listener's
    // "do not wait" setting.
    let ready = stream.set_nonblocking(false).is_ok()
        && stream.set_write_timeout(Some(REQUEST_TIME)).is_ok();
    let Some(second) = stream.try_clone().ok().filter(|_| ready) else {
        return;
    };
    lock(&shared.connections).insert(id, second);
    let for_thread = Arc::clone(shared);
    let spawned = thread::Builder::new()
        .name(format!("mock-rws-{id}"))
        .spawn(move || {
            serve(stream, id, &for_thread);
            lock(&for_thread.connections).remove(&id);
        });
    match spawned {
        Ok(handle) => threads.push(handle),
        Err(_) => {
            lock(&shared.connections).remove(&id);
        }
    }
}

/// Serves one connection until it ends.
fn serve(stream: TcpStream, id: u64, shared: &Shared) {
    let _ = stream.set_nodelay(true);
    let mut reader = BufReader::new(stream);
    loop {
        let req = match read_request(&mut reader, shared) {
            Incoming::Request(req) => req,
            Incoming::Closed => break,
            Incoming::Unreadable(status, why) => {
                let reply = shared.state().unreadable(status, why);
                let _ = write_reply(reader.get_mut(), &reply, true);
                break;
            }
        };
        let outcome = shared.state().handle(id, &req, Instant::now());
        match outcome {
            Outcome::Reply(reply) => {
                if write_reply(reader.get_mut(), &reply, false).is_err() {
                    break;
                }
            }
            Outcome::Silent => {
                stay_silent(reader.get_mut(), shared);
                break;
            }
            Outcome::WebSocket { reply, group } => {
                if write_reply(reader.get_mut(), &reply, false).is_ok() {
                    // What the client sent right behind its handshake.
                    let early = reader.buffer().to_vec();
                    websocket(reader.get_mut(), early, group, shared);
                }
                break;
            }
        }
    }
    // The session forgets this connection (its WebSocket, or one of its
    // HTTP connections) before the client can see the end of the stream,
    // so a client that reconnects at once finds the place free.
    shared.state().connection_closed(id);
    let _ = reader.get_ref().shutdown(Shutdown::Both);
}

/// What arrived on a connection.
enum Incoming {
    Request(Req),
    /// The client closed the connection, it broke, or the mock is ending.
    Closed,
    /// Bytes that are not a request the mock reads: the status and the
    /// message to answer with before closing.
    Unreadable(u16, &'static str),
}

fn read_request(reader: &mut BufReader<TcpStream>, shared: &Shared) -> Incoming {
    // Wait for the first byte in short waits, to see the stop flag.
    if reader.get_ref().set_read_timeout(Some(IDLE_POLL)).is_err() {
        return Incoming::Closed;
    }
    loop {
        if shared.stopping() {
            return Incoming::Closed;
        }
        match reader.fill_buf() {
            Ok([]) => return Incoming::Closed,
            Ok(_) => break,
            Err(e) if net::is_timeout(&e) || e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Incoming::Closed,
        }
    }
    // A request that has begun must arrive whole within its time.
    if reader
        .get_ref()
        .set_read_timeout(Some(REQUEST_TIME))
        .is_err()
    {
        return Incoming::Closed;
    }
    let head = match http::read_head(reader, &Limits::default()) {
        Ok(head) => head,
        Err(Broken::Protocol(_)) => {
            return Incoming::Unreadable(400, "the request is not HTTP the mock reads (mock)");
        }
        Err(_) => return Incoming::Closed,
    };
    let mut words = head.start.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return Incoming::Unreadable(400, "the request line is not HTTP (mock)");
    };
    if !version.starts_with("HTTP/1.") || method.is_empty() || !target.starts_with('/') {
        return Incoming::Unreadable(400, "the request line is not HTTP (mock)");
    }
    let header = |name: &str| {
        head.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    };
    if header("Transfer-Encoding").is_some() {
        return Incoming::Unreadable(501, "the mock reads no chunked request (mock)");
    }
    let length = match header("Content-Length").map(|text| text.trim().parse::<u64>()) {
        None => 0,
        Some(Ok(length)) if length <= MAX_BODY => length,
        Some(_) => {
            return Incoming::Unreadable(400, "the request body is too large for the mock (mock)");
        }
    };
    let mut body = Vec::new();
    let complete = Read::take(&mut *reader, length)
        .read_to_end(&mut body)
        .is_ok_and(|read| u64::try_from(read).ok() == Some(length));
    if !complete {
        return Incoming::Closed;
    }
    Incoming::Request(Req {
        method: method.to_string(),
        target: target.to_string(),
        headers: head.headers,
        body,
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        415 => "Unsupported Media Type",
        426 => "Upgrade Required",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

/// Writes one answer: the status line, the reply's headers, and the body
/// as XHTML with its length ("application/xhtml+xml For XML
/// representation", index page).
fn write_reply(stream: &mut TcpStream, reply: &Reply, close: bool) -> io::Result<()> {
    let mut out = format!("HTTP/1.1 {} {}\r\n", reply.status, reason(reply.status));
    for (name, value) in &reply.headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    // 101 and 204 have no body, and no length either.
    if !matches!(reply.status, 101 | 204) {
        if !reply.body.is_empty() {
            out.push_str("Content-Type: application/xhtml+xml\r\n");
        }
        out.push_str(&format!("Content-Length: {}\r\n", reply.body.len()));
    }
    if close {
        out.push_str("Connection: close\r\n");
    }
    out.push_str("\r\n");
    if !matches!(reply.status, 101 | 204) {
        out.push_str(&reply.body);
    }
    stream.write_all(out.as_bytes())?;
    stream.flush()
}

/// Keeps the connection open and says nothing, until the client closes it
/// or the mock ends.
fn stay_silent(stream: &mut TcpStream, shared: &Shared) {
    if stream.set_read_timeout(Some(QUIET_POLL)).is_err() {
        return;
    }
    let mut unread = [0u8; 512];
    while !shared.stopping() {
        match stream.read(&mut unread) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if net::is_timeout(&e) || e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

/// Carries the events of `group` to the client as WebSocket text
/// messages, one event document each, and answers the client's frames: a
/// ping with a pong, a close with a close.
// ASSUMPTION: the keep-alive of a subscription is the WebSocket ping and
// pong of RFC 6455 (control frames). The manual speaks of "a custom
// ping/pong protocol" of "messages" and does not say which
// (docs/plan/m6-rws.md, R6). To be settled by the live controller
// checklist.
fn websocket(stream: &mut TcpStream, early: Vec<u8>, group: u32, shared: &Shared) {
    if stream.set_read_timeout(Some(QUIET_POLL)).is_err() {
        return;
    }
    let mut unread = early;
    let mut piece = [0u8; 2048];
    while !shared.stopping() {
        let Some((events, drop_after_first)) = shared.state().take_events(group) else {
            // The subscription is gone (deleted, or its session logged
            // out): a normal goodbye.
            let _ = stream.write_all(&frames::close(frames::NORMAL));
            return;
        };
        for event in events {
            if stream
                .write_all(&frames::frame(frames::TEXT, event.as_bytes()))
                .is_err()
                || drop_after_first
            {
                return;
            }
        }
        loop {
            match frames::parse(&unread) {
                Ok(Some((frame, used))) => {
                    unread.drain(..used);
                    match frame.opcode {
                        frames::PING => {
                            let pong = frames::frame(frames::PONG, &frame.payload);
                            if stream.write_all(&pong).is_err() {
                                return;
                            }
                        }
                        frames::CLOSE => {
                            let _ = stream.write_all(&frames::close(frames::NORMAL));
                            return;
                        }
                        // A text message or a pong asks for nothing.
                        _ => {}
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    let _ = stream.write_all(&frames::close(frames::PROTOCOL_ERROR));
                    return;
                }
            }
        }
        match stream.read(&mut piece) {
            Ok(0) => return,
            Ok(count) => unread.extend_from_slice(&piece[..count]),
            Err(e) if net::is_timeout(&e) || e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}
