//! What the mock controller holds and what each request does to it.
//!
//! Everything here is plain data behind one lock: no socket, no thread, and
//! the time is handed in, so the rules can be tested without waiting.
//!
//! Paths, form fields, values and status codes are the manual's
//! (Application manual - Robot Web Services, 3HAC050973-001 rev M), each
//! named where it is used. Where the manual does not say how a controller
//! answers, the answer here is marked "OpenStation mock choice": it gives
//! the client something to handle and says nothing about a controller.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use controller_api::{
    ControllerError, ControllerEvent, ControllerState, ExecState, ModuleSource, PointerPos,
    ProgramSource, RobotController, RunMode, StartMode,
};

use super::backend::{self, Backend};
use super::fixtures as fx;
use super::{ElogRow, Exchange, Fault, MockOptions, RmmpScript, RmmpState};
use crate::digest;
use crate::error::{
    RETCODES, SYS_CTRL_E_EXEC_STATE, SYS_CTRL_E_INVALIDARG, SYS_CTRL_E_MASTER_REJECT,
    SYS_CTRL_E_MAX_LIMIT_REACHED, SYS_CTRL_E_MODE_REJECT, SYS_CTRL_E_NO_SUCH_REQUEST,
    SYS_CTRL_E_RAPID_SYNTAX_ERROR, SYS_CTRL_E_RESOURCE_HELD, SYS_CTRL_E_RESOURCE_NOT_HELD,
    SYS_CTRL_S_GRANTED, SYS_CTRL_S_PENDING,
};
use crate::form;
use crate::hash::{base64_decode, base64_encode, hex, md5, sha1};

/// The realm of the mock's digest challenge. The text is invented: the
/// manual shows no challenge of a controller (docs/plan/m6-rws.md, R3).
pub(crate) const REALM: &str = "validusers@robapi.abb";

/// The mock's one RAPID task, named as the manual's examples name theirs.
pub(crate) const TASK: &str = "T_ROB1";

/// "A single session can accommodate a maximum of three connections, that
/// is two HTTP connections and one Websocket connection" (index, Session).
const MAX_HTTP_CONNECTIONS: usize = 2;

/// "a total of 5 sessions or 15 connections are allowed per IP address"
/// (index, Session). Every client of the mock comes from 127.0.0.1.
pub(crate) const MAX_SESSIONS: usize = 5;

/// "A single client can create a maximum of two subscriptions (groups)"
/// (index, Subscriptions).
const MAX_GROUPS: usize = 2;

/// "RWS supports less then 100KB data as input parameter, except file
/// operation" (index, System Level Specification).
const MAX_FORM_BYTES: usize = 100 * 1024;

/// "After 10 seconds, if this resource is not called then the request made
/// for RMMP will be automatically removed" (page `user_rmmp_poll_page`).
const RMMP_KEEP: Duration = Duration::from_secs(10);

/// While a program "runs", the program pointer moves one line this often.
const PP_STEP: Duration = Duration::from_millis(100);

/// The most pointer steps made up in one go after a long pause.
const MAX_STEPS_AT_ONCE: u64 = 1000;

/// Signals on one page of the list when the request names no `limit`.
// ASSUMPTION: 200, the page size of the manual's example link
// ("signals?start=200&limit=200"); the manual does not state a default.
const SIGNALS_PAGE: usize = 200;

/// Events kept for a subscription whose WebSocket is not reading.
const MAX_QUEUE: usize = 4096;

/// The same with a controller behind the mock, which may report a whole
/// run in one go (the virtual controller at full pace): enough that no
/// event of such a run is lost while the WebSocket catches up.
const MAX_BACKEND_QUEUE: usize = 1 << 18;

/// Requests kept for [`MockState::exchanges`].
const MAX_LOG: usize = 20_000;

/// Challenges whose nonce is still accepted.
const MAX_NONCES: usize = 256;

/// Ended sessions whose cookies are still told apart from unknown ones.
const MAX_ENDED: usize = 64;

/// Return codes a test can add to the ones the mock knows.
const MAX_RETCODES: usize = 256;

/// The WebSocket subprotocol of RobotWare 6 subscriptions (index,
/// Subscriptions: "the Websocket subprotocol should be configured as
/// robapi2_subscription").
const WS_PROTOCOL: &str = "robapi2_subscription";

/// The fixed text of the WebSocket handshake (RFC 6455 section 1.3).
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// The content type of form data (index: "application/x-www-form-urlencoded
/// For "form data"").
const FORM_TYPE: &str = "application/x-www-form-urlencoded";

/// The mastership domains (page `msh_resources_page`).
const DOMAINS: [&str; 3] = ["cfg", "motion", "rapid"];

/// A request as the server read it.
pub(crate) struct Req {
    /// The method, as sent.
    pub method: String,
    /// The path with its query, as sent.
    pub target: String,
    /// Header names and values.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl Req {
    /// The first header called `name`.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Whether a comma list in a header called `name` has `word`.
    fn header_lists(&self, name: &str, word: &str) -> bool {
        self.headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .flat_map(|(_, value)| value.split(','))
            .any(|item| item.trim().eq_ignore_ascii_case(word))
    }
}

/// An answer for the server to write.
pub(crate) struct Reply {
    /// The status code.
    pub status: u16,
    /// Headers beyond the ones the server writes itself.
    pub headers: Vec<(&'static str, String)>,
    /// The XHTML body; empty for none.
    pub body: String,
}

impl Reply {
    fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: String::new(),
        }
    }

    fn doc(status: u16, body: String) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body,
        }
    }
}

/// What the server does with a request.
pub(crate) enum Outcome {
    /// Write this answer and wait for the next request.
    Reply(Reply),
    /// Say nothing at all ([`Fault::Silent`]).
    Silent,
    /// Write this answer (101), then carry the events of `group` on the
    /// connection as a WebSocket.
    WebSocket {
        /// The handshake answer.
        reply: Reply,
        /// The subscription group whose events go out.
        group: u32,
    },
}

struct Session {
    token: String,
    abbcx: String,
    /// The HTTP connections that carried a request of this session.
    connections: BTreeSet<u64>,
    /// The connection that is this session's WebSocket.
    websocket: Option<u64>,
}

struct Module {
    name: String,
    kind: &'static str,
    text: String,
}

/// Where the program pointer stands: a routine and one of its lines.
struct Pointer {
    module: String,
    routine: String,
    /// The line number (from 1) of the routine's first line.
    first: usize,
    /// The first and one-past-last column (from 1) of each line.
    spans: Vec<(usize, usize)>,
    /// The line the pointer is on, counted from `first`.
    at: usize,
}

/// Where a pointer stands, as the documents show it: the module, the
/// routine, and the begin and end as line and column (from 1).
struct Place {
    module: String,
    routine: String,
    begin: (usize, usize),
    end: (usize, usize),
}

impl Place {
    fn of(pointer: &PointerPos) -> Self {
        let wide = |n: u32| usize::try_from(n).unwrap_or(usize::MAX);
        Self {
            module: pointer.module.clone(),
            routine: pointer.routine.clone(),
            begin: (wide(pointer.begin.0), wide(pointer.begin.1)),
            end: (wide(pointer.end.0), wide(pointer.end.1)),
        }
    }
}

/// What the controller behind the mock last reported, beside what is kept
/// in the mock's own fields (the controller state, the speed ratio, the
/// cycle, the axes).
#[derive(Default)]
struct Mirror {
    running: bool,
    program: Option<PointerPos>,
    motion: Option<PointerPos>,
}

struct Run {
    started: Instant,
    /// Pointer steps made so far.
    steps: u64,
    /// `cycle=forever`: the pointer wraps round to the routine's first
    /// line. The run still ends after `run_ms`.
    forever: bool,
}

/// Remote access in manual mode ("RMMP").
enum Rmmp {
    None,
    Pending {
        privilege: String,
        /// The session that asked; `None` when a test set the state.
        by: Option<u64>,
        since: Instant,
        polled: Instant,
        /// Set by a test: neither the script nor the 10 s rule moves it.
        held: bool,
    },
    Granted {
        privilege: String,
        by: Option<u64>,
    },
}

struct Signal {
    /// `network/unit/name`.
    path: String,
    kind: String,
    lvalue: String,
}

/// What a subscription can watch.
#[derive(Clone, PartialEq, Eq)]
enum Resource {
    Exec,
    CtrlState,
    OpMode,
    SpeedRatio,
    Pointer,
    Signal(String),
}

struct Group {
    session: u64,
    resources: Vec<Resource>,
    queue: VecDeque<String>,
}

/// The mock controller's whole state.
pub(crate) struct MockState {
    port: u16,
    user: String,
    password: String,
    rwversion: String,
    rwversionname: String,
    ctrl_name: String,
    ctrl_type: String,
    run_ms: u64,
    script: RmmpScript,
    opmode: String,
    ctrlstate: String,
    speedratio: u8,
    cycle: String,
    has_run: bool,
    faults: Vec<Fault>,
    exchanges: VecDeque<Exchange>,
    nonces: VecDeque<String>,
    sessions: BTreeMap<u64, Session>,
    next_session: u64,
    /// The `-http-session-` values of sessions that [`MockState::end_sessions`]
    /// ended.
    ended: VecDeque<String>,
    /// Return codes added by a test: number, name, description.
    retcodes: Vec<(i64, String, String)>,
    files: BTreeMap<String, Vec<u8>>,
    modules: Vec<Module>,
    pointer: Option<Pointer>,
    run: Option<Run>,
    mastership: BTreeMap<&'static str, u64>,
    rmmp: Rmmp,
    signals: Vec<Signal>,
    elog: Vec<(u32, u64, ElogRow)>,
    groups: BTreeMap<u32, Group>,
    next_group: u32,
    joints: [f64; 6],
    base_frame: [f64; 7],
    /// The controller behind the mock, when one stands there.
    backend: Option<Backend>,
    /// Where its signals are served (network, device).
    signal_unit: (String, String),
    /// What it last reported.
    mirror: Mirror,
    /// Its virtual time at the event being sent, for the `os-vtime` span.
    vtime: Option<f64>,
}

fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, value)| value.as_str())
}

/// A `Result` whose both sides are the answer.
fn either(result: Result<Reply, Reply>) -> Reply {
    match result {
        Ok(reply) | Err(reply) => reply,
    }
}

impl MockState {
    pub(crate) fn new(options: &MockOptions, port: u16) -> Self {
        // The two signals of the manual's subscription samples
        // ("/rw/iosystem/signals/Virtual1/Board1/do1;state" and ".../di1").
        let signal = |name: &str, kind: &str| Signal {
            path: format!("Virtual1/Board1/{name}"),
            kind: kind.to_string(),
            lvalue: "0".to_string(),
        };
        Self {
            port,
            user: options.user.clone(),
            password: options.password.clone(),
            rwversion: options.rwversion.clone(),
            rwversionname: options.rwversionname.clone(),
            ctrl_name: options.ctrl_name.clone(),
            ctrl_type: options.ctrl_type.to_string(),
            run_ms: options.run_ms,
            script: options.rmmp,
            opmode: options.opmode.to_string(),
            ctrlstate: options.ctrlstate.to_string(),
            speedratio: 100,
            // The value of the manual's example (`rapid_execution_get_page`).
            cycle: "forever".to_string(),
            has_run: false,
            faults: Vec::new(),
            exchanges: VecDeque::new(),
            nonces: VecDeque::new(),
            sessions: BTreeMap::new(),
            next_session: 1,
            ended: VecDeque::new(),
            retcodes: Vec::new(),
            files: BTreeMap::new(),
            modules: Vec::new(),
            pointer: None,
            run: None,
            mastership: BTreeMap::new(),
            rmmp: Rmmp::None,
            signals: vec![signal("do1", "DO"), signal("di1", "DI")],
            elog: Vec::new(),
            groups: BTreeMap::new(),
            next_group: 1,
            joints: [0.0; 6],
            base_frame: [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0],
            backend: None,
            signal_unit: options.signal_unit.clone(),
            mirror: Mirror::default(),
            vtime: None,
        }
    }

    // ---- A controller behind the mock --------------------------------------------

    /// Puts `controller` behind the mock: the motors as the options say,
    /// its signals in place of the mock's own, its state in the mock's.
    pub(crate) fn attach(&mut self, controller: Box<dyn RobotController + Send>, now: Instant) {
        let mut held = Backend::new(controller, now);
        let motors = match self.ctrlstate.as_str() {
            "motoron" => Some(true),
            "motoroff" => Some(false),
            _ => None,
        };
        if let Some(on) = motors
            && let Err(error) = held.controller.set_motors(on)
        {
            held.error = Some(error.to_string());
        }
        self.backend = Some(held);
        self.signals.clear();
        self.refresh_signals();
        self.sync_backend();
    }

    pub(crate) fn backend_error(&self) -> Option<String> {
        self.backend.as_ref().and_then(|held| held.error.clone())
    }

    /// Moves the controller behind the mock on by the wall time since the
    /// last time, sends every event it reports, in order, and then takes
    /// its `state()` in.
    ///
    /// The last step matters: a `State` event comes only when the
    /// execution state, a pointer or the speed override changed (the
    /// trait's documentation), so the robot's axes during a long move, or
    /// motors the controller switched off by itself, would otherwise stay
    /// as the last event left them. Taking the state in right after
    /// `update()` was drained is consistent with the events just sent, and
    /// sends an event for whatever else changed.
    pub(crate) fn pump(&mut self, now: Instant) {
        let Some(held) = &mut self.backend else {
            return;
        };
        let elapsed = held.elapsed(now);
        match held.controller.update(elapsed) {
            Ok(events) => {
                for event in events {
                    self.take_backend_event(event);
                }
            }
            Err(error) => held.error = Some(error.to_string()),
        }
        self.sync_backend();
    }

