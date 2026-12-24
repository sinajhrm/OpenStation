//! The connection as the application holds it (`Link`), driven against the
//! mock controller over real connections on this computer: the event
//! stream and its fall back to asking, the worker that never keeps a
//! caller waiting past its time, the stop that does not wait for anything,
//! the keep-alive, and the logout at the end.
//!
//! As everywhere in this crate, the mock follows the manual's documents and
//! its own marked choices; these tests prove what the client does with such
//! a controller, and nothing about a real one.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use controller_comms::{
    Answer, Ask, Clock, Config, CtrlState, Cycle, Event, EventKind, ExecState, Fault, Link,
    LinkOptions, LoadOutcome, MockController, MockOptions, OpMode, Request, Response, RmmpScript,
    RwsError, Secret, StopMode, Stopper, Stream, TcpTransport, Transport, TransportError,
    TransportFactory,
};

const WAIT: Duration = Duration::from_secs(10);
const USER: &str = "Default User";
const PASSWORD: &str = "robotics";
const STOP: &str = "/rw/rapid/execution?action=stop";

/// A module for the mock to keep: `main` is lines 3 to 5.
const STATION: &str = "MODULE Station\n  PROC main()\n    MoveJ p10, v1000, z50, tool0;\n    \
    MoveL p20, v1000, z50, tool0;\n    MoveL p30, v1000, fine, tool0;\n  ENDPROC\nENDMODULE\n";

/// The network guard lets a controller be reached only while a Controller
/// permit is held (as `controller.connect` holds one): this test process
/// holds one for its whole life, taken before the first mock starts. Every
/// test talks to the mock on this computer only.
fn controller_permit() {
    static HELD: std::sync::OnceLock<Result<netguard::Permit, netguard::Denied>> =
        std::sync::OnceLock::new();
    let held = HELD.get_or_init(|| netguard::permit(netguard::Purpose::Controller));
    assert!(held.is_ok(), "{held:?}");
}

fn mock_with(change: impl FnOnce(&mut MockOptions)) -> MockController {
    let mut options = MockOptions::default();
    change(&mut options);
    controller_permit();
    MockController::start(options).unwrap()
}

fn config(mock: &MockController) -> Config {
    Config::new(
        format!("127.0.0.1:{}", mock.port()),
        USER,
        Secret::new(PASSWORD),
    )
}

fn factory(mock: &MockController) -> TransportFactory {
    let port = mock.port();
    Arc::new(move || Box::new(TcpTransport::new("127.0.0.1", port)) as Box<dyn Transport>)
}

fn link(mock: &MockController) -> Link {
    Link::spawn(config(mock), factory(mock)).unwrap()
}

/// What a test does when a request is about to go out, or was answered.
type Hook = Arc<dyn Fn(&Request) + Send + Sync>;

fn no_hook() -> Hook {
    Arc::new(|_: &Request| {})
}

/// A connection to the mock that shows each request to `before` right
/// before it is sent and to `after` right after its answer came, on the
/// thread that sends it. A test uses it to do something at an exact place
/// in the client's traffic.
struct Hooked {
    inner: TcpTransport,
    before: Hook,
    after: Hook,
}

impl Transport for Hooked {
    fn send(&mut self, req: &Request, timeout: Duration) -> Result<Response, TransportError> {
        (self.before)(req);
        let answer = self.inner.send(req, timeout);
        (self.after)(req);
        answer
    }

    fn scheme(&self) -> &'static str {
        self.inner.scheme()
    }
}

fn hooked_factory(mock: &MockController, before: Hook, after: Hook) -> TransportFactory {
    let port = mock.port();
    Arc::new(move || {
        Box::new(Hooked {
            inner: TcpTransport::new("127.0.0.1", port),
            before: Arc::clone(&before),
            after: Arc::clone(&after),
        }) as Box<dyn Transport>
    })
}

fn execution_requests(mock: &MockController) -> Vec<String> {
    mock.log()
        .into_iter()
        .filter(|line| line.contains("/rw/rapid/execution?action=st"))
        .collect()
}

fn upload_station() -> Ask {
    Ask::Upload {
        file: "Station.mod".to_string(),
        module: "Station".to_string(),
        bytes: STATION.as_bytes().to_vec(),
        task: "T_ROB1".to_string(),
        unload: Vec::new(),
        replace: true,
    }
}

fn watch_on() -> Ask {
    Ask::Watch {
        on: true,
        signals: Vec::new(),
    }
}

fn count(mock: &MockController, line: &str) -> usize {
    mock.log().iter().filter(|l| *l == line).count()
}

