//! What stands behind the mock controller: its own script, or any
//! controller that implements the controller services trait (decision D21
//! of `docs/plan/README.md`).
//!
//! With [`MockBackend::Controller`], the Robot Web Services side of the
//! mock stays as it is (sign-in, cookies, sessions, mastership, remote
//! access in manual mode, faults), and only the program and the run come
//! from the controller behind it: a load hands it the task's modules, a
//! start starts it, and what it reports from
//! [`RobotController::update`] goes out as the manual's event documents on
//! the subscriptions' WebSockets. The application's tests put the virtual
//! controller there, so that the RWS client carries the virtual
//! controller's run over the same wire as against a controller.
//!
//! Each event item the mock sends in this mode also carries the backend's
//! virtual time as `<span class="os-vtime">S.UUUUUU</span>`. That span is
//! an OpenStation mock extension, not part of RWS: no event a controller
//! sends carries a time (docs/plan/m6-rws.md, R20). It lets a test compare
//! the timing of a run received through the client with the run itself;
//! it proves the transport path, not how a controller times a run.

use std::fmt;
use std::time::{Duration, Instant};

use controller_api::{ControllerError, ErrorKind, RobotController, RunMode, StopMode};

use crate::error::{SYS_CTRL_E_EXEC_STATE, SYS_CTRL_E_INVALIDARG, SYS_CTRL_E_RAPID_SYNTAX_ERROR};

/// The class of the virtual time span the mock adds to each event item
/// when a controller stands behind it.
// OpenStation mock extension, not part of RWS (docs/plan/m6-rws.md, R20).
pub(crate) const VTIME_CLASS: &str = "os-vtime";

/// How often the pump moves the controller behind the mock on.
pub(crate) const PUMP_EVERY: Duration = Duration::from_millis(2);

/// Who decides what the mock's program does.
#[derive(Default)]
pub enum MockBackend {
    /// The mock's own script: a loaded module is kept as text, and a start
    /// "runs" for [`super::MockOptions::run_ms`] while the program pointer
    /// walks the lines of its routine.
    #[default]
    Scripted,
    /// A controller behind the mock: loads, the program pointer, start and
    /// stop, the speed ratio, the motors and signal writes go to it, and
    /// the execution state, the pointers, the speed ratio, the motors, the
    /// robot's axes and the signals come from it. The operating mode stays
    /// the mock's option ([`super::MockOptions::opmode`]): the trait cannot
    /// set it on a real controller either.
    Controller(Box<dyn RobotController + Send>),
}

/// `Debug` names the kind and, for a controller, who it says it is.
impl fmt::Debug for MockBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scripted => f.write_str("Scripted"),
            Self::Controller(controller) => {
                write!(f, "Controller({:?})", controller.identity().name)
            }
        }
    }
}

/// A controller behind the mock, and the clock of its pump.
pub(crate) struct Backend {
    /// The controller.
    pub controller: Box<dyn RobotController + Send>,
    /// When the controller was last moved on.
    pub last_pump: Instant,
    /// The last error the controller gave outside a request (moving it on,
    /// reading its signals), for [`super::MockController::backend_error`].
    pub error: Option<String>,
}

impl Backend {
    pub(crate) fn new(controller: Box<dyn RobotController + Send>, now: Instant) -> Self {
        Self {
            controller,
            last_pump: now,
            error: None,
        }
    }

    /// The wall time since the last call, and the clock moved on to `now`.
    /// A caller that read the clock before another caller took its turn
    /// gets no time: the clock never goes back.
    pub(crate) fn elapsed(&mut self, now: Instant) -> Duration {
        if now > self.last_pump {
            let elapsed = now - self.last_pump;
            self.last_pump = now;
            elapsed
        } else {
            Duration::ZERO
        }
    }
}

/// The stop mode of the manual's `stopmode` word ("stopmode={cycle | instr
/// | stop | qstop} (default: stop)", page `rapid_execution_stop_page`).
pub(crate) fn stop_mode(word: Option<&str>) -> StopMode {
    match word {
        Some("qstop") => StopMode::Quick,
        Some("instr") => StopMode::Instruction,
        Some("cycle") => StopMode::Cycle,
        _ => StopMode::Stop,
    }
}

