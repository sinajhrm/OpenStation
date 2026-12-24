//! Following a controller: one subscription whose events arrive on a
//! WebSocket, and asking for the state instead when that stream cannot be
//! had.
//!
//! The subscription is one group (Application manual - Robot Web Services,
//! 3HAC050973-001 rev M, index, "Subscriptions", and the pages named in
//! `docs/plan/m6-rws.md`, Facts 14 and 39):
//!
//! - `/rw/rapid/execution;ctrlexecstate`, `/rw/panel/ctrlstate`,
//!   `/rw/panel/opmode`, `/rw/panel/speedratio` and
//!   `/rw/rapid/tasks/{task}/pcp;programpointerchange`, each at medium
//!   priority ("only low priority subscription(-p=0) and medium priority
//!   subscription(-p=1) are allowed" for the execution state and the
//!   program pointer);
//! - the signals a caller names, at high priority ("applicable only for
//!   persistent RAPID variables and IO signals"), at most 64.
//!
//! Every message is decoded with the client's own decoder and handed on in
//! the order it arrived; nothing is merged or dropped here.
//!
//! When the WebSocket cannot be opened, or ends, the state is read every
//! 500 ms instead (execution, panel, pointers: about 6 requests a second,
//! inside the manual's "maximum 20 requests per second"), and one
//! [`EventKind::Polling`] says so. Signals are not followed that way.
//!
//! The controller's event log has no documented event; while a controller
//! is watched its log is read every two seconds and each new message is
//! handed on as [`EventKind::Log`].
//!
//! An event that arrives on the WebSocket from OpenStation's mock
//! controller with a controller behind it carries that controller's
//! virtual time in a `<span class="os-vtime">` of its item; it is read into
//! [`Event::vtime`]. That span is an OpenStation mock extension, not part
//! of RWS: a real controller never sends it (docs/plan/m6-rws.md, R20).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::client::{
    EventKind, ExecState, Execution, Panel, Pointer, Pointers, Priority, Rws, event_of,
};
use crate::error::{CtrlState, NotAllowed, OpMode, RwsError};
use crate::net::Gate;
use crate::ws::{Incoming, WsClient, WsTarget};
use crate::xhtml::{self, Item};

/// Something that happened on the controller or to the event stream, as
/// [`crate::Link::try_event`] hands it out.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// What happened.
    pub kind: EventKind,
    /// The virtual time of the event in seconds, when the other side is
    /// OpenStation's mock controller with a controller behind it; a real
    /// controller sends no time, and this is `None`.
    pub vtime: Option<f64>,
}

impl Event {
    /// An event without a time: everything a real controller sends, and
    /// what OpenStation itself reports about the stream.
    pub(crate) fn untimed(kind: EventKind) -> Self {
        Self { kind, vtime: None }
    }
}

/// The class of the span in which OpenStation's mock controller sends the
/// virtual time of an event.
// OpenStation mock extension, not part of RWS (docs/plan/m6-rws.md, R20).
const VTIME_CLASS: &str = "os-vtime";

/// The virtual time an event item carries: `None` without the span.
///
/// # Errors
///
/// [`RwsError::Protocol`] when the span holds anything but a number of
/// seconds that is not negative.
// OpenStation mock extension, not part of RWS (docs/plan/m6-rws.md, R20).
fn vtime_of(item: &Item) -> Result<Option<f64>, RwsError> {
    let Some(text) = item.span(VTIME_CLASS) else {
        return Ok(None);
    };
    match text.trim().parse::<f64>() {
        Ok(seconds) if seconds.is_finite() && seconds >= 0.0 => Ok(Some(seconds)),
        _ => {
            let shown: String = text.chars().take(40).collect();
            Err(RwsError::Protocol(format!(
                "an event carries the virtual time \"{shown}\", not a number of seconds."
            )))
        }
    }
}

