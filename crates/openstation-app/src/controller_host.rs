//! The host of a controller: what stands between the application and a
//! [`RobotController`], for the window and without one.
//!
//! A controller lives longer than a command: it holds a loaded program,
//! its program pointer, a run that is stopped half way. The host owns it
//! and gives the application three things:
//!
//! - **commands**, applied one at a time ([`HostCmd`]): a call of the
//!   controller services trait, a call of what only the virtual controller
//!   has (its execution log, its report, its pace), the watch list;
//! - **the pump** ([`HostCore::pump`]): the controller is given the wall
//!   time that passed, and what it shows now is put into the
//!   [`HostView`];
//! - **the view**: state and pointers, the robot's joints, the signals'
//!   values, the watched values, what happened (events), and the report
//!   of a run that ended.
//!
//! [`HostCore`] is all of that with no thread and no clock of its own, so
//! tests pump it with any durations they like. Around it are the two ways
//! the application runs one ([`ControllerHandle`]):
//!
//! - **in a window**, on a thread ([`ControllerHost`]) that measures wall
//!   time and pumps, so a program that computes for long never holds the
//!   window; virtual time follows the wall clock;
//! - **without a window** (scripts, `--exec`, the local API and MCP
//!   headless), in place: nothing runs between two commands, and
//!   `controller.wait` lets the program run as fast as it can be computed
//!   up to the moment it names. A script therefore acts at exact virtual
//!   times, and its run is the same every time.
//!
//! The pump runs every frame of the window, so it does no work that grows
//! with the length of a run: the view holds no copy of the trajectory or
//! of the log (only the log's length), events are kept up to a fixed
//! number, and the report of a run is copied once, when the run ends.
//! Nothing here opens a connection or starts a program.
//!
//! One host serves every kind of controller ([`Hosted`]); a real
//! controller's client joins it with its own commands, and what is only
//! the virtual controller's is refused for it.

use std::collections::VecDeque;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use controller_api::{
    ControllerError, ControllerEvent, ControllerState, ErrorKind, ExecState, RobotController,
    StopCause, SymbolRef, WatchValue,
};
use virtual_controller::controller::{Pace, VirtualController};
use virtual_controller::exec::RunReport;

use crate::imported::SimJob;

/// The answer of a command.
pub type Answer = Result<String, ControllerError>;

/// Where the answer of a command goes.
pub type Reply = mpsc::Sender<Answer>;

/// A call of the controller services trait.
pub type ControllerCall = Box<dyn FnOnce(&mut dyn RobotController) -> Answer + Send>;

/// A call of what only the virtual controller has.
pub type VirtualCall = Box<dyn FnOnce(&mut VirtualController) -> Answer + Send>;

/// The controller a host holds.
pub enum Hosted {
    /// OpenStation's virtual controller.
    Virtual(Box<VirtualController>),
}

impl Hosted {
    fn controller(&mut self) -> &mut dyn RobotController {
        match self {
            Self::Virtual(vc) => vc.as_mut(),
        }
    }
}

/// One thing asked of a host.
pub enum HostCmd {
    /// Call the controller through the services trait.
    Call(ControllerCall, Reply),
    /// Call the virtual controller's own services (refused with
    /// `Unsupported` when the hosted controller is not virtual).
    Virtual(VirtualCall, Reply),
    /// How virtual time follows wall time from now on.
    SetPace(Pace),
    /// Let a running program go on for this many microseconds of virtual
    /// time; only at [`Pace::Manual`] (tests).
    Advance(u64),
    /// The symbols whose values the view shows from now on.
    Watch(Vec<SymbolRef>),
    /// End the host's thread.
    Shutdown,
}

/// The most events a view keeps for whoever reads them; older ones are
/// dropped first.
pub const MAX_KEPT_EVENTS: usize = 4096;