fn eventually(what: &str, mut happened: impl FnMut() -> bool) {
    let started = Instant::now();
    while !happened() {
        assert!(started.elapsed() < WAIT, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Every event of the link until `done` says so for the events so far.
fn events_until(link: &Link, what: &str, done: impl Fn(&[Event]) -> bool) -> Vec<Event> {
    let started = Instant::now();
    let mut seen = Vec::new();
    loop {
        while let Some(event) = link.try_event() {
            seen.push(event);
        }
        if done(&seen) {
            return seen;
        }
        assert!(
            started.elapsed() < WAIT,
            "never happened: {what}; the events were {seen:#?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn kinds(events: &[Event]) -> Vec<&EventKind> {
    events.iter().map(|event| &event.kind).collect()
}

fn position(events: &[Event], kind: &EventKind) -> Option<usize> {
    events.iter().position(|event| event.kind == *kind)
}

/// The link, its stop handle and its options can go to the threads that
/// need them: the worker's caller and whoever presses Stop.
#[test]
fn link_can_be_shared_between_threads() {
    fn is_send_and_sync<T: Send + Sync>() {}
    fn is_send<T: Send>() {}
    is_send_and_sync::<Link>();
    is_send_and_sync::<Stopper>();
    is_send::<LinkOptions>();
    is_send::<controller_comms::RwsController>();
}

/// A program is started on the mock (it "runs" for 400 ms): the events
/// arrive over the WebSocket, in order, with the program pointer moving
/// in between, and nothing is asked for meanwhile.
#[test]
fn watch_gets_exec_running_then_stopped() {
    let mock = mock_with(|o| o.run_ms = 400);
    let link = link(&mock);
    assert_eq!(link.task(), "T_ROB1");
    assert_eq!(link.hello().system.rwversion, "6.10.0100");
    assert_eq!(
        link.ask(upload_station(), WAIT).unwrap(),
        Answer::Loaded(LoadOutcome {
            release_refused: None
        })
    );
    link.ask(Ask::PpMain, WAIT).unwrap();

    assert_eq!(
        link.ask(watch_on(), WAIT).unwrap(),
        Answer::Watching(Stream::WebSocket)
    );
    // The values at the time of the subscription come first, then the
    // pointer as the stream's first event.
    let first = events_until(&link, "the first values", |seen| {
        seen.iter()
            .any(|e| matches!(e.kind, EventKind::ProgramPointer(_)))
    });
    assert_eq!(
        kinds(&first)[..4],
        [
            &EventKind::Exec(ExecState::Stopped),
            &EventKind::Ctrl(CtrlState::MotorOn),
            &EventKind::OpMode(OpMode::Auto),
            &EventKind::Speed(100),
        ]
    );
    let watched_from = mock.log().len();

    link.ask(Ask::Start(Cycle::Once), WAIT).unwrap();
    let running = EventKind::Exec(ExecState::Running);
    let stopped = EventKind::Exec(ExecState::Stopped);
    let run = events_until(&link, "running, then stopped", |seen| {
        position(seen, &running).is_some_and(|at| seen[at..].iter().any(|e| e.kind == stopped))
    });
    let began = position(&run, &running).unwrap();
    let ended = began + run[began..].iter().position(|e| e.kind == stopped).unwrap();
    let moves: Vec<u32> = run[began..ended]
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ProgramPointer(pointer) if pointer.routine == "main" => {
                Some(pointer.begin.line)
            }
            _ => None,
        })
        .collect();
    assert!(
        !moves.is_empty() && moves.windows(2).all(|pair| pair[0] < pair[1]),
        "the pointer walks main's lines in order: {moves:?}"
    );
    for event in first.iter().chain(&run) {
        assert!(
            !matches!(event.kind, EventKind::Lost(_) | EventKind::Polling),
            "the stream held: {event:?}"
        );
        assert_eq!(event.vtime, None, "a controller sends no time");
    }
    // The state came as events: the execution state was not asked for.
    let asked: Vec<String> = mock.log()[watched_from..].to_vec();
    assert!(
        !asked
            .iter()
            .any(|line| line.starts_with("GET /rw/rapid/execution")),
        "{asked:#?}"
    );
    let snapshot = link.snapshot();
    assert_eq!(snapshot.exec, Some(ExecState::Stopped));
    assert_eq!(snapshot.stream, Stream::WebSocket);
    assert_eq!(snapshot.notes, Vec::<String>::new());

    // Watching ends with its subscription.
    assert_eq!(
        link.ask(
            Ask::Watch {
                on: false,
                signals: Vec::new()
            },
            WAIT
        )
        .unwrap(),
        Answer::Watching(Stream::Off)
    );
    assert_eq!(count(&mock, "DELETE /subscription/1 200"), 1);
    assert_eq!(link.snapshot().stream, Stream::Off);
    link.disconnect().unwrap();
}

/// The mock drops the WebSocket right after its first event: the loss is
/// told once with its reason, one `Polling` follows, the dead subscription
/// is ended, and from then on the state is read by asking, so a run is
/// still seen to start and stop.
#[test]
fn watch_falls_back_to_polling_when_ws_dropped() {
    let mock = mock_with(|o| o.run_ms = 1200);
    let link = link(&mock);
    link.ask(upload_station(), WAIT).unwrap();
    link.ask(Ask::PpMain, WAIT).unwrap();
    mock.inject(Fault::DropWebSocket);
    link.ask(watch_on(), WAIT).unwrap();

    let fell_back = events_until(&link, "the fall back to asking", |seen| {
        position(seen, &EventKind::Polling).is_some()
    });
    let lost: Vec<&String> = fell_back
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Lost(why) => Some(why),
            _ => None,
        })
        .collect();
    assert_eq!(lost.len(), 1, "{fell_back:#?}");
    assert!(
        lost[0].starts_with("The event stream from the controller was lost: ")
            && lost[0].ends_with("OpenStation now asks the controller for its state instead."),
        "{}",
        lost[0]
    );
    let polling_at = position(&fell_back, &EventKind::Polling).unwrap();
    assert!(
        matches!(fell_back[polling_at - 1].kind, EventKind::Lost(_))
            || fell_back[..polling_at]
                .iter()
                .any(|e| matches!(e.kind, EventKind::Lost(_))),
        "the reason comes before the fall back"
    );
    eventually("the snapshot says polling", || {
        link.snapshot().stream == Stream::Polling
    });
    eventually("the dead subscription is ended", || {
        count(&mock, "DELETE /subscription/1 200") == 1
    });

    link.ask(Ask::Start(Cycle::Once), WAIT).unwrap();
    let running = EventKind::Exec(ExecState::Running);
    let stopped = EventKind::Exec(ExecState::Stopped);
    let run = events_until(&link, "running, then stopped, by asking", |seen| {
        position(seen, &running).is_some_and(|at| seen[at..].iter().any(|e| e.kind == stopped))
    });
    assert_eq!(
        run.iter()
            .filter(|e| matches!(e.kind, EventKind::Polling | EventKind::Lost(_)))
            .count(),
        0,
        "the fall back is told once: {run:#?}"
    );
    assert!(
        count(&mock, "GET /rw/rapid/execution 200") >= 3,
        "the state was asked for"
    );
    assert_eq!(link.snapshot().exec, Some(ExecState::Stopped));
    link.disconnect().unwrap();
}

/// Signals are followed at high priority, at most 64 of them ("For high
/// priority subscription, the limit is 64 resources"): the rest are left
/// out with a note. A subscription the controller refuses because of a
/// signal it does not have is the error, and the state is still followed.
#[test]
fn watch_follows_at_most_64_signals() {
    let mock = mock_with(|_| {});
    let paths: Vec<String> = (0..70)
        .map(|n| {
            let name = format!("s{n:02}");
            mock.add_signal("Virtual1", "Board1", &name, "DO", "0");
            format!("Virtual1/Board1/{name}")
        })
        .collect();
    let link = link(&mock);
    assert_eq!(
        link.ask(
            Ask::Watch {
                on: true,
                signals: paths.clone()
            },
            WAIT
        )
        .unwrap(),
        Answer::Watching(Stream::WebSocket)
    );
    assert_eq!(
        link.snapshot().notes,
        [
            "6 of the 70 signals are not followed: Robot Web Services takes at most 64 signals in \
          one subscription."
        ]
    );
    let subscription = mock
        .exchanges()
        .into_iter()
        .find(|e| e.method == "POST" && e.target == "/subscription")
        .unwrap();
    let resources: Vec<&str> = subscription
        .form
        .iter()
        .filter(|(name, _)| name.bytes().all(|b| b.is_ascii_digit()))
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(resources.len(), 5 + 64);
    assert_eq!(
        resources[5],
        "/rw/iosystem/signals/Virtual1/Board1/s00;state"
    );
    assert_eq!(
        resources[68],
        "/rw/iosystem/signals/Virtual1/Board1/s63;state"
    );
    // The signals are asked for at high priority, the state at medium.
    assert_eq!(subscription.field("6-p"), Some("2"));
    assert_eq!(subscription.field("1-p"), Some("1"));

    // A followed signal's change arrives; one that was left out does not.
    while link.try_event().is_some() {}
    for name in ["s69", "s05"] {
        let set = Ask::SetSignal {
            path: format!("Virtual1/Board1/{name}"),
            value: "1".to_string(),
        };
        assert_eq!(link.ask(set, WAIT).unwrap(), Answer::Done);
    }
    assert_eq!(mock.signal("Virtual1/Board1/s69").as_deref(), Some("1"));
    let seen = events_until(&link, "the signal's change", |seen| {
        seen.iter()
            .any(|e| matches!(e.kind, EventKind::Signal { .. }))
    });
    assert_eq!(
        kinds(&seen),
        [&EventKind::Signal {
            path: "Virtual1/Board1/s05".to_string(),
            lvalue: "1".to_string()
        }]
    );

    // A signal the controller does not have: its refusal is the answer,
    // and the state is followed without the signals.
    let refused = link
        .ask(
            Ask::Watch {
                on: true,
                signals: vec!["Virtual1/Board1/nowhere".to_string()],
            },
            WAIT,
        )
        .unwrap_err();
    assert!(
        matches!(refused, RwsError::Controller { status: 400, .. }),
        "{refused:?}"
    );
    let snapshot = link.snapshot();
    assert_eq!(snapshot.stream, Stream::WebSocket);
    assert_eq!(
        snapshot.notes,
        ["The signals are not followed: the controller did not take the subscription with them."]
    );
    link.disconnect().unwrap();
}

/// `Link::cancel` ends a load that waits for the FlexPendant and makes
/// void what waited behind it.
#[test]
fn cancel_ends_a_load_that_waits_and_voids_what_waited() {
    let mock = mock_with(|o| {
        o.opmode = "MANR";
        o.rmmp = RmmpScript::NeverAnswer;
    });
    let link = link(&mock);
    let long = Duration::from_secs(60);
    std::thread::scope(|scope| {
        let load = scope.spawn(|| link.ask(upload_station(), long));
        eventually("the load waits for the FlexPendant", || {
            count(&mock, "GET /users/rmmp/poll 200") > 0
        });
        let motors = scope.spawn(|| link.ask(Ask::Motors(false), long));
        std::thread::sleep(Duration::from_millis(100));
        link.cancel();
        assert_eq!(load.join().unwrap(), Err(RwsError::Cancelled));
        assert_eq!(motors.join().unwrap(), Err(RwsError::Cancelled));
    });
    assert_eq!(count(&mock, "POST /users/rmmp?action=cancel 204"), 1);
    assert!(
        !mock.log().iter().any(|line| line.contains("setctrlstate")),
        "what waited was not carried out"
    );
    // No stop was sent: a cancel is not a stop.
    assert!(!mock.log().iter().any(|line| line.contains("action=stop")));
    // What is asked after the cancel is carried out as usual.
    assert_eq!(link.ask(Ask::Motors(false), WAIT).unwrap(), Answer::Done);
    link.disconnect().unwrap();
}

/// The WebSocket cannot be opened (here: the gate in front of its socket
/// says no): the reason is told, the subscription that was made for it is
/// ended again, and the state is read by asking.
#[test]
fn watch_asks_when_the_websocket_cannot_be_opened() {
    let mock = mock_with(|_| {});
    let gate: controller_comms::Gate = Arc::new(|_host: &str, _port: u16| {
        Err("OpenStation may not open that connection now.".to_string())
    });
    let link = Link::spawn_with(
        config(&mock),
        factory(&mock),
        LinkOptions::default().with_gate(gate),
    )
    .unwrap();
    assert_eq!(
        link.ask(watch_on(), WAIT).unwrap(),
        Answer::Watching(Stream::Polling)
    );
    let first = events_until(&link, "the fall back", |seen| {
        position(seen, &EventKind::Polling).is_some()
    });
    assert_eq!(
        kinds(&first),
        [
            &EventKind::Lost(
                "The event stream from the controller could not be opened: OpenStation may not \
                 open that connection now. OpenStation asks the controller for its state instead."
                    .to_string()
            ),
            &EventKind::Polling,
        ]
    );
    assert_eq!(count(&mock, "POST /subscription 201"), 1);
    assert_eq!(count(&mock, "DELETE /subscription/1 200"), 1);
    assert!(
        !mock.log().iter().any(|line| line.starts_with("GET /poll/")),
        "the socket was never opened"
    );
    link.disconnect().unwrap();
}

/// Without a WebSocket (the option is off) the state is read by asking
/// from the start; nothing was lost, so no loss is told.
#[test]
fn link_without_websocket_asks_for_the_state() {
    let mock = mock_with(|_| {});
    let link = Link::spawn_with(
        config(&mock),
        factory(&mock),
        LinkOptions::default().without_websocket(),
    )
    .unwrap();
    assert_eq!(
        link.ask(watch_on(), WAIT).unwrap(),
        Answer::Watching(Stream::Polling)
    );
    let first = events_until(&link, "the first round of asking", |seen| {
        position(seen, &EventKind::Speed(100)).is_some()
    });
    assert_eq!(
        kinds(&first)[..5],
        [
            &EventKind::Polling,
            &EventKind::Exec(ExecState::Stopped),
            &EventKind::Ctrl(CtrlState::MotorOn),
            &EventKind::OpMode(OpMode::Auto),
            &EventKind::Speed(100),
        ]
    );
    assert_eq!(count(&mock, "POST /subscription 201"), 0);
    // A change on the controller is seen at the next round.
    mock.set_panel("MANR", "motoroff");
    events_until(&link, "the panel change", |seen| {
        position(seen, &EventKind::OpMode(OpMode::ManR)).is_some()
            && position(seen, &EventKind::Ctrl(CtrlState::MotorOff)).is_some()
    });
    assert_eq!(link.snapshot().opmode, Some(OpMode::ManR));
    link.disconnect().unwrap();
}

/// Disconnecting ends the watch and logs out, and so does dropping the
/// link; the traffic lines name each request and hold no secret.
#[test]
fn link_disconnect_logs_out() {
    let mock = mock_with(|_| {});
    let link = link(&mock);
    link.ask(watch_on(), WAIT).unwrap();
    link.stop_now(StopMode::Stop, WAIT).unwrap();
    assert_eq!(mock.sessions(), 1);

    let traffic = link.traffic();
    assert!(traffic.len() > 8 && traffic.len() <= 200, "{traffic:#?}");
    assert!(
        traffic[0].starts_with("GET /ctrl/identity -> 401 in "),
        "{}",
        traffic[0]
    );
    assert!(
        traffic[1].starts_with("GET /ctrl/identity (Authorization: ••••) -> 200 in "),
        "{}",
        traffic[1]
    );
    assert!(
        traffic.iter().any(|line| line.starts_with(
            "POST /rw/rapid/execution?action=stop (Content-Type, Cookie: ••••) -> 204 in "
        )),
        "{traffic:#?}"
    );
    for line in &traffic {
        assert!(!line.contains(PASSWORD), "{line}");
        assert!(!line.contains("ABBCX"), "{line}");
        assert!(!line.contains("Digest "), "{line}");
    }

    link.disconnect().unwrap();
    let log = mock.log();
    assert_eq!(log.last().map(String::as_str), Some("GET /logout 204"));
    assert_eq!(log[log.len() - 2], "DELETE /subscription/1 200");
    assert_eq!(
        count(&mock, "GET /logout 204"),
        1,
        "one session, one logout"
    );
    assert_eq!(mock.sessions(), 0);

    // Dropping a link does the same, in the background.
    let dropped = self::link(&mock);
    dropped.ask(watch_on(), WAIT).unwrap();
    let stopper = dropped.stopper();
    drop(dropped);
    eventually("the dropped link logs out", || mock.sessions() == 0);
    assert_eq!(count(&mock, "GET /logout 204"), 2);
    // A stop handle that outlives its link refuses, and sends nothing.
    let sent = mock.log().len();
    assert_eq!(
        stopper
            .stop_now(StopMode::Stop, WAIT)
            .unwrap_err()
            .to_string(),
        "Not sent: OpenStation is no longer connected to this controller, so it cannot stop the \
         program from here. Stop it at the controller, or connect again."
    );
    assert_eq!(mock.log().len(), sent);
}

/// A caller waits for the worker no longer than the time it names, and an
/// ask it gave up on before the worker began it is never carried out: a
/// start that timed out does not start the robot later.
#[test]
fn link_never_blocks_caller_past_timeout() {
    let mock = mock_with(|_| {});
    let link = Link::spawn(
        config(&mock).with_timeout(Duration::from_millis(900)),
        factory(&mock),
    )
    .unwrap();
    // The controller goes silent on one request; the worker waits for it
    // for the request timeout (900 ms).
    mock.inject(Fault::Silent {
        path_prefix: "/rw/rapid/modules".to_string(),
    });
    let patience = Duration::from_millis(150);
    let began = Instant::now();
    let error = link
        .ask(Ask::Modules("T_ROB1".to_string()), patience)
        .unwrap_err();
    let took = began.elapsed();
    assert!(
        took >= patience && took < Duration::from_millis(600),
        "the caller waited {took:?}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "The controller at 127.0.0.1:{} did not answer within 150 ms while OpenStation \
             waited for an earlier request to finish. Check the address, the cable and that the \
             controller is on, then try again.",
            mock.port()
        )
    );

    // A start asked while the worker is still stuck: the caller gives up
    // in its time too.
    let began = Instant::now();
    let start = link.ask(Ask::Start(Cycle::Once), patience).unwrap_err();
    assert!(matches!(start, RwsError::Timeout { .. }), "{start:?}");
    assert!(began.elapsed() < Duration::from_millis(600));

    // The worker comes free when its own request runs out of time. The
    // next ask is answered, and the abandoned start never went out.
    mock.clear_faults();
    let Answer::State(state) = link.ask(Ask::State, WAIT).unwrap() else {
        panic!("not a state");
    };
    assert_eq!(state.exec, Some(ExecState::Stopped));
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !mock.log().iter().any(|line| line.contains("action=start")),
        "an abandoned start was sent: {:#?}",
        mock.log()
    );
    assert!(!mock.is_running());
    link.disconnect().unwrap();
}