/// The events of one message of a subscription's WebSocket, each with the
/// virtual time its item carries (see [`Event::vtime`]), in the order of
/// the items.
///
/// # Errors
///
/// As [`crate::decode_events`], and when a virtual time is not a number of
/// seconds.
pub(crate) fn timed_events(bytes: &[u8]) -> Result<Vec<Event>, RwsError> {
    let doc = xhtml::parse(bytes)?;
    let mut events = Vec::new();
    for item in &doc.items {
        if let Some(kind) = event_of(item)? {
            events.push(Event {
                kind,
                vtime: vtime_of(item)?,
            });
        }
    }
    Ok(events)
}

/// How the state of a watched controller arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stream {
    /// The controller is not watched.
    #[default]
    Off,
    /// Events arrive on the subscription's WebSocket.
    WebSocket,
    /// The state is read by asking, twice a second.
    Polling,
}

/// Where every event goes, in order.
pub(crate) type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// How often the state is asked for while there is no event stream.
pub(crate) const POLL_EVERY: Duration = Duration::from_millis(500);

/// How long asking pauses after the controller did not answer, so that a
/// controller that is gone does not keep the connection busy.
const POLL_AFTER_FAILURE: Duration = Duration::from_secs(5);

/// How often the client pings the WebSocket, and how long it waits for
/// the pong.
// ASSUMPTION: the keep-alive of a subscription's WebSocket is the ping and
// pong of RFC 6455 (control frames), sent every 25 seconds, and a pong
// that does not come within a second means the stream is lost. The manual
// speaks of "a custom ping/pong protocol" of "messages", recommends a ping
// "every 30 seconds" and gives the second (docs/plan/m6-rws.md, Fact 15,
// R6); it does not say whether those are control frames or text. To be
// settled by the live controller checklist; a change stays in this file
// and `ws.rs`.
pub(crate) const PING_EVERY: Duration = Duration::from_secs(25);
/// See [`PING_EVERY`].
pub(crate) const PONG_WITHIN: Duration = Duration::from_secs(1);

/// The longest the reader waits for bytes before it looks at its stop
/// flag and its ping clock again.
const READ_SLICE: Duration = Duration::from_millis(100);

/// How often the event log is read for new messages.
const ELOG_EVERY: Duration = Duration::from_secs(2);

/// The domain of the event log that is read.
// ASSUMPTION: the messages OpenStation shows are those of domain 0. The
// manual documents `GET /rw/elog/{domain-number}` and its one example is
// `/rw/elog/0` (docs/plan/m6-rws.md, Fact 38); it does not say what each
// domain holds. To be settled by the live controller checklist.
pub(crate) const ELOG_DOMAIN: u32 = 0;

/// The language the event log is asked in: titles and descriptions come
/// "only when lang parameter is provided" (page `elog_domain_get_page`).
// ASSUMPTION: the value of `lang` for English is `en`. The manual's page
// names the parameter (`lang=`, docs/plan/m6-rws.md, Fact 38) and the
// brief's facts give no value for it. With a value the controller does
// not know, titles and descriptions would not arrive and every message
// would show by its number only. To be settled by the live controller
// checklist.
pub(crate) const ELOG_LANG: &str = "en";

/// Where a subscription's WebSocket is opened: the address the session
/// was made with (never the host of the controller's `Location`).
pub(crate) struct WsPlace {
    /// The controller's host.
    pub host: String,
    /// The controller's port.
    pub port: u16,
    /// The check asked before the socket is opened.
    pub gate: Option<Gate>,
    /// The time the connection and the handshake get.
    pub timeout: Duration,
    /// [`PING_EVERY`], or a test's shorter time.
    pub ping_every: Duration,
    /// [`PONG_WITHIN`], or a test's shorter time.
    pub pong_within: Duration,
}