/// What a hosted controller shows.
#[derive(Clone, Debug)]
pub struct HostView {
    /// State, pointers, override, motors, mode, virtual time.
    pub state: ControllerState,
    /// The robot's joints now (rad): for a running program, where its
    /// planned path has the robot at the controller's virtual time, bit
    /// for bit what the finished run's playback shows at that time.
    pub joints_rad: [f64; 6],
    /// The values of the watched symbols, in the order of the watch list.
    pub watch: Vec<WatchValue>,
    /// What happened and was not read yet, oldest first (at most
    /// [`MAX_KEPT_EVENTS`]).
    pub events: VecDeque<ControllerEvent>,
    /// The report of a run that ended (cleanly, with an error or at a
    /// cycle stop), until somebody takes it.
    pub finished: Option<RunReport>,
    /// How many records the execution log has.
    pub log_len: usize,
    /// The speed override the loaded program first started with, in
    /// percent (a report lists only the changes made after that).
    pub started_with_pct: Option<u8>,
    /// How virtual time follows wall time (`None` for a controller that
    /// keeps its own time: a real one).
    pub pace: Option<Pace>,
    /// How many times a program was started (a step, a start after a stop
    /// included): two views with the same count and the same log length
    /// show the same execution log.
    pub starts: u64,
    /// Every signal of the loaded program with its value at the
    /// controller's virtual time, as the robot is shown: the start values
    /// until the program has done anything, then each change as its event
    /// comes ([`ControllerEvent::Signal`]: when the virtual time reaches
    /// it, never earlier). One entry per signal, so it does not grow with
    /// the run.
    pub signals: Vec<(String, f64)>,
}

/// Set `name` to `value` in `signals` (matched without regard to case; a
/// name not there yet is added). True when anything changed.
fn set_signal_value(signals: &mut Vec<(String, f64)>, name: &str, value: f64) -> bool {
    match signals
        .iter_mut()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
    {
        Some((_, v)) if v.to_bits() == value.to_bits() => false,
        Some((_, v)) => {
            *v = value;
            true
        }
        None => {
            signals.push((name.to_owned(), value));
            true
        }
    }
}

/// A controller with its view: commands are applied to it and it is
/// pumped, by a thread or by whoever owns it. It reads no clock.
pub struct HostCore {
    hosted: Hosted,
    view: HostView,
    watch: Vec<SymbolRef>,
    /// The controller's count of starts when a finished run was last
    /// published: a run that ended is published once.
    published_for: u64,
    /// In a window: the copy of the view the window reads, brought up to
    /// date after every command and every pump.
    mirror: Option<Arc<Mutex<HostView>>>,
    /// The view's signal values changed since the mirror last took them.
    signals_changed: bool,
}

/// A lock that a panic elsewhere has not made useless: the data is plain
/// state that is consistent between two statements.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Append `events` to `kept`, the oldest dropped past
/// [`MAX_KEPT_EVENTS`].
fn keep(kept: &mut VecDeque<ControllerEvent>, events: impl IntoIterator<Item = ControllerEvent>) {
    for event in events {
        if kept.len() >= MAX_KEPT_EVENTS {
            kept.pop_front();
        }
        kept.push_back(event);
    }
}

impl HostCore {
    /// A host for the virtual controller `controller`.
    #[must_use]
    pub fn new(controller: VirtualController) -> Self {
        let state = controller.state();
        let joints_rad = controller.joints_now();
        let mut core = Self {
            hosted: Hosted::Virtual(Box::new(controller)),
            view: HostView {
                state,
                joints_rad,
                watch: Vec::new(),
                events: VecDeque::new(),
                finished: None,
                log_len: 0,
                started_with_pct: None,
                pace: None,
                starts: 0,
                signals: Vec::new(),
            },
            watch: Vec::new(),
            published_for: 0,
            mirror: None,
            signals_changed: false,
        };
        core.refresh();
        core
    }

    /// What the controller shows, as of the last command or pump.
    #[must_use]
    pub fn view(&self) -> &HostView {
        &self.view
    }

    /// The view, to take its events or its finished run.
    pub fn view_mut(&mut self) -> &mut HostView {
        &mut self.view
    }

    /// Carry out one command and bring the view up to date. The answer of
    /// a call goes to its reply when the view is current.
    pub fn apply(&mut self, cmd: HostCmd) {
        match cmd {
            HostCmd::Call(call, reply) => {
                let answer = call(self.hosted.controller());
                self.refresh();
                let _ = reply.send(answer);
            }
            HostCmd::Virtual(call, reply) => {
                let Hosted::Virtual(vc) = &mut self.hosted;
                let answer = call(vc);
                self.refresh();
                let _ = reply.send(answer);
            }
            HostCmd::SetPace(pace) => {
                let Hosted::Virtual(vc) = &mut self.hosted;
                vc.set_pace(pace);
                self.refresh();
            }
            HostCmd::Advance(us) => {
                let Hosted::Virtual(vc) = &mut self.hosted;
                if vc.pace() == Pace::Manual {
                    vc.advance_virtual_us(us);
                }
                self.refresh();
            }
            HostCmd::Watch(symbols) => {
                self.watch = symbols;
                self.refresh();
            }
            HostCmd::Shutdown => {}
        }
    }

