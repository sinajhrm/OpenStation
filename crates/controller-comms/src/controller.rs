//! A real controller behind the controller services trait.
//!
//! [`RwsController`] implements [`controller_api::RobotController`] over a
//! [`Link`], so that the application drives a real controller with the
//! same calls as OpenStation's virtual one. What a real controller does
//! not offer through Robot Web Services as OpenStation uses it is switched
//! off in [`RobotController::capabilities`] and refused with
//! [`ErrorKind::Unsupported`]: stepping (withheld on a real robot in this
//! version, an OpenStation choice), program pointer to a cursor, changing
//! the operating mode (the controller's key switch; the manual documents
//! no request for it), the variable watch, an execution log and virtual
//! time. (Virtual time is switched on only against OpenStation's mock
//! controller with a controller behind it, which sends it in an
//! OpenStation-only span of its events: docs/plan/m6-rws.md, R20.)
//!
//! How each call maps (the pages are those of the Application manual -
//! Robot Web Services, 3HAC050973-001 rev M, as listed in
//! `docs/plan/m6-rws.md`):
//!
//! | Call | Robot Web Services |
//! |---|---|
//! | `load` | each module as Latin-1 bytes: `PUT` to the home folder, `loadmod` under mastership, then the module list must show it |
//! | `pp_to_main` | `resetpp` |
//! | `pp_to_routine` | `set-pp-routine`, in automatic mode only |
//! | `start` | OpenStation's own checks (automatic mode, motors on, the speed cap), then `start` with `execmode=continue` |
//! | `stop` | [`Link::stop_now`]: at once, on its own connection |
//! | `set_speed_override` | `setspeedratio` |
//! | `set_motors` | `setctrlstate` |
//! | `set_signal` | the signal's place from the signal list, then `action=set` |
//! | `signals` | the paged signal list, sorted by name |
//! | `update` | the events of the link, folded into the state |
//!
//! Two things differ from the trait's own words, because a real controller
//! is not OpenStation's to rearrange: `load` adds or replaces the modules
//! it is given and leaves the other modules of the task loaded (name them
//! in [`RwsController::load_with`]'s `unload` to remove them), and it does
//! not move the program pointer; call `pp_to_main` for that.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use controller_api::{
    Capabilities, ControllerError, ControllerEvent, ControllerIdentity, ControllerKind,
    ControllerState, ErrorKind, LoadReport, ModuleSource, OperatingMode, PointerPos, ProgramSource,
    RobotController, RunMode, SignalState, SourcePos, StartMode, StopCause, SymbolRef, WatchValue,
};

use crate::client::{
    BaseFrame, Config, Cycle, ElogKind, ElogMessage, EventKind, ExecState, Hello, LoadOutcome,
    ModuleInfo, ModuleKind, Panel, Pointer, RMMP_LIMIT, RemotePath, ReportedCycle, Signal,
    SignalKind, StopMode, TaskInfo,
};
use crate::error::{
    CtrlState, NotAllowed, OpMode, RwsError, SYS_CTRL_E_EXEC_STATE, SYS_CTRL_E_MODE_REJECT,
    SYS_CTRL_E_NOT_MANUAL_MODE, SYS_CTRL_E_RAPID_SYNTAX_ERROR,
};
use crate::link::{
    Answer, Ask, Link, LinkOptions, Snapshot, Stopper, TransportFactory, patience_for,
};

/// Text as the bytes a RobotWare 6 controller stores: ISO Latin-1, one
/// byte for each character, line ends as they are.
///
/// "there is no support for other characters on the controller outside
/// the ISO Latin1 character encoding. A character which cannot be encoded
/// from UTF-8 to Latin1 will be set to '?'" (rev M, index). OpenStation
/// does not let a program change on its way: a character outside Latin-1
/// refuses the text.
///
/// # Errors
///
/// [`NotAllowed::NotLatin1`] with the line and the column (in characters,
/// both counted from 1) of the first such character.
pub fn encode_latin1(text: &str) -> Result<Vec<u8>, RwsError> {
    let mut bytes = Vec::with_capacity(text.len());
    let (mut line, mut col) = (1usize, 1usize);
    for character in text.chars() {
        let Ok(byte) = u8::try_from(u32::from(character)) else {
            return Err(RwsError::NotAllowed {
                reason: NotAllowed::NotLatin1 { line, col },
            });
        };
        bytes.push(byte);
        if character == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    Ok(bytes)
}

/// The first word of `line` when it is `word`, without regard to case,
/// and what follows it.
fn after_word<'a>(line: &'a str, word: &str) -> Option<&'a str> {
    let line = line.trim_start();
    let head = line.get(..word.len())?;
    let rest = &line[word.len()..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with(char::is_whitespace))
        .then(|| rest.trim_start())
}

/// The name at the start of `text`: letters, digits and `_`.
fn leading_name(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    &text[..end]
}

/// The module name of a file's bytes: the name on its first `MODULE`
/// line.
fn module_name_of(bytes: &[u8]) -> Option<String> {
    let text: String = bytes.iter().map(|byte| char::from(*byte)).collect();
    text.lines()
        .find_map(|line| after_word(line, "MODULE"))
        .map(leading_name)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

/// Whether `text` declares the procedure `routine`: a line that begins
/// `PROC <routine>`, or `LOCAL PROC <routine>`, without regard to case.
fn declares_proc(text: &str, routine: &str) -> bool {
    text.lines().any(|line| {
        let line = after_word(line, "LOCAL").unwrap_or(line);
        after_word(line, "PROC")
            .is_some_and(|rest| leading_name(rest).eq_ignore_ascii_case(routine))
    })
}

fn pointer_pos(pointer: &Pointer) -> PointerPos {
    PointerPos {
        module: pointer.module.clone(),
        routine: pointer.routine.clone(),
        begin: (pointer.begin.line, pointer.begin.col),
        end: (pointer.end.line, pointer.end.col),
    }
}

/// The trait's three operating modes for the controller's word. `AUTO` is
/// automatic and `MANF` manual at full speed; every other word (`MANR`,
/// and the words of a mode that is being changed or is not known) is
/// shown as manual at reduced speed, the mode in which nothing is started
/// from here. The controller's own word is in [`RwsController::panel`].
fn operating_mode(mode: &OpMode) -> OperatingMode {
    match mode {
        OpMode::Auto => OperatingMode::Auto,
        OpMode::ManF => OperatingMode::ManualFull,
        _ => OperatingMode::ManualReduced,
    }
}

fn unsupported(why: &str) -> ControllerError {
    ControllerError::new(ErrorKind::Unsupported, why)
}

/// The error of the Robot Web Services client as the trait's error: the
/// message is the client's own sentence, whole; the controller's words
/// (with the name of its return code) are also kept apart.
impl From<RwsError> for ControllerError {
    fn from(error: RwsError) -> Self {
        let kind = match &error {
            RwsError::Auth { .. } => ErrorKind::Auth,
            RwsError::Timeout { .. } => ErrorKind::Timeout,
            RwsError::Refused { .. }
            | RwsError::Ipv6Only { .. }
            | RwsError::Tls(_)
            | RwsError::Denied { .. } => ErrorKind::Connection,
            RwsError::Protocol(_) => ErrorKind::Protocol,
            RwsError::Controller { code, .. } => match code {
                Some(
                    SYS_CTRL_E_EXEC_STATE | SYS_CTRL_E_MODE_REJECT | SYS_CTRL_E_NOT_MANUAL_MODE,
                ) => ErrorKind::InvalidState,
                Some(SYS_CTRL_E_RAPID_SYNTAX_ERROR) => ErrorKind::Program,
                _ => ErrorKind::Refused,
            },
            RwsError::NotAllowed { reason } => match reason {
                NotAllowed::ManualMode(_) | NotAllowed::MotorsOff(_) | NotAllowed::Running => {
                    ErrorKind::InvalidState
                }
                NotAllowed::NotLatin1 { .. } => ErrorKind::Program,
                NotAllowed::TooLarge(_) | NotAllowed::NotSent(_) => ErrorKind::Refused,
            },
            RwsError::SessionLimit { .. } | RwsError::Cancelled => ErrorKind::Refused,
        };
        let said = match &error {
            RwsError::Controller { name, msg, .. } => match (msg, name) {
                (Some(msg), Some(name)) => Some(format!("{msg} ({name})")),
                (Some(msg), None) => Some(msg.clone()),
                (None, Some(name)) => Some((*name).to_string()),
                (None, None) => None,
            },
            _ => None,
        };
        let converted = Self::new(kind, error.to_string());
        match said {
            Some(said) => converted.with_controller_text(said),
            None => converted,
        }
    }
}

/// A real controller, reached over Robot Web Services.
pub struct RwsController {
    link: Link,
    hello: Hello,
    task: String,
    state: ControllerState,
    panel: Panel,
    /// The modules this value loaded, for a routine named without its
    /// module.
    program: Vec<ModuleSource>,
    /// Where each signal is, by name, from the last signal list.
    places: BTreeMap<String, Vec<(String, SignalKind)>>,
    /// Why the program stops, when the stop was asked for here while a
    /// program ran or was being started here.
    stopping: Option<StopCause>,
    /// A run begun through this value has not been seen to end.
    started: bool,
    mechunit: Option<String>,
}

impl std::fmt::Debug for RwsController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RwsController")
            .field("link", &self.link)
            .field("controller", &self.hello.identity.name)
            .finish_non_exhaustive()
    }
}

