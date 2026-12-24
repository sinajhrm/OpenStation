//! The trait's contract, seen from an implementing crate: a small fake
//! controller is driven only through `Box<dyn RobotController + Send>` and
//! `&mut dyn RobotController`, the way the application's host will drive the
//! virtual controller and the RWS client.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use controller_api::{
    Capabilities, ControllerError, ControllerEvent, ControllerIdentity, ControllerKind,
    ControllerState, ErrorKind, ExecState, LoadReport, ModuleSource, OperatingMode, PointerPos,
    ProgramSource, Result, RobotController, RunMode, SignalState, SourcePos, StartMode, StepMode,
    StopCause, StopMode, SymbolRef, WatchValue,
};

/// A scripted controller: `load` records module names, a started run emits
/// one signal event per `update` until it has emitted two, then ends.
struct Fake {
    modules: Vec<String>,
    state: ControllerState,
    signal: f64,
    elapsed: Duration,
}

impl Fake {
    fn new() -> Self {
        Self {
            modules: Vec::new(),
            state: ControllerState {
                exec: ExecState::Stopped,
                cause: None,
                run_mode: RunMode::Once,
                operating_mode: OperatingMode::Auto,
                motors_on: true,
                speed_override_pct: 100,
                loaded: false,
                program_pointer: None,
                motion_pointer: None,
                joints_deg: None,
                virtual_time_s: Some(0.0),
            },
            signal: 0.0,
            elapsed: Duration::ZERO,
        }
    }

    fn unsupported(what: &str) -> ControllerError {
        ControllerError::new(
            ErrorKind::Unsupported,
            format!("the fake controller cannot {what}"),
        )
    }

    fn main_pointer(&self) -> PointerPos {
        PointerPos {
            module: self.modules.first().cloned().unwrap_or_default(),
            routine: "main".to_owned(),
            begin: (2, 5),
            end: (2, 20),
        }
    }
}