/// The safety path. The controller is in manual mode and nobody answers
/// at the FlexPendant, so a load waits in the worker (for up to two
/// minutes) and a start waits behind it. A stop is asked for: it returns
/// within half a second, having gone out on a second connection of the
/// same session while the request for remote access was still pending.
/// The start that waited is void, and the load is cancelled.
///
/// This test fails when the stop goes through the worker: it would wait
/// behind the load.
#[test]
fn stop_now_while_load_waits_for_rmmp() {
    let mock = mock_with(|o| {
        o.opmode = "MANR";
        o.rmmp = RmmpScript::NeverAnswer;
    });
    let link = link(&mock);
    let long = Duration::from_secs(60);
    std::thread::scope(|scope| {
        let load = scope.spawn(|| link.ask(upload_station(), long));
        eventually("the load waits for the FlexPendant", || {
            count(&mock, "GET /users/rmmp/poll 200") > 0
        });
        let start = scope.spawn(|| link.ask(Ask::Start(Cycle::Once), long));
        // The start is in the queue behind the load.
        std::thread::sleep(Duration::from_millis(100));

        let began = Instant::now();
        link.stop_now(StopMode::Stop, WAIT).unwrap();
        let took = began.elapsed();
        assert!(
            took < Duration::from_millis(500),
            "the stop took {took:?} while a load waited"
        );

        assert_eq!(load.join().unwrap(), Err(RwsError::Cancelled));
        assert_eq!(start.join().unwrap(), Err(RwsError::Cancelled));
    });

    let exchanges = mock.exchanges();
    let at = |method: &str, target: &str| {
        exchanges
            .iter()
            .position(|e| e.method == method && e.target == target)
            .unwrap_or_else(|| panic!("no {method} {target} in {:#?}", mock.log()))
    };
    let stop = &exchanges[at("POST", STOP)];
    assert_eq!(stop.status, Some(204));
    assert_eq!(stop.field("stopmode"), Some("stop"));
    assert_eq!(stop.field("usetsp"), Some("normal"));
    // On a second connection: not the one that asked for remote access.
    let asked = &exchanges[at("POST", "/users/rmmp")];
    assert_eq!(asked.status, Some(202));
    assert_ne!(stop.connection, asked.connection);
    // In the same session: the stop connection carried the stop and
    // nothing else, so it did not sign in for itself.
    assert_eq!(
        exchanges
            .iter()
            .filter(|e| e.connection == stop.connection)
            .count(),
        1
    );
    assert_eq!(mock.sessions(), 1);
    // The request for remote access was still pending when the stop was
    // answered: it was withdrawn only afterwards, by the cancelled load.
    assert!(
        at("POST", STOP) < at("POST", "/users/rmmp?action=cancel"),
        "{:#?}",
        mock.log()
    );
    // Nothing was loaded and nothing was started.
    assert!(mock.loaded("T_ROB1").is_empty());
    assert!(!mock.log().iter().any(|line| line.contains("action=start")));

    // The link is of use afterwards, and the next stop uses the same
    // connection again.
    assert!(matches!(link.ask(Ask::State, WAIT), Ok(Answer::State(_))));
    link.stop_now(StopMode::Quick, WAIT).unwrap();
    let second = mock
        .exchanges()
        .into_iter()
        .rev()
        .find(|e| e.target == STOP)
        .unwrap();
    assert_eq!(second.field("stopmode"), Some("qstop"));
    assert_eq!(second.connection, stop.connection);
    link.disconnect().unwrap();
}