impl RwsController {
    /// Connects, signs in and starts following the controller.
    ///
    /// # Errors
    ///
    /// As [`Link::spawn`].
    pub fn connect(config: Config, factory: TransportFactory) -> Result<Self, RwsError> {
        Self::connect_with(config, factory, LinkOptions::default())
    }

    /// [`RwsController::connect`] with the link's options.
    ///
    /// # Errors
    ///
    /// As [`Link::spawn`].
    pub fn connect_with(
        config: Config,
        factory: TransportFactory,
        options: LinkOptions,
    ) -> Result<Self, RwsError> {
        let mechunit = options.mechunit.clone();
        let link = Link::spawn_with(config, factory, options)?;
        let patience = Self::patience_of(&link);
        // Followed from the start, so that the state is current without a
        // request for each look at it. Without an event stream this asks.
        let watching = link.ask(
            Ask::Watch {
                on: true,
                signals: Vec::new(),
            },
            patience,
        );
        let loaded =
            watching.and_then(|_| link.ask(Ask::Modules(link.task().to_string()), patience));
        let modules = match loaded {
            Ok(Answer::Modules(modules)) => modules,
            Ok(_) => Vec::new(),
            Err(error) => {
                let _ = link.disconnect();
                return Err(error);
            }
        };
        let snapshot = link.snapshot();
        let panel = Panel {
            ctrlstate: snapshot
                .ctrlstate
                .clone()
                .unwrap_or(CtrlState::Unknown(String::new())),
            opmode: snapshot
                .opmode
                .clone()
                .unwrap_or(OpMode::Unknown(String::new())),
            speed_ratio: snapshot.speed_ratio.unwrap_or(0),
        };
        let state = ControllerState {
            exec: match snapshot.exec {
                Some(ExecState::Running) => controller_api::ExecState::Running,
                _ => controller_api::ExecState::Stopped,
            },
            cause: None,
            run_mode: match snapshot.cycle {
                Some(ReportedCycle::Forever) => RunMode::Forever,
                _ => RunMode::Once,
            },
            operating_mode: operating_mode(&panel.opmode),
            motors_on: panel.ctrlstate == CtrlState::MotorOn,
            speed_override_pct: panel.speed_ratio,
            loaded: modules.iter().any(|m| m.kind == ModuleKind::Program),
            program_pointer: snapshot.program_pointer.as_ref().map(pointer_pos),
            motion_pointer: snapshot.motion_pointer.as_ref().map(pointer_pos),
            joints_deg: snapshot.joints,
            virtual_time_s: None,
        };
        Ok(Self {
            hello: link.hello().clone(),
            task: link.task().to_string(),
            link,
            state,
            panel,
            program: Vec::new(),
            places: BTreeMap::new(),
            stopping: None,
            started: false,
            mechunit,
        })
    }

    /// How long a caller waits for the worker with an ordinary ask: a few
    /// requests' worth of the request timeout.
    fn patience_of(link: &Link) -> Duration {
        patience_for(link.timeout(), 4, Duration::from_secs(5))
    }

    fn patience(&self) -> Duration {
        Self::patience_of(&self.link)
    }

    fn ask(&self, ask: Ask) -> Result<Answer, RwsError> {
        self.link.ask(ask, self.patience())
    }

    /// The link: its snapshot, its traffic lines, its stop.
    #[must_use]
    pub fn link(&self) -> &Link {
        &self.link
    }

    /// A handle that stops the program and cancels a load from another
    /// thread, also while this value is busy in a call.
    #[must_use]
    pub fn stopper(&self) -> Stopper {
        self.link.stopper()
    }

    /// The panel as last seen, in the controller's own words.
    #[must_use]
    pub fn panel(&self) -> Panel {
        self.panel.clone()
    }

    /// The speed ratio above which a start is refused ([`Link::set_speed_cap`]).
    pub fn set_speed_cap(&self, cap: Option<u8>) {
        self.link.set_speed_cap(cap);
    }

    /// Names the mechanical unit [`RwsController::base_frame`] asks about.
    /// (The unit whose axes are sampled while a program runs is the
    /// link's: [`LinkOptions::with_mechunit`].)
    pub fn set_mechunit(&mut self, mechunit: Option<String>) {
        self.mechunit = mechunit;
    }

    /// The controller's RAPID tasks.
    ///
    /// # Errors
    ///
    /// The refusal or failure of the request.
    pub fn tasks(&mut self) -> Result<Vec<TaskInfo>, RwsError> {
        match self.ask(Ask::Tasks)? {
            Answer::Tasks(tasks) => Ok(tasks),
            _ => Ok(Vec::new()),
        }
    }

    /// The modules of the task this controller acts on.
    ///
    /// # Errors
    ///
    /// The refusal or failure of the request.
    pub fn modules(&mut self) -> Result<Vec<ModuleInfo>, RwsError> {
        self.modules_of(&self.task.clone())
    }

    fn modules_of(&self, task: &str) -> Result<Vec<ModuleInfo>, RwsError> {
        match self.ask(Ask::Modules(task.to_string()))? {
            Answer::Modules(modules) => Ok(modules),
            _ => Ok(Vec::new()),
        }
    }

    /// The controller's signals whose name or place contains `filter`
    /// (without regard to case); all of them without a filter.
    ///
    /// # Errors
    ///
    /// The refusal or failure of the requests.
    pub fn signal_list(&mut self, filter: Option<&str>) -> Result<Vec<Signal>, RwsError> {
        let all = self.read_signals()?;
        let wanted = filter.map(str::to_ascii_lowercase);
        Ok(all
            .into_iter()
            .filter(|signal| {
                wanted.as_ref().is_none_or(|wanted| {
                    signal.name.to_ascii_lowercase().contains(wanted)
                        || signal.path.to_ascii_lowercase().contains(wanted)
                })
            })
            .collect())
    }

    /// The whole signal list; the place of each signal is remembered for
    /// [`RobotController::set_signal`].
    fn read_signals(&mut self) -> Result<Vec<Signal>, RwsError> {
        let Answer::Signals(all) = self.ask(Ask::Signals)? else {
            return Ok(Vec::new());
        };
        self.places.clear();
        for signal in &all {
            self.places
                .entry(signal.name.clone())
                .or_default()
                .push((signal.path.clone(), signal.kind.clone()));
        }
        Ok(all)
    }

    /// Follows these signals too, each named by its place
    /// (`network/unit/name`); their changes then arrive as
    /// [`ControllerEvent::Signal`]. Only the first 64 are taken ("For high
    /// priority subscription, the limit is 64 resources"); the number left
    /// out is returned and noted in the link's snapshot. Signals are
    /// followed only over the event stream, not while the state is read by
    /// asking.
    ///
    /// # Errors
    ///
    /// The controller's refusal of the subscription (a signal it does not
    /// have); the state is then followed without the signals.
    pub fn watch_signals(&mut self, paths: &[String]) -> Result<usize, RwsError> {
        self.ask(Ask::Watch {
            on: true,
            signals: paths.to_vec(),
        })?;
        Ok(paths.len().saturating_sub(crate::client::MAX_HIGH_PRIORITY))
    }