    fn take_backend_event(&mut self, event: ControllerEvent) {
        match event {
            ControllerEvent::State(state) => self.mirror_state(&state),
            ControllerEvent::Signal {
                name,
                value,
                virtual_time_s,
            } => {
                self.vtime = virtual_time_s;
                let (network, unit) = &self.signal_unit;
                let path = format!("{network}/{unit}/{name}");
                let lvalue = backend::lvalue_text(value);
                if !self.signals.iter().any(|s| s.path == path) {
                    // A signal the list did not have yet: read the list
                    // again, so that it can be subscribed to from now on.
                    self.refresh_signals();
                }
                if let Some(signal) = self.signals.iter_mut().find(|s| s.path == path) {
                    signal.lvalue = lvalue;
                }
                self.emit(&Resource::Signal(path));
            }
            // OpenStation mock choice: messages of the controller behind
            // the mock have no documented place on the wire (the event log
            // is the controller's own); they are not sent.
            _ => {}
        }
    }

    /// Takes a state the controller behind the mock reported into the
    /// mock's state, and sends an event for each resource that changed:
    /// the controller state, the speed ratio, the program pointer, then
    /// the execution state.
    fn mirror_state(&mut self, state: &ControllerState) {
        self.vtime = state.virtual_time_s;
        if (self.ctrlstate == "motoron") != state.motors_on {
            self.ctrlstate = if state.motors_on {
                "motoron"
            } else {
                "motoroff"
            }
            .to_string();
            self.emit(&Resource::CtrlState);
        }
        let speed = state.speed_override_pct.min(100);
        if self.speedratio != speed {
            self.speedratio = speed;
            self.emit(&Resource::SpeedRatio);
        }
        self.cycle = match state.run_mode {
            RunMode::Once => "once",
            RunMode::Forever => "forever",
        }
        .to_string();
        if let Some(joints) = state.joints_deg {
            self.joints = joints;
        }
        self.mirror.motion.clone_from(&state.motion_pointer);
        if self.mirror.program != state.program_pointer {
            self.mirror.program.clone_from(&state.program_pointer);
            self.emit(&Resource::Pointer);
        }
        let running = state.exec == ExecState::Running;
        if self.mirror.running != running {
            self.mirror.running = running;
            self.has_run |= running;
            self.emit(&Resource::Exec);
        }
    }

    /// The controller's state now, taken in.
    fn sync_backend(&mut self) {
        if let Some(held) = &self.backend {
            let state = held.controller.state();
            self.mirror_state(&state);
        }
    }

    /// The controller's signals, read again, in place of the mock's list.
    fn refresh_signals(&mut self) {
        let Some(held) = &mut self.backend else {
            return;
        };
        match held.controller.signals() {
            Ok(list) => {
                let (network, unit) = &self.signal_unit;
                self.signals = list
                    .into_iter()
                    .map(|signal| Signal {
                        path: format!("{network}/{unit}/{}", signal.name),
                        kind: signal.kind,
                        lvalue: backend::lvalue_text(signal.value),
                    })
                    .collect();
            }
            Err(error) => held.error = Some(error.to_string()),
        }
    }

    /// Hands a request to the controller behind the mock: `None` when the
    /// mock runs its own script; otherwise 204 when the controller did it,
    /// or the controller's refusal (400 with [`backend::call_code`]). The
    /// controller's state is taken in either way.
    fn call_backend(
        &mut self,
        call: impl FnOnce(&mut dyn RobotController) -> controller_api::Result<()>,
    ) -> Option<Result<Reply, Reply>> {
        let held = self.backend.as_mut()?;
        let result = call(held.controller.as_mut());
        self.sync_backend();
        Some(match result {
            Ok(()) => Ok(Reply::empty(204)),
            Err(error) => Err(self.backend_refusal(backend::call_code(&error), &error)),
        })
    }

    /// The answer to a request the controller behind the mock refused: 400
    /// with `code` and the controller's error as the message.
    fn backend_refusal(&self, code: i64, error: &ControllerError) -> Reply {
        self.refuse(400, Some(code), &error.to_string())
    }

    /// Whether the program is running: the script's run, or the controller
    /// behind the mock's state.
    fn exec_running(&self) -> bool {
        if self.backend.is_some() {
            self.mirror.running
        } else {
            self.run.is_some()
        }
    }

    // ---- For the tests that drive the mock -----------------------------------

    pub(crate) fn inject(&mut self, fault: Fault) {
        self.faults.push(fault);
    }

    pub(crate) fn clear_faults(&mut self) {
        self.faults.clear();
    }

    pub(crate) fn exchanges(&self) -> Vec<Exchange> {
        self.exchanges.iter().cloned().collect()
    }

    pub(crate) fn files(&self) -> BTreeMap<String, Vec<u8>> {
        self.files.clone()
    }

    pub(crate) fn loaded(&self, task: &str) -> Vec<String> {
        if task != TASK {
            return Vec::new();
        }
        self.modules.iter().map(|m| m.name.clone()).collect()
    }

    pub(crate) fn speed_ratio(&self) -> u8 {
        self.speedratio
    }

    pub(crate) fn is_running(&self) -> bool {
        self.exec_running()
    }

    pub(crate) fn sessions(&self) -> usize {
        self.sessions.len()
    }

    pub(crate) fn mastership_held(&self, domain: &str) -> bool {
        self.mastership.contains_key(domain)
    }

    pub(crate) fn set_panel(&mut self, opmode: &str, ctrlstate: &str) {
        if self.opmode != opmode {
            self.opmode = opmode.to_string();
            self.emit(&Resource::OpMode);
        }
        let motors = match ctrlstate {
            "motoron" => Some(true),
            "motoroff" => Some(false),
            _ => None,
        };
        if let (Some(held), Some(on)) = (&mut self.backend, motors) {
            // The motors of a controller behind the mock are its own: it
            // is asked, and the mock shows what it then reports.
            if let Err(error) = held.controller.set_motors(on) {
                held.error = Some(error.to_string());
            }
            self.sync_backend();
            return;
        }
        self.set_ctrlstate(ctrlstate);
    }

    pub(crate) fn set_rmmp(&mut self, state: RmmpState, now: Instant) {
        let (privilege, by) = match std::mem::replace(&mut self.rmmp, Rmmp::None) {
            Rmmp::Pending { privilege, by, .. } | Rmmp::Granted { privilege, by } => {
                (privilege, by)
            }
            Rmmp::None => ("modify".to_string(), None),
        };
        self.rmmp = match state {
            RmmpState::None => Rmmp::None,
            RmmpState::Pending => Rmmp::Pending {
                privilege,
                by,
                since: now,
                polled: now,
                held: true,
            },
            RmmpState::Granted => Rmmp::Granted { privilege, by },
        };
    }

    pub(crate) fn add_signal(&mut self, path: String, kind: &str, lvalue: &str) {
        self.signals.retain(|s| s.path != path);
        self.signals.push(Signal {
            path,
            kind: kind.to_string(),
            lvalue: lvalue.to_string(),
        });
    }

    pub(crate) fn signal(&self, path: &str) -> Option<String> {
        self.signals
            .iter()
            .find(|s| s.path == path)
            .map(|s| s.lvalue.clone())
    }

    pub(crate) fn push_elog(&mut self, domain: u32, row: ElogRow) {
        let seq = self
            .elog
            .iter()
            .filter(|(d, _, _)| *d == domain)
            .map(|(_, seq, _)| *seq)
            .max()
            .unwrap_or(0)
            + 1;
        self.elog.push((domain, seq, row));
    }

    pub(crate) fn set_joints(&mut self, joints: [f64; 6]) {
        self.joints = joints;
    }

    pub(crate) fn set_base_frame(&mut self, frame: [f64; 7]) {
        self.base_frame = frame;
    }

    /// Ends every session, with what each held, and remembers their
    /// cookies as ended.
    pub(crate) fn end_sessions(&mut self) {
        let ids: Vec<u64> = self.sessions.keys().copied().collect();
        for id in ids {
            if let Some(session) = self.sessions.get(&id) {
                if self.ended.len() >= MAX_ENDED {
                    self.ended.pop_front();
                }
                self.ended.push_back(session.token.clone());
            }
            // The answer is the logout's own; nobody asked here.
            let _ = self.logout(id);
        }
    }

    /// Adds a return code to the ones `GET /rw/retcode` knows, or replaces
    /// the one of that number.
    pub(crate) fn add_retcode(&mut self, code: i64, name: &str, description: &str) {
        self.retcodes.retain(|(known, _, _)| *known != code);
        if self.retcodes.len() < MAX_RETCODES {
            self.retcodes
                .push((code, name.to_string(), description.to_string()));
        }
    }

    // ---- Time ----------------------------------------------------------------

    /// Brings the state up to `now`: a run moves its pointer and ends (or
    /// the controller behind the mock is moved on, so that what it did
    /// before a request goes out before the request's own events), a
    /// request for remote access is granted, denied or forgotten.
    pub(crate) fn tick(&mut self, now: Instant) {
        self.settle_rmmp(now);
        if self.backend.is_some() {
            self.pump(now);
        } else {
            self.advance_run(now);
        }
    }

    fn settle_rmmp(&mut self, now: Instant) {
        let Rmmp::Pending {
            since,
            polled,
            held: false,
            ..
        } = &self.rmmp
        else {
            return;
        };
        let waited = now.saturating_duration_since(*since);
        let unpolled = now.saturating_duration_since(*polled);
        let answer = match self.script {
            RmmpScript::GrantAfter(after) if waited >= after => Some(true),
            RmmpScript::DenyAfter(after) if waited >= after => Some(false),
            _ => None,
        };
        match answer {
            Some(true) => {
                if let Rmmp::Pending { privilege, by, .. } =
                    std::mem::replace(&mut self.rmmp, Rmmp::None)
                {
                    self.rmmp = Rmmp::Granted { privilege, by };
                }
            }
            Some(false) => self.rmmp = Rmmp::None,
            None if unpolled >= RMMP_KEEP => self.rmmp = Rmmp::None,
            None => {}
        }
    }

    fn advance_run(&mut self, now: Instant) {
        let Some(run) = &self.run else {
            return;
        };
        let (started, done, forever) = (run.started, run.steps, run.forever);
        let elapsed = now.saturating_duration_since(started);
        // Every run ends after run_ms, `cycle=forever` included (the brief:
        // "runs for run_ms ... then stops"); "forever" only makes the
        // pointer wrap round meanwhile.
        let length = Duration::from_millis(self.run_ms);
        let ran = elapsed.min(length);
        let due = u64::try_from(ran.as_millis() / PP_STEP.as_millis()).unwrap_or(u64::MAX);
        // After a long pause only the last steps are made up.
        let from = done.max(due.saturating_sub(MAX_STEPS_AT_ONCE));
        for _ in from..due {
            self.step_pointer(forever);
        }
        if let Some(run) = &mut self.run {
            run.steps = due;
        }
        if elapsed >= length {
            self.end_run();
        }
    }

    /// The pointer goes to the routine's next line; at the last line it
    /// stays, or starts again when the program runs for ever.
    fn step_pointer(&mut self, wrap: bool) {
        let Some(pointer) = &mut self.pointer else {
            return;
        };
        let next = if pointer.at + 1 < pointer.spans.len() {
            pointer.at + 1
        } else if wrap {
            0
        } else {
            pointer.at
        };
        if next != pointer.at {
            pointer.at = next;
            self.emit(&Resource::Pointer);
        }
    }

    fn end_run(&mut self) {
        if self.run.take().is_some() {
            self.emit(&Resource::Exec);
        }
    }

    // ---- A request -------------------------------------------------------------