impl RobotController for Fake {
    fn identity(&self) -> ControllerIdentity {
        ControllerIdentity {
            name: "fake".to_owned(),
            kind: ControllerKind::Virtual,
            robotware: None,
            task: "T_ROB1".to_owned(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            steps: vec![StepMode::Into],
            read_signals: true,
            virtual_time: true,
            ..Capabilities::default()
        }
    }

    fn load(&mut self, program: &ProgramSource) -> Result<LoadReport> {
        if program.modules.is_empty() {
            return Err(ControllerError::new(
                ErrorKind::Program,
                "the program has no module; add one and load again",
            ));
        }
        self.modules = program.modules.iter().map(|m| m.name.clone()).collect();
        self.state.loaded = true;
        self.state.program_pointer = Some(self.main_pointer());
        Ok(LoadReport {
            modules: self.modules.clone(),
            diagnostics: Vec::new(),
        })
    }

    fn pp_to_main(&mut self) -> Result<()> {
        if !self.state.loaded {
            return Err(ControllerError::new(ErrorKind::NotLoaded, "load first"));
        }
        self.state.program_pointer = Some(self.main_pointer());
        Ok(())
    }

    fn pp_to_routine(&mut self, _module: Option<&str>, routine: &str) -> Result<()> {
        Err(ControllerError::new(
            ErrorKind::NotFound,
            format!("no routine named {routine}"),
        ))
    }

    fn pp_to_cursor(&mut self, _routine: &str, _at: &SourcePos) -> Result<()> {
        Err(Self::unsupported("move the program pointer to a cursor"))
    }

    fn start(&mut self, mode: StartMode, run_mode: RunMode) -> Result<()> {
        if !self.state.loaded {
            return Err(ControllerError::new(
                ErrorKind::NotLoaded,
                "no program is loaded; load one first",
            ));
        }
        if let StartMode::Step(step) = mode
            && !self.capabilities().steps.contains(&step)
        {
            return Err(Self::unsupported("step that way"));
        }
        self.state.exec = ExecState::Running;
        self.state.cause = None;
        self.state.run_mode = run_mode;
        Ok(())
    }

    fn stop(&mut self, _mode: StopMode) -> Result<()> {
        self.state.exec = ExecState::Stopped;
        self.state.cause = Some(StopCause::User);
        Ok(())
    }

    fn set_speed_override(&mut self, pct: u8) -> Result<()> {
        if pct == 0 || pct > 100 {
            return Err(ControllerError::new(
                ErrorKind::InvalidState,
                "the speed override is 1 to 100 %",
            ));
        }
        self.state.speed_override_pct = pct;
        Ok(())
    }

    fn set_motors(&mut self, _on: bool) -> Result<()> {
        Err(Self::unsupported("switch the motors"))
    }

    fn set_operating_mode(&mut self, _mode: OperatingMode) -> Result<()> {
        Err(Self::unsupported("change the operating mode")
            .with_controller_text("the operating mode is the key switch"))
    }

    fn set_signal(&mut self, _name: &str, _value: f64) -> Result<()> {
        Err(Self::unsupported("set signals"))
    }

    fn signals(&mut self) -> Result<Vec<SignalState>> {
        Ok(vec![SignalState {
            name: "doGrip".to_owned(),
            kind: "DO".to_owned(),
            value: self.signal,
        }])
    }

    fn watch(&mut self, symbols: &[SymbolRef]) -> Result<Vec<WatchValue>> {
        Ok(symbols
            .iter()
            .map(|s| WatchValue {
                symbol: s.clone(),
                type_name: String::new(),
                value: Err(format!("{} is not declared", s.name)),
            })
            .collect())
    }

    fn state(&self) -> ControllerState {
        self.state.clone()
    }

    fn update(&mut self, elapsed: Duration) -> Result<Vec<ControllerEvent>> {
        if self.state.exec != ExecState::Running {
            return Ok(Vec::new());
        }
        self.elapsed += elapsed;
        let t = self.elapsed.as_secs_f64();
        self.state.virtual_time_s = Some(t);
        self.signal = 1.0 - self.signal;
        let mut events = vec![ControllerEvent::Signal {
            name: "doGrip".to_owned(),
            value: self.signal,
            virtual_time_s: Some(t),
        }];
        if self.elapsed >= Duration::from_millis(200) {
            self.state.exec = ExecState::Stopped;
            self.state.cause = Some(StopCause::ProgramEnd);
            events.push(ControllerEvent::State(self.state.clone()));
        }
        Ok(events)
    }
}

/// What the host does with `HostCmd::Call`: one call through `&mut dyn`.
fn set_half_speed(c: &mut dyn RobotController) -> Result<u8> {
    c.set_speed_override(50)?;
    Ok(c.state().speed_override_pct)
}

fn assert_send_sync<T: Send + Sync + 'static>() {}

#[test]
fn trait_is_object_safe_with_a_fake() {
    // The vocabulary crosses threads (the host runs on its own thread).
    assert_send_sync::<ControllerState>();
    assert_send_sync::<ControllerEvent>();
    assert_send_sync::<ControllerError>();
    assert_send_sync::<Capabilities>();
    assert_send_sync::<WatchValue>();

    let mut c: Box<dyn RobotController + Send> = Box::new(Fake::new());
    assert_eq!(c.identity().kind, ControllerKind::Virtual);
    assert_eq!(c.capabilities().steps, vec![StepMode::Into]);

    // Nothing loaded: start is refused with the kind a caller can act on.
    let err = c.start(StartMode::Continue, RunMode::Once).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotLoaded);
    assert!(!c.state().loaded);

    let report = c
        .load(&ProgramSource {
            task: "T_ROB1".to_owned(),
            modules: vec![ModuleSource {
                name: "MainModule".to_owned(),
                text: "MODULE MainModule\nENDMODULE\n".to_owned(),
            }],
        })
        .unwrap();
    assert_eq!(report.modules, vec!["MainModule".to_owned()]);
    let state = c.state();
    assert!(state.loaded);
    let pp = state.program_pointer.expect("PP after load");
    assert_eq!(
        (pp.module.as_str(), pp.routine.as_str()),
        ("MainModule", "main")
    );

    // An undeclared step mode is refused as Unsupported; a declared one runs.
    let err = c
        .start(StartMode::Step(StepMode::Back), RunMode::Once)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert_eq!(c.state().exec, ExecState::Stopped);