    /// The controller's event log, oldest first; with `since`, only the
    /// messages after that number.
    ///
    /// # Errors
    ///
    /// The refusal or failure of the request.
    pub fn event_log(&mut self, since: Option<u64>) -> Result<Vec<ElogMessage>, RwsError> {
        match self.ask(Ask::Elog { since })? {
            Answer::Elog(messages) => Ok(messages),
            _ => Ok(Vec::new()),
        }
    }

    /// The base frame of the mechanical unit named with
    /// [`RwsController::set_mechunit`] or [`LinkOptions::with_mechunit`].
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal when no unit is named; the refusal or failure
    /// of the request.
    pub fn base_frame(&mut self) -> Result<BaseFrame, RwsError> {
        let Some(unit) = self.mechunit.clone() else {
            return Err(RwsError::NotAllowed {
                reason: NotAllowed::NotSent(
                    "Not sent: no mechanical unit is named for this controller, so OpenStation \
                     cannot ask for a base frame. Name the robot's mechanical unit first."
                        .to_string(),
                ),
            });
        };
        match self.ask(Ask::BaseFrame(unit))? {
            Answer::BaseFrame(frame) => Ok(frame),
            _ => Err(RwsError::Protocol(
                "the connection answered the base frame with something else.".to_string(),
            )),
        }
    }

    /// Sets the speed ratio, 0 to 100, with the client's own error.
    ///
    /// # Errors
    ///
    /// A "Not sent:" refusal for a number over 100; the controller's
    /// refusal ("Only supported in auto mode.").
    pub fn speed_ratio(&mut self, pct: u8) -> Result<(), RwsError> {
        self.ask(Ask::Speed(pct)).map(drop)
    }

    /// Sends the modules of `program` as Latin-1 bytes ([`encode_latin1`]),
    /// each as `<name>.mod`, and loads them: [`RwsController::load_files`].
    ///
    /// # Errors
    ///
    /// Kind `Program` with the line and column for a character the
    /// controller cannot store, before anything is sent; otherwise as
    /// [`RwsController::load_files`].
    pub fn load_with(
        &mut self,
        program: &ProgramSource,
        unload: &[String],
        replace: bool,
        cancel: &AtomicBool,
    ) -> controller_api::Result<LoadReport> {
        let mut files = Vec::with_capacity(program.modules.len());
        for module in &program.modules {
            let bytes = encode_latin1(&module.text)?;
            files.push((format!("{}.mod", module.name), module.name.clone(), bytes));
        }
        let report = self.load_named(&program.task, &files, unload, replace, cancel)?;
        for module in &program.modules {
            self.program
                .retain(|held| !held.name.eq_ignore_ascii_case(&module.name));
            self.program.push(module.clone());
        }
        Ok(report)
    }

    /// Sends files byte for byte as they are (the files of a transfer
    /// package) and loads each, in the order given: the file to the
    /// controller's home folder, the load under mastership, then the
    /// task's module list must show the module (the name on the file's
    /// `MODULE` line, else the file's name without its ending). The
    /// modules of `unload` are unloaded before the first load. The first
    /// failure ends the walk and is the error.
    ///
    /// In a manual mode the first load asks the person at the FlexPendant
    /// for access and waits for the answer; `cancel` ends that wait, as
    /// does a stop.
    ///
    /// # Errors
    ///
    /// The client's error for the file that failed, as the trait's error;
    /// kind `Refused` with "Cancelled before the controller finished."
    /// when cancelled.
    pub fn load_files(
        &mut self,
        task: &str,
        files: &[(String, Vec<u8>)],
        unload: &[String],
        replace: bool,
        cancel: &AtomicBool,
    ) -> controller_api::Result<LoadReport> {
        let mut named = Vec::with_capacity(files.len());
        for (file, bytes) in files {
            let module = match module_name_of(bytes) {
                Some(module) => module,
                None => RemotePath::home(file)?.stem().to_string(),
            };
            named.push((file.clone(), module, bytes.clone()));
        }
        self.load_named(task, &named, unload, replace, cancel)
    }

    /// One upload and load for each `(file, module, bytes)`.
    fn load_named(
        &mut self,
        task: &str,
        files: &[(String, String, Vec<u8>)],
        unload: &[String],
        replace: bool,
        cancel: &AtomicBool,
    ) -> controller_api::Result<LoadReport> {
        // A load in manual mode may wait for the FlexPendant.
        let patience = patience_for(
            self.link.timeout(),
            10,
            RMMP_LIMIT + Duration::from_secs(30),
        );
        let mut diagnostics = Vec::new();
        for (index, (file, module, bytes)) in files.iter().enumerate() {
            let ask = Ask::Upload {
                file: file.clone(),
                module: module.clone(),
                bytes: bytes.clone(),
                task: task.to_string(),
                unload: if index == 0 {
                    unload.to_vec()
                } else {
                    Vec::new()
                },
                replace,
            };
            let answer = self.link.ask_cancellable(ask, patience, cancel)?;
            if let Answer::Loaded(LoadOutcome {
                release_refused: Some(refusal),
            }) = answer
            {
                diagnostics.push(format!(
                    "Module {module} is loaded, but the controller did not take back the write \
                     access (mastership) OpenStation held for the load: {refusal} It ends when \
                     OpenStation disconnects."
                ));
            }
        }
        if !files.is_empty() {
            self.state.loaded = true;
        }
        let modules = self
            .modules_of(task)?
            .into_iter()
            .map(|module| module.name)
            .collect();
        Ok(LoadReport {
            modules,
            diagnostics,
        })
    }

    /// Ends the watch, logs out and waits for it.
    ///
    /// # Errors
    ///
    /// As [`Link::disconnect`].
    pub fn disconnect(self) -> Result<(), RwsError> {
        self.link.disconnect()
    }

    /// Takes one event of the link into the state; whether the state
    /// changed, and what to tell beside that.
    ///
    /// An event with a virtual time (only OpenStation's mock controller
    /// with a controller behind it sends one, R20) moves
    /// [`ControllerState::virtual_time_s`] to it. A change of that time
    /// alone is not a change of the state: it is told with the next real
    /// change, and a signal carries its own time.
    fn take(&mut self, kind: EventKind, vtime: Option<f64>) -> (bool, Option<ControllerEvent>) {
        if vtime.is_some() {
            self.state.virtual_time_s = vtime;
        }
        let before = self.state.clone();
        let mut tell = None;
        match kind {
            EventKind::Exec(exec) => {
                let running = exec == ExecState::Running;
                let was_running = self.state.exec == controller_api::ExecState::Running;
                if running && !was_running {
                    self.state.exec = controller_api::ExecState::Running;
                    self.state.cause = None;
                } else if !running && was_running {
                    self.state.exec = controller_api::ExecState::Stopped;
                    // A real controller does not say why it stopped. The
                    // cause is known only for a stop asked for here.
                    self.state.cause = self.stopping.take();
                    self.started = false;
                }
            }
            EventKind::Ctrl(ctrlstate) => {
                self.state.motors_on = ctrlstate == CtrlState::MotorOn;
                self.panel.ctrlstate = ctrlstate;
            }
            EventKind::OpMode(mode) => {
                self.state.operating_mode = operating_mode(&mode);
                self.panel.opmode = mode;
            }
            EventKind::Speed(pct) => {
                self.state.speed_override_pct = pct;
                self.panel.speed_ratio = pct;
            }
            EventKind::ProgramPointer(pointer) => {
                self.state.program_pointer = Some(pointer_pos(&pointer));
            }
            EventKind::Signal { path, lvalue } => {
                let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                tell = Some(match lvalue.trim().parse::<f64>() {
                    Ok(value) if value.is_finite() => ControllerEvent::Signal {
                        name,
                        value,
                        virtual_time_s: vtime,
                    },
                    _ => ControllerEvent::Message {
                        error: true,
                        text: format!(
                            "Signal {name} changed to \"{}\", which is not a number.",
                            lvalue.trim()
                        ),
                    },
                });
            }
            EventKind::Log(message) => {
                let text = match (&message.title, message.code) {
                    (Some(title), Some(code)) => format!("{code}: {title}"),
                    (Some(title), None) => title.clone(),
                    (None, Some(code)) => format!("Event log message {code}"),
                    (None, None) => format!("Event log message number {}", message.seq),
                };
                tell = Some(ControllerEvent::Message {
                    error: message.kind == ElogKind::Error,
                    text,
                });
            }
            EventKind::Lost(text) => tell = Some(ControllerEvent::Message { error: true, text }),
            EventKind::Polling => {
                tell = Some(ControllerEvent::Message {
                    error: false,
                    text: "The controller's state is now read twice a second, because its event \
                           stream is not available. Signal changes are not shown meanwhile."
                        .to_string(),
                });
            }
        }
        (self.state != before, tell)
    }