    /// Answers one request that arrived on connection `conn`, and notes it
    /// for [`MockState::exchanges`].
    pub(crate) fn handle(&mut self, conn: u64, req: &Req, now: Instant) -> Outcome {
        self.tick(now);
        let outcome = self.answer(conn, req, now);
        let status = match &outcome {
            Outcome::Reply(reply) | Outcome::WebSocket { reply, .. } => Some(reply.status),
            Outcome::Silent => None,
        };
        let form = if is_form(req) && req.body.len() <= MAX_FORM_BYTES {
            std::str::from_utf8(&req.body)
                .ok()
                .and_then(form::decode)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if self.exchanges.len() >= MAX_LOG {
            self.exchanges.pop_front();
        }
        self.exchanges.push_back(Exchange {
            connection: conn,
            method: req.method.clone(),
            target: req.target.clone(),
            status,
            form,
        });
        outcome
    }

    /// The answer to a request the server could not read as HTTP.
    pub(crate) fn unreadable(&self, status: u16, why: &str) -> Reply {
        self.refuse(status, None, why)
    }

    fn has_fault(&self, is: impl Fn(&Fault) -> bool) -> bool {
        self.faults.iter().any(is)
    }

    fn answer(&mut self, conn: u64, req: &Req, now: Instant) -> Outcome {
        let silent = self.has_fault(
            |f| matches!(f, Fault::Silent { path_prefix } if req.target.starts_with(path_prefix.as_str())),
        );
        if silent {
            return Outcome::Silent;
        }
        if self.has_fault(|f| matches!(f, Fault::SessionsFull)) {
            return Outcome::Reply(self.no_session());
        }

        let mut cookies = Vec::new();
        let session = match self.session_of(req) {
            Some(session) => session,
            None => {
                if self.carries_ended_session(req) {
                    // OpenStation mock choice: 503 for the cookies of a
                    // session that has ended. The manual answers 503 to a
                    // request that fails "to send the cookie" (index,
                    // Cookie Management) and does not say what a cookie
                    // of a removed session gets (docs/plan/m6-rws.md, R19).
                    return Outcome::Reply(self.refuse(503, None, "this session has ended (mock)"));
                }
                if !self.signed(req) {
                    return Outcome::Reply(self.challenge());
                }
                if self.sessions.len() >= MAX_SESSIONS {
                    return Outcome::Reply(self.no_session());
                }
                let (session, set) = self.sign_in(conn);
                cookies = set;
                session
            }
        };

        let websocket = req.method == "GET" && req.target.starts_with("/poll/");
        if !websocket {
            let Some(held) = self.sessions.get_mut(&session) else {
                return Outcome::Reply(self.no_session());
            };
            if !held.connections.contains(&conn) && held.connections.len() >= MAX_HTTP_CONNECTIONS {
                // OpenStation mock choice: 503 for a third HTTP connection
                // of one session. The manual gives the limit of two and
                // not the answer when it is passed (docs/plan/m6-rws.md,
                // R15).
                return Outcome::Reply(self.refuse(
                    503,
                    None,
                    "this session already has two HTTP connections (mock)",
                ));
            }
            held.connections.insert(conn);
        }

        let mut outcome = self.route(conn, session, req, now);
        if let Outcome::Reply(reply) | Outcome::WebSocket { reply, .. } = &mut outcome {
            reply
                .headers
                .extend(cookies.into_iter().map(|c| ("Set-Cookie", c)));
        }
        outcome
    }

    /// The server tells that connection `conn` has ended.
    pub(crate) fn connection_closed(&mut self, conn: u64) {
        for session in self.sessions.values_mut() {
            session.connections.remove(&conn);
            if session.websocket == Some(conn) {
                session.websocket = None;
            }
        }
    }

    /// The events waiting for the WebSocket of `group`, oldest first, and
    /// whether the connection is to be dropped after the first of them
    /// ([`Fault::DropWebSocket`]). `None` when the group is gone.
    pub(crate) fn take_events(&mut self, group: u32) -> Option<(Vec<String>, bool)> {
        let drop_after_first = self.has_fault(|f| matches!(f, Fault::DropWebSocket));
        let held = self.groups.get_mut(&group)?;
        Some((held.queue.drain(..).collect(), drop_after_first))
    }

    // ---- Signing in ------------------------------------------------------------

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// A refusal: the status, and the error document with the controller's
    /// return code (when the refusal has one) and a message. Every message
    /// text is the mock's own.
    fn refuse(&self, status: u16, code: Option<i64>, msg: &str) -> Reply {
        let code = code
            .map(|code| fx::fill(fx::ERROR_CODE, &[("code", code.to_string().as_str())]))
            .unwrap_or_default();
        let base = self.base();
        Reply::doc(
            status,
            fx::fill(
                fx::ERROR,
                &[
                    ("base", base.as_str()),
                    ("code", code.as_str()),
                    ("msg", msg),
                ],
            ),
        )
    }

    fn invalid(&self, msg: &str) -> Reply {
        // "POST | Correct | Correct | Correct | Wrong | Bad Request" (page
        // `http_status_codes`): a wrong data parameter is 400.
        self.refuse(400, Some(SYS_CTRL_E_INVALIDARG), msg)
    }

    fn not_found(&self, msg: &str) -> Reply {
        self.refuse(404, None, msg)
    }

    fn no_session(&self) -> Reply {
        // "If the total number of session exceeds 70, then creating a new
        // session will return "Service Unavailable" (503)" (index, Session).
        self.refuse(503, None, "no free session (mock)")
    }

    /// A document from a template, with `{base}` filled in.
    fn doc(&self, template: &str, values: &[(&str, &str)]) -> Reply {
        let base = self.base();
        let mut all = vec![("base", base.as_str())];
        all.extend_from_slice(values);
        Reply::doc(200, fx::fill(template, &all))
    }

    /// The session a request belongs to: both cookies the manual names
    /// ("A session is maintained using cookies (-http-session- and
    /// ABBCX)") must be those of one session.
    fn session_of(&self, req: &Req) -> Option<u64> {
        let (token, abbcx) = session_cookies(req);
        let (token, abbcx) = (token?, abbcx?);
        self.sessions
            .iter()
            .find(|(_, s)| s.token == token && s.abbcx == abbcx)
            .map(|(id, _)| *id)
    }

    /// Whether the request carries the session cookie of a session that
    /// [`MockState::end_sessions`] ended.
    fn carries_ended_session(&self, req: &Req) -> bool {
        session_cookies(req)
            .0
            .is_some_and(|token| self.ended.iter().any(|ended| ended == token))
    }

    /// The 401 that asks for credentials.
    fn challenge(&mut self) -> Reply {
        let nonce = digest::cnonce();
        if self.nonces.len() >= MAX_NONCES {
            self.nonces.pop_front();
        }
        self.nonces.push_back(nonce.clone());
        let mut reply = self.refuse(401, None, "sign in first (mock)");
        reply.headers.push((
            "WWW-Authenticate",
            format!("Digest realm=\"{REALM}\", nonce=\"{nonce}\", qop=\"auth\", algorithm=MD5"),
        ));
        reply
    }

    /// Whether the request carries the right digest answer (RFC 7616
    /// section 3.4.1) to one of the mock's challenges.
    fn signed(&self, req: &Req) -> bool {
        if self.has_fault(|f| matches!(f, Fault::BadPassword)) {
            return false;
        }
        let Some(value) = req.header("Authorization") else {
            return false;
        };
        let offered = digest::challenges(value);
        let Some(answer) = offered
            .first()
            .filter(|c| c.scheme.eq_ignore_ascii_case("Digest"))
        else {
            return false;
        };
        let param = |name: &str| answer.param(name).unwrap_or("");
        let user = digest::credential_bytes(&self.user, false);
        let user_text: String = user.iter().map(|b| char::from(*b)).collect();
        let (nonce, nc, cnonce) = (param("nonce"), param("nc"), param("cnonce"));
        let well_formed = param("username") == user_text
            && param("realm") == REALM
            && param("uri") == req.target
            && param("qop").eq_ignore_ascii_case("auth")
            && answer
                .param("algorithm")
                .is_none_or(|a| a.eq_ignore_ascii_case("MD5"))
            && self.nonces.iter().any(|known| known == nonce)
            && nc.len() == 8
            && nc.bytes().all(|b| b.is_ascii_hexdigit())
            && !cnonce.is_empty();
        if !well_formed {
            return false;
        }
        let mut a1 = user;
        a1.push(b':');
        a1.extend_from_slice(REALM.as_bytes());
        a1.push(b':');
        a1.extend_from_slice(&digest::credential_bytes(&self.password, false));
        let ha1 = hex(&md5(&a1));
        let ha2 = hex(&md5(format!("{}:{}", req.method, req.target).as_bytes()));
        let want = hex(&md5(
            format!("{ha1}:{nonce}:{nc}:{cnonce}:auth:{ha2}").as_bytes()
        ));
        param("response") == want
    }

    /// A new session for connection `conn`, and its two `Set-Cookie`
    /// values. The cookie values and the `path` attribute are invented:
    /// the manual gives the cookie names only.
    fn sign_in(&mut self, conn: u64) -> (u64, Vec<String>) {
        let id = self.next_session;
        self.next_session += 1;
        let token = digest::cnonce();
        let abbcx = id.to_string();
        let cookies = vec![
            format!("-http-session-={token}; path=/"),
            format!("ABBCX={abbcx}; path=/"),
        ];
        // The connection now speaks for the new session only.
        for other in self.sessions.values_mut() {
            other.connections.remove(&conn);
        }
        self.sessions.insert(
            id,
            Session {
                token,
                abbcx,
                connections: BTreeSet::new(),
                websocket: None,
            },
        );
        (id, cookies)
    }

    /// "Logs out the user and removes the associated session" (page
    /// `root_resource_logout_page`); with the session go its "resources
    /// such as subscriptions, mastership etc." (index, Session).
    fn logout(&mut self, session: u64) -> Reply {
        self.sessions.remove(&session);
        self.mastership.retain(|_, holder| *holder != session);
        self.groups.retain(|_, group| group.session != session);
        if let Rmmp::Pending { by, .. } | Rmmp::Granted { by, .. } = &self.rmmp
            && *by == Some(session)
        {
            self.rmmp = Rmmp::None;
        }
        Reply::empty(204)
    }

    // ---- Routes ----------------------------------------------------------------

    fn route(&mut self, conn: u64, session: u64, req: &Req, now: Instant) -> Outcome {
        let (path, query) = req
            .target
            .split_once('?')
            .unwrap_or((req.target.as_str(), ""));
        let (Some(segments), Some(query)) = (decode_path(path), form::decode(query)) else {
            return Outcome::Reply(self.invalid("the request path is not readable (mock)"));
        };
        let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
        let action = field(&query, "action");
        let method = req.method.as_str();
        if let ("GET", ["poll", group]) = (method, segments.as_slice()) {
            return self.open_websocket(conn, session, req, group);
        }
        let fields = match self.fields(req) {
            Ok(fields) => fields,
            Err(refusal) => return Outcome::Reply(refusal),
        };
        // The signals of a controller behind the mock come and go with its
        // program: read them again before they are listed, read, written
        // or subscribed to.
        if self.backend.is_some()
            && matches!(
                segments.as_slice(),
                ["rw", "iosystem", ..] | ["subscription", ..]
            )
        {
            self.refresh_signals();
        }
        let reply = match (method, segments.as_slice(), action) {
            ("GET", ["logout"], None) => self.logout(session),
            ("GET", ["ctrl", "identity"], None) => self.doc(
                fx::IDENTITY,
                &[
                    ("ctrl-name", self.ctrl_name.as_str()),
                    ("ctrl-type", self.ctrl_type.as_str()),
                ],
            ),
            ("GET", ["rw", "system"], None) => self.system(),
            ("GET", ["rw", "retcode"], None) => either(self.retcode_doc(&query)),

            ("GET", ["rw", "panel", "ctrlstate"], None) => {
                self.doc(fx::CTRLSTATE, &[("ctrlstate", self.ctrlstate.as_str())])
            }
            ("POST", ["rw", "panel", "ctrlstate"], Some("setctrlstate")) => {
                either(self.set_motors(&fields))
            }
            ("GET", ["rw", "panel", "opmode"], None) => {
                self.doc(fx::OPMODE, &[("opmode", self.opmode.as_str())])
            }
            ("GET", ["rw", "panel", "speedratio"], None) => self.doc(
                fx::SPEEDRATIO,
                &[("speedratio", self.speedratio.to_string().as_str())],
            ),
            ("POST", ["rw", "panel", "speedratio"], Some("setspeedratio")) => {
                either(self.set_speed_ratio(&fields))
            }

            ("GET", ["rw", "rapid", "execution"], None) => self.doc(
                fx::EXECUTION,
                &[
                    ("ctrlexecstate", self.exec_text()),
                    ("cycle", self.cycle.as_str()),
                ],
            ),
            ("POST", ["rw", "rapid", "execution"], Some("start")) => either(
                self.may_run(session)
                    .and_then(|()| self.start(&fields, now)),
            ),
            ("POST", ["rw", "rapid", "execution"], Some("stop")) => either(self.stop(&fields)),
            ("POST", ["rw", "rapid", "execution"], Some("resetpp")) => {
                match self.may_run(session) {
                    Ok(()) => self.reset_pp(),
                    Err(refusal) => refusal,
                }
            }

            ("GET", ["rw", "rapid", "tasks"], None) => self.tasks(),
            ("GET", ["rw", "rapid", "modules"], None) => {
                either(self.module_list(field(&query, "task")))
            }
            ("POST", ["rw", "rapid", "tasks", task], Some("loadmod")) => {
                either(self.load_module(session, task, &fields))
            }
            ("POST", ["rw", "rapid", "tasks", task], Some("unloadmod")) => {
                either(self.unload_module(session, task, &fields))
            }
            ("GET", ["rw", "rapid", "tasks", task, "pcp"], None) => either(self.pointers(task)),
            ("POST", ["rw", "rapid", "tasks", task, "pcp"], Some("set-pp-routine")) => either(
                self.may_run(session)
                    .and_then(|()| self.set_pp_routine(task, &fields)),
            ),

            ("PUT", ["fileservice", place @ ..], None) => either(self.upload(place, &req.body)),
            ("DELETE", ["fileservice", place @ ..], None) => either(self.delete_file(place)),

            ("GET", ["rw", "mastership"], None) => self.doc(fx::MASTERSHIP, &[]),
            ("POST", ["rw", "mastership"], Some(what)) => {
                either(self.mastership(session, None, what))
            }
            ("POST", ["rw", "mastership", domain], Some(what)) => {
                either(self.mastership(session, Some(domain), what))
            }

            ("POST", ["users"], None) => either(self.register(&fields)),
            ("GET", ["users", "rmmp"], None) => self.rmmp_state(session),
            ("POST", ["users", "rmmp"], None) => either(self.rmmp_request(session, &fields, now)),
            ("POST", ["users", "rmmp"], Some("cancel")) => either(self.rmmp_cancel(session)),
            ("GET", ["users", "rmmp", "poll"], None) => self.rmmp_poll(session, now),

            ("GET", ["rw", "iosystem", "signals"], None) => either(self.signal_list(&query)),
            ("GET", ["rw", "iosystem", "signals", network, unit, name], None) => {
                match name.strip_suffix(";state") {
                    Some(name) => {
                        either(self.signal_state_doc(&format!("{network}/{unit}/{name}")))
                    }
                    None => either(self.signal_doc(&format!("{network}/{unit}/{name}"))),
                }
            }
            ("POST", ["rw", "iosystem", "signals", network, unit, name], Some("set")) => {
                either(self.set_signal(&format!("{network}/{unit}/{name}"), &fields))
            }

            ("GET", ["rw", "elog", domain], None) => either(self.elog_doc(domain, &query)),

            ("GET", ["rw", "motionsystem", "mechunits", unit, "jointtarget"], None) => {
                self.joint_target(unit)
            }
            ("GET", ["rw", "motionsystem", "mechunits", unit, "baseframe"], None) => {
                self.base_frame_doc(unit)
            }

            ("POST", ["subscription"], None) => either(self.subscribe(session, &fields)),
            ("DELETE", ["subscription", group, resource @ ..], None) => {
                either(self.unsubscribe(session, group, resource))
            }

            _ => self.not_found(&format!(
                "the mock has nothing at {} {} (mock)",
                req.method, req.target
            )),
        };
        Outcome::Reply(reply)
    }

    /// The form fields of a request body; none for an empty body.
    fn fields(&self, req: &Req) -> Result<Vec<(String, String)>, Reply> {
        if req.body.is_empty() || req.method == "PUT" {
            return Ok(Vec::new());
        }
        if !is_form(req) {
            // 415 is in the manual's list of status codes (page
            // `http_status_codes`) and among the errors of the speed ratio
            // page; that this is when it is sent is HTTP's own meaning.
            return Err(self.refuse(
                415,
                None,
                "this request takes form data, application/x-www-form-urlencoded (mock)",
            ));
        }
        if req.body.len() > MAX_FORM_BYTES {
            return Err(self.invalid("form data over 100 KB (mock)"));
        }
        std::str::from_utf8(&req.body)
            .ok()
            .and_then(form::decode)
            .ok_or_else(|| self.invalid("the form data is not readable (mock)"))
    }

    fn system(&self) -> Reply {
        // "major ... minor ... build" from the version's three parts.
        let mut parts = self.rwversion.split('.');
        let mut part = || parts.next().unwrap_or("");
        let (major, minor, build) = (part(), part(), part());
        self.doc(
            fx::SYSTEM,
            &[
                ("major", major),
                ("minor", minor),
                ("build", build),
                ("rwversion", self.rwversion.as_str()),
                ("rwversionname", self.rwversionname.as_str()),
                // An invented system id in the form of the example's.
                ("sysid", "{00000000-0000-0000-0000-000000000000}"),
            ],
        )
    }

    /// `GET /rw/retcode`: "returns a list of all the defined internal
    /// error codes with their description", and `GET
    /// /rw/retcode?code={error-code}` one of them (index, Error handling).
    /// The mock knows the codes of the manual's table (page
    /// `common_return_codes`) and the ones a test added.
    fn retcode_doc(&self, query: &[(String, String)]) -> Result<Reply, Reply> {
        let item = |code: i64, name: &str, description: &str| {
            fx::fill(
                fx::RETCODE,
                &[
                    ("code", code.to_string().as_str()),
                    ("name", name),
                    ("description", description),
                ],
            )
        };
        let added = self
            .retcodes
            .iter()
            .map(|(code, name, description)| (*code, name.as_str(), description.as_str()));
        let table = RETCODES
            .iter()
            .filter(|known| !self.retcodes.iter().any(|(code, _, _)| *code == known.code))
            .map(|known| (known.code, known.name, known.description));
        let mut all = added.chain(table);
        let items = match field(query, "code") {
            None => all
                .map(|(code, name, description)| item(code, name, description))
                .collect::<String>(),
            Some(text) => {
                let wanted = text.parse::<i64>().ok();
                match all.find(|(code, _, _)| Some(*code) == wanted) {
                    Some((code, name, description)) => item(code, name, description),
                    // OpenStation mock choice: 400 with
                    // SYS_CTRL_E_INVALIDARG for a code it does not know.
                    None => return Err(self.invalid(&format!("no return code {text} (mock)"))),
                }
            }
        };
        Ok(self.doc(fx::RETCODES, &[("items", items.as_str())]))
    }

    // ---- Panel -----------------------------------------------------------------

    fn is_auto(&self) -> bool {
        self.opmode == "AUTO"
    }

    fn is_manual(&self) -> bool {
        matches!(self.opmode.as_str(), "MANR" | "MANF")
    }

    fn set_ctrlstate(&mut self, ctrlstate: &str) {
        if self.ctrlstate == ctrlstate {
            return;
        }
        self.ctrlstate = ctrlstate.to_string();
        self.emit(&Resource::CtrlState);
        // OpenStation mock choice: a run ends when the motors go off.
        if ctrlstate != "motoron" {
            self.end_run();
        }
    }

    /// `POST /rw/panel/ctrlstate?action=setctrlstate` with "ctrl-state =
    /// The controller state {motoron | motoroff} Required" (page
    /// `panel_ctrlstate_set_page`).
    fn set_motors(&mut self, fields: &[(String, String)]) -> Result<Reply, Reply> {
        let state = match field(fields, "ctrl-state") {
            Some(state @ ("motoron" | "motoroff")) => state.to_string(),
            _ => return Err(self.invalid("ctrl-state must be motoron or motoroff (mock)")),
        };
        if let Some(answer) = self.call_backend(|c| c.set_motors(state == "motoron")) {
            return answer;
        }
        self.set_ctrlstate(&state);
        Ok(Reply::empty(204))
    }

    /// `POST /rw/panel/speedratio?action=setspeedratio` with "speed-ratio
    /// = The speed ratio value between 0 and 100"; "Only supported in auto
    /// mode." (page `panel_speedratio_set_page`).
    fn set_speed_ratio(&mut self, fields: &[(String, String)]) -> Result<Reply, Reply> {
        let Some(ratio) = field(fields, "speed-ratio")
            .and_then(|text| text.parse::<u8>().ok())
            .filter(|ratio| *ratio <= 100)
        else {
            return Err(self.invalid("speed-ratio must be a number from 0 to 100 (mock)"));
        };
        if !self.is_auto() {
            // OpenStation mock choice: 403 with SYS_CTRL_E_MODE_REJECT
            // outside automatic mode. The manual says "Only supported in
            // auto mode" and lists 403 among the errors, without the code
            // (docs/plan/m6-rws.md, R15).
            return Err(self.refuse(
                403,
                Some(SYS_CTRL_E_MODE_REJECT),
                "the speed ratio can be set in automatic mode only (mock)",
            ));
        }
        if let Some(answer) = self.call_backend(|c| c.set_speed_override(ratio)) {
            return answer;
        }
        if self.speedratio != ratio {
            self.speedratio = ratio;
            self.emit(&Resource::SpeedRatio);
        }
        Ok(Reply::empty(204))
    }

    // ---- Execution ---------------------------------------------------------------

    /// Whether this client may start the program or move its pointer.
    /// Always, unless [`Fault::ExecutionNeedsMastership`] is acted out:
    /// then only with mastership of the rapid domain.
    fn may_run(&self, session: u64) -> Result<(), Reply> {
        if self.has_fault(|f| matches!(f, Fault::ExecutionNeedsMastership)) {
            // OpenStation mock choice: the same refusal as for a load
            // without mastership. The manual names no mastership for
            // start, resetpp or set-pp-routine (docs/plan/m6-rws.md, R2);
            // the fault lets the client's retry be tested.
            self.holds_rapid(session)
        } else {
            Ok(())
        }
    }

    fn exec_text(&self) -> &'static str {
        if self.exec_running() {
            "running"
        } else {
            "stopped"
        }
    }