    /// Give the controller the wall time that passed since the last pump
    /// and bring the view up to date: what happened joins the view's
    /// events. What a run does never depends on `elapsed`.
    pub fn pump(&mut self, elapsed: Duration) {
        match self.hosted.controller().update(elapsed) {
            Ok(events) => {
                for event in &events {
                    if let ControllerEvent::Signal { name, value, .. } = event {
                        self.signals_changed |=
                            set_signal_value(&mut self.view.signals, name, *value);
                    }
                }
                keep(&mut self.view.events, events);
            }
            Err(e) => keep(
                &mut self.view.events,
                [ControllerEvent::Message {
                    error: true,
                    text: e.to_string(),
                }],
            ),
        }
        self.refresh();
    }

    /// The view as the controller is now. Nothing here grows with the
    /// length of the run but the one copy of the report when a run ends.
    fn refresh(&mut self) {
        let Hosted::Virtual(vc) = &mut self.hosted;
        self.view.state = vc.state();
        self.view.joints_rad = vc.joints_now();
        self.view.log_len = vc.exec_log_len();
        self.view.started_with_pct = vc.started_with_pct();
        self.view.pace = Some(vc.pace());
        self.view.starts = vc.starts();
        // Nothing of the loaded program has run (it was loaded, or loaded
        // again): its signals stand at their start values. From its first
        // record on, the values follow the signal events (`pump`), which
        // come only when the virtual time reaches them; what a move of the
        // program pointer takes back lies after that time, so it was never
        // shown. The list has one entry per signal.
        if self.view.log_len == 0 {
            let start: Vec<(String, f64)> = vc
                .machine()
                .map(|m| m.signals().into_iter().map(|s| (s.name, s.value)).collect())
                .unwrap_or_default();
            if start != self.view.signals {
                self.view.signals = start;
                self.signals_changed = true;
            }
        }
        self.view.watch = if self.watch.is_empty() {
            Vec::new()
        } else {
            match vc.watch(&self.watch) {
                Ok(values) => values,
                // Nothing loaded: every symbol says so.
                Err(e) => self
                    .watch
                    .iter()
                    .map(|symbol| WatchValue {
                        symbol: symbol.clone(),
                        type_name: String::new(),
                        value: Err(e.message.clone()),
                    })
                    .collect(),
            }
        };
        let ended = self.view.state.exec == ExecState::Stopped
            && matches!(
                self.view.state.cause,
                Some(StopCause::ProgramEnd | StopCause::Error(_) | StopCause::Cycle)
            );
        if ended && vc.starts() != self.published_for {
            self.published_for = vc.starts();
            self.view.finished = vc.report();
        }
        if let Some(mirror) = &self.mirror {
            let mut shown = lock(mirror);
            shown.state = self.view.state.clone();
            shown.joints_rad = self.view.joints_rad;
            shown.log_len = self.view.log_len;
            shown.started_with_pct = self.view.started_with_pct;
            shown.pace = self.view.pace;
            shown.starts = self.view.starts;
            shown.watch.clone_from(&self.view.watch);
            if self.signals_changed {
                shown.signals.clone_from(&self.view.signals);
            }
            keep(&mut shown.events, self.view.events.drain(..));
            if let Some(report) = self.view.finished.take() {
                shown.finished = Some(report);
            }
        }
        self.signals_changed = false;
    }
}

/// How long the host's thread waits for a command before it pumps: short
/// while a program runs, longer while nothing does.
const RUNNING_WAIT: Duration = Duration::from_millis(2);
const IDLE_WAIT: Duration = Duration::from_millis(20);

/// How long a caller waits for the host's thread to answer.
const ANSWER_WAIT: Duration = Duration::from_secs(60);

/// A [`HostCore`] on a thread of its own, pumped with measured wall time:
/// the window's host. The thread ends when the host is dropped.
pub struct ControllerHost {
    tx: mpsc::Sender<HostCmd>,
    shared: Arc<Mutex<HostView>>,
    thread: Option<JoinHandle<()>>,
}