/// The resources of the one subscription: the four state resources and
/// the task's program pointer at medium priority, then each signal
/// (`network/unit/name`) at high priority.
pub(crate) fn resources(task: &str, signals: &[String]) -> Vec<(String, Priority)> {
    let mut all: Vec<(String, Priority)> = [
        "/rw/rapid/execution;ctrlexecstate".to_string(),
        "/rw/panel/ctrlstate".to_string(),
        "/rw/panel/opmode".to_string(),
        "/rw/panel/speedratio".to_string(),
        format!("/rw/rapid/tasks/{task}/pcp;programpointerchange"),
    ]
    .into_iter()
    .map(|resource| (resource, Priority::Medium))
    .collect();
    all.extend(
        signals
            .iter()
            .map(|path| (format!("/rw/iosystem/signals/{path};state"), Priority::High)),
    );
    all
}

/// The values the last round of asking saw.
#[derive(Debug, Default)]
struct Seen {
    exec: Option<ExecState>,
    ctrl: Option<CtrlState>,
    opmode: Option<OpMode>,
    speed: Option<u8>,
    pointer: Option<Pointer>,
}

/// What differs from the round before, as the events a subscription would
/// have sent. The first round reports every value, like the answer to a
/// subscription does.
fn changes(
    seen: &mut Seen,
    execution: &Execution,
    panel: &Panel,
    pointers: &Pointers,
) -> Vec<EventKind> {
    let mut events = Vec::new();
    if seen.exec.as_ref() != Some(&execution.state) {
        seen.exec = Some(execution.state.clone());
        events.push(EventKind::Exec(execution.state.clone()));
    }
    if seen.ctrl.as_ref() != Some(&panel.ctrlstate) {
        seen.ctrl = Some(panel.ctrlstate.clone());
        events.push(EventKind::Ctrl(panel.ctrlstate.clone()));
    }
    if seen.opmode.as_ref() != Some(&panel.opmode) {
        seen.opmode = Some(panel.opmode.clone());
        events.push(EventKind::OpMode(panel.opmode.clone()));
    }
    if seen.speed != Some(panel.speed_ratio) {
        seen.speed = Some(panel.speed_ratio);
        events.push(EventKind::Speed(panel.speed_ratio));
    }
    if let Some(pointer) = &pointers.program
        && seen.pointer.as_ref() != Some(pointer)
    {
        seen.pointer = Some(pointer.clone());
        events.push(EventKind::ProgramPointer(pointer.clone()));
    }
    events
}