    /// What has no event: the motion pointer and the sampled axes, from
    /// the link's snapshot. Whether the state changed.
    fn take_samples(&mut self, snapshot: &Snapshot) -> bool {
        let before = self.state.clone();
        self.state.motion_pointer = snapshot.motion_pointer.as_ref().map(pointer_pos);
        if snapshot.joints.is_some() {
            self.state.joints_deg = snapshot.joints;
        }
        self.state != before
    }
}

impl RobotController for RwsController {
    fn identity(&self) -> ControllerIdentity {
        ControllerIdentity {
            name: self.hello.identity.name.clone(),
            kind: ControllerKind::Real,
            robotware: Some(self.hello.system.rwversion.clone()),
            task: self.task.clone(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            steps: Vec::new(),
            pp_to_cursor: false,
            pp_to_routine: true,
            motion_pointer: true,
            override_in_manual: false,
            watch_locals: false,
            watch_subscribe: false,
            execution_log: false,
            // A real controller sends no time. OpenStation's mock with a
            // controller behind it does (R20): from its first timed event
            // on, the state has a virtual time.
            virtual_time: self.state.virtual_time_s.is_some(),
            motors: true,
            set_operating_mode: false,
            set_signals: true,
            read_signals: true,
            run_forever: true,
        }
    }

    fn load(&mut self, program: &ProgramSource) -> controller_api::Result<LoadReport> {
        self.load_with(program, &[], true, &AtomicBool::new(false))
    }

    fn pp_to_main(&mut self) -> controller_api::Result<()> {
        self.ask(Ask::PpMain)?;
        Ok(())
    }

    fn pp_to_routine(&mut self, module: Option<&str>, routine: &str) -> controller_api::Result<()> {
        let module = match module {
            Some(module) => module.to_string(),
            None => {
                let holders: Vec<&str> = self
                    .program
                    .iter()
                    .filter(|module| declares_proc(&module.text, routine))
                    .map(|module| module.name.as_str())
                    .collect();
                match holders.as_slice() {
                    [one] => (*one).to_string(),
                    [] => {
                        return Err(ControllerError::new(
                            ErrorKind::NotFound,
                            format!(
                                "Routine {routine} is in none of the modules OpenStation loaded \
                                 on this controller. Name the module that holds it."
                            ),
                        ));
                    }
                    several => {
                        return Err(ControllerError::new(
                            ErrorKind::NotFound,
                            format!(
                                "Routine {routine} is in more than one module ({}). Name the \
                                 module.",
                                several.join(", ")
                            ),
                        ));
                    }
                }
            }
        };
        self.ask(Ask::PpRoutine {
            task: self.task.clone(),
            module,
            routine: routine.to_string(),
        })?;
        Ok(())
    }

    fn pp_to_cursor(&mut self, _routine: &str, _at: &SourcePos) -> controller_api::Result<()> {
        Err(unsupported(
            "OpenStation does not set the program pointer to a line on a real controller. Set \
             it to main or to a routine, or use the FlexPendant.",
        ))
    }

    fn start(&mut self, mode: StartMode, run_mode: RunMode) -> controller_api::Result<()> {
        if let StartMode::Step(_) = mode {
            return Err(unsupported(
                "OpenStation does not step a program on a real controller in this version. \
                 Step it at the FlexPendant.",
            ));
        }
        let cycle = match run_mode {
            RunMode::Once => Cycle::Once,
            RunMode::Forever => Cycle::Forever,
        };
        self.ask(Ask::Start(cycle))?;
        self.state.run_mode = run_mode;
        self.stopping = None;
        self.started = true;
        Ok(())
    }

    fn stop(&mut self, mode: controller_api::StopMode) -> controller_api::Result<()> {
        let (wire, cause) = match mode {
            controller_api::StopMode::Stop => (StopMode::Stop, StopCause::User),
            controller_api::StopMode::Quick => (StopMode::Quick, StopCause::User),
            controller_api::StopMode::Instruction => (StopMode::Instruction, StopCause::User),
            controller_api::StopMode::Cycle => (StopMode::Cycle, StopCause::Cycle),
        };
        // Whether there is a run this stop can be the cause of: one the
        // link has heard of (its snapshot is ahead of the events `update`
        // has taken), or one begun here that has not been seen to end. A
        // stop sent while nothing runs is the cause of nothing: kept, it
        // would be shown for a later run that somebody else started and
        // that ended by itself.
        let running = self.link.snapshot().exec == Some(ExecState::Running) || self.started;
        self.link.stop_now(wire, self.link.timeout())?;
        if running {
            self.stopping = Some(cause);
        }
        Ok(())
    }

    fn set_speed_override(&mut self, pct: u8) -> controller_api::Result<()> {
        self.ask(Ask::Speed(pct))?;
        Ok(())
    }

    fn set_motors(&mut self, on: bool) -> controller_api::Result<()> {
        self.ask(Ask::Motors(on))?;
        Ok(())
    }

    fn set_operating_mode(&mut self, _mode: OperatingMode) -> controller_api::Result<()> {
        Err(unsupported(
            "The operating mode is the controller's key switch: change it at the controller.",
        ))
    }

    fn set_signal(&mut self, name: &str, value: f64) -> controller_api::Result<()> {
        if !self.places.contains_key(name) {
            self.read_signals()?;
        }
        let (path, kind) = match self.places.get(name).map(Vec::as_slice) {
            Some([one]) => one.clone(),
            Some([]) | None => {
                return Err(ControllerError::new(
                    ErrorKind::NotFound,
                    format!("The controller has no signal named {name}."),
                ));
            }
            Some(several) => {
                let places: Vec<&str> = several.iter().map(|(path, _)| path.as_str()).collect();
                return Err(ControllerError::new(
                    ErrorKind::NotFound,
                    format!(
                        "The controller has more than one signal named {name} ({}). OpenStation \
                         writes a signal only when its name is unique.",
                        places.join(", ")
                    ),
                ));
            }
        };
        let whole = matches!(
            kind,
            SignalKind::Do | SignalKind::Di | SignalKind::Go | SignalKind::Gi
        );
        if !value.is_finite() || (whole && (value.fract() != 0.0 || value < 0.0)) {
            return Err(ControllerError::new(
                ErrorKind::Refused,
                format!(
                    "Not sent: {value} is not a value for signal {name} ({kind}). A digital or \
                     group signal takes a whole number, an analog signal a number."
                ),
            ));
        }
        self.ask(Ask::SetSignal {
            path,
            value: format!("{value}"),
        })?;
        Ok(())
    }

    fn signals(&mut self) -> controller_api::Result<Vec<SignalState>> {
        let mut states = Vec::new();
        for signal in self.read_signals()? {
            let value = signal
                .lvalue
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(|| {
                    RwsError::Protocol(format!(
                        "signal {} has the value \"{}\", which is not a number.",
                        signal.path,
                        signal.lvalue.trim()
                    ))
                })?;
            states.push(SignalState {
                name: signal.name,
                kind: signal.kind.as_wire().to_string(),
                value,
            });
        }
        states.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(states)
    }

    fn watch(&mut self, _symbols: &[SymbolRef]) -> controller_api::Result<Vec<WatchValue>> {
        Err(unsupported(
            "OpenStation does not read program data from a real controller in this version.",
        ))
    }

    fn state(&self) -> ControllerState {
        self.state.clone()
    }

    fn update(&mut self, _elapsed: Duration) -> controller_api::Result<Vec<ControllerEvent>> {
        let mut events = Vec::new();
        while let Some(event) = self.link.try_event() {
            let (changed, tell) = self.take(event.kind, event.vtime);
            if changed {
                events.push(ControllerEvent::State(self.state.clone()));
            }
            events.extend(tell);
        }
        if self.take_samples(&self.link.snapshot()) {
            events.push(ControllerEvent::State(self.state.clone()));
        }
        Ok(events)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::digest::Secret;
    use crate::http::{TcpTransport, Transport};
    use crate::mock::{ElogRow, Fault, MockController, MockOptions};
    use controller_api::StepMode;
    use std::sync::Arc;
    use std::time::Instant;

    const STATION: &str = "MODULE Station\n  PROC main()\n    MoveJ p10, v1000, z50, tool0;\n    \
        MoveL p20, v1000, z50, tool0;\n  ENDPROC\n  PROC other()\n    Stop;\n  \
        ENDPROC\nENDMODULE\n";

    fn factory(mock: &MockController) -> TransportFactory {
        let port = mock.port();
        Arc::new(move || Box::new(TcpTransport::new("127.0.0.1", port)) as Box<dyn Transport>)
    }

    fn connect(mock: &MockController) -> RwsController {
        let config = Config::new(
            format!("127.0.0.1:{}", mock.port()),
            "Default User",
            Secret::new("robotics"),
        );
        RwsController::connect(config, factory(mock)).unwrap()
    }

    fn station() -> ProgramSource {
        ProgramSource {
            task: "T_ROB1".to_string(),
            modules: vec![ModuleSource {
                name: "Station".to_string(),
                text: STATION.to_string(),
            }],
        }
    }

    /// Calls `update` until `done` says so, and returns every event seen.
    fn until(
        controller: &mut RwsController,
        what: &str,
        mut done: impl FnMut(&RwsController, &[ControllerEvent]) -> bool,
    ) -> Vec<ControllerEvent> {
        let started = Instant::now();
        let mut seen = Vec::new();
        loop {
            seen.extend(controller.update(Duration::from_millis(10)).unwrap());
            if done(controller, &seen) {
                return seen;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "never happened: {what}; seen {seen:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn count(mock: &MockController, line: &str) -> usize {
        mock.log().iter().filter(|l| *l == line).count()
    }

    /// Each call of the trait against the mock: what it sends, what the
    /// state shows afterwards, and what a real controller does not offer.
    #[test]
    fn controller_trait_maps() {
        let mock = MockController::start(MockOptions {
            run_ms: 60_000,
            ..MockOptions::default()
        })
        .unwrap();
        // A second signal list page and a name that sorts before `di1`.
        mock.add_signal("Local", "DRV_1", "aux", "GO", "5");
        mock.add_signal("Local", "DRV_1", "level", "AO", "2.5");
        let mut controller = connect(&mock);

        // identity(): from the first answers, and always a real controller.
        assert_eq!(
            controller.identity(),
            ControllerIdentity {
                name: "OpenStation-Mock".to_string(),
                kind: ControllerKind::Real,
                robotware: Some("6.10.0100".to_string()),
                task: "T_ROB1".to_string(),
            }
        );

        // capabilities(): exactly the brief's table.
        assert_eq!(
            controller.capabilities(),
            Capabilities {
                steps: vec![],
                pp_to_cursor: false,
                pp_to_routine: true,
                motion_pointer: true,
                override_in_manual: false,
                watch_locals: false,
                watch_subscribe: false,
                execution_log: false,
                virtual_time: false,
                motors: true,
                set_operating_mode: false,
                set_signals: true,
                read_signals: true,
                run_forever: true,
            }
        );

        // state(): the panel and the execution state at the start; nothing
        // loaded, no virtual time.
        let state = controller.state();
        assert_eq!(state.exec, controller_api::ExecState::Stopped);
        assert_eq!(state.cause, None);
        assert_eq!(state.operating_mode, OperatingMode::Auto);
        assert!(state.motors_on);
        assert_eq!(state.speed_override_pct, 100);
        assert!(!state.loaded);
        assert_eq!(state.program_pointer, None);
        assert_eq!(state.virtual_time_s, None);

        // load(): the file as Latin-1 bytes, the load under mastership,
        // and the task's module list as the report (the mock's task has
        // two system modules of its own).
        let report = controller.load(&station()).unwrap();
        assert_eq!(report.modules, ["user", "BASE", "Station"]);
        assert_eq!(report.diagnostics, Vec::<String>::new());
        assert_eq!(mock.files()["$home/Station.mod"], STATION.as_bytes());
        assert_eq!(mock.loaded("T_ROB1"), ["Station"]);
        let load = mock
            .exchanges()
            .into_iter()
            .find(|e| e.target == "/rw/rapid/tasks/T_ROB1?action=loadmod")
            .unwrap();
        assert_eq!(load.field("modulepath"), Some("$HOME/Station.mod"));
        assert_eq!(load.field("replace"), Some("true"));
        assert!(!mock.mastership_held("rapid"));
        assert!(controller.state().loaded);
        // It does not move the program pointer by itself.
        assert_eq!(
            count(&mock, "POST /rw/rapid/execution?action=resetpp 204"),
            0
        );

        // pp_to_main(): resetpp; the pointer arrives as an event.
        controller.pp_to_main().unwrap();
        assert_eq!(
            count(&mock, "POST /rw/rapid/execution?action=resetpp 204"),
            1
        );
        until(&mut controller, "the pointer is at main", |c, _| {
            c.state().program_pointer.is_some()
        });
        let at_main = controller.state().program_pointer.unwrap();
        assert_eq!(
            (at_main.module.as_str(), at_main.routine.as_str()),
            ("Station", "main")
        );
        assert_eq!(at_main.begin.0, 3, "main's first instruction is line 3");

        // pp_to_routine(): the module is found in the loaded program when
        // it is not named, and asked for when the routine is unknown.
        controller.pp_to_routine(None, "other").unwrap();
        let set = mock
            .exchanges()
            .into_iter()
            .rev()
            .find(|e| e.target == "/rw/rapid/tasks/T_ROB1/pcp?action=set-pp-routine")
            .unwrap();
        assert_eq!(set.field("module"), Some("Station"));
        assert_eq!(set.field("routine"), Some("other"));
        let unknown = controller.pp_to_routine(None, "nowhere").unwrap_err();
        assert_eq!(unknown.kind, ErrorKind::NotFound);
        assert_eq!(
            unknown.message,
            "Routine nowhere is in none of the modules OpenStation loaded on this controller. \
             Name the module that holds it."
        );
        controller.pp_to_routine(Some("Station"), "main").unwrap();

        // pp_to_cursor(), start(Step), set_operating_mode() and watch():
        // not offered, and nothing is sent.
        let sent = mock.log().len();
        let at = SourcePos {
            module: "Station".to_string(),
            line: 4,
            column: 5,
        };
        assert_eq!(
            controller.pp_to_cursor("main", &at).unwrap_err().kind,
            ErrorKind::Unsupported
        );
        let step = controller
            .start(StartMode::Step(StepMode::Into), RunMode::Once)
            .unwrap_err();
        assert_eq!(step.kind, ErrorKind::Unsupported);
        assert_eq!(
            step.message,
            "OpenStation does not step a program on a real controller in this version. Step it \
             at the FlexPendant."
        );
        let mode = controller
            .set_operating_mode(OperatingMode::ManualReduced)
            .unwrap_err();
        assert_eq!(mode.kind, ErrorKind::Unsupported);
        assert_eq!(
            mode.message,
            "The operating mode is the controller's key switch: change it at the controller."
        );
        assert_eq!(
            controller
                .watch(&[SymbolRef::named("reg1")])
                .unwrap_err()
                .kind,
            ErrorKind::Unsupported
        );
        let asked_meanwhile: Vec<String> = mock.log()[sent..]
            .iter()
            .filter(|line| line.starts_with("POST"))
            .cloned()
            .collect();
        assert_eq!(asked_meanwhile, Vec::<String>::new());

        // set_speed_override(): setspeedratio; the state follows.
        controller.set_speed_override(40).unwrap();
        assert_eq!(mock.speed_ratio(), 40);
        until(&mut controller, "the speed is 40", |c, _| {
            c.state().speed_override_pct == 40
        });
        assert_eq!(controller.panel().speed_ratio, 40);

        // set_motors(): setctrlstate; and a start with the motors off is
        // refused by OpenStation before anything is sent.
        controller.set_motors(false).unwrap();
        until(&mut controller, "the motors are off", |c, _| {
            !c.state().motors_on
        });
        let refused = controller
            .start(StartMode::Continue, RunMode::Once)
            .unwrap_err();
        assert_eq!(refused.kind, ErrorKind::InvalidState);
        assert_eq!(
            refused.message,
            "Start refused: the motors are off (motoroff). Turn the motors on first."
        );
        assert_eq!(refused.controller_text, None);
        controller.set_motors(true).unwrap();
        until(&mut controller, "the motors are on", |c, _| {
            c.state().motors_on
        });

        // The speed cap: a start above it is refused, at it it goes out.
        controller.set_speed_cap(Some(30));
        let capped = controller
            .start(StartMode::Continue, RunMode::Once)
            .unwrap_err();
        assert_eq!(
            capped.message,
            "Not sent: the speed is 40 %, above the 30 % set as this controller's limit in \
             OpenStation. Lower the speed to 30 % or less, then start again."
        );
        assert_eq!(count(&mock, "POST /rw/rapid/execution?action=start 204"), 0);
        controller.set_speed_cap(Some(40));

        // start(Continue, Forever): the six documented fields.
        controller
            .start(StartMode::Continue, RunMode::Forever)
            .unwrap();
        let start = mock
            .exchanges()
            .into_iter()
            .find(|e| e.target == "/rw/rapid/execution?action=start")
            .unwrap();
        let fields: Vec<(&str, &str)> = start
            .form
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            fields,
            [
                ("regain", "continue"),
                ("execmode", "continue"),
                ("cycle", "forever"),
                ("condition", "none"),
                ("stopatbp", "disabled"),
                ("alltaskbytsp", "false"),
            ]
        );
        let seen = until(&mut controller, "the program runs", |c, _| {
            c.state().exec == controller_api::ExecState::Running
        });
        assert!(
            seen.iter().any(|event| matches!(
                event,
                ControllerEvent::State(state) if state.exec == controller_api::ExecState::Running
            )),
            "a State event carries the change: {seen:?}"
        );
        assert_eq!(controller.state().run_mode, RunMode::Forever);
        assert_eq!(controller.state().cause, None);

        // stop(Cycle): stopmode=cycle on the stop's own connection; the
        // cause of the stop is the one the trait gives that mode.
        controller.stop(controller_api::StopMode::Cycle).unwrap();
        let stop = mock
            .exchanges()
            .into_iter()
            .find(|e| e.target == "/rw/rapid/execution?action=stop")
            .unwrap();
        assert_eq!(stop.field("stopmode"), Some("cycle"));
        assert_ne!(
            stop.connection, start.connection,
            "a stop has its own connection"
        );
        until(&mut controller, "the program stopped", |c, _| {
            c.state().exec == controller_api::ExecState::Stopped
        });
        assert_eq!(controller.state().cause, Some(StopCause::Cycle));
        // The other three modes, by their words.
        controller
            .start(StartMode::Continue, RunMode::Once)
            .unwrap();
        until(&mut controller, "it runs again", |c, _| {
            c.state().exec == controller_api::ExecState::Running
        });
        for (mode, word) in [
            (controller_api::StopMode::Instruction, "instr"),
            (controller_api::StopMode::Quick, "qstop"),
            (controller_api::StopMode::Stop, "stop"),
        ] {
            controller.stop(mode).unwrap();
            let last = mock
                .exchanges()
                .into_iter()
                .rev()
                .find(|e| e.target == "/rw/rapid/execution?action=stop")
                .unwrap();
            assert_eq!(last.field("stopmode"), Some(word));
        }
        until(&mut controller, "it stopped again", |c, _| {
            c.state().exec == controller_api::ExecState::Stopped
        });
        assert_eq!(controller.state().cause, Some(StopCause::User));

        // signals(): every page of the list (the mock's pages hold 200),
        // sorted by name, whatever order the controller lists them in.
        for number in 0..205 {
            mock.add_signal("Local", "DRV_2", &format!("p{number:03}"), "DI", "1");
        }
        let signals = controller.signals().unwrap();
        assert_eq!(signals.len(), 209);
        assert!(
            mock.log()
                .iter()
                .any(|line| line.starts_with("GET /rw/iosystem/signals?start=200")),
            "the second page was asked for"
        );
        let names: Vec<(&str, &str, f64)> = signals
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str(), s.value))
            .collect();
        assert_eq!(
            names[..5],
            [
                ("aux", "GO", 5.0),
                ("di1", "DI", 0.0),
                ("do1", "DO", 0.0),
                ("level", "AO", 2.5),
                ("p000", "DI", 1.0),
            ]
        );
        assert_eq!(names[208], ("p204", "DI", 1.0));
        assert!(names.windows(2).all(|pair| pair[0].0 <= pair[1].0));

        // set_signal(): the place from the list, a whole number for a
        // digital or group signal, and a refusal for a name it has not.
        controller.set_signal("do1", 1.0).unwrap();
        assert_eq!(mock.signal("Virtual1/Board1/do1").as_deref(), Some("1"));
        controller.set_signal("level", 7.25).unwrap();
        assert_eq!(mock.signal("Local/DRV_1/level").as_deref(), Some("7.25"));
        let half = controller.set_signal("aux", 0.5).unwrap_err();
        assert_eq!(
            half.message,
            "Not sent: 0.5 is not a value for signal aux (GO). A digital or group signal takes \
             a whole number, an analog signal a number."
        );
        assert_eq!(mock.signal("Local/DRV_1/aux").as_deref(), Some("5"));
        let missing = controller.set_signal("nothere", 1.0).unwrap_err();
        assert_eq!(missing.kind, ErrorKind::NotFound);
        assert_eq!(
            missing.message,
            "The controller has no signal named nothere."
        );

        // A followed signal's change is a Signal event, named by the last
        // part of its place, without a virtual time.
        assert_eq!(
            controller
                .watch_signals(&["Virtual1/Board1/do1".to_string()])
                .unwrap(),
            0
        );
        controller.set_signal("do1", 0.0).unwrap();
        let do1 = |value: f64| ControllerEvent::Signal {
            name: "do1".to_string(),
            value,
            virtual_time_s: None,
        };
        let seen = until(&mut controller, "the signal event", |_, seen| {
            seen.contains(&do1(0.0))
        });
        // The value at the time of the subscription comes first, then the
        // change.
        let signals: Vec<&ControllerEvent> = seen
            .iter()
            .filter(|e| matches!(e, ControllerEvent::Signal { .. }))
            .collect();
        assert_eq!(signals, [&do1(1.0), &do1(0.0)]);

        // update(): a new message of the event log is a Message; an error
        // message is marked as one.
        mock.push_elog(
            0,
            ElogRow {
                msgtype: 3,
                code: 10_125,
                src_name: "MC0".to_string(),
                tstamp: "2026-01-01 T 10:00:00".to_string(),
                title: "Program stopped".to_string(),
                desc: "The task has stopped.".to_string(),
            },
        );
        let seen = until(&mut controller, "the event log message", |_, seen| {
            seen.iter()
                .any(|e| matches!(e, ControllerEvent::Message { .. }))
        });
        assert!(
            seen.contains(&ControllerEvent::Message {
                error: true,
                text: "10125: Program stopped".to_string(),
            }),
            "{seen:?}"
        );

        // The RWS-only calls.
        assert_eq!(controller.tasks().unwrap()[0].name, "T_ROB1");
        assert_eq!(controller.modules().unwrap()[2].name, "Station");
        assert_eq!(controller.signal_list(Some("drv_1")).unwrap().len(), 2);
        assert_eq!(controller.event_log(None).unwrap().len(), 1);
        assert_eq!(
            controller.base_frame().unwrap_err().to_string(),
            "Not sent: no mechanical unit is named for this controller, so OpenStation cannot \
             ask for a base frame. Name the robot's mechanical unit first."
        );
        controller.set_mechunit(Some("ROB_1".to_string()));
        mock.set_base_frame([1.0, 2.0, 3.0, 1.0, 0.0, 0.0, 0.0]);
        assert_eq!(controller.base_frame().unwrap().z, 3.0);

        // A refusal of the controller keeps its words apart, with the name
        // of its return code, and the client's whole sentence as message.
        mock.set_panel("MANR", "motoron");
        let refused = controller.set_speed_override(10).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::InvalidState);
        assert!(
            refused.message.starts_with(
                "The controller refused to set the speed ratio to 10 % (HTTP 403): \
                 SYS_CTRL_E_MODE_REJECT (-1073445860):"
            ),
            "{}",
            refused.message
        );
        let said = refused.controller_text.unwrap();
        assert!(said.ends_with("(SYS_CTRL_E_MODE_REJECT)"), "{said}");
        // In a manual mode a start and a routine pointer are refused here.
        until(&mut controller, "manual mode is seen", |c, _| {
            c.state().operating_mode == OperatingMode::ManualReduced
        });
        let manual = controller
            .start(StartMode::Continue, RunMode::Once)
            .unwrap_err();
        assert_eq!(
            manual.message,
            "Start refused: the controller is in MANR (manual). OpenStation starts a real \
             controller only in automatic mode."
        );
        let routine = controller
            .pp_to_routine(Some("Station"), "main")
            .unwrap_err();
        assert_eq!(
            routine.message,
            "Not sent: the program pointer can be set to a routine only in automatic mode, and \
             the controller is in MANR (manual). Switch the controller to automatic, or set the \
             program pointer on the FlexPendant."
        );

        // disconnect(): the session ends.
        controller.disconnect().unwrap();
        assert_eq!(mock.sessions(), 0);
        assert_eq!(
            mock.log().last().map(String::as_str),
            Some("GET /logout 204")
        );
    }