/// The controller has removed the session (as after five quiet minutes):
/// a stop still goes out, signing in for itself, and the session it made
/// is logged out with the link's own at the end.
#[test]
fn stop_now_signs_in_for_itself_when_the_session_is_gone() {
    let mock = mock_with(|o| o.run_ms = 60_000);
    let link = link(&mock);
    link.ask(upload_station(), WAIT).unwrap();
    link.ask(Ask::PpMain, WAIT).unwrap();
    link.ask(Ask::Start(Cycle::Forever), WAIT).unwrap();
    assert!(mock.is_running());

    mock.end_sessions();
    assert_eq!(mock.sessions(), 0);
    link.stop_now(StopMode::Stop, WAIT).unwrap();
    assert!(!mock.is_running(), "the program was stopped");
    assert_eq!(mock.sessions(), 1, "the stop signed in for itself");

    link.disconnect().unwrap();
    assert_eq!(mock.sessions(), 0, "both sessions are logged out");
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /logout 204")
    );
}

/// A start the worker has already begun is not sent once a stop was asked
/// for. The worker reads the panel before a start; here the last of those
/// three requests is held back for a while, and the stop is asked for and
/// answered meanwhile (nothing runs yet, so the controller has nothing to
/// stop). The start then answers `Cancelled` and its request never goes
/// out: the robot does not start after a stop was acknowledged.
///
/// This test fails when the worker does not look for a stop right before
/// the start request.
#[test]
fn stop_now_voids_a_start_the_worker_has_begun() {
    let mock = mock_with(|o| o.run_ms = 60_000);
    let armed = Arc::new(AtomicBool::new(false));
    let reading = Arc::new(AtomicBool::new(false));
    let before: Hook = {
        let (armed, reading) = (Arc::clone(&armed), Arc::clone(&reading));
        Arc::new(move |req: &Request| {
            if req.target.starts_with("/rw/panel/speedratio") && armed.load(Ordering::SeqCst) {
                reading.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(600));
            }
        })
    };
    let link = Link::spawn(config(&mock), hooked_factory(&mock, before, no_hook())).unwrap();
    link.ask(upload_station(), WAIT).unwrap();
    link.ask(Ask::PpMain, WAIT).unwrap();

    armed.store(true, Ordering::SeqCst);
    std::thread::scope(|scope| {
        let start = scope.spawn(|| link.ask(Ask::Start(Cycle::Once), WAIT));
        eventually("the start is reading the panel", || {
            reading.load(Ordering::SeqCst)
        });
        link.stop_now(StopMode::Stop, WAIT).unwrap();
        assert_eq!(start.join().unwrap(), Err(RwsError::Cancelled));
    });
    armed.store(false, Ordering::SeqCst);
    assert_eq!(
        execution_requests(&mock),
        ["POST /rw/rapid/execution?action=stop 204"],
        "the stop went out, the start did not"
    );
    assert!(!mock.is_running());
    // The stop was answered while the start was still reading the panel.
    let log = mock.log();
    let at = |line: &str| log.iter().rposition(|l| l == line).unwrap();
    assert!(
        at("POST /rw/rapid/execution?action=stop 204") < at("GET /rw/panel/speedratio 200"),
        "{log:#?}"
    );

    // A start asked for after the stop is carried out as usual.
    link.ask(Ask::Start(Cycle::Once), WAIT).unwrap();
    assert!(mock.is_running());
    link.stop_now(StopMode::Stop, WAIT).unwrap();
    assert!(!mock.is_running());
    link.disconnect().unwrap();
}