    /// `POST /rw/rapid/execution?action=start`: six fields, all "Required"
    /// (page `rapid_execution_start_page`). The mock does not run RAPID: a
    /// start "runs" for the time its options give, and the program pointer
    /// walks the lines of its routine meanwhile.
    fn start(&mut self, fields: &[(String, String)], now: Instant) -> Result<Reply, Reply> {
        let one_of = |name: &str, allowed: &[&str]| match field(fields, name) {
            Some(value) if allowed.contains(&value) => Ok(value.to_string()),
            Some(_) => Err(format!(
                "{name} must be one of {} (mock)",
                allowed.join(", ")
            )),
            None => Err(format!("{name} is required (mock)")),
        };
        let checked = (|| {
            one_of("regain", &["continue", "regain", "clear"])?;
            // The manual's list for execmode is printed with an ellipsis
            // ("{continue | stepin | ...}"), so any value is taken.
            if field(fields, "execmode").is_none_or(str::is_empty) {
                return Err("execmode is required (mock)".to_string());
            }
            let cycle = one_of("cycle", &["forever", "asis", "once"])?;
            one_of("condition", &["none", "callchain"])?;
            one_of("stopatbp", &["disabled", "enabled"])?;
            one_of("alltaskbytsp", &["true", "false"])?;
            Ok(cycle)
        })();
        let cycle = checked.map_err(|why| self.invalid(&why))?;
        // A controller behind the mock decides itself whether it can start
        // (its motors, its program); its refusal is the answer.
        if let Some(answer) = self.call_backend(|c| {
            let mode = backend::run_mode(&cycle, c.state().run_mode);
            c.start(StartMode::Continue, mode)
        }) {
            return answer;
        }
        if self.ctrlstate != "motoron" {
            // OpenStation mock choice: 400 with SYS_CTRL_E_EXEC_STATE when
            // the motors are off (docs/plan/m6-rws.md, R15).
            return Err(self.refuse(
                400,
                Some(SYS_CTRL_E_EXEC_STATE),
                "start needs the motors on (mock)",
            ));
        }
        // OpenStation mock choice: a start while running changes nothing,
        // not even the cycle GET execution reports.
        if self.run.is_none() {
            if cycle != "asis" {
                self.cycle = cycle;
            }
            self.run = Some(Run {
                started: now,
                steps: 0,
                forever: self.cycle == "forever",
            });
            self.has_run = true;
            self.emit(&Resource::Exec);
        }
        Ok(Reply::empty(204))
    }

    /// `POST /rw/rapid/execution?action=stop`: "stopmode={cycle | instr |
    /// stop | qstop} (default: stop)", "usetsp={normal | alltsk} (default:
    /// normal)" (page `rapid_execution_stop_page`). The mock stops at once
    /// whatever the mode.
    fn stop(&mut self, fields: &[(String, String)]) -> Result<Reply, Reply> {
        let allowed = |name: &str, allowed: &[&str]| {
            field(fields, name).is_none_or(|value| allowed.contains(&value))
        };
        if !allowed("stopmode", &["cycle", "instr", "stop", "qstop"]) {
            return Err(self.invalid("stopmode must be cycle, instr, stop or qstop (mock)"));
        }
        if !allowed("usetsp", &["normal", "alltsk"]) {
            return Err(self.invalid("usetsp must be normal or alltsk (mock)"));
        }
        let mode = backend::stop_mode(field(fields, "stopmode"));
        if let Some(answer) = self.call_backend(|c| c.stop(mode)) {
            return answer;
        }
        self.end_run();
        Ok(Reply::empty(204))
    }

    /// `POST /rw/rapid/execution?action=resetpp`: the program pointer goes
    /// to `main` (page `rapid_execution_resetpp_page`).
    fn reset_pp(&mut self) -> Reply {
        if let Some(answer) = self.call_backend(|c| c.pp_to_main()) {
            return either(answer);
        }
        let found = self
            .modules
            .iter()
            .find_map(|m| routine_lines(&m.text, "main").map(|lines| (m.name.clone(), lines)));
        let Some((module, (first, spans))) = found else {
            return self.invalid("no loaded module has a routine main (mock)");
        };
        self.pointer = Some(Pointer {
            module,
            routine: "main".to_string(),
            first,
            spans,
            at: 0,
        });
        self.emit(&Resource::Pointer);
        Reply::empty(204)
    }

    // ---- Tasks, modules, pointers --------------------------------------------------

    fn tasks(&self) -> Reply {
        // OpenStation mock choice: which of the manual's words a task
        // shows when. `taskstate` is one of "empty, initiated, linked,
        // loaded" and `excstate` one of "ready, stopped, started,
        // uninitialized" (page `rapid_tasks_get_page`); the manual does
        // not say what each means.
        let excstate = if self.exec_running() {
            "started"
        } else if self.has_run {
            "stopped"
        } else {
            "ready"
        };
        let task = fx::fill(
            fx::TASK,
            &[
                ("name", TASK),
                ("taskstate", "linked"),
                ("excstate", excstate),
            ],
        );
        self.doc(fx::TASKS, &[("items", task.as_str())])
    }

    fn known_task(&self, task: &str) -> Result<(), Reply> {
        if task == TASK {
            Ok(())
        } else {
            Err(self.not_found(&format!("no task {task} (mock)")))
        }
    }

    /// `GET /rw/rapid/modules?task={task}` (page `rapid_modules_get_page`):
    /// the two system modules of the manual's example, then what was
    /// loaded.
    fn module_list(&self, task: Option<&str>) -> Result<Reply, Reply> {
        let Some(task) = task else {
            return Err(self.invalid("task is required (mock)"));
        };
        self.known_task(task)?;
        let item = |name: &str, kind: &str| {
            fx::fill(
                fx::MODULE,
                &[("task", task), ("name", name), ("type", kind)],
            )
        };
        let mut items = item("user", "SysMod") + &item("BASE", "SysMod");
        for module in &self.modules {
            items.push_str(&item(&module.name, module.kind));
        }
        Ok(self.doc(fx::MODULES, &[("task", task), ("items", items.as_str())]))
    }