impl ControllerHost {
    /// Start the thread for `core`.
    ///
    /// # Errors
    /// When the system starts no thread.
    pub fn spawn(mut core: HostCore) -> std::io::Result<Self> {
        let shared = Arc::new(Mutex::new(core.view.clone()));
        core.mirror = Some(Arc::clone(&shared));
        let (tx, rx) = mpsc::channel::<HostCmd>();
        let thread = std::thread::Builder::new()
            .name("controller-host".to_owned())
            .spawn(move || {
                let mut last = Instant::now();
                loop {
                    let was_running = core.view.state.exec == ExecState::Running;
                    let wait = if was_running { RUNNING_WAIT } else { IDLE_WAIT };
                    let mut next = match rx.recv_timeout(wait) {
                        Ok(cmd) => Some(cmd),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    };
                    let commanded = next.is_some();
                    if commanded && was_running {
                        // The wall time up to the command is the running
                        // program's: it is given before the command is
                        // applied, so that commands sent while a program
                        // runs (a watch, a state asked for) cost it no
                        // time, and a stop falls where the clock has it.
                        let now = Instant::now();
                        core.pump(now.duration_since(last));
                        last = now;
                    }
                    while let Some(cmd) = next {
                        if matches!(cmd, HostCmd::Shutdown) {
                            return;
                        }
                        core.apply(cmd);
                        next = rx.try_recv().ok();
                    }
                    if commanded && !was_running {
                        // The time a stopped program stood is not given
                        // to it when it starts.
                        last = Instant::now();
                    }
                    let now = Instant::now();
                    core.pump(now.duration_since(last));
                    last = now;
                }
            })?;
        Ok(Self {
            tx,
            shared,
            thread: Some(thread),
        })
    }
}