/// The run mode of the manual's start `cycle` word ("cycle={forever |
/// asis | once}", page `rapid_execution_start_page`); `asis` keeps the
/// controller's own.
pub(crate) fn run_mode(word: &str, current: RunMode) -> RunMode {
    match word {
        "once" => RunMode::Once,
        "forever" => RunMode::Forever,
        _ => current,
    }
}

/// The return code a refused load answers with: a program the controller
/// cannot build is `SYS_CTRL_E_RAPID_SYNTAX_ERROR` ("Operation not allowed
/// due to syntax error(s)."), anything else `SYS_CTRL_E_INVALIDARG`.
// OpenStation mock choice (docs/plan/m6-rws.md, M6-b2): the manual does not
// say what a controller answers to a load it cannot build.
pub(crate) fn load_code(error: &ControllerError) -> i64 {
    match error.kind {
        ErrorKind::Program => SYS_CTRL_E_RAPID_SYNTAX_ERROR,
        _ => SYS_CTRL_E_INVALIDARG,
    }
}

/// The return code another refused request answers with: as for a load,
/// and a request the controller's state does not allow (a start with the
/// motors off, a pointer moved while running) is `SYS_CTRL_E_EXEC_STATE`
/// ("Operation is illegal in current execution state.").
// OpenStation mock choice: the scripted mock answers a start with the
// motors off the same way (docs/plan/m6-rws.md, R15).
pub(crate) fn call_code(error: &ControllerError) -> i64 {
    match error.kind {
        ErrorKind::InvalidState => SYS_CTRL_E_EXEC_STATE,
        _ => load_code(error),
    }
}

/// A signal value as the mock writes `lvalue`: a whole number without a
/// point (`0`, `1`, `12`), any other number as Rust writes it.
pub(crate) fn lvalue_text(value: f64) -> String {
    format!("{value}")
}