/// The one case the look before the start request cannot catch: the stop
/// is asked for after that look, while the start request is on its way.
/// Here the stop is sent, and answered, at the very moment the start
/// request is about to leave, so the controller gets the stop first (it
/// stops nothing) and the start second (the program runs). The worker
/// sees that a stop was asked for since its last look and sends the same
/// stop once more behind the start: the program ends up stopped, and the
/// start answers `Cancelled`.
///
/// This test fails when the worker does not look again after the start
/// was answered: the program keeps running after a stop.
#[test]
fn a_start_that_crosses_a_stop_is_stopped_again() {
    let mock = mock_with(|o| o.run_ms = 60_000);
    let stopper: Arc<Mutex<Option<Stopper>>> = Arc::default();
    let stops: Arc<Mutex<Vec<Result<(), RwsError>>>> = Arc::default();
    let before: Hook = {
        let (stopper, stops) = (Arc::clone(&stopper), Arc::clone(&stops));
        Arc::new(move |req: &Request| {
            if req.method == "POST" && req.target.ends_with("action=start") {
                let stopper = stopper.lock().unwrap().take();
                if let Some(stopper) = stopper {
                    let stopped = stopper.stop_now(StopMode::Quick, WAIT);
                    stops.lock().unwrap().push(stopped);
                }
            }
        })
    };
    let link = Link::spawn(config(&mock), hooked_factory(&mock, before, no_hook())).unwrap();
    link.ask(upload_station(), WAIT).unwrap();
    link.ask(Ask::PpMain, WAIT).unwrap();

    *stopper.lock().unwrap() = Some(link.stopper());
    assert_eq!(
        link.ask(Ask::Start(Cycle::Forever), WAIT),
        Err(RwsError::Cancelled)
    );
    assert_eq!(*stops.lock().unwrap(), [Ok(())], "the stop was answered");
    assert!(!mock.is_running(), "the program was stopped again");
    assert_eq!(
        execution_requests(&mock),
        [
            "POST /rw/rapid/execution?action=stop 204",
            "POST /rw/rapid/execution?action=start 204",
            "POST /rw/rapid/execution?action=stop 204",
        ]
    );
    // The stop that was asked for went out on its own connection; the one
    // behind the start is the same stop, on the worker's connection.
    let exchanges = mock.exchanges();
    let of = |target: &str| -> Vec<_> {
        exchanges
            .iter()
            .filter(|e| e.target == target)
            .cloned()
            .collect()
    };
    let (sent_stops, sent_starts) = (of(STOP), of("/rw/rapid/execution?action=start"));
    assert_eq!(sent_stops[0].field("stopmode"), Some("qstop"));
    assert_eq!(sent_stops[1].field("stopmode"), Some("qstop"));
    assert_ne!(sent_stops[0].connection, sent_starts[0].connection);
    assert_eq!(sent_stops[1].connection, sent_starts[0].connection);

    // Without a stop in the way a start is a start.
    link.ask(Ask::Start(Cycle::Once), WAIT).unwrap();
    assert!(mock.is_running());
    link.stop_now(StopMode::Stop, WAIT).unwrap();
    link.disconnect().unwrap();
}