    fn holds_rapid(&self, session: u64) -> Result<(), Reply> {
        if self.mastership.get("rapid") == Some(&session) {
            return Ok(());
        }
        // OpenStation mock choice: 403 with SYS_CTRL_E_MASTER_REJECT. The
        // manual says "Rapid Mastership Required" and not what comes back
        // without it (docs/plan/m6-rws.md, R15).
        Err(self.refuse(
            403,
            Some(SYS_CTRL_E_MASTER_REJECT),
            "this needs mastership of the rapid domain (mock)",
        ))
    }

    /// `POST /rw/rapid/tasks/{task}?action=loadmod` with "modulepath =
    /// {module_path} Required replace = {true | false} Optional Default
    /// value is false"; "Rapid Mastership Required" (page
    /// `rapid_task_loadmod_page`).
    fn load_module(
        &mut self,
        session: u64,
        task: &str,
        fields: &[(String, String)],
    ) -> Result<Reply, Reply> {
        self.known_task(task)?;
        let Some(path) = field(fields, "modulepath").filter(|p| !p.is_empty()) else {
            return Err(self.invalid("modulepath is required (mock)"));
        };
        let replace = match field(fields, "replace") {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => return Err(self.invalid("replace must be true or false (mock)")),
        };
        self.holds_rapid(session)?;
        let refused = self.faults.iter().find_map(|f| match f {
            Fault::RefuseLoad { code, msg } => Some(self.refuse(400, Some(*code), msg)),
            _ => None,
        });
        if let Some(refusal) = refused {
            return Err(refusal);
        }
        let Some(bytes) = self.files.get(&file_key(path)) else {
            return Err(self.invalid(&format!("rapid load: no file at {path} (mock)")));
        };
        // A module file is ISO Latin-1 text (docs/plan/m6-rws.md, R10).
        let text: String = bytes.iter().map(|b| char::from(*b)).collect();
        let Some(name) = module_name(&text) else {
            return Err(self.refuse(
                400,
                Some(SYS_CTRL_E_RAPID_SYNTAX_ERROR),
                "rapid load: the file has no MODULE line (mock)",
            ));
        };
        let loaded = self.modules.iter().position(|m| m.name == name);
        if loaded.is_some() && !replace {
            return Err(self.invalid(&format!(
                "rapid load: module {name} is already loaded and replace is not true (mock)"
            )));
        }
        if self.has_fault(|f| matches!(f, Fault::LoadDropsModule)) {
            // The answer says the load worked, and nothing was loaded.
            return Ok(Reply::empty(204));
        }
        // OpenStation mock choice: a file called `.sys` is listed as a
        // system module, any other as a program module.
        let kind = if path.to_ascii_lowercase().ends_with(".sys") {
            "SysMod"
        } else {
            "ProgMod"
        };
        let module = Module { name, kind, text };
        let mut modules: Vec<&Module> = self.modules.iter().collect();
        match loaded {
            Some(index) => modules[index] = &module,
            None => modules.push(&module),
        }
        let program = program_source(task, &modules);
        if let Some(held) = &mut self.backend {
            // The controller behind the mock gets every module of the task
            // now loaded, the new one in its place. Known risk (M6-c2;
            // docs/decisions.md, package M6-b2): the client loads a program one
            // module at a time, so a controller that builds and links on
            // load sees an incomplete program first and may refuse it (a
            // call into a module not sent yet), which ends the whole load.
            let result = held.controller.load(&program);
            self.sync_backend();
            if let Err(error) = result {
                // OpenStation mock choice: a load the controller refused
                // leaves the module list as it was.
                return Err(self.backend_refusal(backend::load_code(&error), &error));
            }
            self.refresh_signals();
        }
        self.drop_pointer_in(&module.name);
        match loaded {
            Some(index) => self.modules[index] = module,
            None => self.modules.push(module),
        }
        Ok(Reply::empty(204))
    }