/// `item` (an event `<li>`) with the virtual time span before its end:
/// seconds with six decimals.
// OpenStation mock extension, not part of RWS (docs/plan/m6-rws.md, R20).
pub(crate) fn with_vtime(item: &str, seconds: f64) -> String {
    let span = format!("<span class=\"{VTIME_CLASS}\">{seconds:.6}</span>");
    match item.strip_suffix("</li>") {
        Some(open) => format!("{open}{span}</li>"),
        None => format!("{item}{span}"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::xhtml;

    #[test]
    fn words_map_to_the_trait() {
        assert_eq!(stop_mode(None), StopMode::Stop);
        assert_eq!(stop_mode(Some("stop")), StopMode::Stop);
        assert_eq!(stop_mode(Some("qstop")), StopMode::Quick);
        assert_eq!(stop_mode(Some("instr")), StopMode::Instruction);
        assert_eq!(stop_mode(Some("cycle")), StopMode::Cycle);
        assert_eq!(run_mode("once", RunMode::Forever), RunMode::Once);
        assert_eq!(run_mode("forever", RunMode::Once), RunMode::Forever);
        assert_eq!(run_mode("asis", RunMode::Forever), RunMode::Forever);
        assert_eq!(run_mode("asis", RunMode::Once), RunMode::Once);
    }

    #[test]
    fn refusals_carry_the_documented_codes() {
        let program = ControllerError::new(ErrorKind::Program, "x");
        let state = ControllerError::new(ErrorKind::InvalidState, "x");
        let missing = ControllerError::new(ErrorKind::NotFound, "x");
        assert_eq!(load_code(&program), -1_073_442_803);
        assert_eq!(load_code(&state), -1_073_445_879);
        assert_eq!(load_code(&missing), -1_073_445_879);
        assert_eq!(call_code(&program), -1_073_442_803);
        assert_eq!(call_code(&state), -1_073_442_809);
        assert_eq!(call_code(&missing), -1_073_445_879);
    }

    #[test]
    fn values_and_the_time_span() {
        assert_eq!(lvalue_text(1.0), "1");
        assert_eq!(lvalue_text(0.0), "0");
        assert_eq!(lvalue_text(12.0), "12");
        assert_eq!(lvalue_text(2.5), "2.5");

        let item = r#"<li class="ios-signalstate-ev"><span class="lvalue">1</span></li>"#;
        let timed = with_vtime(item, 0.25);
        assert_eq!(
            timed,
            r#"<li class="ios-signalstate-ev"><span class="lvalue">1</span><span class="os-vtime">0.250000</span></li>"#
        );
        let doc = xhtml::parse(timed.as_bytes()).unwrap();
        assert_eq!(doc.items[0].span("os-vtime"), Some("0.250000"));
        assert_eq!(doc.items[0].span("lvalue"), Some("1"));
        assert_eq!(
            with_vtime("<li>", 1.5),
            "<li><span class=\"os-vtime\">1.500000</span>"
        );
    }

    #[test]
    fn the_pump_clock_never_goes_back() {
        let start = Instant::now();
        let mut backend = Backend::new(Box::new(super::tests_support::Idle), start);
        let later = start + Duration::from_millis(5);
        assert_eq!(backend.elapsed(later), Duration::from_millis(5));
        assert_eq!(backend.elapsed(start), Duration::ZERO, "an older reading");
        assert_eq!(
            backend.elapsed(later + Duration::from_millis(3)),
            Duration::from_millis(3)
        );
    }
}

#[cfg(test)]
mod tests_support {
    use controller_api::{
        Capabilities, ControllerEvent, ControllerIdentity, ControllerKind, ControllerState,
        ExecState, LoadReport, OperatingMode, ProgramSource, Result, RobotController, RunMode,
        SignalState, SourcePos, StartMode, StopMode, SymbolRef, WatchValue,
    };
    use std::time::Duration;

    /// A controller that does nothing, for the clock's test.
    pub(super) struct Idle;

    impl RobotController for Idle {
        fn identity(&self) -> ControllerIdentity {
            ControllerIdentity {
                name: "idle".to_string(),
                kind: ControllerKind::Virtual,
                robotware: None,
                task: "T_ROB1".to_string(),
            }
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }
        fn load(&mut self, _: &ProgramSource) -> Result<LoadReport> {
            Ok(LoadReport::default())
        }
        fn pp_to_main(&mut self) -> Result<()> {
            Ok(())
        }
        fn pp_to_routine(&mut self, _: Option<&str>, _: &str) -> Result<()> {
            Ok(())
        }
        fn pp_to_cursor(&mut self, _: &str, _: &SourcePos) -> Result<()> {
            Ok(())
        }
        fn start(&mut self, _: StartMode, _: RunMode) -> Result<()> {
            Ok(())
        }
        fn stop(&mut self, _: StopMode) -> Result<()> {
            Ok(())
        }
        fn set_speed_override(&mut self, _: u8) -> Result<()> {
            Ok(())
        }
        fn set_motors(&mut self, _: bool) -> Result<()> {
            Ok(())
        }
        fn set_operating_mode(&mut self, _: OperatingMode) -> Result<()> {
            Ok(())
        }
        fn set_signal(&mut self, _: &str, _: f64) -> Result<()> {
            Ok(())
        }
        fn signals(&mut self) -> Result<Vec<SignalState>> {
            Ok(Vec::new())
        }
        fn watch(&mut self, _: &[SymbolRef]) -> Result<Vec<WatchValue>> {
            Ok(Vec::new())
        }
        fn state(&self) -> ControllerState {
            ControllerState {
                exec: ExecState::Stopped,
                cause: None,
                run_mode: RunMode::Once,
                operating_mode: OperatingMode::Auto,
                motors_on: false,
                speed_override_pct: 100,
                loaded: false,
                program_pointer: None,
                motion_pointer: None,
                joints_deg: None,
                virtual_time_s: None,
            }
        }
        fn update(&mut self, _: Duration) -> Result<Vec<ControllerEvent>> {
            Ok(Vec::new())
        }
    }
}