/// An ask that is cancelled while it still waits for the worker is given
/// up at once and never carried out: its caller does not wait until the
/// worker gets to it.
#[test]
fn a_cancelled_ask_that_waits_is_given_up_at_once() {
    let mock = mock_with(|_| {});
    let link = Link::spawn(
        config(&mock).with_timeout(Duration::from_millis(1500)),
        factory(&mock),
    )
    .unwrap();
    // The worker is kept busy by a request the controller never answers,
    // for the request timeout (1.5 s).
    mock.inject(Fault::Silent {
        path_prefix: "/rw/rapid/modules".to_string(),
    });
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stuck = scope.spawn(|| link.ask(Ask::Modules("T_ROB1".to_string()), WAIT));
        std::thread::sleep(Duration::from_millis(100));
        let waiting = scope.spawn(|| {
            let began = Instant::now();
            let answer = link.ask_cancellable(Ask::Motors(false), WAIT, &cancel);
            (answer, began.elapsed())
        });
        std::thread::sleep(Duration::from_millis(100));
        cancel.store(true, Ordering::SeqCst);
        let (answer, took) = waiting.join().unwrap();
        assert_eq!(answer, Err(RwsError::Cancelled));
        assert!(
            took < Duration::from_millis(700),
            "the cancelled ask kept its caller for {took:?}"
        );
        let stuck = stuck.join().unwrap();
        assert!(matches!(stuck, Err(RwsError::Timeout { .. })), "{stuck:?}");
    });
    mock.clear_faults();
    assert!(matches!(link.ask(Ask::State, WAIT), Ok(Answer::State(_))));
    assert!(
        !mock.log().iter().any(|line| line.contains("setctrlstate")),
        "the cancelled ask was not carried out"
    );
    link.disconnect().unwrap();
}