    /// `POST /rw/rapid/tasks/{task}?action=unloadmod` with
    /// "module={modulename}"; "Rapid Mastership Required"; errors 400 and
    /// 404 (page `rapid_task_unloadmod_page`).
    fn unload_module(
        &mut self,
        session: u64,
        task: &str,
        fields: &[(String, String)],
    ) -> Result<Reply, Reply> {
        self.known_task(task)?;
        let Some(name) = field(fields, "module").filter(|m| !m.is_empty()) else {
            return Err(self.invalid("module is required (mock)"));
        };
        self.holds_rapid(session)?;
        let Some(index) = self.modules.iter().position(|m| m.name == name) else {
            return Err(self.not_found(&format!("no module {name} is loaded (mock)")));
        };
        let rest: Vec<&Module> = self
            .modules
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != index)
            .map(|(_, module)| module)
            .collect();
        let program = program_source(task, &rest);
        // OpenStation mock choice: the controller behind the mock is given
        // the modules that stay. The trait has no unload, so when none
        // stays, it keeps the program it had.
        if !program.modules.is_empty()
            && let Some(held) = &mut self.backend
        {
            let result = held.controller.load(&program);
            self.sync_backend();
            if let Err(error) = result {
                return Err(self.backend_refusal(backend::load_code(&error), &error));
            }
            self.refresh_signals();
        }
        self.modules.remove(index);
        self.drop_pointer_in(name);
        Ok(Reply::empty(204))
    }

    /// The pointer is lost when its module goes or is replaced.
    fn drop_pointer_in(&mut self, module: &str) {
        if self.pointer.as_ref().is_some_and(|p| p.module == module) {
            self.pointer = None;
        }
    }

    /// Where the program pointer stands: the script's pointer (its line,
    /// from its first column to the column after its last character), or
    /// the program pointer the controller behind the mock reported.
    fn pointer_place(&self) -> Option<Place> {
        if self.backend.is_some() {
            return self.mirror.program.as_ref().map(Place::of);
        }
        let pointer = self.pointer.as_ref()?;
        let (begin, end) = pointer.spans.get(pointer.at).copied()?;
        let line = pointer.first + pointer.at;
        Some(Place {
            module: pointer.module.clone(),
            routine: pointer.routine.clone(),
            begin: (line, begin),
            end: (line, end),
        })
    }

    /// Where the motion pointer stands. The script has no motion of its
    /// own: its motion pointer shows the program pointer's place.
    fn motion_place(&self) -> Option<Place> {
        if self.backend.is_some() {
            self.mirror.motion.as_ref().map(Place::of)
        } else {
            self.pointer_place()
        }
    }

    /// `GET /rw/rapid/tasks/{task}/pcp` (page `rapid_task_pcp_get_page`).
    fn pointers(&self, task: &str) -> Result<Reply, Reply> {
        self.known_task(task)?;
        // OpenStation mock choice: with no pointer set, every property is
        // empty. The manual shows only a pointer that is set.
        let shown = |place: Option<Place>| match place {
            Some(place) => [
                format!("{},{}", place.begin.0, place.begin.1),
                format!("{},{}", place.end.0, place.end.1),
                place.module,
                place.routine,
            ],
            None => [const { String::new() }; 4],
        };
        let [begin, end, module, routine] = shown(self.pointer_place());
        let [mbegin, mend, mmodule, mroutine] = shown(self.motion_place());
        Ok(self.doc(
            fx::PCP,
            &[
                ("task", task),
                ("begin", begin.as_str()),
                ("end", end.as_str()),
                ("module", module.as_str()),
                ("routine", routine.as_str()),
                ("mbegin", mbegin.as_str()),
                ("mend", mend.as_str()),
                ("mmodule", mmodule.as_str()),
                ("mroutine", mroutine.as_str()),
            ],
        ))
    }

    /// `POST /rw/rapid/tasks/{task}/pcp?action=set-pp-routine` with
    /// "module= ... Required routine= ... Required userlevel= {true |
    /// false}"; "Controller needs to be in auto mode." (page
    /// `rapid_task_pcp_set_to_routine`).
    fn set_pp_routine(&mut self, task: &str, fields: &[(String, String)]) -> Result<Reply, Reply> {
        self.known_task(task)?;
        let (Some(module), Some(routine)) = (
            field(fields, "module").filter(|m| !m.is_empty()),
            field(fields, "routine").filter(|r| !r.is_empty()),
        ) else {
            return Err(self.invalid("module and routine are required (mock)"));
        };
        if !matches!(field(fields, "userlevel"), None | Some("true" | "false")) {
            return Err(self.invalid("userlevel must be true or false (mock)"));
        }
        if !self.is_auto() {
            // OpenStation mock choice: the same answer as for the speed
            // ratio outside automatic mode.
            return Err(self.refuse(
                403,
                Some(SYS_CTRL_E_MODE_REJECT),
                "the program pointer can be set to a routine in automatic mode only (mock)",
            ));
        }
        if let Some(answer) = self.call_backend(|c| c.pp_to_routine(Some(module), routine)) {
            return answer;
        }
        let lines = self
            .modules
            .iter()
            .find(|m| m.name == module)
            .and_then(|m| routine_lines(&m.text, routine));
        let Some((first, spans)) = lines else {
            return Err(self.invalid(&format!(
                "no routine {routine} in a loaded module {module} (mock)"
            )));
        };
        self.pointer = Some(Pointer {
            module: module.to_string(),
            routine: routine.to_string(),
            first,
            spans,
            at: 0,
        });
        self.emit(&Resource::Pointer);
        Ok(Reply::empty(204))
    }

    // ---- Files -------------------------------------------------------------------

    /// The key a file-service path is kept under: its segments joined with
    /// `/`, a leading `$` segment in lower case, as [`file_key`] does for a
    /// `modulepath`, so `$HOME` and `$home` name one folder either way.
    fn file_place(&self, place: &[&str]) -> Result<String, Reply> {
        let plain = place.len() >= 2
            && place.iter().all(|part| {
                !part.is_empty() && *part != "." && *part != ".." && !part.contains('/')
            });
        if plain {
            Ok(file_key(&place.join("/")))
        } else {
            Err(self.invalid("a file path is a device or folder and a file name (mock)"))
        }
    }

    /// `PUT /fileservice/{device|environment_variable|directory}/{file}`
    /// with "Data Params The file content"; "If the file exists, the file
    /// is overwritten"; success "HTTP_OK(200), CREATED(201)" (page
    /// `fs_file_upload_page`). The mock answers 201 for a new file and 200
    /// for one it overwrites, which is HTTP's own meaning of the two.
    fn upload(&mut self, place: &[&str], bytes: &[u8]) -> Result<Reply, Reply> {
        let key = self.file_place(place)?;
        let refused = self.faults.iter().find_map(|f| match f {
            Fault::RefuseUpload { status, code, msg } => {
                Some(self.refuse(*status, Some(*code), msg))
            }
            _ => None,
        });
        if let Some(refusal) = refused {
            return Err(refusal);
        }
        let status = if self.files.insert(key, bytes.to_vec()).is_some() {
            200
        } else {
            201
        };
        Ok(Reply::empty(status))
    }

    /// `DELETE` on the same path; 204 (page `fs_file_delete_page`).
    fn delete_file(&mut self, place: &[&str]) -> Result<Reply, Reply> {
        let key = self.file_place(place)?;
        if self.files.remove(&key).is_some() {
            Ok(Reply::empty(204))
        } else {
            Err(self.not_found(&format!("no file {key} (mock)")))
        }
    }

    // ---- Mastership and remote access in manual mode -------------------------------

    /// `POST /rw/mastership?action=request|release` ("Request mastership
    /// on all domains i.e. CFG, Motion and RAPID") and `POST
    /// /rw/mastership/{domain}?action=request|release`; 204; errors 400,
    /// 404, 403 (pages `msh_request_page`, `msh_release_page`,
    /// `msh_domain_request_page`, `msh_domain_release_page`).
    fn mastership(
        &mut self,
        session: u64,
        domain: Option<&str>,
        what: &str,
    ) -> Result<Reply, Reply> {
        let wanted: Vec<&'static str> = match domain {
            None => DOMAINS.to_vec(),
            Some(domain) => match DOMAINS.iter().find(|known| **known == domain) {
                Some(known) => vec![*known],
                None => {
                    return Err(self.not_found(&format!("no mastership domain {domain} (mock)")));
                }
            },
        };
        match what {
            "request" => {
                let held_elsewhere = self.has_fault(|f| matches!(f, Fault::MastershipHeld))
                    || wanted
                        .iter()
                        .any(|d| self.mastership.get(d).is_some_and(|by| *by != session));
                if held_elsewhere {
                    return Err(self.refuse(
                        403,
                        Some(SYS_CTRL_E_RESOURCE_HELD),
                        "mastership is held by another client (mock)",
                    ));
                }
                if self.is_manual() && !self.has_remote_access(session) {
                    // OpenStation mock choice: 403 with
                    // SYS_CTRL_E_MODE_REJECT. The manual says "In manual
                    // mode, mastership can be gained after getting RMMP"
                    // and not what comes back before that.
                    return Err(self.refuse(
                        403,
                        Some(SYS_CTRL_E_MODE_REJECT),
                        "in manual mode mastership needs remote access granted first (mock)",
                    ));
                }
                for domain in wanted {
                    self.mastership.insert(domain, session);
                }
                Ok(Reply::empty(204))
            }
            "release" => {
                if self.has_fault(|f| matches!(f, Fault::RefuseRelease)) {
                    // OpenStation mock choice: 403 with
                    // SYS_CTRL_E_MODE_REJECT, and nothing is given back.
                    // The manual lists 403 among the errors of a release
                    // and not when a controller sends it.
                    return Err(self.refuse(
                        403,
                        Some(SYS_CTRL_E_MODE_REJECT),
                        "mastership cannot be given back now (mock)",
                    ));
                }
                let mine: Vec<&'static str> = wanted
                    .into_iter()
                    .filter(|d| self.mastership.get(d) == Some(&session))
                    .collect();
                if mine.is_empty() {
                    // OpenStation mock choice: 400 with
                    // SYS_CTRL_E_RESOURCE_NOT_HELD ("The resource is not
                    // held by caller").
                    return Err(self.refuse(
                        400,
                        Some(SYS_CTRL_E_RESOURCE_NOT_HELD),
                        "this client does not hold that mastership (mock)",
                    ));
                }
                for domain in mine {
                    self.mastership.remove(domain);
                }
                Ok(Reply::empty(204))
            }
            _ => Err(self.not_found("mastership has the actions request and release (mock)")),
        }
    }

    fn has_remote_access(&self, session: u64) -> bool {
        matches!(&self.rmmp, Rmmp::Granted { by, .. } if by.is_none_or(|by| by == session))
    }

    /// `POST /users` with "username= ... application= ... location= ...
    /// ulocale= local or remote user", all "Required"; 201 (page
    /// `users_registration_page`).
    fn register(&self, fields: &[(String, String)]) -> Result<Reply, Reply> {
        for name in ["username", "application", "location", "ulocale"] {
            if field(fields, name).is_none() {
                return Err(self.invalid(&format!("{name} is required (mock)")));
            }
        }
        match field(fields, "ulocale") {
            Some("remote") => Ok(Reply::empty(201)),
            // "User can be registered as local client (ulocale=local) only
            // if the request comes from service port or the TPU port." The
            // status is an OpenStation mock choice.
            Some("local") => Err(self.refuse(
                403,
                None,
                "a local user registers from the service port only (mock)",
            )),
            _ => Err(self.invalid("ulocale must be local or remote (mock)")),
        }
    }

    /// `POST /users/rmmp` with "privilege={modify|exec} Required";
    /// "ACCEPTED(202)" (page `user_rmmp_grant_request_page`).
    fn rmmp_request(
        &mut self,
        session: u64,
        fields: &[(String, String)],
        now: Instant,
    ) -> Result<Reply, Reply> {
        let privilege = match field(fields, "privilege") {
            Some(privilege @ ("modify" | "exec")) => privilege.to_string(),
            _ => return Err(self.invalid("privilege must be modify or exec (mock)")),
        };
        let other = match &self.rmmp {
            Rmmp::Pending { by, .. } | Rmmp::Granted { by, .. } => {
                by.is_some_and(|by| by != session)
            }
            Rmmp::None => false,
        };
        if other {
            // OpenStation mock choice: one request at a time.
            return Err(self.refuse(
                403,
                Some(SYS_CTRL_E_RESOURCE_HELD),
                "another client has asked for remote access (mock)",
            ));
        }
        self.rmmp = Rmmp::Pending {
            privilege,
            by: Some(session),
            since: now,
            polled: now,
            held: false,
        };
        Ok(Reply::empty(202))
    }

    /// `POST /users/rmmp?action=cancel`, 204 (page
    /// `user_rmmp_cance_page`): the client's own request, pending or
    /// granted, is withdrawn.
    fn rmmp_cancel(&mut self, session: u64) -> Result<Reply, Reply> {
        let own = match &self.rmmp {
            Rmmp::Pending { by, .. } | Rmmp::Granted { by, .. } => {
                by.is_none_or(|by| by == session)
            }
            Rmmp::None => false,
        };
        if !own {
            // OpenStation mock choice: 400 with SYS_CTRL_E_NO_SUCH_REQUEST
            // ("No request active for the given user") when this client
            // has nothing to cancel; another client's request stays.
            return Err(self.refuse(
                400,
                Some(SYS_CTRL_E_NO_SUCH_REQUEST),
                "this client has no request for remote access to cancel (mock)",
            ));
        }
        self.rmmp = Rmmp::None;
        Ok(Reply::empty(204))
    }

    /// `GET /users/rmmp`: "privilege {none|pending modify|modify|exec}"
    /// and `rmmpheldbyme` (page `user_rmmp_resource_page`).
    fn rmmp_state(&self, session: u64) -> Reply {
        let mine = |by: &Option<u64>| by.is_none_or(|by| by == session);
        let (privilege, held_by_me) = match &self.rmmp {
            // The values of the manual's example: none, and true.
            Rmmp::None => ("none".to_string(), true),
            // OpenStation mock choice: a pending `exec` request reads
            // "pending exec"; the manual lists "pending modify" only.
            Rmmp::Pending { privilege, by, .. } => (format!("pending {privilege}"), mine(by)),
            Rmmp::Granted { privilege, by } => (privilege.clone(), mine(by)),
        };
        self.doc(
            fx::RMMP,
            &[
                ("privilege", privilege.as_str()),
                ("rmmpheldbyme", if held_by_me { "true" } else { "false" }),
            ],
        )
    }

    /// `GET /users/rmmp/poll` (page `user_rmmp_poll_page`): keeps a
    /// pending request alive. The page's one example is the answer with no
    /// request, `-1073445870` and "NO SUCH REQUEST".
    // ASSUMPTION: while a request is pending or granted, the poll answers
    // with SYS_CTRL_S_PENDING or SYS_CTRL_S_GRANTED and the status texts
    // "PENDING" and "GRANTED". The two codes are in the manual's return
    // code table; that the poll sends them, and the two texts, is not
    // documented (docs/plan/m6-rws.md, Fact 62 and R14). The client must
    // not rely on them: it reads the grant from `GET /users/rmmp`.
    fn rmmp_poll(&mut self, session: u64, now: Instant) -> Reply {
        let (code, status) = match &mut self.rmmp {
            Rmmp::Pending { by, polled, .. } if by.is_none_or(|by| by == session) => {
                *polled = now;
                (SYS_CTRL_S_PENDING, "PENDING")
            }
            Rmmp::Granted { by, .. } if by.is_none_or(|by| by == session) => {
                (SYS_CTRL_S_GRANTED, "GRANTED")
            }
            _ => (SYS_CTRL_E_NO_SUCH_REQUEST, "NO SUCH REQUEST"),
        };
        self.doc(
            fx::RMMP_POLL,
            &[("code", code.to_string().as_str()), ("status", status)],
        )
    }

    // ---- Signals -------------------------------------------------------------------

    /// `GET /rw/iosystem/signals` in pages, with `start` and `limit` and a
    /// `rel="next"` link while more follow (index, Representation).
    fn signal_list(&self, query: &[(String, String)]) -> Result<Reply, Reply> {
        let number = |name: &str, default: usize| match field(query, name) {
            None => Ok(default),
            Some(text) => text
                .parse::<usize>()
                .map_err(|_| self.invalid(&format!("{name} must be a number (mock)"))),
        };
        let start = number("start", 0)?;
        let limit = number("limit", SIGNALS_PAGE)?.clamp(1, SIGNALS_PAGE);
        let mut items = String::new();
        for signal in self.signals.iter().skip(start).take(limit) {
            items.push_str(&fx::fill(fx::SIGNALS_ITEM, &signal_values(signal)));
        }
        let end = start.saturating_add(limit);
        let next = if end < self.signals.len() {
            fx::fill(
                fx::SIGNALS_NEXT,
                &[
                    ("start", end.to_string().as_str()),
                    ("limit", limit.to_string().as_str()),
                ],
            )
        } else {
            String::new()
        };
        Ok(self.doc(
            fx::SIGNALS,
            &[("next", next.as_str()), ("items", items.as_str())],
        ))
    }

    fn signal_at(&self, path: &str) -> Result<usize, Reply> {
        // "a request of a non-existing IO-signal will return the HTTP
        // error 400 (Bad Request)" with code -1073445879 (index, Error
        // handling).
        self.signals
            .iter()
            .position(|s| s.path == path)
            .ok_or_else(|| self.invalid(&format!("no signal {path} (mock)")))
    }

    /// `GET /rw/iosystem/signals/{network}/{unit}/{signal}` (page
    /// `ios_signal_get_page`).
    fn signal_doc(&self, path: &str) -> Result<Reply, Reply> {
        let signal = &self.signals[self.signal_at(path)?];
        Ok(self.doc(fx::SIGNAL, &signal_values(signal)))
    }

    /// `GET /rw/iosystem/signals/{network}/{unit}/{signal};state`: "will
    /// return only the IO signal value" (page `ios_signal_get_page`). The
    /// document's shape is an assumption (`fx::SIGNAL_STATE`).
    fn signal_state_doc(&self, path: &str) -> Result<Reply, Reply> {
        let signal = &self.signals[self.signal_at(path)?];
        Ok(self.doc(fx::SIGNAL_STATE, &signal_values(signal)))
    }

    /// `POST .../{signal}?action=set` with "lvalue : logical signal value
    /// Required" (page `ios_signal_value_page`). The mock models the plain
    /// write only: the optional `mode` must be `value` or absent.
    fn set_signal(&mut self, path: &str, fields: &[(String, String)]) -> Result<Reply, Reply> {
        let index = self.signal_at(path)?;
        let Some(value) = field(fields, "lvalue") else {
            return Err(self.invalid("lvalue is required (mock)"));
        };
        if !matches!(field(fields, "mode"), None | Some("value")) {
            return Err(self.invalid("the mock writes a signal with mode=value only (mock)"));
        }
        let fits = match self.signals[index].kind.as_str() {
            "DO" | "DI" => matches!(value, "0" | "1"),
            "GO" | "GI" => value.parse::<u32>().is_ok(),
            _ => value.parse::<f64>().is_ok_and(f64::is_finite),
        };
        if !fits {
            return Err(self.invalid(&format!("{value} is not a value of signal {path} (mock)")));
        }
        if self.backend.is_some() {
            // The controller behind the mock writes its own signal (named
            // by the last part of the path); its change comes back as an
            // event of its own.
            let name = path.rsplit('/').next().unwrap_or(path);
            let Some(number) = value.parse::<f64>().ok().filter(|n| n.is_finite()) else {
                return Err(self.invalid(&format!("{value} is not a number (mock)")));
            };
            if let Some(answer) = self.call_backend(|c| c.set_signal(name, number)) {
                self.refresh_signals();
                return answer;
            }
        }
        if self.signals[index].lvalue != value {
            self.signals[index].lvalue = value.to_string();
            self.emit(&Resource::Signal(path.to_string()));
        }
        Ok(Reply::empty(204))
    }

    // ---- Event log, motion ---------------------------------------------------------

    /// `GET /rw/elog/{domain-number}` with `lang=`, `order={lifo|fifo}`
    /// and `elogseqnum=` (page `elog_domain_get_page`).
    // ASSUMPTION: `elogseqnum=N` asks for the messages after number N, and
    // the default order is newest first, as the page's example lists its
    // messages (5, 4, 3). The page names the parameters without saying
    // what they do.
    fn elog_doc(&self, domain: &str, query: &[(String, String)]) -> Result<Reply, Reply> {
        let Ok(number) = domain.parse::<u32>() else {
            return Err(self.not_found(&format!("no event log domain {domain} (mock)")));
        };
        let after = match field(query, "elogseqnum") {
            None => 0,
            Some(text) => text
                .parse::<u64>()
                .map_err(|_| self.invalid("elogseqnum must be a number (mock)"))?,
        };
        let oldest_first = match field(query, "order") {
            None | Some("lifo") => false,
            Some("fifo") => true,
            Some(_) => return Err(self.invalid("order must be lifo or fifo (mock)")),
        };
        let with_text = field(query, "lang").is_some();
        let mut rows: Vec<&(u32, u64, ElogRow)> = self
            .elog
            .iter()
            .filter(|(d, seq, _)| *d == number && *seq > after)
            .collect();
        if !oldest_first {
            rows.reverse();
        }
        let mut items = String::new();
        for (_, seq, row) in rows {
            let text = if with_text {
                fx::fill(
                    fx::ELOG_TEXT,
                    &[("title", row.title.as_str()), ("desc", row.desc.as_str())],
                )
            } else {
                String::new()
            };
            items.push_str(&fx::fill(
                fx::ELOG_ITEM,
                &[
                    ("domain", domain),
                    ("seq", seq.to_string().as_str()),
                    ("msgtype", row.msgtype.to_string().as_str()),
                    ("code", row.code.to_string().as_str()),
                    ("src-name", row.src_name.as_str()),
                    ("tstamp", row.tstamp.as_str()),
                    ("text", text.as_str()),
                ],
            ));
        }
        Ok(self.doc(fx::ELOG, &[("domain", domain), ("items", items.as_str())]))
    }

    /// `GET /rw/motionsystem/mechunits/{mechunit}/jointtarget` (page
    /// `ms_mechunit_jointtarget_page`). The mock has one robot and answers
    /// for it under any unit name: the plan quotes no name of a unit.
    fn joint_target(&self, unit: &str) -> Reply {
        let text = self.joints.map(|value| value.to_string());
        let names = ["rax_1", "rax_2", "rax_3", "rax_4", "rax_5", "rax_6"];
        let mut values = vec![("mechunit", unit)];
        values.extend(names.iter().copied().zip(text.iter().map(String::as_str)));
        self.doc(fx::JOINTTARGET, &values)
    }

    /// `GET /rw/motionsystem/mechunits/{mechunit}/baseframe` (page
    /// `ms_mechunit_baseframe_page`).
    fn base_frame_doc(&self, unit: &str) -> Reply {
        let text = self.base_frame.map(|value| value.to_string());
        let names = ["x", "y", "z", "q1", "q2", "q3", "q4"];
        let mut values = vec![("mechunit", unit)];
        values.extend(names.iter().copied().zip(text.iter().map(String::as_str)));
        self.doc(fx::BASEFRAME, &values)
    }

    // ---- Subscriptions -------------------------------------------------------------

    fn resource(&self, text: &str) -> Option<Resource> {
        let pointer = format!("/rw/rapid/tasks/{TASK}/pcp;programpointerchange");
        Some(match text {
            "/rw/rapid/execution;ctrlexecstate" => Resource::Exec,
            "/rw/panel/ctrlstate" => Resource::CtrlState,
            "/rw/panel/opmode" => Resource::OpMode,
            "/rw/panel/speedratio" => Resource::SpeedRatio,
            other if other == pointer => Resource::Pointer,
            other => {
                let path = other
                    .strip_prefix("/rw/iosystem/signals/")?
                    .strip_suffix(";state")?;
                self.signals.iter().find(|s| s.path == path)?;
                Resource::Signal(path.to_string())
            }
        })
    }

    /// The event item that shows a resource's value now; `None` for a
    /// program pointer that is not set. With a controller behind the mock
    /// the item also carries that controller's virtual time (R20).
    fn event_item(&self, resource: &Resource) -> Option<String> {
        let panel = |name: &str, value: &str| {
            fx::fill(fx::EVENT_PANEL, &[("name", name), ("value", value)])
        };
        let item = match resource {
            Resource::Exec => fx::fill(fx::EVENT_EXEC, &[("ctrlexecstate", self.exec_text())]),
            Resource::CtrlState => panel("ctrlstate", &self.ctrlstate),
            Resource::OpMode => panel("opmode", &self.opmode),
            Resource::SpeedRatio => panel("speedratio", &self.speedratio.to_string()),
            Resource::Pointer => {
                let place = self.pointer_place()?;
                let numbers = [place.begin.0, place.begin.1, place.end.0, place.end.1];
                pointer_event(
                    &place.module,
                    &place.routine,
                    &numbers.map(|n| n.to_string()),
                )
            }
            Resource::Signal(path) => {
                let signal = self.signals.iter().find(|s| s.path == *path)?;
                fx::fill(fx::EVENT_SIGNAL, &signal_values(signal))
            }
        };
        Some(match (&self.backend, self.vtime) {
            // OpenStation mock extension, not part of RWS (R20).
            (Some(_), Some(seconds)) => backend::with_vtime(&item, seconds),
            _ => item,
        })
    }

    /// The document of an event (or of the answer to a subscription) for
    /// `group`, around its items.
    fn event_doc(&self, group: u32, items: &str) -> String {
        let list = if items.is_empty() {
            String::new()
        } else {
            fx::fill(fx::EVENT_LIST, &[("items", items)])
        };
        fx::fill(
            fx::EVENT,
            &[
                ("base", self.base().as_str()),
                ("ws", format!("ws://127.0.0.1:{}", self.port).as_str()),
                ("group", group.to_string().as_str()),
                ("list", list.as_str()),
            ],
        )
    }

    fn queue(&mut self, group: u32, event: String) {
        let most = if self.backend.is_some() {
            MAX_BACKEND_QUEUE
        } else {
            MAX_QUEUE
        };
        if let Some(held) = self.groups.get_mut(&group) {
            if held.queue.len() >= most {
                held.queue.pop_front();
            }
            held.queue.push_back(event);
        }
    }

    /// Sends the value of `resource` to every subscription that watches
    /// it.
    fn emit(&mut self, resource: &Resource) {
        let Some(item) = self.event_item(resource) else {
            return;
        };
        let watching: Vec<u32> = self
            .groups
            .iter()
            .filter(|(_, group)| group.resources.contains(resource))
            .map(|(id, _)| *id)
            .collect();
        for group in watching {
            let event = self.event_doc(group, &item);
            self.queue(group, event);
        }
    }

    /// `POST /subscription`; "CREATED(201)"; "Response to this HTTP
    /// request is a list of initial events ... along with the location
    /// header. The value of the location header is the Websocket address."
    /// The body is the manual's "resources=1&1=/rw/iosystem/signals/
    /// Virtual1/Board1/do1;state&1-p=1" (index, Subscriptions).
    fn subscribe(&mut self, session: u64, fields: &[(String, String)]) -> Result<Reply, Reply> {
        if field(fields, "resources").is_none() {
            return Err(self.invalid("resources is required (mock)"));
        }
        // OpenStation mock choice: every field named by a number is a
        // resource, and its priority is the field of the same number with
        // "-p". The manual's sample has one resource and does not show how
        // several are listed.
        let mut resources = Vec::new();
        for (name, value) in fields {
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Some(resource) = self.resource(value) else {
                return Err(self.invalid(&format!(
                    "the mock has no resource {value} to subscribe to (mock)"
                )));
            };
            // "2 means "High", priority 1 means "Medium", and priority 0
            // means "Low" ... "High" priority subscription is applicable
            // only for persistent RAPID variables and IO signals."
            let high_allowed = matches!(resource, Resource::Signal(_));
            match field(fields, &format!("{name}-p")) {
                Some("0" | "1") => {}
                Some("2") if high_allowed => {}
                Some("2") => {
                    return Err(self.invalid(&format!("{value} takes priority 0 or 1 only (mock)")));
                }
                _ => {
                    return Err(
                        self.invalid(&format!("{name}-p must be the priority 0, 1 or 2 (mock)"))
                    );
                }
            }
            if !resources.contains(&resource) {
                resources.push(resource);
            }
        }
        if resources.is_empty() {
            return Err(self.invalid("the subscription names no resource (mock)"));
        }
        let held = self
            .groups
            .values()
            .filter(|g| g.session == session)
            .count();
        if held >= MAX_GROUPS {
            // OpenStation mock choice: 400 with
            // SYS_CTRL_E_MAX_LIMIT_REACHED for a third group.
            return Err(self.refuse(
                400,
                Some(SYS_CTRL_E_MAX_LIMIT_REACHED),
                "a client has at most two subscription groups (mock)",
            ));
        }
        let group = self.next_group;
        self.next_group += 1;

        // The answer lists each resource's value now. A program pointer is
        // not in it (the manual's answer to that subscription has no
        // item): "On subscription an empty initial event will be generated
        // followed by the current value" (page `rapid_pcp_subscribe_page`),
        // which the mock sends on the WebSocket.
        let mut initial = String::new();
        for resource in resources.iter().filter(|r| **r != Resource::Pointer) {
            initial.push_str(&self.event_item(resource).unwrap_or_default());
        }
        let watches_pointer = resources.contains(&Resource::Pointer);
        self.groups.insert(
            group,
            Group {
                session,
                resources,
                queue: VecDeque::new(),
            },
        );
        if watches_pointer {
            // OpenStation mock choice: the "empty initial event" is a
            // pointer event whose properties are all empty.
            let empty = pointer_event("", "", &[const { String::new() }; 4]);
            let event = self.event_doc(group, &empty);
            self.queue(group, event);
            self.emit_to(group, &Resource::Pointer);
        }
        let mut reply = Reply::doc(201, self.event_doc(group, &initial));
        reply.headers.push((
            "Location",
            format!("ws://127.0.0.1:{}/poll/{group}", self.port),
        ));
        Ok(reply)
    }

    /// Sends the value of `resource` to one subscription.
    fn emit_to(&mut self, group: u32, resource: &Resource) {
        if let Some(item) = self.event_item(resource) {
            let event = self.event_doc(group, &item);
            self.queue(group, event);
        }
    }

    /// `DELETE /subscription/{group-id}`, "HTTP_OK (200)", and `DELETE
    /// /subscription/1/rw/iosystem/signals/Virtual1/Board1/di1;state` for
    /// one resource (page `subsrv_group_unsub_page`).
    fn unsubscribe(
        &mut self,
        session: u64,
        group: &str,
        resource: &[&str],
    ) -> Result<Reply, Reply> {
        let id = group
            .parse::<u32>()
            .ok()
            .filter(|id| self.groups.get(id).is_some_and(|g| g.session == session));
        let Some(id) = id else {
            return Err(self.not_found(&format!("no subscription group {group} (mock)")));
        };
        if resource.is_empty() {
            self.groups.remove(&id);
            return Ok(Reply::empty(200));
        }
        let text = format!("/{}", resource.join("/"));
        let watched = self.resource(&text).and_then(|resource| {
            let held = self.groups.get_mut(&id)?;
            let before = held.resources.len();
            held.resources.retain(|r| *r != resource);
            (held.resources.len() < before).then_some(())
        });
        match watched {
            Some(()) => Ok(Reply::empty(200)),
            None => Err(self.not_found(&format!("group {group} does not watch {text} (mock)"))),
        }
    }

    /// `GET /poll/{group}` as a WebSocket handshake (RFC 6455 section
    /// 4.2): "The client must send the http-session and the ABBCX cookie
    /// as headers, while creating the Websocket connection ... the
    /// Websocket subprotocol should be configured as robapi2_subscription"
    /// (index, Subscriptions). The cookies were checked before this.
    fn open_websocket(&mut self, conn: u64, session: u64, req: &Req, group: &str) -> Outcome {
        let key = req.header("Sec-WebSocket-Key").unwrap_or("").trim();
        let is_handshake = req.header_lists("Upgrade", "websocket")
            && req.header_lists("Connection", "Upgrade")
            // The key is 16 random bytes in base64.
            && base64_decode(key).is_some_and(|bytes| bytes.len() == 16);
        if !is_handshake {
            return Outcome::Reply(
                self.invalid("this address is the WebSocket of a subscription (mock)"),
            );
        }
        if req.header("Sec-WebSocket-Version").map(str::trim) != Some("13") {
            // RFC 6455 section 4.2.2: another version is answered with an
            // error and the version the server speaks.
            let mut reply = self.refuse(426, None, "the mock speaks WebSocket version 13 (mock)");
            reply
                .headers
                .push(("Sec-WebSocket-Version", "13".to_string()));
            return Outcome::Reply(reply);
        }
        if !req.header_lists("Sec-WebSocket-Protocol", WS_PROTOCOL) {
            return Outcome::Reply(self.invalid(
                "a subscription's WebSocket uses the subprotocol robapi2_subscription (mock)",
            ));
        }
        let id = group
            .parse::<u32>()
            .ok()
            .filter(|id| self.groups.get(id).is_some_and(|g| g.session == session));
        let Some(id) = id else {
            return Outcome::Reply(
                self.not_found(&format!("no subscription group {group} (mock)")),
            );
        };
        let busy = self
            .sessions
            .get(&session)
            .is_none_or(|s| s.websocket.is_some_and(|other| other != conn));
        if busy {
            // OpenStation mock choice: as for a third HTTP connection.
            return Outcome::Reply(self.refuse(
                503,
                None,
                "this session already has its one WebSocket connection (mock)",
            ));
        }
        if let Some(held) = self.sessions.get_mut(&session) {
            // The connection is the session's WebSocket from here on, and
            // no longer one of its two HTTP connections.
            held.connections.remove(&conn);
            held.websocket = Some(conn);
        }
        let accept = base64_encode(&sha1(format!("{key}{WS_GUID}").as_bytes()));
        let mut reply = Reply::empty(101);
        reply.headers = vec![
            ("Upgrade", "websocket".to_string()),
            ("Connection", "Upgrade".to_string()),
            ("Sec-WebSocket-Accept", accept),
            ("Sec-WebSocket-Protocol", WS_PROTOCOL.to_string()),
        ];
        Outcome::WebSocket { reply, group: id }
    }
}