impl Drop for ControllerHost {
    fn drop(&mut self) {
        let _ = self.tx.send(HostCmd::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What the application keeps of the program it loaded into the
/// controller, to keep a finished run as it keeps any other.
pub struct LoadedSource {
    /// The text the program's source ranges point into.
    pub text: String,
    /// The routine the program pointer started on.
    pub entry: String,
    /// The robot's joints at the load: where the run starts.
    pub start_joints: [f64; 6],
    /// The hash of the text that was loaded
    /// ([`crate::vcbuild::open_source_hash`] at the load).
    pub hash: [u8; 32],
    /// Loaded from an opened backup (else from the station's program).
    pub backup: bool,
    /// For a backup: the prepared run the cell's insights of a finished
    /// run come from.
    pub job: Option<Box<SimJob>>,
}

/// How a handle reaches its host.
#[derive(Clone)]
enum Link {
    /// Without a window: the host is here, commands are applied in place.
    Inline(Arc<Mutex<HostCore>>),
    /// In a window: the host is on its thread.
    Thread(Arc<ControllerHost>),
}

/// The application's hold on a hosted controller: commands go through it
/// and the view is read through it. Copies reach the same controller.
#[derive(Clone)]
pub struct ControllerHandle {
    link: Link,
    source: Arc<Mutex<Option<Arc<LoadedSource>>>>,
}

impl ControllerHandle {
    /// A controller without a window: nothing runs between two commands
    /// ([`Pace::Manual`]), and whoever holds the handle lets the program
    /// run ([`ControllerHandle::call_virtual`] with an advance).
    #[must_use]
    pub fn inline(mut controller: VirtualController) -> Self {
        controller.set_pace(Pace::Manual);
        Self {
            link: Link::Inline(Arc::new(Mutex::new(HostCore::new(controller)))),
            source: Arc::default(),
        }
    }

    /// A controller for a window: on a thread, virtual time following the
    /// wall clock one to one until the pace is changed.
    ///
    /// # Errors
    /// When the system starts no thread.
    pub fn threaded(mut controller: VirtualController) -> std::io::Result<Self> {
        controller.set_pace(Pace::RealTime(1.0));
        Ok(Self {
            link: Link::Thread(Arc::new(ControllerHost::spawn(HostCore::new(controller))?)),
            source: Arc::default(),
        })
    }

    /// Whether the controller runs on a thread against the wall clock
    /// (a window's), not in place.
    #[must_use]
    pub fn is_threaded(&self) -> bool {
        matches!(self.link, Link::Thread(_))
    }

    /// Hand a command to the host.
    ///
    /// # Errors
    /// [`ErrorKind::Connection`] when the host's thread has ended.
    pub fn send(&self, cmd: HostCmd) -> Result<(), ControllerError> {
        match &self.link {
            Link::Inline(core) => {
                lock(core).apply(cmd);
                Ok(())
            }
            Link::Thread(host) => host.tx.send(cmd).map_err(|_| {
                ControllerError::new(
                    ErrorKind::Connection,
                    "the controller's host has stopped; load the program again (controller.load)",
                )
            }),
        }
    }

    /// Send a command that answers, and wait for its answer.
    fn request(&self, make: impl FnOnce(Reply) -> HostCmd) -> Answer {
        let (tx, rx) = mpsc::channel();
        self.send(make(tx))?;
        let answer = match &self.link {
            // Applied in place: the answer is there.
            Link::Inline(_) => rx.try_recv().ok(),
            Link::Thread(_) => rx.recv_timeout(ANSWER_WAIT).ok(),
        };
        answer.unwrap_or_else(|| {
            Err(ControllerError::new(
                ErrorKind::Timeout,
                "the controller did not answer in time; it may be computing a long stretch of \
                 the program: ask again",
            ))
        })
    }

    /// Call the controller through the services trait.
    ///
    /// # Errors
    /// What the call answers, or that the host could not be reached.
    pub fn call(
        &self,
        f: impl FnOnce(&mut dyn RobotController) -> Answer + Send + 'static,
    ) -> Answer {
        self.request(|reply| HostCmd::Call(Box::new(f), reply))
    }

    /// Call the virtual controller's own services.
    ///
    /// # Errors
    /// What the call answers, or that the host could not be reached.
    pub fn call_virtual(
        &self,
        f: impl FnOnce(&mut VirtualController) -> Answer + Send + 'static,
    ) -> Answer {
        self.request(|reply| HostCmd::Virtual(Box::new(f), reply))
    }

    /// Pump a controller that is held in place (events are gathered, the
    /// view is brought up to date). A window's controller is pumped by its
    /// thread, and this does nothing.
    pub fn pump(&self, elapsed: Duration) {
        if let Link::Inline(core) = &self.link {
            lock(core).pump(elapsed);
        }
    }

    /// Read or change the view.
    fn with_view<R>(&self, f: impl FnOnce(&mut HostView) -> R) -> R {
        match &self.link {
            Link::Inline(core) => f(&mut lock(core).view),
            Link::Thread(host) => f(&mut lock(&host.shared)),
        }
    }

    /// What the controller shows: state, pointers, override, time.
    #[must_use]
    pub fn state(&self) -> ControllerState {
        self.with_view(|v| v.state.clone())
    }

    /// The robot's joints now (rad).
    #[must_use]
    pub fn joints_rad(&self) -> [f64; 6] {
        self.with_view(|v| v.joints_rad)
    }

    /// The watched values, in the order of the watch list.
    #[must_use]
    pub fn watch_values(&self) -> Vec<WatchValue> {
        self.with_view(|v| v.watch.clone())
    }

    /// How many records the execution log has.
    #[must_use]
    pub fn log_len(&self) -> usize {
        self.with_view(|v| v.log_len)
    }

    /// The speed override the loaded program first started with.
    #[must_use]
    pub fn started_with_pct(&self) -> Option<u8> {
        self.with_view(|v| v.started_with_pct)
    }

    /// How virtual time follows wall time (`None` for a controller that
    /// keeps its own time).
    #[must_use]
    pub fn pace(&self) -> Option<Pace> {
        self.with_view(|v| v.pace)
    }

    /// How many times a program was started on the controller.
    #[must_use]
    pub fn starts(&self) -> u64 {
        self.with_view(|v| v.starts)
    }

    /// Every signal of the loaded program with its value at the
    /// controller's virtual time ([`HostView::signals`]).
    #[must_use]
    pub fn signal_values(&self) -> Vec<(String, f64)> {
        self.with_view(|v| v.signals.clone())
    }

    /// What happened since the last call, oldest first.
    #[must_use]
    pub fn take_events(&self) -> Vec<ControllerEvent> {
        self.with_view(|v| v.events.drain(..).collect())
    }

    /// The report of a run that ended, once.
    #[must_use]
    pub fn take_finished(&self) -> Option<RunReport> {
        self.with_view(|v| v.finished.take())
    }

    /// Remember what was loaded.
    pub fn set_source(&self, source: LoadedSource) {
        *lock(&self.source) = Some(Arc::new(source));
    }

    /// What was loaded last through this handle.
    #[must_use]
    pub fn source(&self) -> Option<Arc<LoadedSource>> {
        lock(&self.source).clone()
    }
}

/// The controller of an [`crate::hook::AppAutomation`].
#[derive(Default)]
pub enum ControllerSlot {
    /// No `controller.*` command has run yet: the first makes the
    /// controller.
    #[default]
    NotYet,
    /// The controller.
    Hosted(ControllerHandle),
    /// A trial copy: it has no controller, and never gets one.
    TrialCopy,
}

impl ControllerSlot {
    /// The controller, when there is one.
    #[must_use]
    pub fn handle(&self) -> Option<&ControllerHandle> {
        match self {
            Self::Hosted(handle) => Some(handle),
            Self::NotYet | Self::TrialCopy => None,
        }
    }
}