/// The controller takes the subscription and then refuses its WebSocket
/// (here: with 503, between the subscription's answer and the client's
/// next request). That is not a refusal of the signals named in the
/// subscription: the watch goes on by asking, the answer says so, and the
/// note says why the signals are not followed.
#[test]
fn a_refused_websocket_is_not_blamed_on_the_signals() {
    let mock = Arc::new(mock_with(|_| {}));
    let armed = Arc::new(AtomicBool::new(false));
    let after: Hook = {
        let (mock, armed) = (Arc::clone(&mock), Arc::clone(&armed));
        Arc::new(move |req: &Request| {
            let subscribed = req.method == "POST" && req.target == "/subscription";
            if subscribed && armed.swap(false, Ordering::SeqCst) {
                mock.inject(Fault::SessionsFull);
            }
        })
    };
    let before: Hook = {
        let mock = Arc::clone(&mock);
        Arc::new(move |_: &Request| mock.clear_faults())
    };
    let link = Link::spawn(config(&mock), hooked_factory(&mock, before, after)).unwrap();
    while link.try_event().is_some() {}

    armed.store(true, Ordering::SeqCst);
    let asked = Ask::Watch {
        on: true,
        signals: vec!["Virtual1/Board1/do1".to_string()],
    };
    assert_eq!(link.ask(asked, WAIT), Ok(Answer::Watching(Stream::Polling)));
    let first = events_until(&link, "the fall back", |seen| {
        position(seen, &EventKind::Polling).is_some()
    });
    assert_eq!(
        kinds(&first),
        [
            &EventKind::Lost(
                "The event stream from the controller could not be opened: The controller \
                 refused to open its event stream (HTTP 503). OpenStation asks the controller \
                 for its state instead."
                    .to_string()
            ),
            &EventKind::Polling,
        ]
    );
    let snapshot = link.snapshot();
    assert_eq!(snapshot.stream, Stream::Polling);
    assert_eq!(
        snapshot.notes,
        [
            "The signals are not followed: the controller's state is read by asking, and signal \
             changes arrive only over its event stream."
        ]
    );
    // One subscription was made and ended again; none was made without
    // the signals.
    assert_eq!(count(&mock, "POST /subscription 201"), 1);
    assert_eq!(count(&mock, "DELETE /subscription/1 200"), 1);
    link.disconnect().unwrap();
}