/// The values of the two session cookies a request carries:
/// `-http-session-` and `ABBCX`.
fn session_cookies(req: &Req) -> (Option<&str>, Option<&str>) {
    let mut token = None;
    let mut abbcx = None;
    for (name, value) in &req.headers {
        if !name.eq_ignore_ascii_case("Cookie") {
            continue;
        }
        for pair in value.split(';') {
            match pair.trim().split_once('=') {
                Some(("-http-session-", value)) => token = Some(value),
                Some(("ABBCX", value)) => abbcx = Some(value),
                _ => {}
            }
        }
    }
    (token, abbcx)
}

/// The modules of `task` as the program a controller behind the mock
/// loads.
fn program_source(task: &str, modules: &[&Module]) -> ProgramSource {
    ProgramSource {
        task: task.to_string(),
        modules: modules
            .iter()
            .map(|module| ModuleSource {
                name: module.name.clone(),
                text: module.text.clone(),
            })
            .collect(),
    }
}

fn is_form(req: &Req) -> bool {
    req.header("Content-Type").is_some_and(|value| {
        value
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case(FORM_TYPE)
    })
}

/// The values of a signal's templates. `lstate` is one of the manual's
/// two, "{simulated | not simulated}"; the mock simulates nothing.
fn signal_values(signal: &Signal) -> [(&'static str, &str); 6] {
    let mut parts = signal.path.split('/');
    let _network = parts.next();
    let unit = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    [
        ("path", signal.path.as_str()),
        ("unit", unit),
        ("name", name),
        ("type", signal.kind.as_str()),
        ("lvalue", signal.lvalue.as_str()),
        ("lstate", "not simulated"),
    ]
}

/// A program pointer event; `place` is the begin line, begin column, end
/// line and end column.
fn pointer_event(module: &str, routine: &str, place: &[String; 4]) -> String {
    fx::fill(
        fx::EVENT_PP,
        &[
            ("task", TASK),
            ("module", module),
            ("routine", routine),
            ("begin-line", place[0].as_str()),
            ("begin-col", place[1].as_str()),
            ("end-line", place[2].as_str()),
            ("end-col", place[3].as_str()),
        ],
    )
}

/// The segments of a request path, percent-escapes decoded. `None` when
/// the path does not start with `/`, an escape is broken, or the bytes are
/// not UTF-8.
fn decode_path(path: &str) -> Option<Vec<String>> {
    let rest = path.strip_prefix('/')?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() {
        return Some(Vec::new());
    }
    rest.split('/').map(percent_decode).collect()
}

fn percent_decode(text: &str) -> Option<String> {
    let raw = text.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut at = 0;
    while at < raw.len() {
        if raw[at] == b'%' {
            let digits = raw.get(at + 1..at + 3)?;
            if !digits.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let digits = std::str::from_utf8(digits).ok()?;
            out.push(u8::from_str_radix(digits, 16).ok()?);
            at += 3;
        } else {
            out.push(raw[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Where the mock keeps the file a `modulepath` names. The manual writes
/// the home folder `$home` in a file path and `$HOME` in a module path
/// (docs/plan/m6-rws.md, R5): the mock takes the two for the same place.
fn file_key(module_path: &str) -> String {
    match module_path.split_once('/') {
        Some((place, rest)) if place.starts_with('$') => {
            format!("{}/{rest}", place.to_ascii_lowercase())
        }
        _ => module_path.to_string(),
    }
}

/// What follows `word` at the start of `text`, when `word` stands there as
/// a whole word (in any case) with white space after it.
fn after_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let head = text.get(..word.len())?;
    let rest = &text[word.len()..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with(char::is_whitespace))
        .then(|| rest.trim_start())
}

/// The letters, digits and `_` at the start of `text`.
fn leading_name(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    &text[..end]
}

/// The name on the file's first `MODULE <name>` line. This looks for that
/// one line and nothing else: the mock does not read RAPID.
fn module_name(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| after_word(line.trim_start(), "MODULE"))
        .map(leading_name)
        .find(|name| name.starts_with(|c: char| c.is_ascii_alphabetic()))
        .map(str::to_string)
}

/// The lines of the routine `PROC <name>` in a module's text: the number
/// (from 1) of its first line, and the first and one-past-last column
/// (from 1) of each line. The lines are those between the `PROC` line and
/// its `ENDPROC`, or the `PROC` line itself when nothing stands between.
/// `None` when the text has no such routine or the routine has no end.
///
/// Like [`module_name`], this finds lines by their first word and does not
/// read RAPID.
fn routine_lines(text: &str, name: &str) -> Option<(usize, Vec<(usize, usize)>)> {
    let lines: Vec<&str> = text.lines().collect();
    let header = lines.iter().position(|line| {
        let line = line.trim_start();
        let line = after_word(line, "LOCAL").unwrap_or(line);
        after_word(line, "PROC").is_some_and(|rest| leading_name(rest).eq_ignore_ascii_case(name))
    })?;
    let length = lines[header + 1..].iter().position(|line| {
        line.trim_start()
            .get(..7)
            .is_some_and(|word| word.eq_ignore_ascii_case("ENDPROC"))
    })?;
    let (first, count) = if length == 0 {
        (header, 1)
    } else {
        (header + 1, length)
    };
    let spans = lines[first..first + count]
        .iter()
        .map(|line| {
            let shown = line.trim_end();
            let indent = shown.chars().take_while(|c| c.is_whitespace()).count();
            let width = shown.chars().count();
            if width == 0 {
                (1, 1)
            } else {
                (indent + 1, width + 1)
            }
        })
        .collect();
    Some((first + 1, spans))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::xhtml;

    const MODULE: &str = "%%%\n  VERSION:1\n  LANGUAGE:ENGLISH\n%%%\n\nMODULE Station(SYSMODULE)\n  \
        CONST num n := 1;\n  LOCAL PROC helper()\n  ENDPROC\n  PROC main()\n    MoveJ p1;\n\n    \
        MoveL p2;\n  ENDPROC\nENDMODULE\n";

    fn state(script: RmmpScript) -> MockState {
        let options = MockOptions {
            rmmp: script,
            ..MockOptions::default()
        };
        MockState::new(&options, 8080)
    }

    #[test]
    fn module_and_routine_lines_are_found_by_their_first_word() {
        assert_eq!(module_name(MODULE).as_deref(), Some("Station"));
        assert_eq!(
            module_name("module  lower\nENDMODULE").as_deref(),
            Some("lower")
        );
        // Not a MODULE line: the word inside another, no name, a digit.
        assert_eq!(
            module_name("ENDMODULE\nMODULES x\nMODULE\nMODULE 9x\n"),
            None
        );
        assert_eq!(module_name(""), None);

        // main: lines 11 to 13; the blank line has no columns to show.
        assert_eq!(
            routine_lines(MODULE, "main"),
            Some((11, vec![(5, 14), (1, 1), (5, 14)]))
        );
        assert_eq!(routine_lines(MODULE, "MAIN"), routine_lines(MODULE, "main"));
        // A routine with nothing in it stands on its own first line.
        assert_eq!(routine_lines(MODULE, "helper"), Some((8, vec![(3, 22)])));
        assert_eq!(routine_lines(MODULE, "mai"), None);
        assert_eq!(routine_lines(MODULE, "other"), None);
        // A routine that never ends is not one.
        assert_eq!(routine_lines("MODULE M\nPROC main()\n  x;\n", "main"), None);
    }

    #[test]
    fn paths_and_file_places() {
        let segments = |path: &str| decode_path(path);
        assert_eq!(
            segments("/fileservice/$home/a%20b.mod"),
            Some(vec![
                "fileservice".to_string(),
                "$home".to_string(),
                "a b.mod".to_string()
            ])
        );
        assert_eq!(segments("/"), Some(vec![]));
        assert_eq!(segments("/rw/system/"), segments("/rw/system"));
        assert_eq!(segments("rw/system"), None);
        assert_eq!(segments("/a%2"), None);
        assert_eq!(segments("/a%zz"), None);
        assert_eq!(segments("/a%ff"), None, "not UTF-8");
        // An escaped slash stays inside its segment.
        assert_eq!(segments("/a%2Fb"), Some(vec!["a/b".to_string()]));
        assert_eq!(file_key("$HOME/Station.mod"), "$home/Station.mod");
        assert_eq!(file_key("$home/Station.mod"), "$home/Station.mod");
        assert_eq!(file_key("HOME/Station.mod"), "HOME/Station.mod");
        assert_eq!(file_key("Station.mod"), "Station.mod");
    }

    fn privilege(state: &MockState, session: u64) -> String {
        let doc = xhtml::parse(state.rmmp_state(session).body.as_bytes()).unwrap();
        doc.item("user-rmmp")
            .unwrap()
            .span("privilege")
            .unwrap()
            .to_string()
    }

    fn poll(state: &mut MockState, session: u64, now: Instant) -> (i64, String) {
        let doc = xhtml::parse(state.rmmp_poll(session, now).body.as_bytes()).unwrap();
        let item = doc.item("user-rmmp-poll").unwrap();
        (
            item.span("code").unwrap().parse().unwrap(),
            item.span("status").unwrap().to_string(),
        )
    }

    fn ask(state: &mut MockState, session: u64, now: Instant) {
        let fields = vec![("privilege".to_string(), "modify".to_string())];
        assert_eq!(
            either(state.rmmp_request(session, &fields, now)).status,
            202
        );
    }

    /// "After 10 seconds, if this resource is not called then the request
    /// made for RMMP will be automatically removed": a request that is
    /// polled lives on, one that is not is gone after ten seconds.
    #[test]
    fn rmmp_request_is_forgotten_ten_seconds_after_its_last_poll() {
        let t0 = Instant::now();
        let secs = Duration::from_secs;
        let mut state = state(RmmpScript::NeverAnswer);
        assert_eq!(
            poll(&mut state, 1, t0),
            (-1_073_445_870, "NO SUCH REQUEST".to_string())
        );
        ask(&mut state, 1, t0);
        // Polled every 6 s: still pending after 18 s.
        for step in 1..=3 {
            let now = t0 + secs(6 * step);
            state.tick(now);
            assert_eq!(privilege(&state, 1), "pending modify", "after {step} polls");
            assert_eq!(poll(&mut state, 1, now).0, SYS_CTRL_S_PENDING);
        }
        // Another client's poll does not keep it alive, and sees nothing.
        state.tick(t0 + secs(27));
        assert_eq!(
            poll(&mut state, 2, t0 + secs(27)).0,
            SYS_CTRL_E_NO_SUCH_REQUEST
        );
        assert_eq!(privilege(&state, 1), "pending modify");
        // Ten seconds after the last poll (at 18 s) it is gone.
        state.tick(t0 + secs(28));
        assert_eq!(privilege(&state, 1), "none");
        assert_eq!(
            poll(&mut state, 1, t0 + secs(28)).0,
            SYS_CTRL_E_NO_SUCH_REQUEST
        );
    }

    #[test]
    fn rmmp_script_grants_or_denies_after_its_time() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut state = state(RmmpScript::GrantAfter(ms(300)));
        ask(&mut state, 1, t0);
        state.tick(t0 + ms(299));
        assert_eq!(privilege(&state, 1), "pending modify");
        assert!(!state.has_remote_access(1));
        state.tick(t0 + ms(300));
        assert_eq!(privilege(&state, 1), "modify");
        assert!(state.has_remote_access(1));
        assert!(!state.has_remote_access(2), "granted to another client");
        assert_eq!(poll(&mut state, 1, t0 + ms(300)).0, SYS_CTRL_S_GRANTED);
        // A grant does not run out.
        state.tick(t0 + Duration::from_secs(60));
        assert_eq!(privilege(&state, 1), "modify");

        let mut state = self::state(RmmpScript::DenyAfter(ms(300)));
        ask(&mut state, 1, t0);
        state.tick(t0 + ms(299));
        assert_eq!(privilege(&state, 1), "pending modify");
        state.tick(t0 + ms(300));
        assert_eq!(privilege(&state, 1), "none");
        assert!(!state.has_remote_access(1));
    }

    /// A run moves the pointer one line every 100 ms, stays on the last
    /// line and ends after its time; a run "for ever" starts the routine
    /// again and also ends after run_ms (or at a stop before that). A start
    /// while running changes nothing, not even the reported cycle.
    #[test]
    fn a_run_walks_the_routine_and_ends() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let start = |cycle: &str| -> Vec<(String, String)> {
            [
                ("regain", "continue"),
                ("execmode", "continue"),
                ("cycle", cycle),
                ("condition", "none"),
                ("stopatbp", "disabled"),
                ("alltaskbytsp", "false"),
            ]
            .iter()
            .map(|(n, v)| ((*n).to_string(), (*v).to_string()))
            .collect()
        };
        let line = |state: &MockState| state.pointer_place().map(|place| place.begin.0);
        let mut state = state(RmmpScript::NeverAnswer);
        state.run_ms = 450;
        state.modules.push(Module {
            name: "Station".to_string(),
            kind: "ProgMod",
            text: MODULE.to_string(),
        });
        assert_eq!(state.reset_pp().status, 204);
        assert_eq!(line(&state), Some(11));

        assert_eq!(either(state.start(&start("once"), t0)).status, 204);
        assert!(state.is_running());
        state.tick(t0 + ms(99));
        assert_eq!(line(&state), Some(11));
        state.tick(t0 + ms(100));
        assert_eq!(line(&state), Some(12));
        state.tick(t0 + ms(449));
        assert_eq!(line(&state), Some(13), "stays on the last line");
        assert!(state.is_running());
        state.tick(t0 + ms(450));
        assert!(!state.is_running());
        assert_eq!(line(&state), Some(13));

        // For ever: the routine starts again, and the run still ends after
        // run_ms.
        assert_eq!(state.reset_pp().status, 204);
        assert_eq!(either(state.start(&start("forever"), t0)).status, 204);
        assert_eq!(state.cycle, "forever");
        state.tick(t0 + ms(300));
        assert_eq!(line(&state), Some(11), "three steps: 12, 13, 11");
        // A second start while running is taken and changes nothing.
        assert_eq!(
            either(state.start(&start("once"), t0 + ms(300))).status,
            204
        );
        assert_eq!(state.cycle, "forever", "the running cycle is reported");
        state.tick(t0 + ms(449));
        assert!(state.is_running());
        assert_eq!(line(&state), Some(12), "four steps: 12, 13, 11, 12");
        state.tick(t0 + ms(450));
        assert!(!state.is_running(), "a run for ever ends after run_ms");

        // A stop ends a run before its time.
        let t1 = t0 + Duration::from_secs(10);
        assert_eq!(either(state.start(&start("forever"), t1)).status, 204);
        state.tick(t1 + ms(100));
        assert!(state.is_running());
        assert_eq!(either(state.stop(&[])).status, 204);
        assert!(!state.is_running());

        // A missing or wrong field is refused, and names the field.
        let mut missing = start("once");
        missing.retain(|(name, _)| name != "stopatbp");
        let refused = either(state.start(&missing, t0));
        assert_eq!(refused.status, 400);
        assert!(
            refused.body.contains("stopatbp is required"),
            "{}",
            refused.body
        );
        assert_eq!(either(state.start(&start("twice"), t0)).status, 400);
        assert!(!state.is_running());
    }
}