    /// A program with a character the controller cannot store is refused
    /// with its place before anything is sent, and a release the
    /// controller refuses after a load that worked is a warning in the
    /// report, not an error.
    #[test]
    fn load_refuses_what_is_not_latin1_and_passes_a_refused_release_on() {
        assert_eq!(
            encode_latin1("a\u{e9}\r\nb").unwrap(),
            [b'a', 0xe9, b'\r', b'\n', b'b']
        );
        assert_eq!(
            encode_latin1("MODULE M\n  ! caf\u{e9} \u{20ac}5\nENDMODULE"),
            Err(RwsError::NotAllowed {
                reason: NotAllowed::NotLatin1 { line: 2, col: 10 }
            })
        );

        let mock = MockController::start(MockOptions::default()).unwrap();
        let mut controller = connect(&mock);
        let sent = mock.log().len();
        let mut bad = station();
        bad.modules[0].text = "MODULE Station\n  ! 5 \u{20ac}\nENDMODULE\n".to_string();
        let error = controller.load(&bad).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Program);
        assert_eq!(
            error.message,
            "Upload refused: line 2, column 7 has a character outside ISO Latin-1, which the \
             controller cannot store. Replace it and send the program again."
        );
        assert!(
            !mock.log()[sent..]
                .iter()
                .any(|line| line.starts_with("PUT")),
            "nothing was uploaded"
        );