/// While the state is read by asking and a program runs, the pointers are
/// read once in each round: the round's own reading counts for the motion
/// pointer too, and no second request follows it. By the clock the link
/// was given, so no test time is spent on the rounds.
#[test]
fn asking_reads_the_pointers_once_a_round() {
    let mock = mock_with(|o| o.run_ms = 600_000);
    let clock = FakeClock::new();
    let link = Link::spawn_with(
        config(&mock),
        factory(&mock),
        LinkOptions::default()
            .without_websocket()
            .with_clock(Box::new(clock.clone())),
    )
    .unwrap();
    link.ask(upload_station(), WAIT).unwrap();
    link.ask(Ask::PpMain, WAIT).unwrap();
    link.ask(Ask::Start(Cycle::Forever), WAIT).unwrap();
    let pointers = || count(&mock, "GET /rw/rapid/tasks/T_ROB1/pcp 200");
    let quiet = Duration::from_millis(200);

    let before = pointers();
    link.ask(watch_on(), WAIT).unwrap();
    eventually("the first round sees the program run", || {
        pointers() > before && link.snapshot().exec == Some(ExecState::Running)
    });
    // The clock stands still: no round is due, and nothing else reads the
    // pointers.
    std::thread::sleep(quiet);
    assert_eq!(pointers(), before + 1, "once in the round, not twice");
    // Half a second later, by the clock: the next round, and again once.
    clock.advance(Duration::from_millis(500));
    eventually("the second round", || pointers() > before + 1);
    std::thread::sleep(quiet);
    assert_eq!(pointers(), before + 2, "once in the round, not twice");

    link.stop_now(StopMode::Stop, WAIT).unwrap();
    link.disconnect().unwrap();
}

/// A clock a test moves by hand; a wait asked of it passes at once.
#[derive(Clone)]
struct FakeClock {
    start: Instant,
    gone: Arc<Mutex<Duration>>,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            gone: Arc::new(Mutex::new(Duration::ZERO)),
        }
    }

    fn advance(&self, time: Duration) {
        *self.gone.lock().unwrap() += time;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.start + *self.gone.lock().unwrap()
    }

    fn sleep(&self, time: Duration) {
        self.advance(time);
    }
}

/// A quiet link asks for the controller state once each time 20 seconds
/// have passed without a request, by the clock it was given: no test
/// second is spent waiting for them.
#[test]
fn keepalive_every_20s_when_idle() {
    let mock = mock_with(|_| {});
    let clock = FakeClock::new();
    let link = Link::spawn_with(
        config(&mock),
        factory(&mock),
        LinkOptions::default().with_clock(Box::new(clock.clone())),
    )
    .unwrap();
    const KEEPALIVE: &str = "GET /rw/panel/ctrlstate 200";
    let quiet = Duration::from_millis(150);
    // The first look at the panel asked for the controller state once.
    let at_start = count(&mock, KEEPALIVE);
    let sent = mock.log().len();

    // The clock stands still: however long one really waits, nothing goes.
    std::thread::sleep(quiet);
    assert_eq!(mock.log().len(), sent);
    // 19 seconds: not yet.
    clock.advance(Duration::from_secs(19));
    std::thread::sleep(quiet);
    assert_eq!(mock.log().len(), sent);
    // 20 seconds: one request, and only one.
    clock.advance(Duration::from_secs(1));
    eventually("the keep-alive at 20 s", || {
        count(&mock, KEEPALIVE) == at_start + 1
    });
    std::thread::sleep(quiet);
    assert_eq!(mock.log().len(), sent + 1, "one request, not one per look");
    // Another 20 seconds: the next one.
    clock.advance(Duration::from_secs(20));
    eventually("the keep-alive at 40 s", || {
        count(&mock, KEEPALIVE) == at_start + 2
    });

    // Any request counts: 19 seconds after one, nothing; at 20, the next.
    link.ask(Ask::Tasks, WAIT).unwrap();
    clock.advance(Duration::from_secs(19));
    std::thread::sleep(quiet);
    assert_eq!(count(&mock, KEEPALIVE), at_start + 2);
    clock.advance(Duration::from_secs(1));
    eventually("the keep-alive 20 s after a request", || {
        count(&mock, KEEPALIVE) == at_start + 3
    });
    link.disconnect().unwrap();
}