    assert_eq!(set_half_speed(c.as_mut()).unwrap(), 50);
    assert_eq!(
        c.set_speed_override(0).unwrap_err().kind,
        ErrorKind::InvalidState
    );
    assert_eq!(c.state().speed_override_pct, 50);

    c.start(StartMode::Continue, RunMode::Once).unwrap();
    assert_eq!(c.state().exec, ExecState::Running);

    let first = c.update(Duration::from_millis(100)).unwrap();
    assert_eq!(
        first,
        vec![ControllerEvent::Signal {
            name: "doGrip".to_owned(),
            value: 1.0,
            virtual_time_s: Some(0.1),
        }]
    );
    assert_eq!(c.signals().unwrap()[0].value, 1.0);

    let second = c.update(Duration::from_millis(100)).unwrap();
    assert_eq!(second.len(), 2, "{second:?}");
    match &second[1] {
        ControllerEvent::State(s) => {
            assert_eq!(s.exec, ExecState::Stopped);
            assert_eq!(s.cause, Some(StopCause::ProgramEnd));
        }
        other => panic!("expected a state event, got {other:?}"),
    }
    assert!(c.update(Duration::from_millis(100)).unwrap().is_empty());

    // The watch answers per symbol, with the reason in the value.
    let values = c.watch(&[SymbolRef::named("nCount")]).unwrap();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].symbol.name, "nCount");
    assert_eq!(values[0].value, Err("nCount is not declared".to_owned()));

    // The box can be moved to another thread and used there.
    let handle = std::thread::spawn(move || {
        c.stop(StopMode::Stop).unwrap();
        c.state()
    });
    let state = handle.join().unwrap();
    assert_eq!(state.cause, Some(StopCause::User));
}

#[test]
fn error_display_carries_controller_text() {
    let plain = ControllerError::new(
        ErrorKind::InvalidState,
        "switch the motors on before starting",
    );
    assert_eq!(plain.to_string(), "switch the motors on before starting");
    assert_eq!(plain.controller_text, None);

    let with_text = ControllerError::new(ErrorKind::Refused, "the controller refused the start")
        .with_controller_text("write access is held by another client");
    assert_eq!(with_text.kind, ErrorKind::Refused);
    assert_eq!(
        with_text.to_string(),
        "the controller refused the start (controller: write access is held by another client)"
    );

    // Blank controller text adds nothing; surrounding blanks are trimmed.
    let blank = plain.clone().with_controller_text("  ");
    assert_eq!(blank.to_string(), "switch the motors on before starting");
    let padded = plain.with_controller_text(" busy\n");
    assert_eq!(
        padded.to_string(),
        "switch the motors on before starting (controller: busy)"
    );

    // Usable as a boxed std error, with no hidden source.
    let boxed: Box<dyn std::error::Error + Send + Sync> = Box::new(with_text);
    assert!(boxed.source().is_none());
    assert!(
        boxed
            .to_string()
            .ends_with("(controller: write access is held by another client)")
    );
}

#[test]
fn capabilities_default_is_all_false() {
    // An exhaustive destructuring: a field added later must be added here too,
    // so its default is checked deliberately.
    let Capabilities {
        steps,
        pp_to_cursor,
        pp_to_routine,
        motion_pointer,
        override_in_manual,
        watch_locals,
        watch_subscribe,
        execution_log,
        virtual_time,
        motors,
        set_operating_mode,
        set_signals,
        read_signals,
        run_forever,
    } = Capabilities::default();
    assert!(steps.is_empty());
    let flags = [
        ("pp_to_cursor", pp_to_cursor),
        ("pp_to_routine", pp_to_routine),
        ("motion_pointer", motion_pointer),
        ("override_in_manual", override_in_manual),
        ("watch_locals", watch_locals),
        ("watch_subscribe", watch_subscribe),
        ("execution_log", execution_log),
        ("virtual_time", virtual_time),
        ("motors", motors),
        ("set_operating_mode", set_operating_mode),
        ("set_signals", set_signals),
        ("read_signals", read_signals),
        ("run_forever", run_forever),
    ];
    for (name, on) in flags {
        assert!(!on, "Capabilities::default().{name} must be false");
    }
}