        mock.inject(Fault::RefuseRelease);
        let report = controller.load(&station()).unwrap();
        assert_eq!(report.modules, ["user", "BASE", "Station"]);
        assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
        assert!(
            report.diagnostics[0].starts_with(
                "Module Station is loaded, but the controller did not take back the write \
                 access (mastership) OpenStation held for the load: The controller refused to \
                 release mastership (HTTP 403): SYS_CTRL_E_MODE_REJECT (-1073445860):"
            ),
            "{}",
            report.diagnostics[0]
        );
        assert!(report.diagnostics[0].ends_with("It ends when OpenStation disconnects."));
        assert!(mock.mastership_held("rapid"));
        // At the end the release is tried once more, then the logout ends
        // the session and what it held.
        mock.clear_faults();
        controller.disconnect().unwrap();
        let log = mock.log();
        let again = log
            .iter()
            .rposition(|line| line == "POST /rw/mastership/rapid?action=release 204")
            .expect("the release was tried again");
        assert!(again > log.len() - 4, "{log:#?}");
        assert!(!mock.mastership_held("rapid"));
    }

    /// The files of a transfer package go out byte for byte, in order,
    /// each named by its own MODULE line, and the unload list is applied
    /// before the first load only.
    #[test]
    fn load_files_sends_bytes_as_given_in_order() {
        let mock = MockController::start(MockOptions::default()).unwrap();
        let mut controller = connect(&mock);
        controller.load(&station()).unwrap();
        let first = b"MODULE Alpha\r\n  PROC main()\r\n    Stop;\r\n  ENDPROC\r\nENDMODULE\r\n";
        let second =
            b"%%%\r\n  VERSION:1\r\n%%%\r\nmodule Beta(SYSMODULE)\r\n  ! caf\xe9\r\nENDMODULE\r\n";
        let report = controller
            .load_files(
                "T_ROB1",
                &[
                    ("a_file.mod".to_string(), first.to_vec()),
                    ("b_file.sys".to_string(), second.to_vec()),
                ],
                &["Station".to_string()],
                true,
                &AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!(report.modules, ["user", "BASE", "Alpha", "Beta"]);
        assert_eq!(mock.files()["$home/a_file.mod"], first);
        assert_eq!(mock.files()["$home/b_file.sys"], second);
        let log = mock.log();
        let at = |line: &str| {
            log.iter()
                .rposition(|l| l == line)
                .unwrap_or_else(|| panic!("no {line} in {log:#?}"))
        };
        let unloads = log
            .iter()
            .filter(|l| l.starts_with("POST /rw/rapid/tasks/T_ROB1?action=unloadmod"))
            .count();
        assert_eq!(
            unloads, 1,
            "Station is unloaded once, before the first load"
        );
        assert!(
            at("PUT /fileservice/$home/a_file.mod 201")
                < at("PUT /fileservice/$home/b_file.sys 201")
        );
        assert!(
            at("POST /rw/rapid/tasks/T_ROB1?action=unloadmod 204")
                < at("PUT /fileservice/$home/b_file.sys 201")
        );
        // A file name the client does not send ends the walk before it.
        let error = controller
            .load_files(
                "T_ROB1",
                &[("../evil.mod".to_string(), b"no module line".to_vec())],
                &[],
                true,
                &AtomicBool::new(false),
            )
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Refused);
        assert!(error.message.starts_with("Not sent:"), "{}", error.message);
        controller.disconnect().unwrap();
    }

    /// In a manual mode a load waits for the person at the FlexPendant.
    /// The caller's cancel flag ends the wait: the request for access is
    /// withdrawn, nothing is loaded, and the error says it was cancelled.
    #[test]
    fn a_load_that_waits_for_the_flexpendant_can_be_cancelled() {
        let mock = MockController::start(MockOptions {
            opmode: "MANR",
            rmmp: crate::mock::RmmpScript::NeverAnswer,
            ..MockOptions::default()
        })
        .unwrap();
        let mut controller = connect(&mock);
        assert_eq!(
            controller.state().operating_mode,
            OperatingMode::ManualReduced
        );
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let error = std::thread::scope(|scope| {
            scope.spawn(|| {
                while count(&mock, "GET /users/rmmp/poll 200") == 0 {
                    assert!(started.elapsed() < Duration::from_secs(20));
                    std::thread::sleep(Duration::from_millis(5));
                }
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            });
            controller
                .load_with(&station(), &[], true, &cancel)
                .unwrap_err()
        });
        assert_eq!(error.kind, ErrorKind::Refused);
        assert_eq!(error.message, "Cancelled before the controller finished.");
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "the cancel took {:?}",
            started.elapsed()
        );
        assert_eq!(count(&mock, "POST /users/rmmp?action=cancel 204"), 1);
        assert!(mock.loaded("T_ROB1").is_empty());
        assert!(!mock.log().iter().any(|line| line.contains("mastership")));
        assert!(!controller.state().loaded);
        controller.disconnect().unwrap();
    }

    /// The cause of a stop is the stop asked for here only when there was
    /// a run for it to end. A stop sent while nothing runs is the cause of
    /// nothing: a later run that somebody else starts and that ends by
    /// itself has no cause. A run begun here and stopped here has its
    /// cause, also when the stop is asked for before the start was seen.
    #[test]
    fn a_stop_while_nothing_runs_is_not_the_cause_of_a_later_stop() {
        let ran = |seen: &[ControllerEvent]| {
            seen.iter().any(|event| {
                matches!(
                    event,
                    ControllerEvent::State(state)
                        if state.exec == controller_api::ExecState::Running
                )
            })
        };
        let stopped = |c: &RwsController| c.state().exec == controller_api::ExecState::Stopped;

        let mock = MockController::start(MockOptions {
            run_ms: 300,
            ..MockOptions::default()
        })
        .unwrap();
        let mut controller = connect(&mock);
        controller.load(&station()).unwrap();
        controller.pp_to_main().unwrap();
        controller.stop(controller_api::StopMode::Stop).unwrap();
        assert_eq!(
            count(&mock, "POST /rw/rapid/execution?action=stop 204"),
            1,
            "the stop is sent all the same"
        );
        // Somebody else starts the program (here: the link, past this
        // value, as the FlexPendant would), and it ends by itself.
        controller
            .link()
            .ask(Ask::Start(Cycle::Once), Duration::from_secs(10))
            .unwrap();
        until(&mut controller, "the other run ends", |c, seen| {
            ran(seen) && stopped(c)
        });
        assert_eq!(controller.state().cause, None);
        controller.disconnect().unwrap();

        let mock = MockController::start(MockOptions {
            run_ms: 60_000,
            ..MockOptions::default()
        })
        .unwrap();
        let mut controller = connect(&mock);
        controller.load(&station()).unwrap();
        controller.pp_to_main().unwrap();
        controller
            .start(StartMode::Continue, RunMode::Once)
            .unwrap();
        // No `update` in between: the start has not been seen yet.
        controller.stop(controller_api::StopMode::Stop).unwrap();
        until(&mut controller, "the run begun here ends", |c, seen| {
            ran(seen) && stopped(c)
        });
        assert_eq!(controller.state().cause, Some(StopCause::User));
        controller.disconnect().unwrap();
    }

    /// What has no event is sampled while a watched program runs: the
    /// motion pointer, and the axes of the mechanical unit that was named.
    /// Without a unit the axes are not asked for.
    #[test]
    fn a_running_program_is_sampled_for_its_axes_and_motion_pointer() {
        let mock = MockController::start(MockOptions {
            run_ms: 60_000,
            ..MockOptions::default()
        })
        .unwrap();
        let pose = [10.0, -20.5, 30.0, 0.0, 45.0, 90.0];
        mock.set_joints(pose);
        let config = Config::new(
            format!("127.0.0.1:{}", mock.port()),
            "Default User",
            Secret::new("robotics"),
        );
        let mut controller = RwsController::connect_with(
            config,
            factory(&mock),
            LinkOptions::default().with_mechunit("ROB_1"),
        )
        .unwrap();
        controller.load(&station()).unwrap();
        controller.pp_to_main().unwrap();
        // Stopped: nothing is sampled.
        std::thread::sleep(Duration::from_millis(300));
        controller.update(Duration::ZERO).unwrap();
        assert_eq!(controller.state().joints_deg, None);
        assert_eq!(
            count(
                &mock,
                "GET /rw/motionsystem/mechunits/ROB_1/jointtarget 200"
            ),
            0
        );

        controller
            .start(StartMode::Continue, RunMode::Once)
            .unwrap();
        let seen = until(&mut controller, "the axes are sampled", |c, _| {
            c.state().joints_deg == Some(pose) && c.state().motion_pointer.is_some()
        });
        assert!(
            seen.iter().any(|event| matches!(
                event,
                ControllerEvent::State(state) if state.joints_deg == Some(pose)
            )),
            "a State event carries the sample"
        );
        let motion = controller.state().motion_pointer.unwrap();
        assert_eq!(
            (motion.module.as_str(), motion.routine.as_str()),
            ("Station", "main")
        );
        controller.stop(controller_api::StopMode::Stop).unwrap();
        controller.disconnect().unwrap();

        // No unit named: the axes are never asked for.
        let mock = MockController::start(MockOptions {
            run_ms: 60_000,
            ..MockOptions::default()
        })
        .unwrap();
        let mut controller = connect(&mock);
        controller.load(&station()).unwrap();
        controller.pp_to_main().unwrap();
        controller
            .start(StartMode::Continue, RunMode::Once)
            .unwrap();
        until(&mut controller, "the motion pointer is sampled", |c, _| {
            c.state().motion_pointer.is_some()
        });
        assert_eq!(controller.state().joints_deg, None);
        assert!(
            !mock.log().iter().any(|line| line.contains("jointtarget")),
            "no unit, no request"
        );
        controller.stop(controller_api::StopMode::Stop).unwrap();
        controller.disconnect().unwrap();
    }

    #[test]
    fn module_and_routine_names_are_found_by_their_lines() {
        assert_eq!(
            module_name_of(b"MODULE Station\n"),
            Some("Station".to_string())
        );
        assert_eq!(
            module_name_of(b"%%%\n VERSION:1\n%%%\n\n  module Sys_1(SYSMODULE, NOSTEPIN)\n"),
            Some("Sys_1".to_string())
        );
        assert_eq!(module_name_of(b"! MODULE Hidden\nENDMODULE\n"), None);
        assert_eq!(module_name_of(b"MODULES x\n"), None);
        assert!(declares_proc(STATION, "main"));
        assert!(declares_proc(STATION, "OTHER"));
        assert!(declares_proc("  local proc helper()\n", "Helper"));
        assert!(!declares_proc(STATION, "mai"));
        assert!(!declares_proc("  ! PROC hidden()\n", "hidden"));
        assert!(!declares_proc("FUNC num main()\n", "main"));
    }

    /// Each kind of client error has its kind in the trait's vocabulary.
    #[test]
    fn errors_map_to_the_traits_kinds() {
        let kind = |error: RwsError| ControllerError::from(error).kind;
        let addr = || "10.0.0.1:80".to_string();
        assert_eq!(kind(RwsError::Auth { addr: addr() }), ErrorKind::Auth);
        assert_eq!(
            kind(RwsError::Timeout {
                addr: addr(),
                doing: "connecting",
                after: Duration::from_secs(1)
            }),
            ErrorKind::Timeout
        );
        assert_eq!(
            kind(RwsError::Refused {
                addr: addr(),
                detail: "the connection was refused".to_string()
            }),
            ErrorKind::Connection
        );
        assert_eq!(
            kind(RwsError::Denied {
                why: "no".to_string()
            }),
            ErrorKind::Connection
        );
        assert_eq!(
            kind(RwsError::Protocol("x".to_string())),
            ErrorKind::Protocol
        );
        assert_eq!(
            kind(RwsError::SessionLimit { addr: addr() }),
            ErrorKind::Refused
        );
        assert_eq!(kind(RwsError::Cancelled), ErrorKind::Refused);
        assert_eq!(
            kind(RwsError::NotAllowed {
                reason: NotAllowed::Running
            }),
            ErrorKind::InvalidState
        );
        let controller = |code: i64| {
            RwsError::controller(
                400,
                "/rw/rapid/execution?action=start",
                crate::error::Doing::Request("to start the program".to_string()),
                Some(&crate::xhtml::Status {
                    code: Some(code),
                    msg: Some("motors are off".to_string()),
                }),
            )
        };
        assert_eq!(
            kind(controller(SYS_CTRL_E_EXEC_STATE)),
            ErrorKind::InvalidState
        );
        assert_eq!(
            kind(controller(SYS_CTRL_E_RAPID_SYNTAX_ERROR)),
            ErrorKind::Program
        );
        assert_eq!(kind(controller(-1_073_445_862)), ErrorKind::Refused);
        let converted = ControllerError::from(controller(SYS_CTRL_E_EXEC_STATE));
        assert_eq!(
            converted.message,
            "The controller refused to start the program (HTTP 400): SYS_CTRL_E_EXEC_STATE \
             (-1073442809): Operation is illegal in current execution state. Controller says: \
             motors are off"
        );
        assert_eq!(
            converted.controller_text.as_deref(),
            Some("motors are off (SYS_CTRL_E_EXEC_STATE)")
        );
    }
}