/// The thread that reads a WebSocket, and how to end it.
struct Reader {
    stop: Arc<AtomicBool>,
    lost: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Reader {
    fn end(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

enum Mode {
    Stream {
        group: String,
        reader: Reader,
    },
    Polling {
        due: Instant,
        seen: Seen,
        failing: bool,
    },
}

/// Reads the stream until it ends or `stop` is set. Events go to `sink`
/// in order; a server's ping is answered; the client's own ping goes out
/// every `ping_every` and must be answered within `pong_within`. A stream
/// that ends by itself is reported once as [`EventKind::Lost`] and marked
/// in `lost`.
fn read_events(
    mut ws: WsClient,
    sink: &Sink,
    stop: &AtomicBool,
    lost: &AtomicBool,
    (ping_every, pong_within): (Duration, Duration),
) {
    let mut last_ping = Instant::now();
    let mut waiting_since: Option<Instant> = None;
    let why = loop {
        if stop.load(Ordering::SeqCst) {
            ws.close();
            return;
        }
        match ws.read(READ_SLICE.min(pong_within)) {
            Ok(Some(Incoming::Message(bytes))) => match timed_events(&bytes) {
                Ok(events) => {
                    for event in events {
                        sink(event);
                    }
                }
                Err(error) => break format!("an event could not be read ({error})"),
            },
            Ok(Some(Incoming::Ping(payload))) => {
                if let Err(error) = ws.pong(&payload) {
                    break error.to_string();
                }
            }
            Ok(Some(Incoming::Pong(_))) => waiting_since = None,
            Ok(Some(Incoming::Close(_))) => break "the controller closed it".to_string(),
            Ok(None) => {}
            Err(error) => break error.to_string(),
        }
        let now = Instant::now();
        match waiting_since {
            Some(since) if now.saturating_duration_since(since) > pong_within => {
                break format!(
                    "the controller did not answer a ping within {} ms",
                    pong_within.as_millis()
                );
            }
            Some(_) => {}
            None if now.saturating_duration_since(last_ping) >= ping_every => {
                if let Err(error) = ws.ping(b"openstation") {
                    break error.to_string();
                }
                last_ping = now;
                waiting_since = Some(now);
            }
            None => {}
        }
    };
    if !stop.load(Ordering::SeqCst) {
        sink(Event::untimed(EventKind::Lost(format!(
            "The event stream from the controller was lost: {why}. OpenStation now asks the \
             controller for its state instead."
        ))));
    }
    lost.store(true, Ordering::SeqCst);
    ws.close();
}

/// Why [`Watch::stream`] gave no event stream.
#[derive(Debug)]
pub(crate) enum NoStream {
    /// The controller did not take the subscription, or the request for
    /// it failed.
    Subscription(RwsError),
    /// The subscription was taken, and its WebSocket could not be opened;
    /// the subscription was ended again.
    Socket(RwsError),
}

/// The event log's clock: the newest message seen, and when to look again.
struct Elog {
    newest: Option<u64>,
    due: Instant,
    off: bool,
}

/// One watched controller.
pub(crate) struct Watch {
    sink: Sink,
    task: String,
    mode: Mode,
    elog: Elog,
}

impl Watch {
    /// Subscribes and opens the WebSocket. The values at the time of the
    /// subscription go to `sink` first, then every event as it arrives.
    ///
    /// # Errors
    ///
    /// The refusal or failure of the subscription, or of the WebSocket,
    /// told apart ([`NoStream`]). A subscription whose WebSocket cannot be
    /// opened is ended again.
    pub(crate) fn stream(
        rws: &mut Rws,
        place: &WsPlace,
        task: &str,
        signals: &[String],
        sink: Sink,
    ) -> Result<Self, NoStream> {
        let subscription = rws
            .subscribe(&resources(task, signals))
            .map_err(NoStream::Subscription)?;
        let cookies = rws.session().cookies().header();
        let target = WsTarget {
            host: &place.host,
            port: place.port,
            path: &subscription.ws_path,
            protocol: rws.dialect().ws_protocol(),
            cookies: cookies.as_deref(),
            gate: place.gate.as_ref(),
        };
        let opened = WsClient::open(&target, place.timeout).and_then(|ws| {
            let stop = Arc::new(AtomicBool::new(false));
            let lost = Arc::new(AtomicBool::new(false));
            let (for_sink, for_stop, for_lost) =
                (Arc::clone(&sink), Arc::clone(&stop), Arc::clone(&lost));
            let times = (place.ping_every, place.pong_within);
            // The values in the answer to the subscription carry no time
            // here: the client reads the answer as RWS documents it.
            for kind in subscription.initial.iter().cloned() {
                sink(Event::untimed(kind));
            }
            thread::Builder::new()
                .name("rws-events".to_string())
                .spawn(move || read_events(ws, &for_sink, &for_stop, &for_lost, times))
                .map(|handle| Reader {
                    stop,
                    lost,
                    handle: Some(handle),
                })
                .map_err(|error| RwsError::NotAllowed {
                    reason: NotAllowed::NotSent(format!(
                        "Not sent: this computer could not start the thread that reads the \
                         controller's events ({error})."
                    )),
                })
        });
        match opened {
            Ok(reader) => Ok(Self {
                elog: Elog::new(rws.now()),
                sink,
                task: task.to_string(),
                mode: Mode::Stream {
                    group: subscription.group,
                    reader,
                },
            }),
            Err(error) => {
                // A client has two groups; one without a stream must not
                // stay behind.
                let _ = rws.unsubscribe(&subscription.group);
                Err(NoStream::Socket(error))
            }
        }
    }

    /// Follows the controller by asking, from now on. `why` is the reason
    /// an event stream could not be had, as a sentence; it is reported
    /// first, then [`EventKind::Polling`]. A connection that has no event
    /// stream by its nature gives no reason: nothing was lost.
    pub(crate) fn polling(rws: &Rws, task: &str, sink: Sink, why: Option<&str>) -> Self {
        if let Some(why) = why {
            sink(Event::untimed(EventKind::Lost(why.to_string())));
        }
        sink(Event::untimed(EventKind::Polling));
        Self {
            elog: Elog::new(rws.now()),
            sink,
            task: task.to_string(),
            mode: Mode::Polling {
                due: rws.now(),
                seen: Seen::default(),
                failing: false,
            },
        }
    }

    /// How the state arrives now.
    pub(crate) fn kind(&self) -> Stream {
        match self.mode {
            Mode::Stream { .. } => Stream::WebSocket,
            Mode::Polling { .. } => Stream::Polling,
        }
    }

    /// The work between requests: a lost stream becomes asking, a round
    /// of asking is made when it is due, and the event log is read when
    /// it is due. Returns the pointers when this call read them.
    pub(crate) fn tick(&mut self, rws: &mut Rws) -> Option<Pointers> {
        let now = rws.now();
        if let Mode::Stream { group, reader } = &mut self.mode
            && reader.lost.load(Ordering::SeqCst)
        {
            // The reader said why the stream ended; its group is of no
            // more use.
            reader.end();
            let _ = rws.unsubscribe(group);
            (self.sink)(Event::untimed(EventKind::Polling));
            self.mode = Mode::Polling {
                due: now,
                seen: Seen::default(),
                failing: false,
            };
        }
        let mut read = None;
        if let Mode::Polling { due, seen, failing } = &mut self.mode
            && now >= *due
        {
            let round = rws.execution().and_then(|execution| {
                let panel = rws.panel()?;
                let pointers = rws.pointers(&self.task)?;
                Ok((execution, panel, pointers))
            });
            match round {
                Ok((execution, panel, pointers)) => {
                    for kind in changes(seen, &execution, &panel, &pointers) {
                        (self.sink)(Event::untimed(kind));
                    }
                    *failing = false;
                    *due = rws.now() + POLL_EVERY;
                    read = Some(pointers);
                }
                Err(error) => {
                    // Said once for a run of failures, not twice a second.
                    if !*failing {
                        (self.sink)(Event::untimed(EventKind::Lost(error.to_string())));
                    }
                    *failing = true;
                    *due = rws.now() + POLL_AFTER_FAILURE;
                }
            }
        }
        self.read_log(rws);
        read
    }

    /// Reads the event log when it is due. The first reading only notes
    /// the newest message: what was in the log before the controller was
    /// watched is not news. A controller that refuses its event log is not
    /// asked again; one that does not answer is asked again later.
    fn read_log(&mut self, rws: &mut Rws) {
        let now = rws.now();
        if self.elog.off || now < self.elog.due {
            return;
        }
        match rws.elog(ELOG_DOMAIN, self.elog.newest, Some(ELOG_LANG)) {
            Ok(messages) => {
                let newest = messages.last().map(|message| message.seq);
                if self.elog.newest.is_some() {
                    for message in messages {
                        (self.sink)(Event::untimed(EventKind::Log(message)));
                    }
                }
                self.elog.newest = Some(newest.or(self.elog.newest).unwrap_or(0));
                self.elog.due = rws.now() + ELOG_EVERY;
            }
            Err(RwsError::Controller { .. }) => self.elog.off = true,
            Err(_) => self.elog.due = rws.now() + POLL_AFTER_FAILURE,
        }
    }

    /// Ends the watch: the reader stops, the WebSocket says goodbye and
    /// the subscription is ended. Nothing is reported.
    pub(crate) fn stop(mut self, rws: &mut Rws) {
        if let Mode::Stream { group, reader } = &mut self.mode {
            reader.end();
            let _ = rws.unsubscribe(group);
        }
    }
}

impl Elog {
    fn new(now: Instant) -> Self {
        Self {
            newest: None,
            due: now,
            off: false,
        }
    }
}

impl Drop for Watch {
    /// A watch that is dropped without [`Watch::stop`] still ends its
    /// reader thread; the subscription then ends with the session.
    fn drop(&mut self) {
        if let Mode::Stream { reader, .. } = &mut self.mode {
            reader.end();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::client::{Position, ReportedCycle};
    use crate::net;
    use crate::ws::accept_for;
    use std::io::{Read, Write};
    use std::sync::Mutex;

    /// The subscription is the brief's one group: the manual's resource
    /// names letter for letter, state at medium priority, signals at high.
    #[test]
    fn the_subscription_names_the_documented_resources() {
        let all = resources("T_ROB1", &["Virtual1/Board1/do1".to_string()]);
        let expected = [
            ("/rw/rapid/execution;ctrlexecstate", Priority::Medium),
            ("/rw/panel/ctrlstate", Priority::Medium),
            ("/rw/panel/opmode", Priority::Medium),
            ("/rw/panel/speedratio", Priority::Medium),
            (
                "/rw/rapid/tasks/T_ROB1/pcp;programpointerchange",
                Priority::Medium,
            ),
            (
                "/rw/iosystem/signals/Virtual1/Board1/do1;state",
                Priority::High,
            ),
        ];
        let got: Vec<(&str, Priority)> = all.iter().map(|(r, p)| (r.as_str(), *p)).collect();
        assert_eq!(got, expected);
        assert_eq!(resources("T_ROB1", &[]).len(), 5);
    }

    /// The mock-only `os-vtime` span (R20) is read into the event's time,
    /// item by item; an item without it has none, and a span that is not
    /// a number of seconds is refused rather than read as no time.
    #[test]
    fn virtual_time_is_read_from_the_mock_span() {
        let message = "<html><body><div class=\"state\"><ul>\
            <li class=\"ios-signalstate-ev\"><a href=\"/rw/iosystem/signals/Virtual1/Board1/do1;state\" \
            rel=\"self\"/><span class=\"lvalue\">1</span><span class=\"os-vtime\">0.250000</span></li>\
            <li class=\"rap-ctrlexecstate-ev\"><span class=\"ctrlexecstate\">stopped</span></li>\
            <li class=\"some-other-ev\"><span class=\"os-vtime\">9.0</span></li>\
            </ul></div></body></html>";
        assert_eq!(
            timed_events(message.as_bytes()).unwrap(),
            [
                Event {
                    kind: EventKind::Signal {
                        path: "Virtual1/Board1/do1".to_string(),
                        lvalue: "1".to_string(),
                    },
                    vtime: Some(0.25),
                },
                Event {
                    kind: EventKind::Exec(ExecState::Stopped),
                    vtime: None,
                },
            ]
        );
        for bad in ["x", "-1.0", "inf", ""] {
            let message = format!(
                "<li class=\"rap-ctrlexecstate-ev\"><span class=\"ctrlexecstate\">running</span>\
                 <span class=\"os-vtime\">{bad}</span></li>"
            );
            let error = timed_events(message.as_bytes()).unwrap_err();
            assert!(
                matches!(&error, RwsError::Protocol(text) if text.contains("virtual time")),
                "{bad}: {error:?}"
            );
        }
    }

    fn pointer(line: u32) -> Pointer {
        Pointer {
            module: "Station".to_string(),
            routine: "main".to_string(),
            begin: Position { line, col: 5 },
            end: Position { line, col: 30 },
        }
    }

    /// A round of asking reports what differs from the round before, and
    /// the first round everything.
    #[test]
    fn a_round_of_asking_reports_only_what_changed() {
        let mut seen = Seen::default();
        let mut execution = Execution {
            state: ExecState::Stopped,
            cycle: ReportedCycle::Once,
        };
        let mut panel = Panel {
            ctrlstate: CtrlState::MotorOn,
            opmode: OpMode::Auto,
            speed_ratio: 100,
        };
        let mut pointers = Pointers {
            program: None,
            motion: None,
        };
        assert_eq!(
            changes(&mut seen, &execution, &panel, &pointers),
            [
                EventKind::Exec(ExecState::Stopped),
                EventKind::Ctrl(CtrlState::MotorOn),
                EventKind::OpMode(OpMode::Auto),
                EventKind::Speed(100),
            ]
        );
        assert_eq!(changes(&mut seen, &execution, &panel, &pointers), []);

        execution.state = ExecState::Running;
        pointers.program = Some(pointer(3));
        assert_eq!(
            changes(&mut seen, &execution, &panel, &pointers),
            [
                EventKind::Exec(ExecState::Running),
                EventKind::ProgramPointer(pointer(3)),
            ]
        );
        panel.speed_ratio = 25;
        panel.opmode = OpMode::ManR;
        pointers.program = Some(pointer(4));
        assert_eq!(
            changes(&mut seen, &execution, &panel, &pointers),
            [
                EventKind::OpMode(OpMode::ManR),
                EventKind::Speed(25),
                EventKind::ProgramPointer(pointer(4)),
            ]
        );
        // A pointer that is no longer set is no event: there is none for it.
        pointers.program = None;
        assert_eq!(changes(&mut seen, &execution, &panel, &pointers), []);
    }

    /// A server that opens the WebSocket and then never answers a ping:
    /// the stream is given up after the pong's time, with one `Lost` that
    /// says why. The times are a test's (30 ms and 100 ms), so nothing
    /// waits the real 25 seconds.
    #[test]
    fn a_stream_without_pongs_is_lost() {
        let listener = net::listen_loopback(0, None).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0u8; 1];
                assert_eq!(stream.read(&mut byte).unwrap(), 1);
                request.push(byte[0]);
            }
            let request = String::from_utf8(request).unwrap();
            let key = request
                .lines()
                .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
                .unwrap();
            let answer = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: \
                 Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                accept_for(key)
            );
            stream.write_all(answer.as_bytes()).unwrap();
            // Reads the client's frames and says nothing, until the client
            // closes the connection.
            let mut frames = Vec::new();
            let _ = stream.read_to_end(&mut frames);
            frames
        });
        let ws = WsClient::open(
            &WsTarget {
                host: "127.0.0.1",
                port,
                path: "/poll/1",
                protocol: "robapi2_subscription",
                cookies: None,
                gate: None,
            },
            Duration::from_secs(10),
        )
        .unwrap();
        let seen: Arc<Mutex<Vec<EventKind>>> = Arc::new(Mutex::new(Vec::new()));
        let for_sink = Arc::clone(&seen);
        let sink: Sink = Arc::new(move |event: Event| {
            assert_eq!(event.vtime, None);
            for_sink.lock().unwrap().push(event.kind);
        });
        let (stop, lost) = (AtomicBool::new(false), AtomicBool::new(false));
        let started = Instant::now();
        read_events(
            ws,
            &sink,
            &stop,
            &lost,
            (Duration::from_millis(30), Duration::from_millis(100)),
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "giving up took {:?}",
            started.elapsed()
        );
        assert!(lost.load(Ordering::SeqCst));
        assert_eq!(
            *seen.lock().unwrap(),
            [EventKind::Lost(
                "The event stream from the controller was lost: the controller did not answer \
                 a ping within 100 ms. OpenStation now asks the controller for its state instead."
                    .to_string()
            )]
        );
        // The server saw one ping (masked, opcode 9) before the goodbye.
        let frames = server.join().unwrap();
        assert_eq!(frames[0], 0x89, "the first frame is a ping");
        assert_eq!(frames[1], 0x80 | 11, "masked, with the payload's length");
    }
}
